use crate::ast::*;
use crate::stdlib;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    Int,
    Float,
    Bool,
    Str,
    Void,
    NoneType,
    List(Box<Type>),
    Set(Box<Type>),
    Map(Box<Type>, Box<Type>),
    Tuple(Vec<Type>),
    Optional(Box<Type>),
    Fn(Vec<Type>, Box<Type>),
    Struct(String),
    Enum(String),
    Module(String),
    Unknown,
}

impl Type {
    pub fn display(&self) -> String {
        match self {
            Type::Int => "int".to_string(),
            Type::Float => "float".to_string(),
            Type::Bool => "bool".to_string(),
            Type::Str => "str".to_string(),
            Type::Void => "void".to_string(),
            Type::NoneType => "none".to_string(),
            Type::List(t) => format!("list[{}]", t.display()),
            Type::Set(t) => format!("set[{}]", t.display()),
            Type::Map(k, v) => format!("map[{}, {}]", k.display(), v.display()),
            Type::Tuple(ts) => {
                let inner: Vec<String> = ts.iter().map(|t| t.display()).collect();
                format!("({})", inner.join(", "))
            }
            Type::Optional(t) => format!("{}?", t.display()),
            Type::Fn(params, ret) => {
                let p: Vec<String> = params.iter().map(|t| t.display()).collect();
                format!("fn({}) -> {}", p.join(", "), ret.display())
            }
            Type::Struct(s) | Type::Enum(s) => s.clone(),
            Type::Module(m) => format!("module({})", m),
            Type::Unknown => "unknown".to_string(),
        }
    }

    pub fn c_mangle(&self) -> String {
        match self {
            Type::Int => "i64".to_string(),
            Type::Float => "f64".to_string(),
            Type::Bool => "bool".to_string(),
            Type::Str => "str".to_string(),
            Type::Void | Type::NoneType => "void".to_string(),
            Type::List(t) => format!("list_{}", t.c_mangle()),
            Type::Set(t) => format!("set_{}", t.c_mangle()),
            Type::Map(k, v) => format!("map_{}_{}", k.c_mangle(), v.c_mangle()),
            Type::Tuple(ts) => {
                let inner: Vec<String> = ts.iter().map(|t| t.c_mangle()).collect();
                format!("tup_{}", inner.join("_"))
            }
            Type::Optional(t) => format!("opt_{}", t.c_mangle()),
            Type::Fn(params, ret) => {
                let p: Vec<String> = params.iter().map(|t| t.c_mangle()).collect();
                format!("fn_{}_{}", ret.c_mangle(), if p.is_empty() { "v".to_string() } else { p.join("_") })
            }
            Type::Struct(s) => format!("st_{}", s),
            Type::Enum(e) => format!("en_{}", e),
            Type::Module(m) => format!("mod_{}", m),
            Type::Unknown => "i64".to_string(),
        }
    }

    pub fn c_type(&self) -> String {
        match self {
            Type::Int => "int64_t".to_string(),
            Type::Float => "double".to_string(),
            Type::Bool => "bool".to_string(),
            Type::Str => "MussStr".to_string(),
            Type::Void | Type::NoneType => "void".to_string(),
            Type::List(t) => format!("MussList_{}", t.c_mangle()),
            Type::Set(t) => format!("MussSet_{}", t.c_mangle()),
            Type::Map(k, v) => format!("MussMap_{}_{}", k.c_mangle(), v.c_mangle()),
            Type::Tuple(ts) => format!("MussTuple_{}", ts.iter().map(|t| t.c_mangle()).collect::<Vec<_>>().join("_")),
            Type::Optional(t) => format!("MussOpt_{}", t.c_mangle()),
            Type::Fn(_, _) => format!("MussFn_{}", self.c_mangle()),
            Type::Struct(s) => format!("ms_{}", s),
            Type::Enum(e) => format!("me_{}", e),
            Type::Module(_) => "void".to_string(),
            Type::Unknown => "int64_t".to_string(),
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Type::Int | Type::Float)
    }

    pub fn is_concrete(&self) -> bool {
        match self {
            Type::Unknown | Type::NoneType => false,
            Type::List(t) | Type::Set(t) | Type::Optional(t) => t.is_concrete(),
            Type::Map(k, v) => k.is_concrete() && v.is_concrete(),
            Type::Tuple(ts) => ts.iter().all(|t| t.is_concrete()),
            Type::Fn(ps, r) => ps.iter().all(|t| t.is_concrete()) && (**r == Type::Void || r.is_concrete()),
            _ => true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FnSig {
    pub params: Vec<(String, Type, bool)>,
    pub defaults: Vec<Option<Expr>>,
    pub ret: Type,
    pub is_method: bool,
    pub has_self: bool,
    pub self_mut: bool,
}

#[derive(Debug, Clone)]
pub struct StructInfo {
    pub name: String,
    pub fields: Vec<(String, Type)>,
    pub methods: HashMap<String, FnSig>,
    pub has_eq: bool,
    pub has_show: bool,
    pub has_clone: bool,
}

#[derive(Debug, Clone)]
pub struct LambdaInfo {
    pub expr_id: usize,
    pub params: Vec<(String, Type)>,
    pub ret: Type,
    pub body: Expr,
}

#[derive(Debug, Clone, Default)]
pub struct TypeInfo {
    pub expr_types: HashMap<usize, Type>,
    pub typeof_strings: HashMap<usize, String>,
    pub sizeof_types: HashMap<usize, Type>,
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashMap<String, Vec<String>>,
    pub type_aliases: HashMap<String, Type>,
    pub fns: HashMap<String, FnSig>,
    pub global_vars: HashMap<String, Type>,
    pub global_order: Vec<String>,
    pub fn_vars: HashMap<String, HashMap<String, Type>>,
    pub used_list_types: BTreeSet<Type>,
    pub used_set_types: BTreeSet<Type>,
    pub used_map_types: BTreeSet<(Type, Type)>,
    pub used_opt_types: BTreeSet<Type>,
    pub used_tuple_types: BTreeSet<Vec<Type>>,
    pub used_fn_types: BTreeSet<(Vec<Type>, Type)>,
    pub lambdas: Vec<LambdaInfo>,
    pub uses_parallel: bool,
    pub used_modules: BTreeSet<String>,
    pub memo_fns: BTreeSet<String>,
}

pub fn check(program: &Program) -> Result<TypeInfo, String> {
    let mut checker = Checker {
        info: TypeInfo::default(),
        scopes: vec![HashMap::new()],
        current_fn: None,
        current_ret: None,
        inferred_rets: Vec::new(),
        imported_modules: BTreeSet::new(),
        seen_lambdas: BTreeSet::new(),
    };

    for item in &program.items {
        if let Item::Use { module, span, is_path } = item {
            if *is_path {
                continue;
            }
            if !stdlib::is_known_module(module) {
                return Err(format!(
                    "{}:{}: Bilinmeyen stdlib modülü: '{}'",
                    span.line, span.col, module
                ));
            }
            checker.imported_modules.insert(module.clone());
            checker.info.used_modules.insert(module.clone());
            if module == "json" {
                checker.info.used_map_types.insert((Type::Str, Type::Str));
                checker.info.used_list_types.insert(Type::Str);
                checker.info.used_list_types.insert(Type::Int);
            }
        }
    }

    // Pass 1: register enums and struct names
    for item in &program.items {
        match item {
            Item::Enum(ed) => {
                checker.info.enums.insert(ed.name.clone(), ed.variants.clone());
            }
            Item::Struct(sd) => {
                checker.info.structs.insert(
                    sd.name.clone(),
                    StructInfo {
                        name: sd.name.clone(),
                        fields: Vec::new(),
                        methods: HashMap::new(),
                        has_eq: sd.has_eq,
                        has_show: sd.has_show,
                        has_clone: sd.has_clone,
                    },
                );
            }
            _ => {}
        }
    }

    // Pass 1.5: resolve type aliases (allow chained aliases in 2 passes)
    for _ in 0..2 {
        for item in &program.items {
            if let Item::TypeAlias { name, target, .. } = item {
                if let Ok(t) = checker.resolve_type(target) {
                    checker.register_container_type(&t);
                    checker.info.type_aliases.insert(name.clone(), t);
                }
            }
        }
    }

    // Pass 2: resolve struct fields and method signatures
    for item in &program.items {
        if let Item::Struct(sd) = item {
            let mut fields = Vec::new();
            for f in &sd.fields {
                let ft = checker.resolve_type(&f.ty)?;
                checker.register_container_type(&ft);
                fields.push((f.name.clone(), ft));
            }
            let mut methods = HashMap::new();
            for m in &sd.methods {
                let sig = checker.build_fn_sig(m, Some(&sd.name))?;
                methods.insert(m.name.clone(), sig);
            }
            let info = checker.info.structs.get_mut(&sd.name).unwrap();
            info.fields = fields;
            info.methods = methods;
        }
    }

    // Pass 3: register top-level function signatures
    for item in &program.items {
        if let Item::Fn(fd) = item {
            let sig = checker.build_fn_sig(fd, None)?;
            checker.info.fns.insert(fd.name.clone(), sig);
            if fd.is_memo {
                checker.info.memo_fns.insert(fd.name.clone());
            }
        }
    }

    // Pass 4: check top-level statements
    for item in &program.items {
        if let Item::Stmt(s) = item {
            checker.check_stmt(s)?;
        }
    }
    let globals = checker.scopes[0].clone();
    for (k, v) in globals {
        checker.info.global_vars.insert(k, v);
    }

    // Pass 5: check function & method bodies (2 passes for return-type inference)
    for _pass in 0..2 {
        for item in &program.items {
            match item {
                Item::Fn(fd) => checker.check_fn(fd, None)?,
                Item::Struct(sd) => {
                    for m in &sd.methods {
                        checker.check_fn(m, Some(&sd.name))?;
                    }
                }
                _ => {}
            }
        }
    }

    // Final top-level pass so expr_types reflect inferred function return types
    for item in &program.items {
        if let Item::Stmt(s) = item {
            checker.check_stmt(s)?;
        }
    }
    let globals = checker.scopes[0].clone();
    for (k, v) in globals {
        checker.info.global_vars.insert(k, v);
    }

    // Filter concrete container types
    checker.info.used_list_types = checker
        .info
        .used_list_types
        .iter()
        .cloned()
        .filter(|t| t.is_concrete())
        .collect();
    checker.info.used_set_types = checker
        .info
        .used_set_types
        .iter()
        .cloned()
        .filter(|t| t.is_concrete())
        .collect();
    checker.info.used_map_types = checker
        .info
        .used_map_types
        .iter()
        .cloned()
        .filter(|(k, v)| k.is_concrete() && v.is_concrete())
        .collect();
    checker.info.used_opt_types = checker
        .info
        .used_opt_types
        .iter()
        .cloned()
        .filter(|t| t.is_concrete())
        .collect();
    checker.info.used_tuple_types = checker
        .info
        .used_tuple_types
        .iter()
        .cloned()
        .filter(|ts| ts.iter().all(|t| t.is_concrete()))
        .collect();

    Ok(checker.info)
}

struct Checker {
    info: TypeInfo,
    scopes: Vec<HashMap<String, Type>>,
    current_fn: Option<String>,
    current_ret: Option<Type>,
    inferred_rets: Vec<Type>,
    imported_modules: BTreeSet<String>,
    seen_lambdas: BTreeSet<usize>,
}

impl Checker {
    fn resolve_type(&self, te: &TypeExpr) -> Result<Type, String> {
        match te.name.as_str() {
            "int" | "i64" => Ok(Type::Int),
            "float" | "f64" => Ok(Type::Float),
            "bool" => Ok(Type::Bool),
            "str" | "string" => Ok(Type::Str),
            "void" | "None" | "none" => Ok(Type::Void),
            "list" => {
                if te.args.len() != 1 {
                    return Err(format!(
                        "{}:{}: list[T] tam 1 tip argümanı alır",
                        te.span.line, te.span.col
                    ));
                }
                Ok(Type::List(Box::new(self.resolve_type(&te.args[0])?)))
            }
            "set" => {
                if te.args.len() != 1 {
                    return Err(format!(
                        "{}:{}: set[T] tam 1 tip argümanı alır",
                        te.span.line, te.span.col
                    ));
                }
                Ok(Type::Set(Box::new(self.resolve_type(&te.args[0])?)))
            }
            "map" => {
                if te.args.len() != 2 {
                    return Err(format!(
                        "{}:{}: map[K, V] tam 2 tip argümanı alır",
                        te.span.line, te.span.col
                    ));
                }
                Ok(Type::Map(
                    Box::new(self.resolve_type(&te.args[0])?),
                    Box::new(self.resolve_type(&te.args[1])?),
                ))
            }
            "__opt" => Ok(Type::Optional(Box::new(self.resolve_type(&te.args[0])?))),
            "__tuple" => {
                let mut ts = Vec::with_capacity(te.args.len());
                for a in &te.args {
                    ts.push(self.resolve_type(a)?);
                }
                Ok(Type::Tuple(ts))
            }
            "__fn" => {
                let ret = self.resolve_type(&te.args[0])?;
                let mut ps = Vec::with_capacity(te.args.len() - 1);
                for a in &te.args[1..] {
                    ps.push(self.resolve_type(a)?);
                }
                Ok(Type::Fn(ps, Box::new(ret)))
            }
            other => {
                if let Some(alias) = self.info.type_aliases.get(other) {
                    Ok(alias.clone())
                } else if self.info.structs.contains_key(other) {
                    Ok(Type::Struct(other.to_string()))
                } else if self.info.enums.contains_key(other) {
                    Ok(Type::Enum(other.to_string()))
                } else {
                    Err(format!(
                        "{}:{}: Bilinmeyen tip: '{}'",
                        te.span.line, te.span.col, other
                    ))
                }
            }
        }
    }

    fn register_container_type(&mut self, ty: &Type) {
        match ty {
            Type::List(inner) => {
                self.register_container_type(inner);
                if inner.is_concrete() {
                    self.info.used_list_types.insert((**inner).clone());
                }
            }
            Type::Set(inner) => {
                self.register_container_type(inner);
                if inner.is_concrete() {
                    self.info.used_set_types.insert((**inner).clone());
                    self.info.used_list_types.insert((**inner).clone());
                }
            }
            Type::Map(k, v) => {
                self.register_container_type(k);
                self.register_container_type(v);
                if k.is_concrete() && v.is_concrete() {
                    self.info.used_map_types.insert(((**k).clone(), (**v).clone()));
                    self.info.used_list_types.insert((**k).clone());
                }
            }
            Type::Optional(inner) => {
                self.register_container_type(inner);
                if inner.is_concrete() {
                    self.info.used_opt_types.insert((**inner).clone());
                }
            }
            Type::Tuple(ts) => {
                for t in ts {
                    self.register_container_type(t);
                }
                if ts.iter().all(|t| t.is_concrete()) {
                    self.info.used_tuple_types.insert(ts.clone());
                }
            }
            Type::Fn(ps, r) => {
                for p in ps {
                    self.register_container_type(p);
                }
                self.register_container_type(r);
                if ps.iter().all(|t| t.is_concrete()) && (**r == Type::Void || r.is_concrete()) {
                    self.info.used_fn_types.insert((ps.clone(), (**r).clone()));
                }
            }
            _ => {}
        }
    }

    fn build_fn_sig(&mut self, fd: &FnDef, owner: Option<&str>) -> Result<FnSig, String> {
        let mut params = Vec::new();
        let mut defaults = Vec::new();
        let mut has_self = false;
        let mut self_mut = false;
        for p in &fd.params {
            if p.is_self {
                has_self = true;
                self_mut = p.is_mut;
                let st = owner
                    .map(|n| Type::Struct(n.to_string()))
                    .ok_or_else(|| {
                        format!(
                            "{}:{}: 'self' sadece struct metodunda kullanılabilir",
                            p.span.line, p.span.col
                        )
                    })?;
                params.push(("self".to_string(), st, p.is_mut));
                defaults.push(None);
            } else {
                let pt = match &p.ty {
                    Some(te) => {
                        let t = self.resolve_type(te)?;
                        self.register_container_type(&t);
                        t
                    }
                    None => Type::Int,
                };
                params.push((p.name.clone(), pt, p.is_mut));
                defaults.push(p.default.clone());
            }
        }
        let ret = match &fd.ret_ty {
            Some(te) => {
                let t = self.resolve_type(te)?;
                self.register_container_type(&t);
                t
            }
            None => Type::Unknown,
        };
        Ok(FnSig {
            params,
            defaults,
            ret,
            is_method: owner.is_some(),
            has_self,
            self_mut,
        })
    }

    fn lookup_var(&self, name: &str) -> Option<Type> {
        for scope in self.scopes.iter().rev() {
            if let Some(t) = scope.get(name) {
                return Some(t.clone());
            }
        }
        self.info.global_vars.get(name).cloned()
    }

    fn set_var(&mut self, name: &str, ty: Type) {
        let is_global = self.scopes.len() == 1;
        let scope = self.scopes.last_mut().unwrap();
        let is_new = !scope.contains_key(name);
        scope.insert(name.to_string(), ty.clone());
        if is_global && is_new && !self.info.global_order.contains(&name.to_string()) {
            self.info.global_order.push(name.to_string());
        }
        if let Some(fn_key) = &self.current_fn {
            self.info
                .fn_vars
                .entry(fn_key.clone())
                .or_default()
                .insert(name.to_string(), ty);
        }
    }

    fn check_fn(&mut self, fd: &FnDef, owner: Option<&str>) -> Result<(), String> {
        let fn_key = match owner {
            Some(o) => format!("{}::{}", o, fd.name),
            None => fd.name.clone(),
        };
        let sig = match owner {
            Some(o) => self.info.structs[o].methods[&fd.name].clone(),
            None => self.info.fns[&fd.name].clone(),
        };

        // Type-check default param expressions
        for d in &sig.defaults {
            if let Some(de) = d {
                self.check_expr(de)?;
            }
        }

        self.scopes.push(HashMap::new());
        self.current_fn = Some(fn_key.clone());
        self.current_ret = if sig.ret == Type::Unknown {
            None
        } else {
            Some(sig.ret.clone())
        };
        self.inferred_rets.clear();

        for (pname, pty, _) in &sig.params {
            self.scopes.last_mut().unwrap().insert(pname.clone(), pty.clone());
        }

        if fd.overboost_mode.as_deref() == Some("parallel") && has_any_for_loop(&fd.body) {
            self.info.uses_parallel = true;
        }

        for s in &fd.body {
            self.check_stmt(s)?;
        }

        let resolved_ret = if sig.ret == Type::Unknown {
            if self.inferred_rets.is_empty() {
                Type::Void
            } else {
                let first = self.inferred_rets[0].clone();
                if self.inferred_rets.iter().any(|t| *t == Type::Float)
                    && self.inferred_rets.iter().all(|t| t.is_numeric())
                {
                    Type::Float
                } else {
                    first
                }
            }
        } else {
            sig.ret.clone()
        };
        self.register_container_type(&resolved_ret);

        match owner {
            Some(o) => {
                self.info
                    .structs
                    .get_mut(o)
                    .unwrap()
                    .methods
                    .get_mut(&fd.name)
                    .unwrap()
                    .ret = resolved_ret;
            }
            None => {
                self.info.fns.get_mut(&fd.name).unwrap().ret = resolved_ret;
            }
        }

        self.scopes.pop();
        self.current_fn = None;
        self.current_ret = None;
        Ok(())
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::Pass(_) | Stmt::Break(_) | Stmt::Continue(_) => Ok(()),
            Stmt::Return(val, sp) => {
                let t = match val {
                    Some(e) => self.check_expr(e)?,
                    None => Type::Void,
                };
                if let Some(expected) = &self.current_ret {
                    if *expected == Type::Void && t != Type::Void {
                        return Err(format!(
                            "{}:{}: 'void' fonksiyon değer döndüremez",
                            sp.line, sp.col
                        ));
                    }
                    if !self.compatible(expected, &t) {
                        return Err(format!(
                            "{}:{}: Dönüş tipi uyuşmazlığı: '{}' beklendi, '{}' bulundu",
                            sp.line,
                            sp.col,
                            expected.display(),
                            t.display()
                        ));
                    }
                } else {
                    self.inferred_rets.push(t);
                }
                Ok(())
            }
            Stmt::Expr(e) => {
                self.check_expr(e)?;
                Ok(())
            }
            Stmt::Assign {
                target,
                ty,
                op,
                value,
                span,
            } => {
                let rhs = self.check_expr(value)?;
                match target {
                    AssignTarget::Var(name) => {
                        let explicit = match ty {
                            Some(te) => {
                                let t = self.resolve_type(te)?;
                                self.register_container_type(&t);
                                Some(t)
                            }
                            None => None,
                        };
                        if *op == AssignOp::Set {
                            if let Some(exp) = explicit {
                                if !self.compatible(&exp, &rhs) {
                                    return Err(format!(
                                        "{}:{}: Tip uyuşmazlığı '{}': '{}' beklendi, '{}' bulundu",
                                        span.line,
                                        span.col,
                                        name,
                                        exp.display(),
                                        rhs.display()
                                    ));
                                }
                                if matches!(&value.kind, ExprKind::List(items) if items.is_empty())
                                    || matches!(&value.kind, ExprKind::Map(pairs) if pairs.is_empty())
                                    || matches!(&value.kind, ExprKind::Set(items) if items.is_empty())
                                    || matches!(&value.kind, ExprKind::NoneLit)
                                {
                                    self.info.expr_types.insert(value.id, exp.clone());
                                }
                                self.set_var(name, exp);
                            } else if let Some(existing) = self.scopes.last().and_then(|s| s.get(name)).cloned() {
                                if existing == Type::Unknown && rhs.is_concrete() {
                                    self.set_var(name, rhs);
                                } else if !self.compatible(&existing, &rhs) {
                                    return Err(format!(
                                        "{}:{}: Değişken '{}' tipi '{}', '{}' atanamaz",
                                        span.line,
                                        span.col,
                                        name,
                                        existing.display(),
                                        rhs.display()
                                    ));
                                } else if (existing == Type::List(Box::new(Type::Unknown))
                                    && matches!(rhs, Type::List(_)))
                                    || (existing == Type::Set(Box::new(Type::Unknown))
                                        && matches!(rhs, Type::Set(_)))
                                {
                                    self.set_var(name, rhs);
                                }
                            } else {
                                self.register_container_type(&rhs);
                                self.set_var(name, rhs);
                            }
                        } else {
                            let existing = self.scopes.last().and_then(|s| s.get(name)).cloned().or_else(|| self.lookup_var(name)).ok_or_else(|| {
                                format!(
                                    "{}:{}: Tanımsız değişken: '{}'",
                                    span.line, span.col, name
                                )
                            })?;
                            if !existing.is_numeric()
                                && !(existing == Type::Str && *op == AssignOp::Add)
                            {
                                return Err(format!(
                                    "{}:{}: '{}' tipine bileşik atama yapılamaz",
                                    span.line,
                                    span.col,
                                    existing.display()
                                ));
                            }
                        }
                    }
                    AssignTarget::Field { object, field } => {
                        let ot = self.check_expr(object)?;
                        if let Type::Struct(sname) = ot {
                            let ft = self.info.structs[&sname]
                                .fields
                                .iter()
                                .find(|(n, _)| n == field)
                                .map(|(_, t)| t.clone())
                                .ok_or_else(|| {
                                    format!(
                                        "{}:{}: '{}' struct'ında '{}' alanı yok",
                                        span.line, span.col, sname, field
                                    )
                                })?;
                            if *op == AssignOp::Set && !self.compatible(&ft, &rhs) {
                                return Err(format!(
                                    "{}:{}: Alan '{}.{}' tip uyuşmazlığı: '{}' beklendi, '{}' bulundu",
                                    span.line,
                                    span.col,
                                    sname,
                                    field,
                                    ft.display(),
                                    rhs.display()
                                ));
                            }
                        } else {
                            return Err(format!(
                                "{}:{}: '{}' tipi üzerinde alan ataması yapılamaz",
                                span.line,
                                span.col,
                                ot.display()
                            ));
                        }
                    }
                    AssignTarget::Index { object, index } => {
                        let ot = self.check_expr(object)?;
                        let it = self.check_expr(index)?;
                        match ot {
                            Type::List(elem) => {
                                if it != Type::Int {
                                    return Err(format!(
                                        "{}:{}: Liste indeksi int olmalı",
                                        span.line, span.col
                                    ));
                                }
                                if *op == AssignOp::Set && !self.compatible(&elem, &rhs) {
                                    return Err(format!(
                                        "{}:{}: Liste eleman tipi uyuşmazlığı",
                                        span.line, span.col
                                    ));
                                }
                            }
                            Type::Map(k, v) => {
                                if !self.compatible(&k, &it) || !self.compatible(&v, &rhs) {
                                    return Err(format!(
                                        "{}:{}: Map tip uyuşmazlığı",
                                        span.line, span.col
                                    ));
                                }
                            }
                            _ => {
                                return Err(format!(
                                    "{}:{}: '{}' tipine indeks ataması yapılamaz",
                                    span.line,
                                    span.col,
                                    ot.display()
                                ))
                            }
                        }
                    }
                }
                Ok(())
            }
            Stmt::MultiAssign {
                targets, values, ..
            } => {
                let mut rtypes = Vec::with_capacity(values.len());
                for v in values {
                    rtypes.push(self.check_expr(v)?);
                }
                for (t, rt) in targets.iter().zip(rtypes.into_iter()) {
                    match t {
                        AssignTarget::Var(name) => {
                            self.register_container_type(&rt);
                            if self.lookup_var(name).is_none() {
                                self.set_var(name, rt);
                            }
                        }
                        AssignTarget::Field { object, .. } => {
                            self.check_expr(object)?;
                        }
                        AssignTarget::Index { object, index } => {
                            self.check_expr(object)?;
                            self.check_expr(index)?;
                        }
                    }
                }
                Ok(())
            }
            Stmt::UnpackAssign {
                targets,
                value,
                span,
            } => {
                let vt = self.check_expr(value)?;
                match vt {
                    Type::Tuple(ts) => {
                        if ts.len() != targets.len() {
                            return Err(format!(
                                "{}:{}: Tuple açma sayısı uyuşmuyor: {} hedef, {} eleman",
                                span.line,
                                span.col,
                                targets.len(),
                                ts.len()
                            ));
                        }
                        for (name, ty) in targets.iter().zip(ts.into_iter()) {
                            self.register_container_type(&ty);
                            self.set_var(name, ty);
                        }
                    }
                    other => {
                        return Err(format!(
                            "{}:{}: Tuple bekleniyor, '{}' bulundu",
                            span.line,
                            span.col,
                            other.display()
                        ))
                    }
                }
                Ok(())
            }
            Stmt::If {
                cond,
                then_body,
                elifs,
                else_body,
                ..
            } => {
                self.check_expr(cond)?;
                for s in then_body {
                    self.check_stmt(s)?;
                }
                for (ec, eb) in elifs {
                    self.check_expr(ec)?;
                    for s in eb {
                        self.check_stmt(s)?;
                    }
                }
                for s in else_body {
                    self.check_stmt(s)?;
                }
                Ok(())
            }
            Stmt::While { cond, body, .. } => {
                self.check_expr(cond)?;
                for s in body {
                    self.check_stmt(s)?;
                }
                Ok(())
            }
            Stmt::ForRange {
                var,
                start,
                end,
                step,
                body,
                decorators,
                ..
            } => {
                self.check_expr(start)?;
                self.check_expr(end)?;
                if let Some(st) = step {
                    self.check_expr(st)?;
                }
                for d in decorators {
                    if d.name == "parallel"
                        || (d.name == "overboost" && d.args.iter().any(|a| a == "parallel"))
                    {
                        self.info.uses_parallel = true;
                    }
                }
                self.set_var(var, Type::Int);
                for s in body {
                    self.check_stmt(s)?;
                }
                Ok(())
            }
            Stmt::ForIter {
                var,
                iter,
                body,
                decorators,
                span,
            } => {
                let it = self.check_expr(iter)?;
                let elem = match it {
                    Type::List(t) | Type::Set(t) => (*t).clone(),
                    Type::Str => Type::Str,
                    other => {
                        return Err(format!(
                            "{}:{}: '{}' tipi üzerinde for döngüsü kurulamaz",
                            span.line,
                            span.col,
                            other.display()
                        ))
                    }
                };
                for d in decorators {
                    if d.name == "parallel"
                        || (d.name == "overboost" && d.args.iter().any(|a| a == "parallel"))
                    {
                        self.info.uses_parallel = true;
                    }
                }
                self.set_var(var, elem);
                for s in body {
                    self.check_stmt(s)?;
                }
                Ok(())
            }
            Stmt::ForPair {
                var1,
                var2,
                iter,
                is_enumerate,
                body,
                span,
                ..
            } => {
                let it = self.check_expr(iter)?;
                if *is_enumerate {
                    match it {
                        Type::List(elem) => {
                            self.set_var(var1, Type::Int);
                            self.set_var(var2, *elem);
                        }
                        Type::Str => {
                            self.set_var(var1, Type::Int);
                            self.set_var(var2, Type::Str);
                        }
                        other => {
                            return Err(format!(
                                "{}:{}: enumerate() '{}' tipini desteklemiyor",
                                span.line,
                                span.col,
                                other.display()
                            ))
                        }
                    }
                } else {
                    match it {
                        Type::Map(k, v) => {
                            self.set_var(var1, *k);
                            self.set_var(var2, *v);
                        }
                        other => {
                            return Err(format!(
                                "{}:{}: 'for k, v in ...' map bekler, '{}' bulundu",
                                span.line,
                                span.col,
                                other.display()
                            ))
                        }
                    }
                }
                for s in body {
                    self.check_stmt(s)?;
                }
                Ok(())
            }
            Stmt::Match { expr, arms, .. } => {
                self.check_expr(expr)?;
                for arm in arms {
                    if !arm.is_wildcard {
                        self.check_expr(&arm.pattern)?;
                    }
                    for s in &arm.body {
                        self.check_stmt(s)?;
                    }
                }
                Ok(())
            }
            Stmt::Try {
                try_body,
                err_var,
                except_body,
                finally_body,
                ..
            } => {
                for s in try_body {
                    self.check_stmt(s)?;
                }
                if let Some(ev) = err_var {
                    self.set_var(ev, Type::Str);
                }
                for s in except_body {
                    self.check_stmt(s)?;
                }
                for s in finally_body {
                    self.check_stmt(s)?;
                }
                Ok(())
            }
            Stmt::Raise(e, _) => {
                self.check_expr(e)?;
                Ok(())
            }
            Stmt::Defer(s, _) => self.check_stmt(s),
            Stmt::OverboostBlock { body, .. } => {
                for s in body {
                    self.check_stmt(s)?;
                }
                Ok(())
            }
            Stmt::MetaWhenStmt { .. } | Stmt::MetaBlockStmt { .. } => Ok(()),
        }
    }

    fn compatible(&self, expected: &Type, actual: &Type) -> bool {
        if expected == actual || *expected == Type::Unknown || *actual == Type::Unknown {
            return true;
        }
        if *expected == Type::Float && *actual == Type::Int {
            return true;
        }
        if let Type::Optional(inner) = expected {
            if *actual == Type::NoneType {
                return true;
            }
            return self.compatible(inner, actual);
        }
        match (expected, actual) {
            (Type::List(a), Type::List(b)) => self.compatible(a, b),
            (Type::Set(a), Type::Set(b)) => self.compatible(a, b),
            (Type::Map(k1, v1), Type::Map(k2, v2)) => {
                self.compatible(k1, k2) && self.compatible(v1, v2)
            }
            (Type::Tuple(a), Type::Tuple(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| self.compatible(x, y))
            }
            _ => false,
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> Result<Type, String> {
        let ty = match &expr.kind {
            ExprKind::Int(_) => Type::Int,
            ExprKind::Float(_) => Type::Float,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Str(_) => Type::Str,
            ExprKind::NoneLit => Type::NoneType,
            ExprKind::FString(parts) => {
                for p in parts {
                    if let FExprPart::Expr(e) = p {
                        self.check_expr(e)?;
                    }
                }
                Type::Str
            }
            ExprKind::Ident(name) => {
                if let Some(t) = self.lookup_var(name) {
                    t
                } else if self.imported_modules.contains(name) || stdlib::is_known_module(name) {
                    self.info.used_modules.insert(name.clone());
                    if name == "json" {
                        self.info.used_map_types.insert((Type::Str, Type::Str));
                        self.info.used_list_types.insert(Type::Str);
                        self.info.used_list_types.insert(Type::Int);
                    }
                    Type::Module(name.clone())
                } else if self.info.structs.contains_key(name) {
                    Type::Struct(name.clone())
                } else if self.info.enums.contains_key(name) {
                    Type::Enum(name.clone())
                } else if let Some(sig) = self.info.fns.get(name) {
                    let ps: Vec<Type> = sig.params.iter().map(|(_, t, _)| t.clone()).collect();
                    let ft = Type::Fn(ps, Box::new(sig.ret.clone()));
                    self.register_container_type(&ft);
                    ft
                } else {
                    return Err(format!(
                        "{}:{}: Tanımsız değişken veya sembol: '{}'",
                        expr.span.line, expr.span.col, name
                    ));
                }
            }
            ExprKind::Tuple(items) => {
                let mut ts = Vec::with_capacity(items.len());
                for it in items {
                    ts.push(self.check_expr(it)?);
                }
                let tt = Type::Tuple(ts);
                self.register_container_type(&tt);
                tt
            }
            ExprKind::TupleIndex { object, index } => {
                let ot = self.check_expr(object)?;
                match ot {
                    Type::Tuple(ts) => ts.get(*index).cloned().ok_or_else(|| {
                        format!(
                            "{}:{}: Tuple indeksi ({}) sınır dışı (len={})",
                            expr.span.line,
                            expr.span.col,
                            index,
                            ts.len()
                        )
                    })?,
                    other => {
                        return Err(format!(
                            "{}:{}: '{}' tipi tuple değil",
                            expr.span.line,
                            expr.span.col,
                            other.display()
                        ))
                    }
                }
            }
            ExprKind::List(items) => {
                if items.is_empty() {
                    Type::List(Box::new(Type::Unknown))
                } else {
                    let mut elem = self.check_expr(&items[0])?;
                    for it in &items[1..] {
                        let t = self.check_expr(it)?;
                        if elem == Type::Int && t == Type::Float {
                            elem = Type::Float;
                        }
                    }
                    let lt = Type::List(Box::new(elem));
                    self.register_container_type(&lt);
                    lt
                }
            }
            ExprKind::Set(items) => {
                if items.is_empty() {
                    Type::Set(Box::new(Type::Unknown))
                } else {
                    let elem = self.check_expr(&items[0])?;
                    for it in &items[1..] {
                        self.check_expr(it)?;
                    }
                    let st = Type::Set(Box::new(elem));
                    self.register_container_type(&st);
                    st
                }
            }
            ExprKind::Map(pairs) => {
                if pairs.is_empty() {
                    Type::Map(Box::new(Type::Unknown), Box::new(Type::Unknown))
                } else {
                    let k = self.check_expr(&pairs[0].0)?;
                    let v = self.check_expr(&pairs[0].1)?;
                    for (pk, pv) in &pairs[1..] {
                        self.check_expr(pk)?;
                        self.check_expr(pv)?;
                    }
                    let mt = Type::Map(Box::new(k), Box::new(v));
                    self.register_container_type(&mt);
                    mt
                }
            }
            ExprKind::ListComp {
                expr: body,
                var,
                start,
                end,
                iter,
                cond,
                ..
            } => {
                let var_ty = if let (Some(s), Some(e)) = (start, end) {
                    self.check_expr(s)?;
                    self.check_expr(e)?;
                    Type::Int
                } else if let Some(it) = iter {
                    match self.check_expr(it)? {
                        Type::List(t) | Type::Set(t) => *t,
                        Type::Str => Type::Str,
                        other => {
                            return Err(format!(
                                "{}:{}: List comprehension '{}' üzerinde çalışmaz",
                                expr.span.line,
                                expr.span.col,
                                other.display()
                            ))
                        }
                    }
                } else {
                    Type::Int
                };
                self.scopes.push(HashMap::new());
                self.scopes.last_mut().unwrap().insert(var.clone(), var_ty);
                if let Some(c) = cond {
                    self.check_expr(c)?;
                }
                let elt = self.check_expr(body)?;
                self.scopes.pop();
                let lt = Type::List(Box::new(elt));
                self.register_container_type(&lt);
                lt
            }
            ExprKind::Lambda {
                params,
                ret_ty,
                body,
            } => {
                let mut p_info = Vec::with_capacity(params.len());
                let mut p_tys = Vec::with_capacity(params.len());
                self.scopes.push(HashMap::new());
                for p in params {
                    let pt = match &p.ty {
                        Some(te) => self.resolve_type(te)?,
                        None => Type::Int,
                    };
                    self.register_container_type(&pt);
                    self.scopes
                        .last_mut()
                        .unwrap()
                        .insert(p.name.clone(), pt.clone());
                    p_info.push((p.name.clone(), pt.clone()));
                    p_tys.push(pt);
                }
                let body_ty = self.check_expr(body)?;
                self.scopes.pop();
                let rt = match ret_ty {
                    Some(te) => self.resolve_type(te)?,
                    None => body_ty,
                };
                self.register_container_type(&rt);
                let ft = Type::Fn(p_tys.clone(), Box::new(rt.clone()));
                self.register_container_type(&ft);
                if self.seen_lambdas.insert(expr.id) {
                    self.info.lambdas.push(LambdaInfo {
                        expr_id: expr.id,
                        params: p_info,
                        ret: rt,
                        body: (**body).clone(),
                    });
                }
                ft
            }
            ExprKind::Unary { op, expr: inner } => {
                let t = self.check_expr(inner)?;
                match op {
                    UnaryOp::Neg => t,
                    UnaryOp::Not => Type::Bool,
                    UnaryOp::BitNot => Type::Int,
                }
            }
            ExprKind::Binary { op, left, right } => {
                let lt = self.check_expr(left)?;
                let rt = self.check_expr(right)?;
                match op {
                    BinOp::Coalesce => match lt {
                        Type::Optional(inner) => *inner,
                        _ => rt,
                    },
                    BinOp::In | BinOp::NotIn => Type::Bool,
                    BinOp::Eq | BinOp::Neq | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if let (Type::Struct(a), Type::Struct(b)) = (&lt, &rt) {
                            if a == b && matches!(op, BinOp::Eq | BinOp::Neq) {
                                if !self.info.structs[a].has_eq {
                                    return Err(format!(
                                        "{}:{}: '{}' karşılaştırması için @derive(Eq) ekleyin",
                                        expr.span.line, expr.span.col, a
                                    ));
                                }
                            }
                        }
                        Type::Bool
                    }
                    BinOp::And | BinOp::Or => Type::Bool,
                    BinOp::Div => Type::Float,
                    BinOp::FloorDiv | BinOp::Mod => {
                        if lt == Type::Float || rt == Type::Float {
                            Type::Float
                        } else {
                            Type::Int
                        }
                    }
                    BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                        Type::Int
                    }
                    BinOp::Add => {
                        if lt == Type::Str && rt == Type::Str {
                            Type::Str
                        } else if lt == Type::Float || rt == Type::Float {
                            Type::Float
                        } else {
                            Type::Int
                        }
                    }
                    BinOp::Mul => {
                        if lt == Type::Str && rt == Type::Int {
                            Type::Str
                        } else if lt == Type::Float || rt == Type::Float {
                            Type::Float
                        } else {
                            Type::Int
                        }
                    }
                    BinOp::Sub | BinOp::Pow => {
                        if lt == Type::Float || rt == Type::Float {
                            Type::Float
                        } else {
                            Type::Int
                        }
                    }
                }
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.check_expr(cond)?;
                let tt = self.check_expr(then_expr)?;
                let et = self.check_expr(else_expr)?;
                if tt == Type::Float || et == Type::Float {
                    if tt.is_numeric() && et.is_numeric() {
                        Type::Float
                    } else {
                        tt
                    }
                } else {
                    tt
                }
            }
            ExprKind::Field { object, field } => {
                let ot = self.check_expr(object)?;
                match ot {
                    Type::Module(mname) => {
                        if let Some(ct) = stdlib::module_const_type(&mname, field) {
                            ct
                        } else {
                            return Err(format!(
                                "{}:{}: '{}.{}' sabiti bulunamadı",
                                expr.span.line, expr.span.col, mname, field
                            ));
                        }
                    }
                    Type::Enum(ename) => {
                        let variants = &self.info.enums[&ename];
                        if !variants.contains(field) {
                            return Err(format!(
                                "{}:{}: '{}' enum'ında '{}' varyantı yok",
                                expr.span.line, expr.span.col, ename, field
                            ));
                        }
                        Type::Enum(ename)
                    }
                    Type::Struct(sname) => self.info.structs[&sname]
                        .fields
                        .iter()
                        .find(|(n, _)| n == field)
                        .map(|(_, t)| t.clone())
                        .ok_or_else(|| {
                            format!(
                                "{}:{}: '{}' struct'ında '{}' alanı yok",
                                expr.span.line, expr.span.col, sname, field
                            )
                        })?,
                    other => {
                        return Err(format!(
                            "{}:{}: '{}' tipinde '{}' alanı yok",
                            expr.span.line,
                            expr.span.col,
                            other.display(),
                            field
                        ))
                    }
                }
            }
            ExprKind::Index { object, index } => {
                let ot = self.check_expr(object)?;
                let it = self.check_expr(index)?;
                match ot {
                    Type::List(elem) => (*elem).clone(),
                    Type::Str => Type::Str,
                    Type::Map(_, v) => {
                        let _ = it;
                        (*v).clone()
                    }
                    other => {
                        return Err(format!(
                            "{}:{}: '{}' tipi indekslenemez",
                            expr.span.line,
                            expr.span.col,
                            other.display()
                        ))
                    }
                }
            }
            ExprKind::Slice { object, start, end } => {
                let ot = self.check_expr(object)?;
                if let Some(s) = start {
                    self.check_expr(s)?;
                }
                if let Some(e) = end {
                    self.check_expr(e)?;
                }
                match ot {
                    Type::Str => Type::Str,
                    Type::List(t) => Type::List(t),
                    other => {
                        return Err(format!(
                            "{}:{}: '{}' tipi dilimlenemez (slice)",
                            expr.span.line,
                            expr.span.col,
                            other.display()
                        ))
                    }
                }
            }
            ExprKind::Intrinsic { name, args } => match name.as_str() {
                "type_of" => {
                    if args.len() != 1 {
                        return Err(format!(
                            "{}:{}: @type_of(expr) tam 1 argüman alır",
                            expr.span.line, expr.span.col
                        ));
                    }
                    let t = self.check_expr(&args[0])?;
                    self.info.typeof_strings.insert(expr.id, t.display());
                    Type::Str
                }
                "sizeof" => {
                    if args.len() != 1 {
                        return Err(format!(
                            "{}:{}: @sizeof(tip) tam 1 argüman alır",
                            expr.span.line, expr.span.col
                        ));
                    }
                    let t = match &args[0].kind {
                        ExprKind::Ident(s) => match s.as_str() {
                            "int" => Type::Int,
                            "float" => Type::Float,
                            "bool" => Type::Bool,
                            "str" => Type::Str,
                            other if self.info.structs.contains_key(other) => {
                                Type::Struct(other.to_string())
                            }
                            other if self.info.enums.contains_key(other) => {
                                Type::Enum(other.to_string())
                            }
                            _ => self.check_expr(&args[0])?,
                        },
                        _ => self.check_expr(&args[0])?,
                    };
                    self.info.sizeof_types.insert(expr.id, t);
                    Type::Int
                }
                "likely" | "unlikely" => {
                    if args.len() != 1 {
                        return Err(format!(
                            "{}:{}: @{}(koşul) tam 1 argüman alır",
                            expr.span.line, expr.span.col, name
                        ));
                    }
                    self.check_expr(&args[0])?;
                    Type::Bool
                }
                "assume" => {
                    if args.len() != 1 {
                        return Err(format!(
                            "{}:{}: @assume(koşul) tam 1 argüman alır",
                            expr.span.line, expr.span.col
                        ));
                    }
                    self.check_expr(&args[0])?;
                    Type::Void
                }
                "prefetch" => {
                    if args.len() != 2 {
                        return Err(format!(
                            "{}:{}: @prefetch(liste, indeks) tam 2 argüman alır",
                            expr.span.line, expr.span.col
                        ));
                    }
                    self.check_expr(&args[0])?;
                    self.check_expr(&args[1])?;
                    Type::Void
                }
                other => {
                    return Err(format!(
                        "{}:{}: Çözümlenmemiş intrinsic: @{}",
                        expr.span.line, expr.span.col, other
                    ))
                }
            },
            ExprKind::Call {
                callee,
                args,
                named_args,
            } => self.check_call(callee, args, named_args, expr.span)?,
        };

        self.info.expr_types.insert(expr.id, ty.clone());
        Ok(ty)
    }

    fn check_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        named_args: &[(String, Expr)],
        sp: crate::token::Span,
    ) -> Result<Type, String> {
        let mut arg_types = Vec::with_capacity(args.len());
        for a in args {
            arg_types.push(self.check_expr(a)?);
        }
        for (_, v) in named_args {
            self.check_expr(v)?;
        }

        if let ExprKind::Field { object, field } = &callee.kind {
            let ot = self.check_expr(object)?;
            match &ot {
                Type::Module(mname) => {
                    if mname == "boost"
                        && matches!(
                            field.as_str(),
                            "matmul"
                                | "threads"
                                | "sum_int"
                                | "sum_float"
                                | "dot"
                                | "add_vec"
                                | "mul_vec"
                                | "fma_vec"
                        )
                    {
                        self.info.uses_parallel = true;
                    }
                    let (ret, _) = stdlib::resolve_module_fn(mname, field, &arg_types, sp)?;
                    self.register_container_type(&ret);
                    return Ok(ret);
                }
                Type::Struct(sname) => {
                    let sig = self.info.structs[sname]
                        .methods
                        .get(field)
                        .cloned()
                        .ok_or_else(|| {
                            format!(
                                "{}:{}: '{}' struct'ında '{}' metodu yok",
                                sp.line, sp.col, sname, field
                            )
                        })?;
                    return Ok(sig.ret);
                }
                Type::Str => {
                    let (ret, _) = stdlib::resolve_str_method(field, &arg_types, sp)?;
                    self.register_container_type(&ret);
                    return Ok(ret);
                }
                Type::List(elem) => {
                    let elem = (**elem).clone();
                    if field == "push" && elem == Type::Unknown && arg_types.len() == 1 {
                        if let ExprKind::Ident(vname) = &object.kind {
                            let new_list_ty = Type::List(Box::new(arg_types[0].clone()));
                            self.register_container_type(&new_list_ty);
                            self.set_var(vname, new_list_ty.clone());
                            self.info.expr_types.insert(object.id, new_list_ty);
                            return Ok(Type::Void);
                        }
                    }
                    let ret = match field.as_str() {
                        "push" | "clear" | "reverse" | "sort" => Type::Void,
                        "pop" => elem,
                        "len" => Type::Int,
                        "is_empty" | "contains" => Type::Bool,
                        "join" => Type::Str,
                        "map" => match arg_types.first() {
                            Some(Type::Fn(_, r)) => Type::List(r.clone()),
                            _ => Type::List(Box::new(elem)),
                        },
                        "filter" => Type::List(Box::new(elem)),
                        other => {
                            return Err(format!(
                                "{}:{}: list üzerinde '{}' metodu yok",
                                sp.line, sp.col, other
                            ))
                        }
                    };
                    self.register_container_type(&ret);
                    return Ok(ret);
                }
                Type::Set(elem) => {
                    let elem = (**elem).clone();
                    if field == "add" && elem == Type::Unknown && arg_types.len() == 1 {
                        if let ExprKind::Ident(vname) = &object.kind {
                            let new_set_ty = Type::Set(Box::new(arg_types[0].clone()));
                            self.register_container_type(&new_set_ty);
                            self.set_var(vname, new_set_ty.clone());
                            self.info.expr_types.insert(object.id, new_set_ty);
                            return Ok(Type::Void);
                        }
                    }
                    let ret = match field.as_str() {
                        "add" | "remove" | "clear" => Type::Void,
                        "has" | "is_empty" => Type::Bool,
                        "len" => Type::Int,
                        "to_list" => Type::List(Box::new(elem)),
                        other => {
                            return Err(format!(
                                "{}:{}: set üzerinde '{}' metodu yok",
                                sp.line, sp.col, other
                            ))
                        }
                    };
                    self.register_container_type(&ret);
                    return Ok(ret);
                }
                Type::Map(k, v) => {
                    let ret = match field.as_str() {
                        "has" => Type::Bool,
                        "get_or" => (**v).clone(),
                        "remove" | "clear" => Type::Void,
                        "len" => Type::Int,
                        "keys" => Type::List(k.clone()),
                        other => {
                            return Err(format!(
                                "{}:{}: map üzerinde '{}' metodu yok",
                                sp.line, sp.col, other
                            ))
                        }
                    };
                    self.register_container_type(&ret);
                    return Ok(ret);
                }
                other => {
                    return Err(format!(
                        "{}:{}: '{}' tipinde '{}' metodu çağrılamaz",
                        sp.line,
                        sp.col,
                        other.display(),
                        field
                    ))
                }
            }
        }

        if let ExprKind::Ident(name) = &callee.kind {
            if let Some(Type::Fn(_, ret)) = self.lookup_var(name) {
                return Ok(*ret);
            }
            if let Some(sinfo) = self.info.structs.get(name) {
                return Ok(Type::Struct(sinfo.name.clone()));
            }
            if let Some(sig) = self.info.fns.get(name) {
                let ret = sig.ret.clone();
                if ret == Type::Unknown {
                    return Ok(Type::Int);
                }
                return Ok(ret);
            }
            if let Some(ret) = stdlib::resolve_builtin(name, &arg_types, sp)? {
                self.register_container_type(&ret);
                return Ok(ret);
            }
            return Err(format!(
                "{}:{}: Tanımsız fonksiyon: '{}'",
                sp.line, sp.col, name
            ));
        }

        // Calling a function-typed expression (e.g. a lambda or propagated fn value)
        let ct = self.check_expr(callee)?;
        if let Type::Fn(_, ret) = ct {
            return Ok(*ret);
        }

        Err(format!(
            "{}:{}: Çağrılabilir ifade bekleniyor",
            sp.line, sp.col
        ))
    }
}

fn has_any_for_loop(stmts: &[Stmt]) -> bool {
    for s in stmts {
        match s {
            Stmt::ForRange { .. } | Stmt::ForIter { .. } | Stmt::ForPair { .. } => return true,
            Stmt::If {
                then_body,
                elifs,
                else_body,
                ..
            } => {
                if has_any_for_loop(then_body)
                    || elifs.iter().any(|(_, b)| has_any_for_loop(b))
                    || has_any_for_loop(else_body)
                {
                    return true;
                }
            }
            Stmt::While { body, .. } | Stmt::OverboostBlock { body, .. } => {
                if has_any_for_loop(body) {
                    return true;
                }
            }
            Stmt::Try {
                try_body,
                except_body,
                finally_body,
                ..
            } => {
                if has_any_for_loop(try_body)
                    || has_any_for_loop(except_body)
                    || has_any_for_loop(finally_body)
                {
                    return true;
                }
            }
            Stmt::Match { arms, .. } => {
                if arms.iter().any(|a| has_any_for_loop(&a.body)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}
