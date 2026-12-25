use crate::token::{FStringPart, Span, Token, TokenKind};

pub fn lex(source: &str) -> Result<Vec<Token>, String> {
    let mut lexer = Lexer::new(source);
    lexer.tokenize()
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    col: usize,
    indent_stack: Vec<usize>,
    bracket_depth: usize,
    at_line_start: bool,
    tokens: Vec<Token>,
}

impl Lexer {
    fn new(source: &str) -> Self {
        // Normalize CRLF -> LF
        let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
        Self {
            chars: normalized.chars().collect(),
            pos: 0,
            line: 1,
            col: 1,
            indent_stack: vec![0],
            bracket_depth: 0,
            at_line_start: true,
            tokens: Vec::new(),
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<char> {
        self.chars.get(self.pos + 1).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn span(&self) -> Span {
        Span::new(self.line, self.col)
    }

    fn tokenize(&mut self) -> Result<Vec<Token>, String> {
        while self.pos < self.chars.len() {
            if self.at_line_start && self.bracket_depth == 0 {
                self.handle_indentation()?;
                self.at_line_start = false;
                if self.pos >= self.chars.len() {
                    break;
                }
            }

            let Some(ch) = self.peek() else { break };

            match ch {
                ' ' | '\t' => {
                    self.advance();
                }
                '#' => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.advance();
                    }
                }
                '\n' => {
                    let sp = self.span();
                    self.advance();
                    if self.bracket_depth == 0 {
                        if !matches!(
                            self.tokens.last().map(|t| &t.kind),
                            None | Some(TokenKind::Newline)
                                | Some(TokenKind::Indent)
                                | Some(TokenKind::Dedent)
                        ) {
                            self.tokens.push(Token::new(TokenKind::Newline, sp));
                        }
                        self.at_line_start = true;
                    }
                }
                'f' | 'F' if matches!(self.peek_next(), Some('"') | Some('\'')) => {
                    let sp = self.span();
                    self.advance(); // consume f
                    let quote = self.advance().unwrap();
                    let parts = self.lex_fstring(quote, sp)?;
                    self.tokens.push(Token::new(TokenKind::FString(parts), sp));
                }
                '"' | '\'' => {
                    let sp = self.span();
                    let quote = self.advance().unwrap();
                    let s = self.lex_string(quote, sp)?;
                    self.tokens.push(Token::new(TokenKind::Str(s), sp));
                }
                c if c.is_ascii_digit() => {
                    let sp = self.span();
                    let tok = self.lex_number(sp)?;
                    self.tokens.push(tok);
                }
                c if c.is_ascii_alphabetic() || c == '_' => {
                    let sp = self.span();
                    let ident = self.lex_ident();
                    let kind = match ident.as_str() {
                        "fn" => TokenKind::Fn,
                        "meta" => TokenKind::Meta,
                        "struct" => TokenKind::Struct,
                        "enum" => TokenKind::Enum,
                        "try" => TokenKind::Try,
                        "except" => TokenKind::Except,
                        "finally" => TokenKind::Finally,
                        "raise" => TokenKind::Raise,
                        "defer" => TokenKind::Defer,
                        "none" | "None" => TokenKind::NoneLit,
                        "if" => TokenKind::If,
                        "elif" => TokenKind::Elif,
                        "else" => TokenKind::Else,
                        "while" => TokenKind::While,
                        "for" => TokenKind::For,
                        "in" => TokenKind::In,
                        "match" => TokenKind::Match,
                        "case" => TokenKind::Case,
                        "return" => TokenKind::Return,
                        "break" => TokenKind::Break,
                        "continue" => TokenKind::Continue,
                        "pass" => TokenKind::Pass,
                        "and" => TokenKind::And,
                        "or" => TokenKind::Or,
                        "not" => TokenKind::Not,
                        "true" | "True" => TokenKind::Bool(true),
                        "false" | "False" => TokenKind::Bool(false),
                        "use" => TokenKind::Use,
                        "import" => TokenKind::Import,
                        "mut" => TokenKind::Mut,
                        "const" => TokenKind::Const,
                        "when" => TokenKind::When,
                        "self" => TokenKind::SelfKw,
                        _ => TokenKind::Ident(ident),
                    };
                    self.tokens.push(Token::new(kind, sp));
                }
                _ => {
                    let sp = self.span();
                    let kind = self.lex_punct(sp)?;
                    self.tokens.push(Token::new(kind, sp));
                }
            }
        }

        // Emit trailing newline if needed
        let eof_span = self.span();
        if !matches!(
            self.tokens.last().map(|t| &t.kind),
            None | Some(TokenKind::Newline) | Some(TokenKind::Dedent)
        ) {
            self.tokens.push(Token::new(TokenKind::Newline, eof_span));
        }

        while self.indent_stack.len() > 1 {
            self.indent_stack.pop();
            self.tokens.push(Token::new(TokenKind::Dedent, eof_span));
        }

        self.tokens.push(Token::new(TokenKind::Eof, eof_span));
        Ok(std::mem::take(&mut self.tokens))
    }

    fn handle_indentation(&mut self) -> Result<(), String> {
        loop {
            let start_pos = self.pos;
            let start_col = self.col;
            let mut indent = 0usize;
            while let Some(c) = self.peek() {
                match c {
                    ' ' => {
                        indent += 1;
                        self.advance();
                    }
                    '\t' => {
                        indent += 4;
                        self.advance();
                    }
                    _ => break,
                }
            }

            // Skip blank lines and comment-only lines
            match self.peek() {
                Some('\n') => {
                    self.advance();
                    continue;
                }
                Some('#') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.advance();
                    }
                    if self.peek() == Some('\n') {
                        self.advance();
                        continue;
                    }
                    return Ok(());
                }
                None => return Ok(()),
                _ => {}
            }

            let sp = Span::new(self.line, start_col);
            let current = *self.indent_stack.last().unwrap_or(&0);
            if indent > current {
                self.indent_stack.push(indent);
                self.tokens.push(Token::new(TokenKind::Indent, sp));
            } else if indent < current {
                while let Some(&top) = self.indent_stack.last() {
                    if indent < top {
                        self.indent_stack.pop();
                        self.tokens.push(Token::new(TokenKind::Dedent, sp));
                    } else {
                        break;
                    }
                }
                if *self.indent_stack.last().unwrap_or(&0) != indent {
                    let _ = start_pos;
                    return Err(format!(
                        "{}:{}: Tutarsız girinti (indentation) seviyesi: {} boşluk",
                        sp.line, sp.col, indent
                    ));
                }
            }
            return Ok(());
        }
    }

    fn lex_escape(&mut self, sp: Span) -> Result<char, String> {
        match self.advance() {
            Some('n') => Ok('\n'),
            Some('t') => Ok('\t'),
            Some('r') => Ok('\r'),
            Some('\\') => Ok('\\'),
            Some('"') => Ok('"'),
            Some('\'') => Ok('\''),
            Some('0') => Ok('\0'),
            Some(c) => Err(format!(
                "{}:{}: Bilinmeyen kaçış dizisi: \\{}",
                sp.line, sp.col, c
            )),
            None => Err(format!(
                "{}:{}: String içinde beklenmeyen dosya sonu",
                sp.line, sp.col
            )),
        }
    }

    fn lex_string(&mut self, quote: char, start: Span) -> Result<String, String> {
        let mut s = String::new();
        // Triple-quoted multiline string support: """...""" or '''...'''
        if self.peek() == Some(quote) && self.peek_next() == Some(quote) {
            self.advance();
            self.advance();
            while let Some(c) = self.advance() {
                if c == quote && self.peek() == Some(quote) && self.peek_next() == Some(quote) {
                    self.advance();
                    self.advance();
                    return Ok(s);
                } else if c == '\\' {
                    let esc = self.lex_escape(self.span())?;
                    s.push(esc);
                } else {
                    s.push(c);
                }
            }
            return Err(format!(
                "{}:{}: Kapatılmamış çok satırlı string sabiti",
                start.line, start.col
            ));
        }
        while let Some(c) = self.advance() {
            if c == quote {
                return Ok(s);
            } else if c == '\\' {
                let esc = self.lex_escape(self.span())?;
                s.push(esc);
            } else {
                s.push(c);
            }
        }
        Err(format!(
            "{}:{}: Kapatılmamış string sabiti",
            start.line, start.col
        ))
    }

    fn lex_fstring(&mut self, quote: char, start: Span) -> Result<Vec<FStringPart>, String> {
        let mut parts = Vec::new();
        let mut lit = String::new();

        while let Some(c) = self.advance() {
            if c == quote {
                if !lit.is_empty() {
                    parts.push(FStringPart::Literal(lit));
                }
                return Ok(parts);
            } else if c == '\\' {
                let esc = self.lex_escape(self.span())?;
                lit.push(esc);
            } else if c == '{' {
                if self.peek() == Some('{') {
                    self.advance();
                    lit.push('{');
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(FStringPart::Literal(std::mem::take(&mut lit)));
                }
                let mut expr_src = String::new();
                let mut depth = 1usize;
                while let Some(ec) = self.advance() {
                    if ec == '{' {
                        depth += 1;
                        expr_src.push(ec);
                    } else if ec == '}' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        expr_src.push(ec);
                    } else if ec == ':' && depth == 1 {
                        expr_src.push(ec);
                    } else {
                        expr_src.push(ec);
                    }
                }
                if depth != 0 {
                    return Err(format!(
                        "{}:{}: f-string içinde kapatılmamış '{{'",
                        start.line, start.col
                    ));
                }
                if expr_src.trim().is_empty() {
                    return Err(format!(
                        "{}:{}: f-string içinde boş '{{}}' ifadesi",
                        start.line, start.col
                    ));
                }
                parts.push(FStringPart::Expr(expr_src));
            } else if c == '}' && self.peek() == Some('}') {
                self.advance();
                lit.push('}');
            } else {
                lit.push(c);
            }
        }
        Err(format!(
            "{}:{}: Kapatılmamış f-string sabiti",
            start.line, start.col
        ))
    }

    fn lex_number(&mut self, sp: Span) -> Result<Token, String> {
        let mut raw = String::new();
        // Hex prefix 0x
        if self.peek() == Some('0') && matches!(self.peek_next(), Some('x') | Some('X')) {
            self.advance();
            self.advance();
            let mut hex = String::new();
            while let Some(c) = self.peek() {
                if c.is_ascii_hexdigit() {
                    hex.push(c);
                    self.advance();
                } else if c == '_' {
                    self.advance();
                } else {
                    break;
                }
            }
            let val = i64::from_str_radix(&hex, 16)
                .map_err(|_| format!("{}:{}: Geçersiz hex sayı: 0x{}", sp.line, sp.col, hex))?;
            return Ok(Token::new(TokenKind::Int(val), sp));
        }

        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                raw.push(c);
                self.advance();
            } else if c == '_' {
                self.advance();
            } else {
                break;
            }
        }

        let mut is_float = false;
        if self.peek() == Some('.')
            && self.peek_next() != Some('.')
            && matches!(self.peek_next(), Some(c) if c.is_ascii_digit())
        {
            is_float = true;
            raw.push('.');
            self.advance();
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    raw.push(c);
                    self.advance();
                } else if c == '_' {
                    self.advance();
                } else {
                    break;
                }
            }
        }

        if matches!(self.peek(), Some('e') | Some('E')) {
            is_float = true;
            raw.push(self.advance().unwrap());
            if matches!(self.peek(), Some('+') | Some('-')) {
                raw.push(self.advance().unwrap());
            }
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    raw.push(c);
                    self.advance();
                } else {
                    break;
                }
            }
        }

        if is_float {
            let val = raw
                .parse::<f64>()
                .map_err(|_| format!("{}:{}: Geçersiz ondalık sayı: {}", sp.line, sp.col, raw))?;
            Ok(Token::new(TokenKind::Float(val), sp))
        } else {
            let val = raw
                .parse::<i64>()
                .map_err(|_| format!("{}:{}: Geçersiz tam sayı: {}", sp.line, sp.col, raw))?;
            Ok(Token::new(TokenKind::Int(val), sp))
        }
    }

    fn lex_ident(&mut self) -> String {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == '_' {
                s.push(c);
                self.advance();
            } else {
                break;
            }
        }
        s
    }

    fn lex_punct(&mut self, sp: Span) -> Result<TokenKind, String> {
        let c = self.advance().unwrap();
        let kind = match c {
            '(' => {
                self.bracket_depth += 1;
                TokenKind::LParen
            }
            ')' => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
                TokenKind::RParen
            }
            '[' => {
                self.bracket_depth += 1;
                TokenKind::LBracket
            }
            ']' => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
                TokenKind::RBracket
            }
            '{' => {
                self.bracket_depth += 1;
                TokenKind::LBrace
            }
            '}' => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
                TokenKind::RBrace
            }
            ':' => TokenKind::Colon,
            ',' => TokenKind::Comma,
            '@' => TokenKind::At,
            '~' => TokenKind::Tilde,
            '?' => {
                if self.peek() == Some('?') {
                    self.advance();
                    TokenKind::QuestionQuestion
                } else {
                    TokenKind::Question
                }
            }
            '&' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::AmpEq
                } else {
                    TokenKind::Amp
                }
            }
            '|' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::PipeEq
                } else {
                    TokenKind::Pipe
                }
            }
            '^' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::CaretEq
                } else {
                    TokenKind::Caret
                }
            }
            '.' => {
                if self.peek() == Some('.') {
                    self.advance();
                    if self.peek() == Some('=') {
                        self.advance();
                        TokenKind::DotDotEq
                    } else {
                        TokenKind::DotDot
                    }
                } else {
                    TokenKind::Dot
                }
            }
            '+' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::PlusEq
                } else {
                    TokenKind::Plus
                }
            }
            '-' => {
                if self.peek() == Some('>') {
                    self.advance();
                    TokenKind::Arrow
                } else if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::MinusEq
                } else {
                    TokenKind::Minus
                }
            }
            '*' => {
                if self.peek() == Some('*') {
                    self.advance();
                    TokenKind::StarStar
                } else if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::StarEq
                } else {
                    TokenKind::Star
                }
            }
            '/' => {
                if self.peek() == Some('/') {
                    self.advance();
                    if self.peek() == Some('=') {
                        self.advance();
                        TokenKind::SlashSlashEq
                    } else {
                        TokenKind::SlashSlash
                    }
                } else if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::SlashEq
                } else {
                    TokenKind::Slash
                }
            }
            '%' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::PercentEq
                } else {
                    TokenKind::Percent
                }
            }
            '=' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::EqEq
                } else {
                    TokenKind::Eq
                }
            }
            '!' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::BangEq
                } else {
                    return Err(format!(
                        "{}:{}: Beklenmeyen karakter '!' ('!=' veya 'not' kullanın)",
                        sp.line, sp.col
                    ));
                }
            }
            '<' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::LtEq
                } else if self.peek() == Some('<') {
                    self.advance();
                    if self.peek() == Some('=') {
                        self.advance();
                        TokenKind::ShlEq
                    } else {
                        TokenKind::Shl
                    }
                } else {
                    TokenKind::Lt
                }
            }
            '>' => {
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::GtEq
                } else if self.peek() == Some('>') {
                    self.advance();
                    if self.peek() == Some('=') {
                        self.advance();
                        TokenKind::ShrEq
                    } else {
                        TokenKind::Shr
                    }
                } else {
                    TokenKind::Gt
                }
            }
            other => {
                return Err(format!(
                    "{}:{}: Beklenmeyen karakter '{}'",
                    sp.line, sp.col, other
                ));
            }
        };
        Ok(kind)
    }
}
