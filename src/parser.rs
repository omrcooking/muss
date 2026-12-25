use crate::ast::*;
use crate::lexer::lex;
use crate::token::{FStringPart, Span, Token, TokenKind};

pub fn parse(source: &str) -> Result<Program, String> {
    let tokens = lex(source)?;
    let mut parser = Parser::new(tokens);
    parser.parse_program()
}

pub fn parse_expr_str(source: &str, id_offset: usize) -> Result<(Expr, usize), String> {
    let tokens = lex(source)?;
    let mut parser = Parser::new(tokens);
    parser.next_id = id_offset;
    let expr = parser.parse_expr()?;
    parser.skip_newlines();
    if !parser.at_eof() {
        let sp = parser.cur_span();
        return Err(format!(
            "{}:{}: Beklenmeyen token: {:?}",
            sp.line,
            sp.col,
            parser.peek().kind
        ));
    }
    Ok((expr, parser.next_id))
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    next_id: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            next_id: 1,
        }
    }

    fn alloc_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn make_expr(&mut self, kind: ExprKind, span: Span) -> Expr {
        Expr {
            id: self.alloc_id(),
            kind,
            span,
        }
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_at(&self, offset: usize) -> &TokenKind {
        self.tokens
            .get(self.pos + offset)
            .map(|t| &t.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    fn cur_span(&self) -> Span {
        self.peek().span
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        tok
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek().kind, TokenKind::Newline) {
            self.advance();
        }
    }

    fn expect(&mut self, expected: TokenKind, msg: &str) -> Result<Token, String> {
        if self.peek().kind == expected {
            Ok(self.advance())
        } else {
            let sp = self.cur_span();
            Err(format!(
                "{}:{}: {} beklendi, {:?} bulundu",
                sp.line,
                sp.col,
                msg,
                self.peek().kind
            ))
        }
    }

    fn expect_ident(&mut self, msg: &str) -> Result<(String, Span), String> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(name) => {
                self.advance();
                Ok((name, tok.span))
            }
            _ => Err(format!(
                "{}:{}: {} beklendi, {:?} bulundu",
                tok.span.line, tok.span.col, msg, tok.kind
            )),
        }
    }

    fn eat_newline_or_eof(&mut self) {
        while matches!(self.peek().kind, TokenKind::Newline) {
            self.advance();
        }
    }

    fn parse_program(&mut self) -> Result<Program, String> {
        let mut items = Vec::new();
        self.skip_newlines();
        while !self.at_eof() {
            items.push(self.parse_item()?);
            self.skip_newlines();
        }
        Ok(Program { items })
    }

    fn parse_item(&mut self) -> Result<Item, String> {
        // Check if it's a decorator line: `@name ...`
        // Distinguish from intrinsic expression `@foo(...)` at start of a statement!
        let decorators = if self.is_decorator_start() {
            self.parse_decorators()?
        } else {
            Vec::new()
        };

        if !decorators.is_empty() {
            match self.peek().kind {
                TokenKind::Struct => return Ok(Item::Struct(self.parse_struct(decorators)?)),
                TokenKind::Fn => return Ok(Item::Fn(self.parse_fn(false, decorators)?)),
                TokenKind::Meta => {
                    let sp = self.cur_span();
                    if matches!(self.peek_at(1), TokenKind::Fn) {
                        self.advance(); // meta
                        return Ok(Item::Fn(self.parse_fn(true, decorators)?));
                    }
                    return Err(format!(
                        "{}:{}: Decorator sadece fn, struct, meta fn veya for üzerine konabilir",
                        sp.line, sp.col
                    ));
                }
                TokenKind::For => {
                    return Ok(Item::Stmt(self.parse_for(decorators)?));
                }
                _ => {
                    let sp = self.cur_span();
                    return Err(format!(
                        "{}:{}: Decorator sonrası fn, struct veya for beklendi, {:?} bulundu",
                        sp.line,
                        sp.col,
                        self.peek().kind
                    ));
                }
            }
        }

        match self.peek().kind {
            TokenKind::Use | TokenKind::Import => self.parse_use(),
            TokenKind::Struct => Ok(Item::Struct(self.parse_struct(Vec::new())?)),
            TokenKind::Enum => Ok(Item::Enum(self.parse_enum()?)),
            TokenKind::Fn => Ok(Item::Fn(self.parse_fn(false, Vec::new())?)),
            TokenKind::Meta => self.parse_meta_item(),
            TokenKind::Ident(ref s)
                if s == "type"
                    && matches!(self.peek_at(1), TokenKind::Ident(_))
                    && self.peek_at(2) == &TokenKind::Eq =>
            {
                self.parse_type_alias()
            }
            _ => Ok(Item::Stmt(self.parse_stmt()?)),
        }
    }

    fn is_decorator_start(&self) -> bool {
        if self.peek().kind != TokenKind::At {
            return false;
        }
        // Only treat `@name` / `@name(...)` followed by Newline AND a valid target
        // (fn, struct, meta fn, for, or another decorator) as a decorator.
        // Intrinsics like `@assert(cond, msg)` or `@log(msg)` inside blocks are statements!
        let mut i = 1;
        if !matches!(self.peek_at(i), TokenKind::Ident(_)) {
            return false;
        }
        let name = if let TokenKind::Ident(n) = self.peek_at(i) {
            n.as_str()
        } else {
            return false;
        };
        if matches!(
            name,
            "assert"
                | "log"
                | "fields"
                | "field_count"
                | "env"
                | "include_str"
                | "target"
                | "overboost_enabled"
                | "boost_level"
                | "line"
                | "file"
                | "type_of"
                | "sizeof"
                | "likely"
                | "unlikely"
                | "assume"
                | "prefetch"
                | "cpu_cores"
        ) {
            return false;
        }
        i += 1;
        if matches!(self.peek_at(i), TokenKind::LParen) {
            let mut depth = 0usize;
            while !matches!(self.peek_at(i), TokenKind::Eof) {
                match self.peek_at(i) {
                    TokenKind::LParen => depth += 1,
                    TokenKind::RParen => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
        }
        matches!(self.peek_at(i), TokenKind::Newline)
    }

    fn parse_decorators(&mut self) -> Result<Vec<Decorator>, String> {
        let mut decs = Vec::new();
        while self.is_decorator_start() {
            let sp = self.advance().span; // @
            let (name, _) = self.expect_ident("Decorator adı")?;
            let mut args = Vec::new();
            let mut int_arg = None;
            if self.peek().kind == TokenKind::LParen {
                self.advance();
                while self.peek().kind != TokenKind::RParen && !self.at_eof() {
                    match self.peek().kind.clone() {
                        TokenKind::Ident(s) => {
                            self.advance();
                            args.push(s);
                        }
                        TokenKind::Int(n) => {
                            self.advance();
                            int_arg = Some(n);
                        }
                        TokenKind::Str(s) => {
                            self.advance();
                            args.push(s);
                        }
                        _ => {
                            let esp = self.cur_span();
                            return Err(format!(
                                "{}:{}: Geçersiz decorator argümanı: {:?}",
                                esp.line,
                                esp.col,
                                self.peek().kind
                            ));
                        }
                    }
                    if self.peek().kind == TokenKind::Comma {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "')'")?;
            }
            self.expect(TokenKind::Newline, "Satır sonu")?;
            self.skip_newlines();
            decs.push(Decorator {
                name,
                args,
                int_arg,
                span: sp,
            });
        }
        Ok(decs)
    }

    fn parse_use(&mut self) -> Result<Item, String> {
        let sp = self.advance().span; // use / import
        let (module, is_path) = match self.peek().kind.clone() {
            TokenKind::Str(p) => {
                self.advance();
                (p, true)
            }
            _ => {
                let (m, _) = self.expect_ident("Modül adı veya dosya yolu")?;
                (m, false)
            }
        };
        self.eat_newline_or_eof();
        Ok(Item::Use {
            module,
            is_path,
            span: sp,
        })
    }

    fn parse_enum(&mut self) -> Result<EnumDef, String> {
        let sp = self.expect(TokenKind::Enum, "'enum'")?.span;
        let (name, _) = self.expect_ident("Enum adı")?;
        self.expect(TokenKind::Colon, "':'")?;
        self.expect(TokenKind::Newline, "Satır sonu")?;
        self.expect(TokenKind::Indent, "Girinti")?;
        let mut variants = Vec::new();
        self.skip_newlines();
        while self.peek().kind != TokenKind::Dedent && !self.at_eof() {
            if self.peek().kind == TokenKind::Pass {
                self.advance();
                self.eat_newline_or_eof();
                continue;
            }
            let (v, _) = self.expect_ident("Enum varyantı")?;
            variants.push(v);
            self.eat_newline_or_eof();
            self.skip_newlines();
        }
        self.expect(TokenKind::Dedent, "Girinti sonu")?;
        Ok(EnumDef {
            name,
            variants,
            span: sp,
        })
    }

    fn parse_type_alias(&mut self) -> Result<Item, String> {
        let sp = self.advance().span; // type
        let (name, _) = self.expect_ident("Tip alias adı")?;
        self.expect(TokenKind::Eq, "'='")?;
        let target = self.parse_type()?;
        self.eat_newline_or_eof();
        Ok(Item::TypeAlias {
            name,
            target,
            span: sp,
        })
    }

    fn parse_meta_item(&mut self) -> Result<Item, String> {
        let sp = self.advance().span; // meta
        match self.peek().kind {
            TokenKind::Fn => Ok(Item::Fn(self.parse_fn(true, Vec::new())?)),
            TokenKind::Const => {
                self.advance();
                let (name, _) = self.expect_ident("Sabit adı")?;
                let ty = if self.peek().kind == TokenKind::Colon {
                    self.advance();
                    Some(self.parse_type()?)
                } else {
                    None
                };
                self.expect(TokenKind::Eq, "'='")?;
                let value = self.parse_expr()?;
                self.eat_newline_or_eof();
                Ok(Item::MetaConst {
                    name,
                    ty,
                    value,
                    span: sp,
                })
            }
            TokenKind::When => {
                self.advance();
                let cond = self.parse_expr()?;
                self.expect(TokenKind::Colon, "':'")?;
                self.expect(TokenKind::Newline, "Satır sonu")?;
                self.expect(TokenKind::Indent, "Girinti")?;
                let mut then_items = Vec::new();
                while self.peek().kind != TokenKind::Dedent && !self.at_eof() {
                    then_items.push(self.parse_item()?);
                    self.skip_newlines();
                }
                self.expect(TokenKind::Dedent, "Girinti sonu")?;
                let mut else_items = Vec::new();
                self.skip_newlines();
                if self.peek().kind == TokenKind::Else {
                    self.advance();
                    self.expect(TokenKind::Colon, "':'")?;
                    self.expect(TokenKind::Newline, "Satır sonu")?;
                    self.expect(TokenKind::Indent, "Girinti")?;
                    while self.peek().kind != TokenKind::Dedent && !self.at_eof() {
                        else_items.push(self.parse_item()?);
                        self.skip_newlines();
                    }
                    self.expect(TokenKind::Dedent, "Girinti sonu")?;
                }
                Ok(Item::MetaWhen {
                    cond,
                    then_items,
                    else_items,
                    span: sp,
                })
            }
            TokenKind::Colon => {
                self.advance();
                let body = self.parse_block()?;
                Ok(Item::MetaBlock { body, span: sp })
            }
            _ => Err(format!(
                "{}:{}: 'meta' sonrası fn, const, when veya ':' beklendi, {:?} bulundu",
                sp.line,
                sp.col,
                self.peek().kind
            )),
        }
    }

    fn parse_struct(&mut self, decorators: Vec<Decorator>) -> Result<StructDef, String> {
        let sp = self.expect(TokenKind::Struct, "'struct'")?.span;
        let (name, _) = self.expect_ident("Struct adı")?;
        self.expect(TokenKind::Colon, "':'")?;
        self.expect(TokenKind::Newline, "Satır sonu")?;
        self.expect(TokenKind::Indent, "Girinti")?;

        let mut fields = Vec::new();
        let mut methods = Vec::new();
        self.skip_newlines();
        while self.peek().kind != TokenKind::Dedent && !self.at_eof() {
            if self.peek().kind == TokenKind::Pass {
                self.advance();
                self.eat_newline_or_eof();
                continue;
            }
            let mdecs = if self.is_decorator_start() {
                self.parse_decorators()?
            } else {
                Vec::new()
            };
            if self.peek().kind == TokenKind::Fn {
                methods.push(self.parse_fn(false, mdecs)?);
            } else if !mdecs.is_empty() {
                let esp = self.cur_span();
                return Err(format!(
                    "{}:{}: Struct içinde decorator sadece metot (fn) üzerine konabilir",
                    esp.line, esp.col
                ));
            } else {
                let (fname, fsp) = self.expect_ident("Alan adı")?;
                self.expect(TokenKind::Colon, "':'")?;
                let ty = self.parse_type()?;
                self.eat_newline_or_eof();
                fields.push(FieldDef {
                    name: fname,
                    ty,
                    span: fsp,
                });
            }
            self.skip_newlines();
        }
        self.expect(TokenKind::Dedent, "Girinti sonu")?;

        Ok(StructDef {
            name,
            fields,
            methods,
            decorators,
            has_eq: false,
            has_show: false,
            has_clone: false,
            is_overboost: false,
            align: None,
            is_packed: false,
            span: sp,
        })
    }

    fn parse_fn(&mut self, is_meta: bool, decorators: Vec<Decorator>) -> Result<FnDef, String> {
        let sp = self.expect(TokenKind::Fn, "'fn'")?.span;
        let (name, _) = self.expect_ident("Fonksiyon adı")?;
        self.expect(TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        while self.peek().kind != TokenKind::RParen && !self.at_eof() {
            let psp = self.cur_span();
            let is_mut = if self.peek().kind == TokenKind::Mut {
                self.advance();
                true
            } else {
                false
            };
            if self.peek().kind == TokenKind::SelfKw {
                self.advance();
                params.push(Param {
                    name: "self".to_string(),
                    ty: None,
                    default: None,
                    is_mut,
                    is_self: true,
                    span: psp,
                });
            } else {
                let (pname, _) = self.expect_ident("Parametre adı")?;
                let ty = if self.peek().kind == TokenKind::Colon {
                    self.advance();
                    Some(self.parse_type()?)
                } else {
                    None
                };
                let default = if self.peek().kind == TokenKind::Eq {
                    self.advance();
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                params.push(Param {
                    name: pname,
                    ty,
                    default,
                    is_mut,
                    is_self: false,
                    span: psp,
                });
            }
            if self.peek().kind == TokenKind::Comma {
                self.advance();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RParen, "')'")?;
        let ret_ty = if self.peek().kind == TokenKind::Arrow {
            self.advance();
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(TokenKind::Colon, "':'")?;
        let body = self.parse_block()?;
        Ok(FnDef {
            name,
            params,
            ret_ty,
            body,
            is_meta,
            decorators,
            is_tco: false,
            is_memo: false,
            is_overboost: false,
            is_inline: false,
            is_pure: false,
            is_hot: false,
            overboost_mode: None,
            span: sp,
        })
    }

    fn parse_type(&mut self) -> Result<TypeExpr, String> {
        let base = if self.peek().kind == TokenKind::LParen {
            let sp = self.advance().span;
            let mut args = Vec::new();
            while self.peek().kind != TokenKind::RParen && !self.at_eof() {
                args.push(self.parse_type()?);
                if self.peek().kind == TokenKind::Comma {
                    self.advance();
                } else {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "')'")?;
            TypeExpr {
                name: "__tuple".to_string(),
                args,
                span: sp,
            }
        } else if self.peek().kind == TokenKind::Fn {
            let sp = self.advance().span;
            self.expect(TokenKind::LParen, "'('")?;
            let mut param_tys = Vec::new();
            while self.peek().kind != TokenKind::RParen && !self.at_eof() {
                param_tys.push(self.parse_type()?);
                if self.peek().kind == TokenKind::Comma {
                    self.advance();
                } else {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "')'")?;
            let ret_ty = if self.peek().kind == TokenKind::Arrow {
                self.advance();
                self.parse_type()?
            } else {
                TypeExpr {
                    name: "void".to_string(),
                    args: Vec::new(),
                    span: sp,
                }
            };
            let mut args = Vec::with_capacity(param_tys.len() + 1);
            args.push(ret_ty);
            args.extend(param_tys);
            TypeExpr {
                name: "__fn".to_string(),
                args,
                span: sp,
            }
        } else if self.peek().kind == TokenKind::NoneLit {
            let sp = self.advance().span;
            TypeExpr {
                name: "void".to_string(),
                args: Vec::new(),
                span: sp,
            }
        } else {
            let (name, sp) = self.expect_ident("Tip adı")?;
            let mut args = Vec::new();
            if self.peek().kind == TokenKind::LBracket {
                self.advance();
                while self.peek().kind != TokenKind::RBracket && !self.at_eof() {
                    args.push(self.parse_type()?);
                    if self.peek().kind == TokenKind::Comma {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect(TokenKind::RBracket, "']'")?;
            }
            TypeExpr { name, args, span: sp }
        };

        // Optional suffix `T?`
        if self.peek().kind == TokenKind::Question {
            let sp = self.advance().span;
            return Ok(TypeExpr {
                name: "__opt".to_string(),
                args: vec![base],
                span: sp,
            });
        }
        Ok(base)
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        // Allow single-line suite: `if cond: return 1`
        if self.peek().kind != TokenKind::Newline {
            let stmt = self.parse_stmt()?;
            return Ok(vec![stmt]);
        }
        self.expect(TokenKind::Newline, "Satır sonu")?;
        self.skip_newlines();
        self.expect(TokenKind::Indent, "Girinti")?;
        let mut stmts = Vec::new();
        self.skip_newlines();
        while self.peek().kind != TokenKind::Dedent && !self.at_eof() {
            stmts.push(self.parse_stmt()?);
            self.skip_newlines();
        }
        self.expect(TokenKind::Dedent, "Girinti sonu")?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        if self.is_decorator_start() {
            let decs = self.parse_decorators()?;
            if self.peek().kind == TokenKind::For {
                return self.parse_for(decs);
            }
            let sp = self.cur_span();
            return Err(format!(
                "{}:{}: Blok içi decorator sadece 'for' döngüsüne uygulanabilir",
                sp.line, sp.col
            ));
        }

        // Contextual `overboost:` block statement
        if let TokenKind::Ident(ref name) = self.peek().kind {
            if name == "overboost" && self.peek_at(1) == &TokenKind::Colon {
                let sp = self.advance().span;
                self.advance(); // :
                let body = self.parse_block()?;
                return Ok(Stmt::OverboostBlock { body, span: sp });
            }
        }

        match self.peek().kind {
            TokenKind::If => self.parse_if(),
            TokenKind::While => self.parse_while(),
            TokenKind::For => self.parse_for(Vec::new()),
            TokenKind::Match => self.parse_match(),
            TokenKind::Try => self.parse_try(),
            TokenKind::Raise => {
                let sp = self.advance().span;
                let expr = self.parse_expr()?;
                self.eat_newline_or_eof();
                Ok(Stmt::Raise(expr, sp))
            }
            TokenKind::Defer => {
                let sp = self.advance().span;
                let inner = self.parse_stmt()?;
                Ok(Stmt::Defer(Box::new(inner), sp))
            }
            TokenKind::Return => {
                let sp = self.advance().span;
                let val = if matches!(self.peek().kind, TokenKind::Newline | TokenKind::Eof) {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.eat_newline_or_eof();
                Ok(Stmt::Return(val, sp))
            }
            TokenKind::Break => {
                let sp = self.advance().span;
                self.eat_newline_or_eof();
                Ok(Stmt::Break(sp))
            }
            TokenKind::Continue => {
                let sp = self.advance().span;
                self.eat_newline_or_eof();
                Ok(Stmt::Continue(sp))
            }
            TokenKind::Pass => {
                let sp = self.advance().span;
                self.eat_newline_or_eof();
                Ok(Stmt::Pass(sp))
            }
            TokenKind::Meta => {
                let sp = self.advance().span;
                if self.peek().kind == TokenKind::When {
                    self.advance();
                    let cond = self.parse_expr()?;
                    self.expect(TokenKind::Colon, "':'")?;
                    let then_body = self.parse_block()?;
                    let mut else_body = Vec::new();
                    self.skip_newlines();
                    if self.peek().kind == TokenKind::Else {
                        self.advance();
                        self.expect(TokenKind::Colon, "':'")?;
                        else_body = self.parse_block()?;
                    }
                    Ok(Stmt::MetaWhenStmt {
                        cond,
                        then_body,
                        else_body,
                        span: sp,
                    })
                } else if self.peek().kind == TokenKind::Colon {
                    self.advance();
                    let body = self.parse_block()?;
                    Ok(Stmt::MetaBlockStmt { body, span: sp })
                } else {
                    Err(format!(
                        "{}:{}: Blok içinde 'meta' sonrası 'when' veya ':' beklendi",
                        sp.line, sp.col
                    ))
                }
            }
            TokenKind::Const => {
                // `const x = ...` treated as annotated/plain assignment
                let sp = self.advance().span;
                let (name, _) = self.expect_ident("Değişken adı")?;
                let ty = if self.peek().kind == TokenKind::Colon {
                    self.advance();
                    Some(self.parse_type()?)
                } else {
                    None
                };
                self.expect(TokenKind::Eq, "'='")?;
                let value = self.parse_expr()?;
                self.eat_newline_or_eof();
                Ok(Stmt::Assign {
                    target: AssignTarget::Var(name),
                    ty,
                    op: AssignOp::Set,
                    value,
                    span: sp,
                })
            }
            _ => self.parse_expr_or_assign(),
        }
    }

    fn parse_try(&mut self) -> Result<Stmt, String> {
        let sp = self.expect(TokenKind::Try, "'try'")?.span;
        self.expect(TokenKind::Colon, "':'")?;
        let try_body = self.parse_block()?;
        self.skip_newlines();
        let mut err_var = None;
        let mut except_body = Vec::new();
        if self.peek().kind == TokenKind::Except {
            self.advance();
            if self.peek().kind != TokenKind::Colon {
                let (v, _) = self.expect_ident("Hata değişkeni")?;
                err_var = Some(v);
            }
            self.expect(TokenKind::Colon, "':'")?;
            except_body = self.parse_block()?;
            self.skip_newlines();
        }
        let mut finally_body = Vec::new();
        if self.peek().kind == TokenKind::Finally {
            self.advance();
            self.expect(TokenKind::Colon, "':'")?;
            finally_body = self.parse_block()?;
        }
        Ok(Stmt::Try {
            try_body,
            err_var,
            except_body,
            finally_body,
            span: sp,
        })
    }

    fn parse_expr_or_assign(&mut self) -> Result<Stmt, String> {
        let sp = self.cur_span();
        // Fast check for typed variable declaration: `name: Type = expr`
        if let TokenKind::Ident(_) = self.peek().kind {
            if self.peek_at(1) == &TokenKind::Colon {
                let (name, _) = self.expect_ident("Değişken adı")?;
                self.advance(); // :
                let ty = self.parse_type()?;
                self.expect(TokenKind::Eq, "'='")?;
                let value = self.parse_expr()?;
                self.eat_newline_or_eof();
                return Ok(Stmt::Assign {
                    target: AssignTarget::Var(name),
                    ty: Some(ty),
                    op: AssignOp::Set,
                    value,
                    span: sp,
                });
            }
        }

        let expr = self.parse_expr()?;

        // Multi-target assignment: `a, b = e1, e2` or tuple unpack `q, r = divmod(...)`
        if self.peek().kind == TokenKind::Comma {
            let mut targets = vec![self.expr_to_assign_target(expr, sp)?];
            while self.peek().kind == TokenKind::Comma {
                self.advance();
                let next_e = self.parse_expr()?;
                targets.push(self.expr_to_assign_target(next_e, sp)?);
            }
            self.expect(TokenKind::Eq, "'='")?;
            let first_val = self.parse_expr()?;
            if self.peek().kind == TokenKind::Comma {
                let mut values = vec![first_val];
                while self.peek().kind == TokenKind::Comma {
                    self.advance();
                    values.push(self.parse_expr()?);
                }
                if targets.len() != values.len() {
                    return Err(format!(
                        "{}:{}: Çoklu atamada hedef ({}) ve değer ({}) sayısı eşleşmiyor",
                        sp.line,
                        sp.col,
                        targets.len(),
                        values.len()
                    ));
                }
                self.eat_newline_or_eof();
                return Ok(Stmt::MultiAssign {
                    targets,
                    values,
                    span: sp,
                });
            } else {
                let mut names = Vec::with_capacity(targets.len());
                for t in targets {
                    match t {
                        AssignTarget::Var(v) => names.push(v),
                        _ => {
                            return Err(format!(
                                "{}:{}: Tuple açma (unpack) sadece değişken adlarına yapılabilir",
                                sp.line, sp.col
                            ))
                        }
                    }
                }
                self.eat_newline_or_eof();
                return Ok(Stmt::UnpackAssign {
                    targets: names,
                    value: first_val,
                    span: sp,
                });
            }
        }

        let op = match self.peek().kind {
            TokenKind::Eq => Some(AssignOp::Set),
            TokenKind::PlusEq => Some(AssignOp::Add),
            TokenKind::MinusEq => Some(AssignOp::Sub),
            TokenKind::StarEq => Some(AssignOp::Mul),
            TokenKind::SlashEq => Some(AssignOp::Div),
            TokenKind::SlashSlashEq => Some(AssignOp::FloorDiv),
            TokenKind::PercentEq => Some(AssignOp::Mod),
            TokenKind::AmpEq => Some(AssignOp::BitAnd),
            TokenKind::PipeEq => Some(AssignOp::BitOr),
            TokenKind::CaretEq => Some(AssignOp::BitXor),
            TokenKind::ShlEq => Some(AssignOp::Shl),
            TokenKind::ShrEq => Some(AssignOp::Shr),
            _ => None,
        };
        if let Some(assign_op) = op {
            self.advance();
            let target = self.expr_to_assign_target(expr, sp)?;
            let value = self.parse_expr()?;
            self.eat_newline_or_eof();
            return Ok(Stmt::Assign {
                target,
                ty: None,
                op: assign_op,
                value,
                span: sp,
            });
        }
        self.eat_newline_or_eof();
        Ok(Stmt::Expr(expr))
    }

    fn expr_to_assign_target(&self, expr: Expr, sp: Span) -> Result<AssignTarget, String> {
        match expr.kind {
            ExprKind::Ident(name) => Ok(AssignTarget::Var(name)),
            ExprKind::Field { object, field } => Ok(AssignTarget::Field {
                object: *object,
                field,
            }),
            ExprKind::Index { object, index } => Ok(AssignTarget::Index {
                object: *object,
                index: *index,
            }),
            _ => Err(format!(
                "{}:{}: Geçersiz atama hedefi",
                sp.line, sp.col
            )),
        }
    }

    fn parse_if(&mut self) -> Result<Stmt, String> {
        let sp = self.expect(TokenKind::If, "'if'")?.span;
        let cond = self.parse_expr()?;
        self.expect(TokenKind::Colon, "':'")?;
        let then_body = self.parse_block()?;
        let mut elifs = Vec::new();
        let mut else_body = Vec::new();
        self.skip_newlines();
        while self.peek().kind == TokenKind::Elif {
            self.advance();
            let ec = self.parse_expr()?;
            self.expect(TokenKind::Colon, "':'")?;
            let eb = self.parse_block()?;
            elifs.push((ec, eb));
            self.skip_newlines();
        }
        if self.peek().kind == TokenKind::Else {
            self.advance();
            self.expect(TokenKind::Colon, "':'")?;
            else_body = self.parse_block()?;
        }
        Ok(Stmt::If {
            cond,
            then_body,
            elifs,
            else_body,
            span: sp,
        })
    }

    fn parse_while(&mut self) -> Result<Stmt, String> {
        let sp = self.expect(TokenKind::While, "'while'")?.span;
        let cond = self.parse_expr()?;
        self.expect(TokenKind::Colon, "':'")?;
        let body = self.parse_block()?;
        Ok(Stmt::While {
            cond,
            body,
            span: sp,
        })
    }

    fn parse_for(&mut self, decorators: Vec<Decorator>) -> Result<Stmt, String> {
        let sp = self.expect(TokenKind::For, "'for'")?.span;
        let (var, _) = self.expect_ident("Döngü değişkeni")?;

        // `for k, v in map:` or `for i, x in enumerate(list):`
        if self.peek().kind == TokenKind::Comma {
            self.advance();
            let (var2, _) = self.expect_ident("İkinci döngü değişkeni")?;
            self.expect(TokenKind::In, "'in'")?;
            let iter_expr = self.parse_expr()?;
            self.expect(TokenKind::Colon, "':'")?;
            let body = self.parse_block()?;
            if let ExprKind::Call {
                callee,
                args,
                named_args,
            } = &iter_expr.kind
            {
                if named_args.is_empty() && args.len() == 1 {
                    if let ExprKind::Ident(fname) = &callee.kind {
                        if fname == "enumerate" {
                            return Ok(Stmt::ForPair {
                                var1: var,
                                var2,
                                iter: args[0].clone(),
                                is_enumerate: true,
                                body,
                                decorators,
                                span: sp,
                            });
                        }
                    }
                }
            }
            return Ok(Stmt::ForPair {
                var1: var,
                var2,
                iter: iter_expr,
                is_enumerate: false,
                body,
                decorators,
                span: sp,
            });
        }

        self.expect(TokenKind::In, "'in'")?;

        let first = self.parse_expr()?;
        // Range syntax: `start..end` or `start..=end`
        if matches!(self.peek().kind, TokenKind::DotDot | TokenKind::DotDotEq) {
            let inclusive = self.advance().kind == TokenKind::DotDotEq;
            let end = self.parse_expr()?;
            self.expect(TokenKind::Colon, "':'")?;
            let body = self.parse_block()?;
            return Ok(Stmt::ForRange {
                var,
                start: first,
                end,
                inclusive,
                step: None,
                body,
                decorators,
                span: sp,
            });
        }

        // Pythonic `range(...)` syntax
        if let ExprKind::Call {
            callee,
            args,
            named_args,
        } = &first.kind
        {
            if named_args.is_empty() {
                if let ExprKind::Ident(fname) = &callee.kind {
                    if fname == "range" && (1..=3).contains(&args.len()) {
                        self.expect(TokenKind::Colon, "':'")?;
                        let body = self.parse_block()?;
                        let (start, end, step) = if args.len() == 1 {
                            (
                                self.make_expr(ExprKind::Int(0), sp),
                                args[0].clone(),
                                None,
                            )
                        } else if args.len() == 2 {
                            (args[0].clone(), args[1].clone(), None)
                        } else {
                            (
                                args[0].clone(),
                                args[1].clone(),
                                Some(args[2].clone()),
                            )
                        };
                        return Ok(Stmt::ForRange {
                            var,
                            start,
                            end,
                            inclusive: false,
                            step,
                            body,
                            decorators,
                            span: sp,
                        });
                    }
                }
            }
        }

        self.expect(TokenKind::Colon, "':'")?;
        let body = self.parse_block()?;
        Ok(Stmt::ForIter {
            var,
            iter: first,
            body,
            decorators,
            span: sp,
        })
    }

    fn parse_match(&mut self) -> Result<Stmt, String> {
        let sp = self.expect(TokenKind::Match, "'match'")?.span;
        let expr = self.parse_expr()?;
        self.expect(TokenKind::Colon, "':'")?;
        self.expect(TokenKind::Newline, "Satır sonu")?;
        self.expect(TokenKind::Indent, "Girinti")?;
        let mut arms = Vec::new();
        self.skip_newlines();
        while self.peek().kind != TokenKind::Dedent && !self.at_eof() {
            let asp = self.expect(TokenKind::Case, "'case'")?.span;
            let (pattern, is_wildcard) = match &self.peek().kind {
                TokenKind::Ident(s) if s == "_" => {
                    self.advance();
                    (self.make_expr(ExprKind::Ident("_".to_string()), asp), true)
                }
                _ => (self.parse_expr()?, false),
            };
            self.expect(TokenKind::Colon, "':'")?;
            let body = self.parse_block()?;
            arms.push(MatchArm {
                pattern,
                is_wildcard,
                body,
                span: asp,
            });
            self.skip_newlines();
        }
        self.expect(TokenKind::Dedent, "Girinti sonu")?;
        Ok(Stmt::Match {
            expr,
            arms,
            span: sp,
        })
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<Expr, String> {
        let expr = self.parse_coalesce()?;
        if self.peek().kind == TokenKind::If {
            let sp = self.advance().span;
            let cond = self.parse_coalesce()?;
            self.expect(TokenKind::Else, "'else'")?;
            let else_expr = self.parse_ternary()?;
            return Ok(self.make_expr(
                ExprKind::Ternary {
                    cond: Box::new(cond),
                    then_expr: Box::new(expr),
                    else_expr: Box::new(else_expr),
                },
                sp,
            ));
        }
        Ok(expr)
    }

    fn parse_coalesce(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_or()?;
        while self.peek().kind == TokenKind::QuestionQuestion {
            let sp = self.advance().span;
            let right = self.parse_or()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op: BinOp::Coalesce,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_and()?;
        while self.peek().kind == TokenKind::Or {
            let sp = self.advance().span;
            let right = self.parse_and()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op: BinOp::Or,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_not()?;
        while self.peek().kind == TokenKind::And {
            let sp = self.advance().span;
            let right = self.parse_not()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op: BinOp::And,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_not(&mut self) -> Result<Expr, String> {
        if self.peek().kind == TokenKind::Not {
            let sp = self.advance().span;
            let expr = self.parse_not()?;
            return Ok(self.make_expr(
                ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(expr),
                },
                sp,
            ));
        }
        self.parse_comparison()
    }

    fn parse_comparison(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_bitor()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::BangEq => BinOp::Neq,
                TokenKind::Lt => BinOp::Lt,
                TokenKind::LtEq => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::GtEq => BinOp::Ge,
                TokenKind::In => BinOp::In,
                TokenKind::Not if self.peek_at(1) == &TokenKind::In => {
                    self.advance(); // not
                    BinOp::NotIn
                }
                _ => break,
            };
            let sp = self.advance().span;
            let right = self.parse_bitor()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_bitor(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_bitxor()?;
        while self.peek().kind == TokenKind::Pipe {
            let sp = self.advance().span;
            let right = self.parse_bitxor()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op: BinOp::BitOr,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_bitxor(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_bitand()?;
        while self.peek().kind == TokenKind::Caret {
            let sp = self.advance().span;
            let right = self.parse_bitand()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op: BinOp::BitXor,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_bitand(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_shift()?;
        while self.peek().kind == TokenKind::Amp {
            let sp = self.advance().span;
            let right = self.parse_shift()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op: BinOp::BitAnd,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_shift(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_add()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Shl => BinOp::Shl,
                TokenKind::Shr => BinOp::Shr,
                _ => break,
            };
            let sp = self.advance().span;
            let right = self.parse_add()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_mul()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            let sp = self.advance().span;
            let right = self.parse_mul()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::SlashSlash => BinOp::FloorDiv,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            let sp = self.advance().span;
            let right = self.parse_unary()?;
            left = self.make_expr(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            );
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        match self.peek().kind {
            TokenKind::Minus => {
                let sp = self.advance().span;
                let expr = self.parse_unary()?;
                Ok(self.make_expr(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    sp,
                ))
            }
            TokenKind::Tilde => {
                let sp = self.advance().span;
                let expr = self.parse_unary()?;
                Ok(self.make_expr(
                    ExprKind::Unary {
                        op: UnaryOp::BitNot,
                        expr: Box::new(expr),
                    },
                    sp,
                ))
            }
            TokenKind::Plus => {
                self.advance();
                self.parse_unary()
            }
            _ => self.parse_pow(),
        }
    }

    fn parse_pow(&mut self) -> Result<Expr, String> {
        let left = self.parse_postfix()?;
        if self.peek().kind == TokenKind::StarStar {
            let sp = self.advance().span;
            let right = self.parse_unary()?; // right-associative
            return Ok(self.make_expr(
                ExprKind::Binary {
                    op: BinOp::Pow,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                sp,
            ));
        }
        Ok(left)
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek().kind {
                TokenKind::LParen => {
                    let sp = self.advance().span;
                    let mut args = Vec::new();
                    let mut named_args = Vec::new();
                    while self.peek().kind != TokenKind::RParen && !self.at_eof() {
                        // Named argument: `ident : expr` (used for struct construction)
                        if let TokenKind::Ident(arg_name) = self.peek().kind.clone() {
                            if self.peek_at(1) == &TokenKind::Colon {
                                self.advance();
                                self.advance();
                                let val = self.parse_expr()?;
                                named_args.push((arg_name, val));
                            } else {
                                args.push(self.parse_expr()?);
                            }
                        } else {
                            args.push(self.parse_expr()?);
                        }
                        if self.peek().kind == TokenKind::Comma {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, "')'")?;
                    expr = self.make_expr(
                        ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                            named_args,
                        },
                        sp,
                    );
                }
                TokenKind::Dot => {
                    let sp = self.advance().span;
                    if let TokenKind::Int(idx) = self.peek().kind {
                        self.advance();
                        expr = self.make_expr(
                            ExprKind::TupleIndex {
                                object: Box::new(expr),
                                index: idx.max(0) as usize,
                            },
                            sp,
                        );
                    } else {
                        let (field, _) = self.expect_ident("Alan/metot adı")?;
                        expr = self.make_expr(
                            ExprKind::Field {
                                object: Box::new(expr),
                                field,
                            },
                            sp,
                        );
                    }
                }
                TokenKind::LBracket => {
                    let sp = self.advance().span;
                    if self.peek().kind == TokenKind::Colon {
                        self.advance();
                        let end = if self.peek().kind == TokenKind::RBracket {
                            None
                        } else {
                            Some(Box::new(self.parse_expr()?))
                        };
                        self.expect(TokenKind::RBracket, "']'")?;
                        expr = self.make_expr(
                            ExprKind::Slice {
                                object: Box::new(expr),
                                start: None,
                                end,
                            },
                            sp,
                        );
                    } else {
                        let first = self.parse_expr()?;
                        if self.peek().kind == TokenKind::Colon {
                            self.advance();
                            let end = if self.peek().kind == TokenKind::RBracket {
                                None
                            } else {
                                Some(Box::new(self.parse_expr()?))
                            };
                            self.expect(TokenKind::RBracket, "']'")?;
                            expr = self.make_expr(
                                ExprKind::Slice {
                                    object: Box::new(expr),
                                    start: Some(Box::new(first)),
                                    end,
                                },
                                sp,
                            );
                        } else {
                            self.expect(TokenKind::RBracket, "']'")?;
                            expr = self.make_expr(
                                ExprKind::Index {
                                    object: Box::new(expr),
                                    index: Box::new(first),
                                },
                                sp,
                            );
                        }
                    }
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Int(v) => {
                self.advance();
                Ok(self.make_expr(ExprKind::Int(v), tok.span))
            }
            TokenKind::Float(v) => {
                self.advance();
                Ok(self.make_expr(ExprKind::Float(v), tok.span))
            }
            TokenKind::Bool(v) => {
                self.advance();
                Ok(self.make_expr(ExprKind::Bool(v), tok.span))
            }
            TokenKind::NoneLit => {
                self.advance();
                Ok(self.make_expr(ExprKind::NoneLit, tok.span))
            }
            TokenKind::Pipe => {
                // Lambda expression: `|x: int, y: int| expr` or `|x| expr`
                let sp = self.advance().span;
                let mut params = Vec::new();
                while self.peek().kind != TokenKind::Pipe && !self.at_eof() {
                    let psp = self.cur_span();
                    let (pname, _) = self.expect_ident("Lambda parametresi")?;
                    let ty = if self.peek().kind == TokenKind::Colon {
                        self.advance();
                        Some(self.parse_type()?)
                    } else {
                        None
                    };
                    params.push(Param {
                        name: pname,
                        ty,
                        default: None,
                        is_mut: false,
                        is_self: false,
                        span: psp,
                    });
                    if self.peek().kind == TokenKind::Comma {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect(TokenKind::Pipe, "'|'")?;
                let ret_ty = if self.peek().kind == TokenKind::Arrow {
                    self.advance();
                    Some(self.parse_type()?)
                } else {
                    None
                };
                let body = self.parse_expr()?;
                Ok(self.make_expr(
                    ExprKind::Lambda {
                        params,
                        ret_ty,
                        body: Box::new(body),
                    },
                    sp,
                ))
            }
            TokenKind::Str(s) => {
                self.advance();
                Ok(self.make_expr(ExprKind::Str(s), tok.span))
            }
            TokenKind::FString(parts) => {
                self.advance();
                let mut fparts = Vec::new();
                for p in parts {
                    match p {
                        FStringPart::Literal(l) => fparts.push(FExprPart::Literal(l)),
                        FStringPart::Expr(src) => {
                            let (e, next) = parse_expr_str(&src, self.next_id).map_err(|err| {
                                format!(
                                    "{}:{}: f-string ifadesi hatası ({}): {}",
                                    tok.span.line, tok.span.col, src, err
                                )
                            })?;
                            self.next_id = next;
                            fparts.push(FExprPart::Expr(e));
                        }
                    }
                }
                Ok(self.make_expr(ExprKind::FString(fparts), tok.span))
            }
            TokenKind::Ident(name) => {
                self.advance();
                Ok(self.make_expr(ExprKind::Ident(name), tok.span))
            }
            TokenKind::SelfKw => {
                self.advance();
                Ok(self.make_expr(ExprKind::Ident("self".to_string()), tok.span))
            }
            TokenKind::At => {
                self.advance();
                let (name, _) = self.expect_ident("Intrinsic adı")?;
                let mut args = Vec::new();
                if self.peek().kind == TokenKind::LParen {
                    self.advance();
                    while self.peek().kind != TokenKind::RParen && !self.at_eof() {
                        args.push(self.parse_expr()?);
                        if self.peek().kind == TokenKind::Comma {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, "')'")?;
                }
                Ok(self.make_expr(ExprKind::Intrinsic { name, args }, tok.span))
            }
            TokenKind::LParen => {
                self.advance();
                if self.peek().kind == TokenKind::RParen {
                    self.advance();
                    return Ok(self.make_expr(ExprKind::Tuple(Vec::new()), tok.span));
                }
                let first = self.parse_expr()?;
                if self.peek().kind == TokenKind::Comma {
                    let mut elems = vec![first];
                    while self.peek().kind == TokenKind::Comma {
                        self.advance();
                        if self.peek().kind == TokenKind::RParen {
                            break;
                        }
                        elems.push(self.parse_expr()?);
                    }
                    self.expect(TokenKind::RParen, "')'")?;
                    return Ok(self.make_expr(ExprKind::Tuple(elems), tok.span));
                }
                self.expect(TokenKind::RParen, "')'")?;
                Ok(first)
            }
            TokenKind::LBracket => {
                self.advance();
                if self.peek().kind == TokenKind::RBracket {
                    self.advance();
                    return Ok(self.make_expr(ExprKind::List(Vec::new()), tok.span));
                }
                let first = self.parse_expr()?;
                // List comprehension: `[expr for var in a..b (if cond)?]` or `[expr for var in xs (if cond)?]`
                if self.peek().kind == TokenKind::For {
                    self.advance();
                    let (var, _) = self.expect_ident("Comprehension değişkeni")?;
                    self.expect(TokenKind::In, "'in'")?;
                    let src = self.parse_coalesce()?;
                    let (start, end, inclusive, iter) =
                        if matches!(self.peek().kind, TokenKind::DotDot | TokenKind::DotDotEq) {
                            let inc = self.advance().kind == TokenKind::DotDotEq;
                            let end_e = self.parse_coalesce()?;
                            (Some(Box::new(src)), Some(Box::new(end_e)), inc, None)
                        } else {
                            (None, None, false, Some(Box::new(src)))
                        };
                    let cond = if self.peek().kind == TokenKind::If {
                        self.advance();
                        Some(Box::new(self.parse_expr()?))
                    } else {
                        None
                    };
                    self.expect(TokenKind::RBracket, "']'")?;
                    return Ok(self.make_expr(
                        ExprKind::ListComp {
                            expr: Box::new(first),
                            var,
                            start,
                            end,
                            inclusive,
                            iter,
                            cond,
                        },
                        tok.span,
                    ));
                }
                let mut items = vec![first];
                while self.peek().kind == TokenKind::Comma {
                    self.advance();
                    if self.peek().kind == TokenKind::RBracket {
                        break;
                    }
                    items.push(self.parse_expr()?);
                }
                self.expect(TokenKind::RBracket, "']'")?;
                Ok(self.make_expr(ExprKind::List(items), tok.span))
            }
            TokenKind::LBrace => {
                self.advance();
                if self.peek().kind == TokenKind::RBrace {
                    self.advance();
                    return Ok(self.make_expr(ExprKind::Map(Vec::new()), tok.span));
                }
                let first = self.parse_expr()?;
                if self.peek().kind == TokenKind::Colon {
                    self.advance();
                    let first_v = self.parse_expr()?;
                    let mut pairs = vec![(first, first_v)];
                    while self.peek().kind == TokenKind::Comma {
                        self.advance();
                        if self.peek().kind == TokenKind::RBrace {
                            break;
                        }
                        let k = self.parse_expr()?;
                        self.expect(TokenKind::Colon, "':'")?;
                        let v = self.parse_expr()?;
                        pairs.push((k, v));
                    }
                    self.expect(TokenKind::RBrace, "'}'")?;
                    Ok(self.make_expr(ExprKind::Map(pairs), tok.span))
                } else {
                    // Set literal: `{1, 2, 3}`
                    let mut elems = vec![first];
                    while self.peek().kind == TokenKind::Comma {
                        self.advance();
                        if self.peek().kind == TokenKind::RBrace {
                            break;
                        }
                        elems.push(self.parse_expr()?);
                    }
                    self.expect(TokenKind::RBrace, "'}'")?;
                    Ok(self.make_expr(ExprKind::Set(elems), tok.span))
                }
            }
            _ => Err(format!(
                "{}:{}: İfade beklendi, {:?} bulundu",
                tok.span.line, tok.span.col, tok.kind
            )),
        }
    }
}
