use crate::token::Span;

#[derive(Debug, Clone)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Item {
    Use {
        module: String,
        is_path: bool,
        span: Span,
    },
    Struct(StructDef),
    Enum(EnumDef),
    TypeAlias {
        name: String,
        target: TypeExpr,
        span: Span,
    },
    Fn(FnDef),
    MetaConst {
        name: String,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Span,
    },
    MetaBlock {
        body: Vec<Stmt>,
        span: Span,
    },
    MetaWhen {
        cond: Expr,
        then_items: Vec<Item>,
        else_items: Vec<Item>,
        span: Span,
    },
    Stmt(Stmt),
}

#[derive(Debug, Clone)]
pub struct Decorator {
    pub name: String,
    pub args: Vec<String>,
    pub int_arg: Option<i64>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub name: String,
    pub args: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FieldDef {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<FieldDef>,
    pub methods: Vec<FnDef>,
    pub decorators: Vec<Decorator>,
    pub has_eq: bool,
    pub has_show: bool,
    pub has_clone: bool,
    pub is_overboost: bool,
    pub align: Option<i64>,
    pub is_packed: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub default: Option<Expr>,
    pub is_mut: bool,
    pub is_self: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnDef {
    pub name: String,
    pub params: Vec<Param>,
    pub ret_ty: Option<TypeExpr>,
    pub body: Vec<Stmt>,
    pub is_meta: bool,
    pub decorators: Vec<Decorator>,
    pub is_tco: bool,
    pub is_memo: bool,
    pub is_overboost: bool,
    pub is_inline: bool,
    pub is_pure: bool,
    pub is_hot: bool,
    pub overboost_mode: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AssignTarget {
    Var(String),
    Field { object: Expr, field: String },
    Index { object: Expr, index: Expr },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Expr,
    pub is_wildcard: bool,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Assign {
        target: AssignTarget,
        ty: Option<TypeExpr>,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    Expr(Expr),
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        elifs: Vec<(Expr, Vec<Stmt>)>,
        else_body: Vec<Stmt>,
        span: Span,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    ForRange {
        var: String,
        start: Expr,
        end: Expr,
        inclusive: bool,
        step: Option<Expr>,
        body: Vec<Stmt>,
        decorators: Vec<Decorator>,
        span: Span,
    },
    ForIter {
        var: String,
        iter: Expr,
        body: Vec<Stmt>,
        decorators: Vec<Decorator>,
        span: Span,
    },
    Match {
        expr: Expr,
        arms: Vec<MatchArm>,
        span: Span,
    },
    Return(Option<Expr>, Span),
    Break(Span),
    Continue(Span),
    Pass(Span),
    MetaWhenStmt {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
        span: Span,
    },
    MetaBlockStmt {
        body: Vec<Stmt>,
        span: Span,
    },
    OverboostBlock {
        body: Vec<Stmt>,
        span: Span,
    },
    MultiAssign {
        targets: Vec<AssignTarget>,
        values: Vec<Expr>,
        span: Span,
    },
    UnpackAssign {
        targets: Vec<String>,
        value: Expr,
        span: Span,
    },
    ForPair {
        var1: String,
        var2: String,
        iter: Expr,
        is_enumerate: bool,
        body: Vec<Stmt>,
        decorators: Vec<Decorator>,
        span: Span,
    },
    Try {
        try_body: Vec<Stmt>,
        err_var: Option<String>,
        except_body: Vec<Stmt>,
        finally_body: Vec<Stmt>,
        span: Span,
    },
    Raise(Expr, Span),
    Defer(Box<Stmt>, Span),
}

#[derive(Debug, Clone)]
pub enum FExprPart {
    Literal(String),
    Expr(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    Pow,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    In,
    NotIn,
    Coalesce,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub id: usize,
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    FString(Vec<FExprPart>),
    Ident(String),
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        named_args: Vec<(String, Expr)>,
    },
    Field {
        object: Box<Expr>,
        field: String,
    },
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    Slice {
        object: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
    },
    Intrinsic {
        name: String,
        args: Vec<Expr>,
    },
    NoneLit,
    Tuple(Vec<Expr>),
    TupleIndex {
        object: Box<Expr>,
        index: usize,
    },
    Set(Vec<Expr>),
    ListComp {
        expr: Box<Expr>,
        var: String,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
        inclusive: bool,
        iter: Option<Box<Expr>>,
        cond: Option<Box<Expr>>,
    },
    Lambda {
        params: Vec<Param>,
        ret_ty: Option<TypeExpr>,
        body: Box<Expr>,
    },
}

pub struct IdGen {
    next: usize,
}

impl IdGen {
    pub fn new(start: usize) -> Self {
        Self { next: start }
    }

    pub fn next_id(&mut self) -> usize {
        let id = self.next;
        self.next += 1;
        id
    }

    pub fn reassign_program(&mut self, prog: &mut Program) {
        for item in &mut prog.items {
            self.reassign_item(item);
        }
    }

    fn reassign_item(&mut self, item: &mut Item) {
        match item {
            Item::Use { .. } | Item::Enum(_) | Item::TypeAlias { .. } => {}
            Item::Struct(sd) => {
                for m in &mut sd.methods {
                    for p in &mut m.params {
                        if let Some(d) = &mut p.default {
                            self.reassign_expr(d);
                        }
                    }
                    for s in &mut m.body {
                        self.reassign_stmt(s);
                    }
                }
            }
            Item::Fn(fd) => {
                for p in &mut fd.params {
                    if let Some(d) = &mut p.default {
                        self.reassign_expr(d);
                    }
                }
                for s in &mut fd.body {
                    self.reassign_stmt(s);
                }
            }
            Item::MetaConst { value, .. } => self.reassign_expr(value),
            Item::MetaBlock { body, .. } => {
                for s in body {
                    self.reassign_stmt(s);
                }
            }
            Item::MetaWhen {
                cond,
                then_items,
                else_items,
                ..
            } => {
                self.reassign_expr(cond);
                for it in then_items {
                    self.reassign_item(it);
                }
                for it in else_items {
                    self.reassign_item(it);
                }
            }
            Item::Stmt(s) => self.reassign_stmt(s),
        }
    }

    fn reassign_stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Assign { target, value, .. } => {
                match target {
                    AssignTarget::Var(_) => {}
                    AssignTarget::Field { object, .. } => self.reassign_expr(object),
                    AssignTarget::Index { object, index } => {
                        self.reassign_expr(object);
                        self.reassign_expr(index);
                    }
                }
                self.reassign_expr(value);
            }
            Stmt::Expr(e) => self.reassign_expr(e),
            Stmt::If {
                cond,
                then_body,
                elifs,
                else_body,
                ..
            } => {
                self.reassign_expr(cond);
                for s in then_body {
                    self.reassign_stmt(s);
                }
                for (c, b) in elifs {
                    self.reassign_expr(c);
                    for s in b {
                        self.reassign_stmt(s);
                    }
                }
                for s in else_body {
                    self.reassign_stmt(s);
                }
            }
            Stmt::While { cond, body, .. } => {
                self.reassign_expr(cond);
                for s in body {
                    self.reassign_stmt(s);
                }
            }
            Stmt::ForRange {
                start,
                end,
                step,
                body,
                ..
            } => {
                self.reassign_expr(start);
                self.reassign_expr(end);
                if let Some(st) = step {
                    self.reassign_expr(st);
                }
                for s in body {
                    self.reassign_stmt(s);
                }
            }
            Stmt::ForIter { iter, body, .. } => {
                self.reassign_expr(iter);
                for s in body {
                    self.reassign_stmt(s);
                }
            }
            Stmt::Match { expr, arms, .. } => {
                self.reassign_expr(expr);
                for arm in arms {
                    self.reassign_expr(&mut arm.pattern);
                    for s in &mut arm.body {
                        self.reassign_stmt(s);
                    }
                }
            }
            Stmt::Return(Some(e), _) => self.reassign_expr(e),
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) | Stmt::Pass(_) => {}
            Stmt::MetaWhenStmt {
                cond,
                then_body,
                else_body,
                ..
            } => {
                self.reassign_expr(cond);
                for s in then_body {
                    self.reassign_stmt(s);
                }
                for s in else_body {
                    self.reassign_stmt(s);
                }
            }
            Stmt::MetaBlockStmt { body, .. } | Stmt::OverboostBlock { body, .. } => {
                for s in body {
                    self.reassign_stmt(s);
                }
            }
            Stmt::MultiAssign {
                targets, values, ..
            } => {
                for t in targets {
                    match t {
                        AssignTarget::Var(_) => {}
                        AssignTarget::Field { object, .. } => self.reassign_expr(object),
                        AssignTarget::Index { object, index } => {
                            self.reassign_expr(object);
                            self.reassign_expr(index);
                        }
                    }
                }
                for v in values {
                    self.reassign_expr(v);
                }
            }
            Stmt::UnpackAssign { value, .. } => self.reassign_expr(value),
            Stmt::ForPair { iter, body, .. } => {
                self.reassign_expr(iter);
                for s in body {
                    self.reassign_stmt(s);
                }
            }
            Stmt::Try {
                try_body,
                except_body,
                finally_body,
                ..
            } => {
                for s in try_body {
                    self.reassign_stmt(s);
                }
                for s in except_body {
                    self.reassign_stmt(s);
                }
                for s in finally_body {
                    self.reassign_stmt(s);
                }
            }
            Stmt::Raise(e, _) => self.reassign_expr(e),
            Stmt::Defer(s, _) => self.reassign_stmt(s),
        }
    }

    pub fn reassign_expr(&mut self, expr: &mut Expr) {
        expr.id = self.next_id();
        match &mut expr.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Ident(_) => {}
            ExprKind::FString(parts) => {
                for p in parts {
                    if let FExprPart::Expr(e) = p {
                        self.reassign_expr(e);
                    }
                }
            }
            ExprKind::List(items) => {
                for it in items {
                    self.reassign_expr(it);
                }
            }
            ExprKind::Map(pairs) => {
                for (k, v) in pairs {
                    self.reassign_expr(k);
                    self.reassign_expr(v);
                }
            }
            ExprKind::Unary { expr: inner, .. } => self.reassign_expr(inner),
            ExprKind::Binary { left, right, .. } => {
                self.reassign_expr(left);
                self.reassign_expr(right);
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.reassign_expr(cond);
                self.reassign_expr(then_expr);
                self.reassign_expr(else_expr);
            }
            ExprKind::Call {
                callee,
                args,
                named_args,
            } => {
                self.reassign_expr(callee);
                for a in args {
                    self.reassign_expr(a);
                }
                for (_, a) in named_args {
                    self.reassign_expr(a);
                }
            }
            ExprKind::Field { object, .. } => self.reassign_expr(object),
            ExprKind::Index { object, index } => {
                self.reassign_expr(object);
                self.reassign_expr(index);
            }
            ExprKind::Slice { object, start, end } => {
                self.reassign_expr(object);
                if let Some(s) = start {
                    self.reassign_expr(s);
                }
                if let Some(e) = end {
                    self.reassign_expr(e);
                }
            }
            ExprKind::Intrinsic { args, .. } => {
                for a in args {
                    self.reassign_expr(a);
                }
            }
            ExprKind::NoneLit => {}
            ExprKind::Tuple(items) | ExprKind::Set(items) => {
                for it in items {
                    self.reassign_expr(it);
                }
            }
            ExprKind::TupleIndex { object, .. } => self.reassign_expr(object),
            ExprKind::ListComp {
                expr: body,
                start,
                end,
                iter,
                cond,
                ..
            } => {
                self.reassign_expr(body);
                if let Some(s) = start {
                    self.reassign_expr(s);
                }
                if let Some(e) = end {
                    self.reassign_expr(e);
                }
                if let Some(it) = iter {
                    self.reassign_expr(it);
                }
                if let Some(c) = cond {
                    self.reassign_expr(c);
                }
            }
            ExprKind::Lambda { body, params, .. } => {
                for p in params {
                    if let Some(d) = &mut p.default {
                        self.reassign_expr(d);
                    }
                }
                self.reassign_expr(body);
            }
        }
    }
}
