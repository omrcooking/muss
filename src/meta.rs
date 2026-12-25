use crate::ast::*;
use crate::token::Span;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct MetaStats {
    pub meta_calls_evaluated: usize,
    pub meta_consts_baked: usize,
    pub derives_generated: usize,
    pub meta_asserts_passed: usize,
    pub meta_when_folded: usize,
    pub logs: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum MetaVal {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    List(Vec<MetaVal>),
    Void,
}

impl MetaVal {
    fn to_truthy(&self) -> bool {
        match self {
            MetaVal::Bool(b) => *b,
            MetaVal::Int(n) => *n != 0,
            MetaVal::Float(f) => *f != 0.0,
            MetaVal::Str(s) => !s.is_empty(),
            MetaVal::List(v) => !v.is_empty(),
            MetaVal::Void => false,
        }
    }

    fn display(&self) -> String {
        match self {
            MetaVal::Int(n) => n.to_string(),
            MetaVal::Float(f) => {
                if f.fract() == 0.0 && f.is_finite() {
                    format!("{:.1}", f)
                } else {
                    format!("{}", f)
                }
            }
            MetaVal::Bool(b) => {
                if *b {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            }
            MetaVal::Str(s) => s.clone(),
            MetaVal::List(items) => {
                let inner: Vec<String> = items.iter().map(|i| i.display()).collect();
                format!("[{}]", inner.join(", "))
            }
            MetaVal::Void => "void".to_string(),
        }
    }

    fn to_expr(&self, id_gen: &mut IdGen, span: Span) -> Result<Expr, String> {
        let kind = match self {
            MetaVal::Int(n) => ExprKind::Int(*n),
            MetaVal::Float(f) => ExprKind::Float(*f),
            MetaVal::Bool(b) => ExprKind::Bool(*b),
            MetaVal::Str(s) => ExprKind::Str(s.clone()),
            MetaVal::List(items) => {
                let mut exprs = Vec::with_capacity(items.len());
                for it in items {
                    exprs.push(it.to_expr(id_gen, span)?);
                }
                ExprKind::List(exprs)
            }
            MetaVal::Void => {
                return Err(format!(
                    "{}:{}: 'void' compile-time değeri ifade olarak kullanılamaz",
                    span.line, span.col
                ));
            }
        };
        Ok(Expr {
            id: id_gen.next_id(),
            kind,
            span,
        })
    }
}

enum ControlFlow {
    None,
    Return(MetaVal),
    Break,
    Continue,
}

pub struct MetaOptions {
    pub source_path: PathBuf,
    pub overboost: bool,
    pub boost_level: u8,
    pub print_logs: bool,
}

pub fn expand(program: &mut Program, opts: &MetaOptions) -> Result<MetaStats, String> {
    let mut ctx = MetaCtx {
        meta_fns: HashMap::new(),
        structs: HashMap::new(),
        consts: HashMap::new(),
        stats: MetaStats::default(),
        id_gen: IdGen::new(1_000_000),
        source_dir: opts
            .source_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf(),
        source_file: opts.source_path.display().to_string(),
        overboost: opts.overboost,
        boost_level: opts.boost_level,
        print_logs: opts.print_logs,
        steps: 0,
        step_limit: 2_000_000,
    };

    // Pass 1: collect meta functions and struct schemas
    collect_declarations(&program.items, &mut ctx)?;

    // Pass 2: expand top-level items (meta when, meta const, meta blocks, derives, calls)
    let orig_items = std::mem::take(&mut program.items);
    let expanded = ctx.expand_items(orig_items)?;
    program.items = expanded;

    Ok(ctx.stats)
}

fn collect_declarations(items: &[Item], ctx: &mut MetaCtx) -> Result<(), String> {
    for item in items {
        match item {
            Item::Fn(fd) if fd.is_meta => {
                ctx.meta_fns.insert(fd.name.clone(), fd.clone());
            }
            Item::Struct(sd) => {
                ctx.structs.insert(
                    sd.name.clone(),
                    sd.fields.iter().map(|f| f.name.clone()).collect(),
                );
            }
            Item::MetaWhen {
                then_items,
                else_items,
                ..
            } => {
                // Pre-collect struct names/meta fns inside winning branch during expansion
                let _ = (then_items, else_items);
            }
            _ => {}
        }
    }
    Ok(())
}

struct MetaCtx {
    meta_fns: HashMap<String, FnDef>,
    structs: HashMap<String, Vec<String>>,
    consts: HashMap<String, MetaVal>,
    stats: MetaStats,
    id_gen: IdGen,
    source_dir: PathBuf,
    source_file: String,
    overboost: bool,
    boost_level: u8,
    print_logs: bool,
    steps: usize,
    step_limit: usize,
}

impl MetaCtx {
    fn tick(&mut self, span: Span) -> Result<(), String> {
        self.steps += 1;
        if self.steps > self.step_limit {
            return Err(format!(
                "{}:{}: Compile-time meta adım sınırı aşıldı ({} adım) — sonsuz meta döngü/özyineleme olabilir",
                span.line, span.col, self.step_limit
            ));
        }
        Ok(())
    }

    fn expand_items(&mut self, items: Vec<Item>) -> Result<Vec<Item>, String> {
        let mut out = Vec::new();
        for item in items {
            match item {
                Item::Use { .. } | Item::Enum(_) | Item::TypeAlias { .. } => out.push(item),
                Item::Fn(mut fd) => {
                    if fd.is_meta {
                        self.meta_fns.insert(fd.name.clone(), fd);
                        continue;
                    }
                    self.apply_fn_decorators(&mut fd)?;
                    for p in &mut fd.params {
                        if let Some(d) = p.default.take() {
                            p.default = Some(self.expand_expr(d)?);
                        }
                    }
                    fd.body = self.expand_stmts(fd.body)?;
                    out.push(Item::Fn(fd));
                }
                Item::Struct(mut sd) => {
                    self.structs.insert(
                        sd.name.clone(),
                        sd.fields.iter().map(|f| f.name.clone()).collect(),
                    );
                    self.apply_struct_derives(&mut sd)?;
                    for m in &mut sd.methods {
                        self.apply_fn_decorators(m)?;
                        m.body = self.expand_stmts(std::mem::take(&mut m.body))?;
                    }
                    out.push(Item::Struct(sd));
                }
                Item::MetaConst {
                    name,
                    ty,
                    value,
                    span,
                } => {
                    let mut env = self.consts.clone();
                    let val = self.eval_expr(&value, &mut env)?;
                    let folded = val.to_expr(&mut self.id_gen, span)?;
                    self.consts.insert(name.clone(), val);
                    self.stats.meta_consts_baked += 1;
                    out.push(Item::Stmt(Stmt::Assign {
                        target: AssignTarget::Var(name),
                        ty,
                        op: AssignOp::Set,
                        value: folded,
                        span,
                    }));
                }
                Item::MetaBlock { body, .. } => {
                    let mut env = self.consts.clone();
                    let _ = self.exec_stmts(&body, &mut env)?;
                    for (k, v) in env {
                        self.consts.insert(k, v);
                    }
                }
                Item::MetaWhen {
                    cond,
                    then_items,
                    else_items,
                    ..
                } => {
                    let mut env = self.consts.clone();
                    let c = self.eval_expr(&cond, &mut env)?;
                    self.stats.meta_when_folded += 1;
                    let chosen = if c.to_truthy() {
                        then_items
                    } else {
                        else_items
                    };
                    // Collect any structs or meta fns in the winning branch
                    collect_declarations(&chosen, self)?;
                    let sub = self.expand_items(chosen)?;
                    out.extend(sub);
                }
                Item::Stmt(s) => {
                    let expanded = self.expand_stmt(s)?;
                    for es in expanded {
                        out.push(Item::Stmt(es));
                    }
                }
            }
        }
        Ok(out)
    }

    fn apply_fn_decorators(&mut self, fd: &mut FnDef) -> Result<(), String> {
        for d in &fd.decorators {
            match d.name.as_str() {
                "overboost" => {
                    fd.is_overboost = true;
                    fd.is_hot = true;
                    if let Some(m) = d.args.first() {
                        fd.overboost_mode = Some(m.clone());
                    }
                }
                "inline" => fd.is_inline = true,
                "memo" => fd.is_memo = true,
                "pure" => fd.is_pure = true,
                "hot" => fd.is_hot = true,
                "unroll" | "parallel" | "simd" | "vectorize" => {}
                other => {
                    return Err(format!(
                        "{}:{}: Bilinmeyen fonksiyon decorator'ı: @{}",
                        d.span.line, d.span.col, other
                    ));
                }
            }
        }
        Ok(())
    }

    fn apply_struct_derives(&mut self, sd: &mut StructDef) -> Result<(), String> {
        let decs = sd.decorators.clone();
        for d in decs {
            if d.name == "derive" {
                for trait_name in &d.args {
                    match trait_name.as_str() {
                        "Show" => {
                            if !sd.has_show {
                                sd.has_show = true;
                                self.stats.derives_generated += 1;
                                let m = self.generate_show_method(sd);
                                sd.methods.push(m);
                            }
                        }
                        "Eq" => {
                            if !sd.has_eq {
                                sd.has_eq = true;
                                self.stats.derives_generated += 1;
                            }
                        }
                        "Clone" => {
                            if !sd.has_clone {
                                sd.has_clone = true;
                                self.stats.derives_generated += 1;
                                let m = self.generate_clone_method(sd);
                                sd.methods.push(m);
                            }
                        }
                        other => {
                            return Err(format!(
                                "{}:{}: Bilinmeyen @derive özelliği: '{}'",
                                d.span.line, d.span.col, other
                            ));
                        }
                    }
                }
            } else if d.name == "overboost" {
                sd.is_overboost = true;
                for m in &mut sd.methods {
                    m.is_overboost = true;
                    m.is_hot = true;
                }
            } else if d.name == "align" {
                let a = d.int_arg.unwrap_or(32);
                sd.align = Some(a.max(1));
            } else if d.name == "packed" {
                sd.is_packed = true;
            } else {
                return Err(format!(
                    "{}:{}: Bilinmeyen struct decorator'ı: @{}",
                    d.span.line, d.span.col, d.name
                ));
            }
        }
        Ok(())
    }

    fn generate_show_method(&mut self, sd: &StructDef) -> FnDef {
        let sp = sd.span;
        let mut parts = Vec::new();
        parts.push(FExprPart::Literal(format!("{}(", sd.name)));
        for (idx, field) in sd.fields.iter().enumerate() {
            if idx > 0 {
                parts.push(FExprPart::Literal(", ".to_string()));
            }
            parts.push(FExprPart::Literal(format!("{}=", field.name)));
            let self_expr = Expr {
                id: self.id_gen.next_id(),
                kind: ExprKind::Ident("self".to_string()),
                span: sp,
            };
            let field_expr = Expr {
                id: self.id_gen.next_id(),
                kind: ExprKind::Field {
                    object: Box::new(self_expr),
                    field: field.name.clone(),
                },
                span: sp,
            };
            parts.push(FExprPart::Expr(field_expr));
        }
        parts.push(FExprPart::Literal(")".to_string()));
        let fstr = Expr {
            id: self.id_gen.next_id(),
            kind: ExprKind::FString(parts),
            span: sp,
        };
        FnDef {
            name: "to_str".to_string(),
            params: vec![Param {
                name: "self".to_string(),
                ty: None,
                default: None,
                is_mut: false,
                is_self: true,
                span: sp,
            }],
            ret_ty: Some(TypeExpr {
                name: "str".to_string(),
                args: Vec::new(),
                span: sp,
            }),
            body: vec![Stmt::Return(Some(fstr), sp)],
            is_meta: false,
            decorators: Vec::new(),
            is_tco: false,
            is_memo: false,
            is_overboost: false,
            is_inline: false,
            is_pure: false,
            is_hot: false,
            overboost_mode: None,
            span: sp,
        }
    }

    fn generate_clone_method(&mut self, sd: &StructDef) -> FnDef {
        let sp = sd.span;
        let callee = Expr {
            id: self.id_gen.next_id(),
            kind: ExprKind::Ident(sd.name.clone()),
            span: sp,
        };
        let mut args = Vec::new();
        for f in &sd.fields {
            let self_expr = Expr {
                id: self.id_gen.next_id(),
                kind: ExprKind::Ident("self".to_string()),
                span: sp,
            };
            args.push(Expr {
                id: self.id_gen.next_id(),
                kind: ExprKind::Field {
                    object: Box::new(self_expr),
                    field: f.name.clone(),
                },
                span: sp,
            });
        }
        let call = Expr {
            id: self.id_gen.next_id(),
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args,
                named_args: Vec::new(),
            },
            span: sp,
        };
        FnDef {
            name: "clone".to_string(),
            params: vec![Param {
                name: "self".to_string(),
                ty: None,
                default: None,
                is_mut: false,
                is_self: true,
                span: sp,
            }],
            ret_ty: Some(TypeExpr {
                name: sd.name.clone(),
                args: Vec::new(),
                span: sp,
            }),
            body: vec![Stmt::Return(Some(call), sp)],
            is_meta: false,
            decorators: Vec::new(),
            is_tco: false,
            is_memo: false,
            is_overboost: false,
            is_inline: false,
            is_pure: false,
            is_hot: false,
            overboost_mode: None,
            span: sp,
        }
    }

    fn expand_stmts(&mut self, stmts: Vec<Stmt>) -> Result<Vec<Stmt>, String> {
        let mut out = Vec::new();
        for s in stmts {
            out.extend(self.expand_stmt(s)?);
        }
        Ok(out)
    }

    fn expand_stmt(&mut self, stmt: Stmt) -> Result<Vec<Stmt>, String> {
        match stmt {
            Stmt::MetaWhenStmt {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let mut env = self.consts.clone();
                let c = self.eval_expr(&cond, &mut env)?;
                self.stats.meta_when_folded += 1;
                let chosen = if c.to_truthy() { then_body } else { else_body };
                self.expand_stmts(chosen)
            }
            Stmt::MetaBlockStmt { body, .. } => {
                let mut env = self.consts.clone();
                let _ = self.exec_stmts(&body, &mut env)?;
                for (k, v) in env {
                    self.consts.insert(k, v);
                }
                Ok(Vec::new())
            }
            Stmt::OverboostBlock { body, span } => Ok(vec![Stmt::OverboostBlock {
                body: self.expand_stmts(body)?,
                span,
            }]),
            Stmt::MultiAssign {
                targets,
                values,
                span,
            } => {
                let mut new_targets = Vec::with_capacity(targets.len());
                for mut t in targets {
                    match &mut t {
                        AssignTarget::Var(_) => {}
                        AssignTarget::Field { object, .. } => {
                            *object = self.expand_expr(object.clone())?;
                        }
                        AssignTarget::Index { object, index } => {
                            *object = self.expand_expr(object.clone())?;
                            *index = self.expand_expr(index.clone())?;
                        }
                    }
                    new_targets.push(t);
                }
                let mut new_vals = Vec::with_capacity(values.len());
                for v in values {
                    new_vals.push(self.expand_expr(v)?);
                }
                Ok(vec![Stmt::MultiAssign {
                    targets: new_targets,
                    values: new_vals,
                    span,
                }])
            }
            Stmt::UnpackAssign {
                targets,
                value,
                span,
            } => Ok(vec![Stmt::UnpackAssign {
                targets,
                value: self.expand_expr(value)?,
                span,
            }]),
            Stmt::ForPair {
                var1,
                var2,
                iter,
                is_enumerate,
                body,
                decorators,
                span,
            } => Ok(vec![Stmt::ForPair {
                var1,
                var2,
                iter: self.expand_expr(iter)?,
                is_enumerate,
                body: self.expand_stmts(body)?,
                decorators,
                span,
            }]),
            Stmt::Try {
                try_body,
                err_var,
                except_body,
                finally_body,
                span,
            } => Ok(vec![Stmt::Try {
                try_body: self.expand_stmts(try_body)?,
                err_var,
                except_body: self.expand_stmts(except_body)?,
                finally_body: self.expand_stmts(finally_body)?,
                span,
            }]),
            Stmt::Raise(e, sp) => Ok(vec![Stmt::Raise(self.expand_expr(e)?, sp)]),
            Stmt::Defer(s, sp) => {
                let mut exp = self.expand_stmt(*s)?;
                if let Some(first) = exp.pop() {
                    Ok(vec![Stmt::Defer(Box::new(first), sp)])
                } else {
                    Ok(Vec::new())
                }
            }
            Stmt::Expr(e) => {
                // Handle statement-level compile-time intrinsics (@assert, @log)
                if let ExprKind::Intrinsic { name, args } = &e.kind {
                    if name == "assert" || name == "log" {
                        let mut env = self.consts.clone();
                        let _ = self.eval_intrinsic(name, args, e.span, &mut env)?;
                        return Ok(Vec::new());
                    }
                }
                let e2 = self.expand_expr(e)?;
                Ok(vec![Stmt::Expr(e2)])
            }
            Stmt::Assign {
                mut target,
                ty,
                op,
                value,
                span,
            } => {
                match &mut target {
                    AssignTarget::Var(_) => {}
                    AssignTarget::Field { object, .. } => {
                        *object = self.expand_expr(object.clone())?;
                    }
                    AssignTarget::Index { object, index } => {
                        *object = self.expand_expr(object.clone())?;
                        *index = self.expand_expr(index.clone())?;
                    }
                }
                let v2 = self.expand_expr(value)?;
                Ok(vec![Stmt::Assign {
                    target,
                    ty,
                    op,
                    value: v2,
                    span,
                }])
            }
            Stmt::If {
                cond,
                then_body,
                elifs,
                else_body,
                span,
            } => {
                let c = self.expand_expr(cond)?;
                let tb = self.expand_stmts(then_body)?;
                let mut new_elifs = Vec::new();
                for (ec, eb) in elifs {
                    new_elifs.push((self.expand_expr(ec)?, self.expand_stmts(eb)?));
                }
                let ebody = self.expand_stmts(else_body)?;
                Ok(vec![Stmt::If {
                    cond: c,
                    then_body: tb,
                    elifs: new_elifs,
                    else_body: ebody,
                    span,
                }])
            }
            Stmt::While { cond, body, span } => Ok(vec![Stmt::While {
                cond: self.expand_expr(cond)?,
                body: self.expand_stmts(body)?,
                span,
            }]),
            Stmt::ForRange {
                var,
                start,
                end,
                inclusive,
                step,
                body,
                decorators,
                span,
            } => Ok(vec![Stmt::ForRange {
                var,
                start: self.expand_expr(start)?,
                end: self.expand_expr(end)?,
                inclusive,
                step: match step {
                    Some(st) => Some(self.expand_expr(st)?),
                    None => None,
                },
                body: self.expand_stmts(body)?,
                decorators,
                span,
            }]),
            Stmt::ForIter {
                var,
                iter,
                body,
                decorators,
                span,
            } => Ok(vec![Stmt::ForIter {
                var,
                iter: self.expand_expr(iter)?,
                body: self.expand_stmts(body)?,
                decorators,
                span,
            }]),
            Stmt::Match { expr, arms, span } => {
                let e = self.expand_expr(expr)?;
                let mut new_arms = Vec::new();
                for arm in arms {
                    new_arms.push(MatchArm {
                        pattern: if arm.is_wildcard {
                            arm.pattern
                        } else {
                            self.expand_expr(arm.pattern)?
                        },
                        is_wildcard: arm.is_wildcard,
                        body: self.expand_stmts(arm.body)?,
                        span: arm.span,
                    });
                }
                Ok(vec![Stmt::Match {
                    expr: e,
                    arms: new_arms,
                    span,
                }])
            }
            Stmt::Return(val, sp) => Ok(vec![Stmt::Return(
                match val {
                    Some(e) => Some(self.expand_expr(e)?),
                    None => None,
                },
                sp,
            )]),
            other => Ok(vec![other]),
        }
    }

    fn expand_expr(&mut self, expr: Expr) -> Result<Expr, String> {
        let sp = expr.span;
        let id = expr.id;
        match expr.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::NoneLit => Ok(expr),
            ExprKind::Tuple(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.expand_expr(it)?);
                }
                Ok(Expr {
                    id,
                    kind: ExprKind::Tuple(out),
                    span: sp,
                })
            }
            ExprKind::TupleIndex { object, index } => Ok(Expr {
                id,
                kind: ExprKind::TupleIndex {
                    object: Box::new(self.expand_expr(*object)?),
                    index,
                },
                span: sp,
            }),
            ExprKind::Set(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.expand_expr(it)?);
                }
                Ok(Expr {
                    id,
                    kind: ExprKind::Set(out),
                    span: sp,
                })
            }
            ExprKind::ListComp {
                expr: body,
                var,
                start,
                end,
                inclusive,
                iter,
                cond,
            } => Ok(Expr {
                id,
                kind: ExprKind::ListComp {
                    expr: Box::new(self.expand_expr(*body)?),
                    var,
                    start: match start {
                        Some(s) => Some(Box::new(self.expand_expr(*s)?)),
                        None => None,
                    },
                    end: match end {
                        Some(e) => Some(Box::new(self.expand_expr(*e)?)),
                        None => None,
                    },
                    inclusive,
                    iter: match iter {
                        Some(it) => Some(Box::new(self.expand_expr(*it)?)),
                        None => None,
                    },
                    cond: match cond {
                        Some(c) => Some(Box::new(self.expand_expr(*c)?)),
                        None => None,
                    },
                },
                span: sp,
            }),
            ExprKind::Lambda {
                params,
                ret_ty,
                body,
            } => Ok(Expr {
                id,
                kind: ExprKind::Lambda {
                    params,
                    ret_ty,
                    body: Box::new(self.expand_expr(*body)?),
                },
                span: sp,
            }),
            ExprKind::Ident(ref name) => {
                // Only inline meta consts directly when they are NOT shadowed?
                // Meta consts are also emitted as top-level variables in codegen,
                // except we keep literal baking if referenced in meta contexts.
                // Let's keep Ident untouched at runtime for clean readability unless
                // it's a scalar meta const used inside an overboost/meta call.
                let _ = name;
                Ok(expr)
            }
            ExprKind::FString(parts) => {
                let mut out = Vec::new();
                for p in parts {
                    match p {
                        FExprPart::Literal(l) => out.push(FExprPart::Literal(l)),
                        FExprPart::Expr(e) => out.push(FExprPart::Expr(self.expand_expr(e)?)),
                    }
                }
                Ok(Expr {
                    id,
                    kind: ExprKind::FString(out),
                    span: sp,
                })
            }
            ExprKind::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.expand_expr(it)?);
                }
                Ok(Expr {
                    id,
                    kind: ExprKind::List(out),
                    span: sp,
                })
            }
            ExprKind::Map(pairs) => {
                let mut out = Vec::with_capacity(pairs.len());
                for (k, v) in pairs {
                    out.push((self.expand_expr(k)?, self.expand_expr(v)?));
                }
                Ok(Expr {
                    id,
                    kind: ExprKind::Map(out),
                    span: sp,
                })
            }
            ExprKind::Unary { op, expr: inner } => Ok(Expr {
                id,
                kind: ExprKind::Unary {
                    op,
                    expr: Box::new(self.expand_expr(*inner)?),
                },
                span: sp,
            }),
            ExprKind::Binary { op, left, right } => Ok(Expr {
                id,
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(self.expand_expr(*left)?),
                    right: Box::new(self.expand_expr(*right)?),
                },
                span: sp,
            }),
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => Ok(Expr {
                id,
                kind: ExprKind::Ternary {
                    cond: Box::new(self.expand_expr(*cond)?),
                    then_expr: Box::new(self.expand_expr(*then_expr)?),
                    else_expr: Box::new(self.expand_expr(*else_expr)?),
                },
                span: sp,
            }),
            ExprKind::Call {
                callee,
                args,
                named_args,
            } => {
                // Compile-time evaluation of `meta fn` calls!
                if let ExprKind::Ident(ref fname) = callee.kind {
                    if self.meta_fns.contains_key(fname) && named_args.is_empty() {
                        let mut env = self.consts.clone();
                        let mut eval_args = Vec::with_capacity(args.len());
                        for a in &args {
                            eval_args.push(self.eval_expr(a, &mut env)?);
                        }
                        let val = self.call_meta_fn(fname, eval_args, sp)?;
                        return val.to_expr(&mut self.id_gen, sp);
                    }
                }
                let callee2 = Box::new(self.expand_expr(*callee)?);
                let mut args2 = Vec::with_capacity(args.len());
                for a in args {
                    args2.push(self.expand_expr(a)?);
                }
                let mut named2 = Vec::with_capacity(named_args.len());
                for (k, v) in named_args {
                    named2.push((k, self.expand_expr(v)?));
                }
                Ok(Expr {
                    id,
                    kind: ExprKind::Call {
                        callee: callee2,
                        args: args2,
                        named_args: named2,
                    },
                    span: sp,
                })
            }
            ExprKind::Field { object, field } => Ok(Expr {
                id,
                kind: ExprKind::Field {
                    object: Box::new(self.expand_expr(*object)?),
                    field,
                },
                span: sp,
            }),
            ExprKind::Index { object, index } => Ok(Expr {
                id,
                kind: ExprKind::Index {
                    object: Box::new(self.expand_expr(*object)?),
                    index: Box::new(self.expand_expr(*index)?),
                },
                span: sp,
            }),
            ExprKind::Slice { object, start, end } => Ok(Expr {
                id,
                kind: ExprKind::Slice {
                    object: Box::new(self.expand_expr(*object)?),
                    start: match start {
                        Some(s) => Some(Box::new(self.expand_expr(*s)?)),
                        None => None,
                    },
                    end: match end {
                        Some(e) => Some(Box::new(self.expand_expr(*e)?)),
                        None => None,
                    },
                },
                span: sp,
            }),
            ExprKind::Intrinsic { name, args } => {
                // Keep type/size/overboost intrinsics for typechecker & codegen
                if matches!(
                    name.as_str(),
                    "type_of" | "sizeof" | "likely" | "unlikely" | "assume" | "prefetch"
                ) {
                    let mut args2 = Vec::with_capacity(args.len());
                    for a in args {
                        args2.push(self.expand_expr(a)?);
                    }
                    return Ok(Expr {
                        id,
                        kind: ExprKind::Intrinsic { name, args: args2 },
                        span: sp,
                    });
                }
                let mut env = self.consts.clone();
                let val = self.eval_intrinsic(&name, &args, sp, &mut env)?;
                val.to_expr(&mut self.id_gen, sp)
            }
        }
    }

    fn eval_intrinsic(
        &mut self,
        name: &str,
        args: &[Expr],
        sp: Span,
        env: &mut HashMap<String, MetaVal>,
    ) -> Result<MetaVal, String> {
        match name {
            "assert" => {
                if args.is_empty() {
                    return Err(format!("{}:{}: @assert bir koşul gerektirir", sp.line, sp.col));
                }
                let cond = self.eval_expr(&args[0], env)?;
                if !cond.to_truthy() {
                    let msg = if args.len() >= 2 {
                        self.eval_expr(&args[1], env)?.display()
                    } else {
                        "compile-time assertion failed".to_string()
                    };
                    return Err(format!("{}:{}: @assert BAŞARISIZ: {}", sp.line, sp.col, msg));
                }
                self.stats.meta_asserts_passed += 1;
                Ok(MetaVal::Void)
            }
            "log" => {
                let mut parts = Vec::new();
                for a in args {
                    parts.push(self.eval_expr(a, env)?.display());
                }
                let msg = parts.join(" ");
                if self.print_logs {
                    eprintln!("[meta] {}", msg);
                }
                self.stats.logs.push(msg);
                Ok(MetaVal::Void)
            }
            "fields" => {
                if args.len() != 1 {
                    return Err(format!("{}:{}: @fields(StructAdı) 1 argüman alır", sp.line, sp.col));
                }
                let sname = self.extract_type_name(&args[0])?;
                let fields = self.structs.get(&sname).ok_or_else(|| {
                    format!("{}:{}: Bilinmeyen struct: '{}'", sp.line, sp.col, sname)
                })?;
                Ok(MetaVal::List(
                    fields.iter().map(|f| MetaVal::Str(f.clone())).collect(),
                ))
            }
            "field_count" => {
                if args.len() != 1 {
                    return Err(format!(
                        "{}:{}: @field_count(StructAdı) 1 argüman alır",
                        sp.line, sp.col
                    ));
                }
                let sname = self.extract_type_name(&args[0])?;
                let fields = self.structs.get(&sname).ok_or_else(|| {
                    format!("{}:{}: Bilinmeyen struct: '{}'", sp.line, sp.col, sname)
                })?;
                Ok(MetaVal::Int(fields.len() as i64))
            }
            "env" => {
                if args.is_empty() || args.len() > 2 {
                    return Err(format!(
                        "{}:{}: @env(key, [default]) 1 veya 2 argüman alır",
                        sp.line, sp.col
                    ));
                }
                let key = self.eval_expr(&args[0], env)?.display();
                let default = if args.len() == 2 {
                    self.eval_expr(&args[1], env)?.display()
                } else {
                    String::new()
                };
                Ok(MetaVal::Str(std::env::var(&key).unwrap_or(default)))
            }
            "include_str" => {
                if args.len() != 1 {
                    return Err(format!(
                        "{}:{}: @include_str(yol) 1 argüman alır",
                        sp.line, sp.col
                    ));
                }
                let rel = self.eval_expr(&args[0], env)?.display();
                let full = self.source_dir.join(&rel);
                let content = std::fs::read_to_string(&full).map_err(|e| {
                    format!(
                        "{}:{}: @include_str('{}') okunamadı: {}",
                        sp.line,
                        sp.col,
                        full.display(),
                        e
                    )
                })?;
                Ok(MetaVal::Str(content))
            }
            "target" => Ok(MetaVal::Str(format!(
                "{}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ))),
            "overboost_enabled" => Ok(MetaVal::Bool(self.overboost)),
            "boost_level" => Ok(MetaVal::Int(self.boost_level as i64)),
            "cpu_cores" => Ok(MetaVal::Int(
                std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(1) as i64,
            )),
            "line" => Ok(MetaVal::Int(sp.line as i64)),
            "file" => Ok(MetaVal::Str(self.source_file.clone())),
            other => Err(format!(
                "{}:{}: Bilinmeyen compile-time intrinsic: @{}",
                sp.line, sp.col, other
            )),
        }
    }

    fn extract_type_name(&self, expr: &Expr) -> Result<String, String> {
        match &expr.kind {
            ExprKind::Ident(s) | ExprKind::Str(s) => Ok(s.clone()),
            _ => Err(format!(
                "{}:{}: Struct adı beklendi",
                expr.span.line, expr.span.col
            )),
        }
    }

    fn call_meta_fn(
        &mut self,
        name: &str,
        args: Vec<MetaVal>,
        sp: Span,
    ) -> Result<MetaVal, String> {
        self.tick(sp)?;
        self.stats.meta_calls_evaluated += 1;
        let fd = self
            .meta_fns
            .get(name)
            .cloned()
            .ok_or_else(|| format!("{}:{}: Bilinmeyen meta fonksiyon: '{}'", sp.line, sp.col, name))?;
        if args.len() != fd.params.len() {
            return Err(format!(
                "{}:{}: meta fn '{}' {} argüman bekliyor, {} verildi",
                sp.line,
                sp.col,
                name,
                fd.params.len(),
                args.len()
            ));
        }
        let mut local_env = self.consts.clone();
        for (p, v) in fd.params.iter().zip(args.into_iter()) {
            local_env.insert(p.name.clone(), v);
        }
        match self.exec_stmts(&fd.body, &mut local_env)? {
            ControlFlow::Return(v) => Ok(v),
            _ => Ok(MetaVal::Void),
        }
    }

    fn exec_stmts(
        &mut self,
        stmts: &[Stmt],
        env: &mut HashMap<String, MetaVal>,
    ) -> Result<ControlFlow, String> {
        for s in stmts {
            match self.exec_stmt(s, env)? {
                ControlFlow::None => {}
                other => return Ok(other),
            }
        }
        Ok(ControlFlow::None)
    }

    fn exec_stmt(
        &mut self,
        stmt: &Stmt,
        env: &mut HashMap<String, MetaVal>,
    ) -> Result<ControlFlow, String> {
        match stmt {
            Stmt::Pass(_) => Ok(ControlFlow::None),
            Stmt::Break(_) => Ok(ControlFlow::Break),
            Stmt::Continue(_) => Ok(ControlFlow::Continue),
            Stmt::Return(val, _) => {
                let v = match val {
                    Some(e) => self.eval_expr(e, env)?,
                    None => MetaVal::Void,
                };
                Ok(ControlFlow::Return(v))
            }
            Stmt::Expr(e) => {
                let _ = self.eval_expr(e, env)?;
                Ok(ControlFlow::None)
            }
            Stmt::Assign {
                target,
                op,
                value,
                span,
                ..
            } => {
                self.tick(*span)?;
                let rhs = self.eval_expr(value, env)?;
                match target {
                    AssignTarget::Var(name) => {
                        let new_val = if *op == AssignOp::Set {
                            rhs
                        } else {
                            let cur = env.get(name).cloned().ok_or_else(|| {
                                format!(
                                    "{}:{}: Tanımsız meta değişken: '{}'",
                                    span.line, span.col, name
                                )
                            })?;
                            let bop = match op {
                                AssignOp::Add => BinOp::Add,
                                AssignOp::Sub => BinOp::Sub,
                                AssignOp::Mul => BinOp::Mul,
                                AssignOp::Div => BinOp::Div,
                                AssignOp::FloorDiv => BinOp::FloorDiv,
                                AssignOp::Mod => BinOp::Mod,
                                AssignOp::BitAnd => BinOp::BitAnd,
                                AssignOp::BitOr => BinOp::BitOr,
                                AssignOp::BitXor => BinOp::BitXor,
                                AssignOp::Shl => BinOp::Shl,
                                AssignOp::Shr => BinOp::Shr,
                                AssignOp::Set => unreachable!(),
                            };
                            self.eval_binary(bop, cur, rhs, *span)?
                        };
                        env.insert(name.clone(), new_val);
                    }
                    AssignTarget::Index { object, index } => {
                        if let ExprKind::Ident(lname) = &object.kind {
                            let idx = match self.eval_expr(index, env)? {
                                MetaVal::Int(n) => n,
                                _ => {
                                    return Err(format!(
                                        "{}:{}: Liste indeksi int olmalı",
                                        span.line, span.col
                                    ))
                                }
                            };
                            if let Some(MetaVal::List(vec)) = env.get_mut(lname) {
                                let i = if idx < 0 {
                                    (vec.len() as i64 + idx) as usize
                                } else {
                                    idx as usize
                                };
                                if i >= vec.len() {
                                    return Err(format!(
                                        "{}:{}: Meta liste indeksi sınır dışı",
                                        span.line, span.col
                                    ));
                                }
                                vec[i] = rhs;
                            }
                        } else {
                            return Err(format!(
                                "{}:{}: Desteklenmeyen meta indeks ataması",
                                span.line, span.col
                            ));
                        }
                    }
                    AssignTarget::Field { .. } => {
                        return Err(format!(
                            "{}:{}: Meta blokta alan ataması desteklenmiyor",
                            span.line, span.col
                        ));
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::If {
                cond,
                then_body,
                elifs,
                else_body,
                ..
            } => {
                if self.eval_expr(cond, env)?.to_truthy() {
                    return self.exec_stmts(then_body, env);
                }
                for (ec, eb) in elifs {
                    if self.eval_expr(ec, env)?.to_truthy() {
                        return self.exec_stmts(eb, env);
                    }
                }
                self.exec_stmts(else_body, env)
            }
            Stmt::While { cond, body, span } => {
                while self.eval_expr(cond, env)?.to_truthy() {
                    self.tick(*span)?;
                    match self.exec_stmts(body, env)? {
                        ControlFlow::None | ControlFlow::Continue => {}
                        ControlFlow::Break => break,
                        ControlFlow::Return(v) => return Ok(ControlFlow::Return(v)),
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::ForRange {
                var,
                start,
                end,
                inclusive,
                step,
                body,
                span,
                ..
            } => {
                let s = match self.eval_expr(start, env)? {
                    MetaVal::Int(n) => n,
                    _ => return Err(format!("{}:{}: Meta range int olmalı", span.line, span.col)),
                };
                let e = match self.eval_expr(end, env)? {
                    MetaVal::Int(n) => n,
                    _ => return Err(format!("{}:{}: Meta range int olmalı", span.line, span.col)),
                };
                let st = match step {
                    Some(st_expr) => match self.eval_expr(st_expr, env)? {
                        MetaVal::Int(n) if n != 0 => n,
                        _ => {
                            return Err(format!(
                                "{}:{}: Meta range adımı sıfırdan farklı int olmalı",
                                span.line, span.col
                            ))
                        }
                    },
                    None => 1,
                };
                let mut i = s;
                loop {
                    let cont = if st > 0 {
                        if *inclusive { i <= e } else { i < e }
                    } else if *inclusive {
                        i >= e
                    } else {
                        i > e
                    };
                    if !cont {
                        break;
                    }
                    self.tick(*span)?;
                    env.insert(var.clone(), MetaVal::Int(i));
                    match self.exec_stmts(body, env)? {
                        ControlFlow::None | ControlFlow::Continue => {}
                        ControlFlow::Break => break,
                        ControlFlow::Return(v) => return Ok(ControlFlow::Return(v)),
                    }
                    i += st;
                }
                Ok(ControlFlow::None)
            }
            Stmt::ForIter {
                var,
                iter,
                body,
                span,
                ..
            } => {
                let items = match self.eval_expr(iter, env)? {
                    MetaVal::List(v) => v,
                    _ => {
                        return Err(format!(
                            "{}:{}: Meta for döngüsü liste üzerinde çalışır",
                            span.line, span.col
                        ))
                    }
                };
                for it in items {
                    self.tick(*span)?;
                    env.insert(var.clone(), it);
                    match self.exec_stmts(body, env)? {
                        ControlFlow::None | ControlFlow::Continue => {}
                        ControlFlow::Break => break,
                        ControlFlow::Return(v) => return Ok(ControlFlow::Return(v)),
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::Match { expr, arms, .. } => {
                let target = self.eval_expr(expr, env)?;
                for arm in arms {
                    if arm.is_wildcard {
                        return self.exec_stmts(&arm.body, env);
                    }
                    let pat = self.eval_expr(&arm.pattern, env)?;
                    if self.vals_eq(&target, &pat) {
                        return self.exec_stmts(&arm.body, env);
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::MetaWhenStmt {
                cond,
                then_body,
                else_body,
                ..
            } => {
                if self.eval_expr(cond, env)?.to_truthy() {
                    self.exec_stmts(then_body, env)
                } else {
                    self.exec_stmts(else_body, env)
                }
            }
            Stmt::MetaBlockStmt { body, .. } | Stmt::OverboostBlock { body, .. } => {
                self.exec_stmts(body, env)
            }
            Stmt::MultiAssign { .. }
            | Stmt::UnpackAssign { .. }
            | Stmt::ForPair { .. }
            | Stmt::Try { .. }
            | Stmt::Raise(_, _)
            | Stmt::Defer(_, _) => Err("Bu ifade compile-time meta blok içinde desteklenmiyor".to_string()),
        }
    }

    fn eval_expr(
        &mut self,
        expr: &Expr,
        env: &mut HashMap<String, MetaVal>,
    ) -> Result<MetaVal, String> {
        self.tick(expr.span)?;
        match &expr.kind {
            ExprKind::Int(n) => Ok(MetaVal::Int(*n)),
            ExprKind::Float(f) => Ok(MetaVal::Float(*f)),
            ExprKind::Bool(b) => Ok(MetaVal::Bool(*b)),
            ExprKind::Str(s) => Ok(MetaVal::Str(s.clone())),
            ExprKind::FString(parts) => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        FExprPart::Literal(l) => out.push_str(l),
                        FExprPart::Expr(e) => out.push_str(&self.eval_expr(e, env)?.display()),
                    }
                }
                Ok(MetaVal::Str(out))
            }
            ExprKind::Ident(name) => env.get(name).cloned().ok_or_else(|| {
                format!(
                    "{}:{}: Compile-time meta değişkeni bulunamadı: '{}'",
                    expr.span.line, expr.span.col, name
                )
            }),
            ExprKind::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.eval_expr(it, env)?);
                }
                Ok(MetaVal::List(out))
            }
            ExprKind::Unary { op, expr: inner } => {
                let v = self.eval_expr(inner, env)?;
                match (op, v) {
                    (UnaryOp::Neg, MetaVal::Int(n)) => Ok(MetaVal::Int(n.wrapping_neg())),
                    (UnaryOp::Neg, MetaVal::Float(f)) => Ok(MetaVal::Float(-f)),
                    (UnaryOp::Not, val) => Ok(MetaVal::Bool(!val.to_truthy())),
                    (UnaryOp::BitNot, MetaVal::Int(n)) => Ok(MetaVal::Int(!n)),
                    _ => Err(format!(
                        "{}:{}: Geçersiz meta unary işlem",
                        expr.span.line, expr.span.col
                    )),
                }
            }
            ExprKind::Binary { op, left, right } => {
                if *op == BinOp::And {
                    let l = self.eval_expr(left, env)?;
                    if !l.to_truthy() {
                        return Ok(MetaVal::Bool(false));
                    }
                    let r = self.eval_expr(right, env)?;
                    return Ok(MetaVal::Bool(r.to_truthy()));
                }
                if *op == BinOp::Or {
                    let l = self.eval_expr(left, env)?;
                    if l.to_truthy() {
                        return Ok(MetaVal::Bool(true));
                    }
                    let r = self.eval_expr(right, env)?;
                    return Ok(MetaVal::Bool(r.to_truthy()));
                }
                let l = self.eval_expr(left, env)?;
                let r = self.eval_expr(right, env)?;
                self.eval_binary(*op, l, r, expr.span)
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                if self.eval_expr(cond, env)?.to_truthy() {
                    self.eval_expr(then_expr, env)
                } else {
                    self.eval_expr(else_expr, env)
                }
            }
            ExprKind::Index { object, index } => {
                let obj = self.eval_expr(object, env)?;
                let idx = match self.eval_expr(index, env)? {
                    MetaVal::Int(n) => n,
                    _ => {
                        return Err(format!(
                            "{}:{}: Meta indeks int olmalı",
                            expr.span.line, expr.span.col
                        ))
                    }
                };
                match obj {
                    MetaVal::List(v) => {
                        let i = if idx < 0 {
                            (v.len() as i64 + idx) as usize
                        } else {
                            idx as usize
                        };
                        v.get(i).cloned().ok_or_else(|| {
                            format!(
                                "{}:{}: Meta liste indeksi sınır dışı",
                                expr.span.line, expr.span.col
                            )
                        })
                    }
                    MetaVal::Str(s) => {
                        let chars: Vec<char> = s.chars().collect();
                        let i = if idx < 0 {
                            (chars.len() as i64 + idx) as usize
                        } else {
                            idx as usize
                        };
                        chars
                            .get(i)
                            .map(|c| MetaVal::Str(c.to_string()))
                            .ok_or_else(|| {
                                format!(
                                    "{}:{}: Meta string indeksi sınır dışı",
                                    expr.span.line, expr.span.col
                                )
                            })
                    }
                    _ => Err(format!(
                        "{}:{}: Meta indeksleme desteklenmiyor",
                        expr.span.line, expr.span.col
                    )),
                }
            }
            ExprKind::Call { callee, args, .. } => {
                // Method calls on lists (e.g. `res.push(x)`)
                if let ExprKind::Field { object, field } = &callee.kind {
                    if field == "push" && args.len() == 1 {
                        if let ExprKind::Ident(lname) = &object.kind {
                            let val = self.eval_expr(&args[0], env)?;
                            if let Some(MetaVal::List(vec)) = env.get_mut(lname) {
                                vec.push(val);
                                return Ok(MetaVal::Void);
                            }
                        }
                    } else if field == "len" && args.is_empty() {
                        let obj = self.eval_expr(object, env)?;
                        return match obj {
                            MetaVal::List(v) => Ok(MetaVal::Int(v.len() as i64)),
                            MetaVal::Str(s) => Ok(MetaVal::Int(s.chars().count() as i64)),
                            _ => Err(format!("{}:{}: len() geçersiz", expr.span.line, expr.span.col)),
                        };
                    } else if field == "upper" && args.is_empty() {
                        if let MetaVal::Str(s) = self.eval_expr(object, env)? {
                            return Ok(MetaVal::Str(s.to_uppercase()));
                        }
                    } else if field == "lower" && args.is_empty() {
                        if let MetaVal::Str(s) = self.eval_expr(object, env)? {
                            return Ok(MetaVal::Str(s.to_lowercase()));
                        }
                    }
                }
                if let ExprKind::Ident(fname) = &callee.kind {
                    if self.meta_fns.contains_key(fname) {
                        let mut eval_args = Vec::with_capacity(args.len());
                        for a in args {
                            eval_args.push(self.eval_expr(a, env)?);
                        }
                        return self.call_meta_fn(fname, eval_args, expr.span);
                    }
                    // Built-in compile-time helpers
                    match fname.as_str() {
                        "len" if args.len() == 1 => {
                            let v = self.eval_expr(&args[0], env)?;
                            return match v {
                                MetaVal::List(vec) => Ok(MetaVal::Int(vec.len() as i64)),
                                MetaVal::Str(s) => Ok(MetaVal::Int(s.chars().count() as i64)),
                                _ => Err(format!(
                                    "{}:{}: meta len() liste veya str alır",
                                    expr.span.line, expr.span.col
                                )),
                            };
                        }
                        "str" if args.len() == 1 => {
                            let v = self.eval_expr(&args[0], env)?;
                            return Ok(MetaVal::Str(v.display()));
                        }
                        "int" if args.len() == 1 => {
                            let v = self.eval_expr(&args[0], env)?;
                            return match v {
                                MetaVal::Int(n) => Ok(MetaVal::Int(n)),
                                MetaVal::Float(f) => Ok(MetaVal::Int(f as i64)),
                                MetaVal::Bool(b) => Ok(MetaVal::Int(if b { 1 } else { 0 })),
                                MetaVal::Str(s) => s.trim().parse::<i64>().map(MetaVal::Int).map_err(
                                    |_| format!("{}:{}: Geçersiz int: '{}'", expr.span.line, expr.span.col, s),
                                ),
                                _ => Err(format!("{}:{}: int() dönüştürülemedi", expr.span.line, expr.span.col)),
                            };
                        }
                        "float" if args.len() == 1 => {
                            let v = self.eval_expr(&args[0], env)?;
                            return match v {
                                MetaVal::Int(n) => Ok(MetaVal::Float(n as f64)),
                                MetaVal::Float(f) => Ok(MetaVal::Float(f)),
                                _ => Err(format!("{}:{}: float() dönüştürülemedi", expr.span.line, expr.span.col)),
                            };
                        }
                        "abs" if args.len() == 1 => {
                            return match self.eval_expr(&args[0], env)? {
                                MetaVal::Int(n) => Ok(MetaVal::Int(n.abs())),
                                MetaVal::Float(f) => Ok(MetaVal::Float(f.abs())),
                                _ => Err(format!("{}:{}: abs() sayı alır", expr.span.line, expr.span.col)),
                            };
                        }
                        "min" if args.len() == 2 => {
                            let a = self.eval_expr(&args[0], env)?;
                            let b = self.eval_expr(&args[1], env)?;
                            return match (a, b) {
                                (MetaVal::Int(x), MetaVal::Int(y)) => Ok(MetaVal::Int(x.min(y))),
                                (MetaVal::Float(x), MetaVal::Float(y)) => {
                                    Ok(MetaVal::Float(x.min(y)))
                                }
                                _ => Err(format!("{}:{}: min() tip hatası", expr.span.line, expr.span.col)),
                            };
                        }
                        "max" if args.len() == 2 => {
                            let a = self.eval_expr(&args[0], env)?;
                            let b = self.eval_expr(&args[1], env)?;
                            return match (a, b) {
                                (MetaVal::Int(x), MetaVal::Int(y)) => Ok(MetaVal::Int(x.max(y))),
                                (MetaVal::Float(x), MetaVal::Float(y)) => {
                                    Ok(MetaVal::Float(x.max(y)))
                                }
                                _ => Err(format!("{}:{}: max() tip hatası", expr.span.line, expr.span.col)),
                            };
                        }
                        "print" => {
                            let mut parts = Vec::new();
                            for a in args {
                                parts.push(self.eval_expr(a, env)?.display());
                            }
                            let msg = parts.join(" ");
                            if self.print_logs {
                                eprintln!("[meta] {}", msg);
                            }
                            self.stats.logs.push(msg);
                            return Ok(MetaVal::Void);
                        }
                        _ => {}
                    }
                }
                Err(format!(
                    "{}:{}: Compile-time meta bağlamında çağrılamayan ifade",
                    expr.span.line, expr.span.col
                ))
            }
            ExprKind::Intrinsic { name, args } => self.eval_intrinsic(name, args, expr.span, env),
            _ => Err(format!(
                "{}:{}: Compile-time meta bağlamında desteklenmeyen ifade",
                expr.span.line, expr.span.col
            )),
        }
    }

    fn eval_binary(
        &self,
        op: BinOp,
        left: MetaVal,
        right: MetaVal,
        sp: Span,
    ) -> Result<MetaVal, String> {
        match (op, &left, &right) {
            (BinOp::Eq, _, _) => Ok(MetaVal::Bool(self.vals_eq(&left, &right))),
            (BinOp::Neq, _, _) => Ok(MetaVal::Bool(!self.vals_eq(&left, &right))),
            (BinOp::Add, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Int(a.wrapping_add(*b))),
            (BinOp::Sub, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Int(a.wrapping_sub(*b))),
            (BinOp::Mul, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Int(a.wrapping_mul(*b))),
            (BinOp::Div, MetaVal::Int(a), MetaVal::Int(b)) => {
                if *b == 0 {
                    return Err(format!("{}:{}: Meta sıfıra bölme", sp.line, sp.col));
                }
                Ok(MetaVal::Float(*a as f64 / *b as f64))
            }
            (BinOp::FloorDiv, MetaVal::Int(a), MetaVal::Int(b)) => {
                if *b == 0 {
                    return Err(format!("{}:{}: Meta sıfıra bölme", sp.line, sp.col));
                }
                Ok(MetaVal::Int(a.div_euclid(*b)))
            }
            (BinOp::Mod, MetaVal::Int(a), MetaVal::Int(b)) => {
                if *b == 0 {
                    return Err(format!("{}:{}: Meta sıfıra mod", sp.line, sp.col));
                }
                Ok(MetaVal::Int(a.rem_euclid(*b)))
            }
            (BinOp::Pow, MetaVal::Int(a), MetaVal::Int(b)) if *b >= 0 => {
                Ok(MetaVal::Int(a.wrapping_pow(*b as u32)))
            }
            (BinOp::Pow, MetaVal::Int(a), MetaVal::Int(b)) => {
                Ok(MetaVal::Float((*a as f64).powf(*b as f64)))
            }
            (BinOp::BitAnd, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Int(a & b)),
            (BinOp::BitOr, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Int(a | b)),
            (BinOp::BitXor, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Int(a ^ b)),
            (BinOp::Shl, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Int(a << (*b & 63))),
            (BinOp::Shr, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Int(a >> (*b & 63))),
            (BinOp::Lt, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Bool(a < b)),
            (BinOp::Le, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Bool(a <= b)),
            (BinOp::Gt, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Bool(a > b)),
            (BinOp::Ge, MetaVal::Int(a), MetaVal::Int(b)) => Ok(MetaVal::Bool(a >= b)),
            (BinOp::Add, MetaVal::Str(a), MetaVal::Str(b)) => {
                Ok(MetaVal::Str(format!("{}{}", a, b)))
            }
            (BinOp::Mul, MetaVal::Str(a), MetaVal::Int(n)) => {
                Ok(MetaVal::Str(a.repeat((*n).max(0) as usize)))
            }
            _ => {
                // Float promotion fallback
                let to_f = |v: &MetaVal| match v {
                    MetaVal::Int(n) => Some(*n as f64),
                    MetaVal::Float(f) => Some(*f),
                    _ => None,
                };
                if let (Some(a), Some(b)) = (to_f(&left), to_f(&right)) {
                    return match op {
                        BinOp::Add => Ok(MetaVal::Float(a + b)),
                        BinOp::Sub => Ok(MetaVal::Float(a - b)),
                        BinOp::Mul => Ok(MetaVal::Float(a * b)),
                        BinOp::Div => Ok(MetaVal::Float(a / b)),
                        BinOp::FloorDiv => Ok(MetaVal::Float((a / b).floor())),
                        BinOp::Pow => Ok(MetaVal::Float(a.powf(b))),
                        BinOp::Lt => Ok(MetaVal::Bool(a < b)),
                        BinOp::Le => Ok(MetaVal::Bool(a <= b)),
                        BinOp::Gt => Ok(MetaVal::Bool(a > b)),
                        BinOp::Ge => Ok(MetaVal::Bool(a >= b)),
                        _ => Err(format!(
                            "{}:{}: Desteklenmeyen meta ikili işlem: {:?}",
                            sp.line, sp.col, op
                        )),
                    };
                }
                Err(format!(
                    "{}:{}: Desteklenmeyen meta işlem: {:?} ({:?}, {:?})",
                    sp.line, sp.col, op, left, right
                ))
            }
        }
    }

    fn vals_eq(&self, a: &MetaVal, b: &MetaVal) -> bool {
        match (a, b) {
            (MetaVal::Int(x), MetaVal::Int(y)) => x == y,
            (MetaVal::Float(x), MetaVal::Float(y)) => x == y,
            (MetaVal::Int(x), MetaVal::Float(y)) => (*x as f64) == *y,
            (MetaVal::Float(x), MetaVal::Int(y)) => *x == (*y as f64),
            (MetaVal::Bool(x), MetaVal::Bool(y)) => x == y,
            (MetaVal::Str(x), MetaVal::Str(y)) => x == y,
            (MetaVal::List(x), MetaVal::List(y)) => {
                x.len() == y.len() && x.iter().zip(y.iter()).all(|(a, b)| self.vals_eq(a, b))
            }
            (MetaVal::Void, MetaVal::Void) => true,
            _ => false,
        }
    }
}
