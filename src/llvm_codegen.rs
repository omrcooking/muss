use crate::ast::*;
use crate::optimize::OptLevel;
use crate::stdlib;
use crate::token::Span;
use crate::types::{FnSig, Type, TypeInfo};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

pub struct ShardedLlvm {
    pub units: Vec<(String, String)>, // (filename.ll, llvm_ir)
}

pub fn target_triple() -> &'static str {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "x86_64-w64-windows-gnu"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "arm64-apple-darwin"
    } else {
        "x86_64-unknown-linux-gnu"
    }
}

pub fn generate_llvm_ir(program: &Program, info: &TypeInfo, level: OptLevel) -> String {
    let mut cg = LlvmCodegen::new(program, info, level, false);
    cg.emit_module_header();
    cg.emit_globals(false);
    cg.emit_enum_helpers(program);
    cg.emit_derive_helpers(program);
    cg.emit_lambdas(program);
    cg.emit_memo_globals(program);
    cg.emit_all_methods(program, None);
    cg.emit_all_functions(program, None);
    cg.emit_main(program);
    cg.finish()
}

pub fn generate_sharded_llvm_ir(
    program: &Program,
    info: &TypeInfo,
    level: OptLevel,
    max_shards: usize,
) -> ShardedLlvm {
    let mut shard_items: Vec<(Option<String>, &FnDef)> = Vec::new();
    for item in &program.items {
        match item {
            Item::Struct(sd) => {
                for m in &sd.methods {
                    shard_items.push((Some(sd.name.clone()), m));
                }
            }
            Item::Fn(fd) if !fd.is_inline => {
                shard_items.push((None, fd));
            }
            _ => {}
        }
    }

    let k = max_shards.max(1).min(shard_items.len().max(1));
    let mut buckets: Vec<Vec<(Option<String>, &FnDef)>> = vec![Vec::new(); k];
    for (idx, entry) in shard_items.into_iter().enumerate() {
        buckets[idx % k].push(entry);
    }

    let mut units = Vec::with_capacity(k + 1);
    for (si, bucket) in buckets.into_iter().enumerate() {
        if bucket.is_empty() {
            continue;
        }
        let mut cg = LlvmCodegen::new(program, info, level, true);
        cg.tmp_counter = si * 100_000 + 1;
        cg.emit_module_header();
        cg.emit_globals(true);
        cg.emit_inline_fn_defs(program);
        cg.emit_extern_fn_decls(program, &bucket);
        for (owner, fd) in bucket {
            if let Some(sname) = owner {
                if let Some(sd) = find_struct(program, &sname) {
                    cg.emit_method(sd, fd);
                }
            } else {
                cg.emit_function(fd, false);
            }
        }
        units.push((format!("unit_{}.ll", si), cg.finish()));
    }

    let mut main_cg = LlvmCodegen::new(program, info, level, true);
    main_cg.tmp_counter = 9_000_000;
    main_cg.emit_module_header();
    main_cg.emit_globals(false);
    main_cg.emit_enum_helpers(program);
    main_cg.emit_derive_helpers(program);
    main_cg.emit_lambdas(program);
    main_cg.emit_memo_globals(program);
    main_cg.emit_inline_fn_defs(program);
    main_cg.emit_extern_fn_decls(program, &[]);
    main_cg.emit_main(program);
    units.push(("unit_main.ll".to_string(), main_cg.finish()));

    ShardedLlvm { units }
}

fn find_struct<'a>(program: &'a Program, name: &str) -> Option<&'a StructDef> {
    program.items.iter().find_map(|it| match it {
        Item::Struct(sd) if sd.name == name => Some(sd),
        _ => None,
    })
}

fn key_kind_code(ty: &Type) -> i32 {
    match ty {
        Type::Int | Type::Enum(_) | Type::Unknown => 0,
        Type::Float => 1,
        Type::Bool => 2,
        Type::Str => 3,
        _ => 4,
    }
}

fn escape_llvm_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        match b {
            b'\\' => out.push_str("\\5C"),
            b'"' => out.push_str("\\22"),
            32..=126 => out.push(b as char),
            _ => {
                write!(out, "\\{:02X}", b).unwrap();
            }
        }
    }
    out
}

fn llvm_float_lit(v: f64) -> String {
    if v.is_nan() {
        "0x7FF8000000000000".to_string()
    } else if v.is_infinite() {
        if v.is_sign_positive() {
            "0x7FF0000000000000".to_string()
        } else {
            "0xFFF0000000000000".to_string()
        }
    } else {
        // Exact IEEE 754 bit pattern guarantees lossless round-trip in LLVM IR
        format!("0x{:016X}", v.to_bits())
    }
}

fn llvm_ty(ty: &Type) -> String {
    match ty {
        Type::Int | Type::Enum(_) | Type::Unknown => "i64".to_string(),
        Type::Float => "double".to_string(),
        Type::Bool => "i8".to_string(),
        Type::Str => "%MussStr".to_string(),
        Type::List(_) => "%MussList".to_string(),
        Type::Map(_, _) | Type::Set(_) | Type::Fn(_, _) => "ptr".to_string(),
        Type::Struct(s) => format!("%ms_{}", s),
        Type::Tuple(ts) => {
            if ts.is_empty() {
                "{ i64 }".to_string()
            } else {
                let inner: Vec<String> = ts.iter().map(llvm_ty).collect();
                format!("{{ {} }}", inner.join(", "))
            }
        }
        Type::Optional(t) => format!("{{ i8, {} }}", llvm_ty(t)),
        Type::Void | Type::NoneType | Type::Module(_) => "void".to_string(),
    }
}

fn is_agg_or_str(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Str | Type::List(_) | Type::Struct(_) | Type::Tuple(_) | Type::Optional(_)
    )
}

fn sanitize_ident(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect()
}

#[derive(Clone)]
struct MemoCtx {
    fn_name: String,
    params: Vec<(String, Type)>,
    ret_ty: Type,
}

struct FnCtx {
    entry_allocas: String,
    body: String,
    local_slots: HashMap<String, (String, Type)>,
    local_order: Vec<String>,
    loop_stack: Vec<(String, String)>, // (continue_lbl, break_lbl)
    deferred_stmts: Vec<Stmt>,
    terminated: bool,
    current_label: String,
    ret_ty: Type,
    fn_key: Option<String>,
    tco_enabled: bool,
    tco_params: Vec<(String, Type)>,
    tco_label: Option<String>,
    self_mut: bool,
    self_struct: Option<String>,
    in_overboost: bool,
    nonneg_vars: HashSet<String>,
    memo_ctx: Option<MemoCtx>,
    try_ret_override: Option<(String, String, Type)>, // (flag_ptr, val_ptr, ret_ty)
    par_red_override: HashMap<String, (String, Type)>,
    ext_ptr_override: HashMap<String, (String, Type)>, // var_name -> (ptr_reg, ty) inside outlined fns
    is_outlined_void: bool,
    is_main: bool,
}

impl FnCtx {
    fn new(ret_ty: Type, _fn_sym: String, fn_key: Option<String>, in_overboost: bool) -> Self {
        Self {
            entry_allocas: String::new(),
            body: String::new(),
            local_slots: HashMap::new(),
            local_order: Vec::new(),
            loop_stack: Vec::new(),
            deferred_stmts: Vec::new(),
            terminated: false,
            current_label: "entry".to_string(),
            ret_ty,
            fn_key,
            tco_enabled: false,
            tco_params: Vec::new(),
            tco_label: None,
            self_mut: false,
            self_struct: None,
            in_overboost,
            nonneg_vars: HashSet::new(),
            memo_ctx: None,
            try_ret_override: None,
            par_red_override: HashMap::new(),
            ext_ptr_override: HashMap::new(),
            is_outlined_void: false,
            is_main: false,
        }
    }
}

struct LlvmCodegen<'a> {
    info: &'a TypeInfo,
    level: OptLevel,
    sharded: bool,
    tmp_counter: usize,
    lbl_counter: usize,
    str_pool: BTreeMap<Vec<u8>, String>,
    str_order: Vec<(String, Vec<u8>)>,
    header_buf: String,
    globals_buf: String,
    fns_buf: String,
    extra_fns_buf: String,
    declared_rt: bool,
    struct_defs: HashMap<String, bool>, // name -> packed
    struct_aligns: HashMap<String, i64>,
    fn_param_types: HashMap<String, Vec<Type>>,
    lambda_map: HashMap<usize, String>,
    memo_set: HashSet<String>,
    metadata_defs: Vec<String>,
}

impl<'a> LlvmCodegen<'a> {
    fn new(program: &'a Program, info: &'a TypeInfo, level: OptLevel, sharded: bool) -> Self {
        let mut struct_defs = HashMap::new();
        let mut struct_aligns = HashMap::new();
        for item in &program.items {
            if let Item::Struct(sd) = item {
                struct_defs.insert(sd.name.clone(), sd.is_packed);
                if let Some(a) = sd.align {
                    if a > 0 {
                        struct_aligns.insert(sd.name.clone(), a);
                    }
                }
            }
        }
        let mut lambda_map = HashMap::new();
        for lam in &info.lambdas {
            lambda_map.insert(lam.expr_id, format!("@mlambda_{}", lam.expr_id));
        }
        Self {
            info,
            level,
            sharded,
            tmp_counter: 1,
            lbl_counter: 1,
            str_pool: BTreeMap::new(),
            str_order: Vec::new(),
            header_buf: String::with_capacity(8192),
            globals_buf: String::with_capacity(4096),
            fns_buf: String::with_capacity(16384),
            extra_fns_buf: String::with_capacity(8192),
            declared_rt: false,
            struct_defs,
            struct_aligns,
            fn_param_types: HashMap::new(),
            lambda_map,
            memo_set: info.memo_fns.iter().cloned().collect(),
            metadata_defs: Vec::new(),
        }
    }

    fn add_loop_md(&mut self, prop: &str) -> String {
        let prop_id = self.metadata_defs.len();
        self.metadata_defs.push(format!("!{prop_id} = !{{{prop}}}"));
        let loop_id = self.metadata_defs.len();
        self.metadata_defs.push(format!("!{loop_id} = distinct !{{!{loop_id}, !{prop_id}}}"));
        format!(", !llvm.loop !{loop_id}")
    }

    fn next_tmp(&mut self) -> String {
        let n = self.tmp_counter;
        self.tmp_counter += 1;
        format!("%t{}", n)
    }

    fn next_lbl(&mut self, prefix: &str) -> String {
        let n = self.lbl_counter;
        self.lbl_counter += 1;
        format!("{}_{}", prefix, n)
    }

    fn intern_str(&mut self, s: &str) -> (String, usize) {
        let bytes = s.as_bytes().to_vec();
        let len = bytes.len();
        if let Some(name) = self.str_pool.get(&bytes) {
            return (name.clone(), len);
        }
        let name = format!("@.str.{}", self.str_order.len());
        self.str_pool.insert(bytes.clone(), name.clone());
        self.str_order.push((name.clone(), bytes));
        (name, len)
    }

    fn emit_module_header(&mut self) {
        writeln!(self.header_buf, "; Muss Native LLVM 19 IR Output (Zero-C Backend)").unwrap();
        writeln!(self.header_buf, "target triple = \"{}\"", target_triple()).unwrap();
        writeln!(self.header_buf).unwrap();
        writeln!(self.header_buf, "%MussStr = type {{ ptr, i64 }}").unwrap();
        writeln!(self.header_buf, "%MussList = type {{ ptr, i64, i64 }}").unwrap();

        // Emit struct type definitions
        let mut s_names: Vec<String> = self.info.structs.keys().cloned().collect();
        s_names.sort();
        for sn in s_names {
            let sinfo = &self.info.structs[&sn];
            let packed = self.struct_defs.get(&sn).copied().unwrap_or(false);
            let fields: Vec<String> = if sinfo.fields.is_empty() {
                vec!["i64".to_string()]
            } else {
                sinfo.fields.iter().map(|(_, ft)| llvm_ty(ft)).collect()
            };
            if packed {
                writeln!(self.header_buf, "%ms_{} = type <{{ {} }}>", sn, fields.join(", ")).unwrap();
            } else {
                writeln!(self.header_buf, "%ms_{} = type {{ {} }}", sn, fields.join(", ")).unwrap();
            }
        }
        writeln!(self.header_buf).unwrap();
        if !self.declared_rt {
            self.declared_rt = true;
            self.header_buf.push_str(LLVM_RT_DECLS);
            self.header_buf.push('\n');
        }
    }

    fn emit_globals(&mut self, as_extern: bool) {
        for gname in &self.info.global_order {
            if let Some(ty) = self.info.global_vars.get(gname) {
                if ty.is_concrete() && !matches!(ty, Type::Void | Type::Module(_)) {
                    let lt = llvm_ty(ty);
                    if as_extern {
                        writeln!(self.globals_buf, "@gv_{} = external global {}", gname, lt).unwrap();
                    } else {
                        let linkage = if self.sharded { "dso_local " } else { "internal " };
                        writeln!(self.globals_buf, "@gv_{} = {}global {} zeroinitializer", gname, linkage, lt).unwrap();
                    }
                }
            }
        }
    }

    fn emit_enum_helpers(&mut self, program: &Program) {
        for item in &program.items {
            if let Item::Enum(ed) = item {
                // Generate @me_<Enum>_to_str(i64 %v, ptr %out)
                let mut body = String::new();
                writeln!(body, "define void @me_{}_to_str(i64 %v, ptr %out) {{", ed.name).unwrap();
                writeln!(body, "entry:").unwrap();
                writeln!(body, "  switch i64 %v, label %def [").unwrap();
                for (i, _v) in ed.variants.iter().enumerate() {
                    writeln!(body, "    i64 {}, label %arm_{}", i, i).unwrap();
                }
                writeln!(body, "  ]").unwrap();
                for (i, v) in ed.variants.iter().enumerate() {
                    let txt = format!("{}.{}", ed.name, v);
                    let (sym, len) = self.intern_str(&txt);
                    writeln!(body, "arm_{}:", i).unwrap();
                    writeln!(body, "  %s{i} = insertvalue %MussStr undef, ptr {sym}, 0").unwrap();
                    writeln!(body, "  %s{i}b = insertvalue %MussStr %s{i}, i64 {len}, 1").unwrap();
                    writeln!(body, "  store %MussStr %s{i}b, ptr %out").unwrap();
                    writeln!(body, "  ret void").unwrap();
                }
                let (dsym, dlen) = self.intern_str(&ed.name);
                writeln!(body, "def:").unwrap();
                writeln!(body, "  %sd = insertvalue %MussStr undef, ptr {dsym}, 0").unwrap();
                writeln!(body, "  %sdb = insertvalue %MussStr %sd, i64 {dlen}, 1").unwrap();
                writeln!(body, "  store %MussStr %sdb, ptr %out").unwrap();
                writeln!(body, "  ret void").unwrap();
                writeln!(body, "}}\n").unwrap();
                self.fns_buf.push_str(&body);
            }
        }
    }

    fn emit_derive_helpers(&mut self, program: &Program) {
        for item in &program.items {
            if let Item::Struct(sd) = item {
                if !sd.has_eq {
                    continue;
                }
                let sinfo = &self.info.structs[&sd.name];
                let mut ctx = FnCtx::new(Type::Bool, format!("@ms_{}_eq", sd.name), None, false);
                let ap = self.alloca_slot(&mut ctx, &Type::Struct(sd.name.clone()), "eq_a");
                let bp = self.alloca_slot(&mut ctx, &Type::Struct(sd.name.clone()), "eq_b");
                let st_lt = format!("%ms_{}", sd.name);
                writeln!(ctx.body, "  store {st_lt} %a, ptr {ap}").unwrap();
                writeln!(ctx.body, "  store {st_lt} %b, ptr {bp}").unwrap();

                let mut acc = "1".to_string();
                for (i, (_, fty)) in sinfo.fields.iter().enumerate() {
                    let fa_p = self.next_tmp();
                    let fb_p = self.next_tmp();
                    writeln!(ctx.body, "  {fa_p} = getelementptr inbounds {st_lt}, ptr {ap}, i32 0, i32 {i}").unwrap();
                    writeln!(ctx.body, "  {fb_p} = getelementptr inbounds {st_lt}, ptr {bp}, i32 0, i32 {i}").unwrap();
                    let cmp_i8 = match fty {
                        Type::Str => {
                            let r = self.next_tmp();
                            writeln!(ctx.body, "  {r} = call i8 @muss_rt_str_eq(ptr {fa_p}, ptr {fb_p})").unwrap();
                            r
                        }
                        Type::Struct(sn) => {
                            let va = self.next_tmp();
                            let vb = self.next_tmp();
                            let r = self.next_tmp();
                            writeln!(ctx.body, "  {va} = load %ms_{sn}, ptr {fa_p}").unwrap();
                            writeln!(ctx.body, "  {vb} = load %ms_{sn}, ptr {fb_p}").unwrap();
                            writeln!(ctx.body, "  {r} = call i8 @ms_{sn}_eq(%ms_{sn} {va}, %ms_{sn} {vb})").unwrap();
                            r
                        }
                        Type::Float => {
                            let va = self.next_tmp();
                            let vb = self.next_tmp();
                            let c = self.next_tmp();
                            let r = self.next_tmp();
                            writeln!(ctx.body, "  {va} = load double, ptr {fa_p}").unwrap();
                            writeln!(ctx.body, "  {vb} = load double, ptr {fb_p}").unwrap();
                            writeln!(ctx.body, "  {c} = fcmp oeq double {va}, {vb}").unwrap();
                            writeln!(ctx.body, "  {r} = zext i1 {c} to i8").unwrap();
                            r
                        }
                        _ => {
                            let ft = llvm_ty(fty);
                            let va = self.next_tmp();
                            let vb = self.next_tmp();
                            let c = self.next_tmp();
                            let r = self.next_tmp();
                            writeln!(ctx.body, "  {va} = load {ft}, ptr {fa_p}").unwrap();
                            writeln!(ctx.body, "  {vb} = load {ft}, ptr {fb_p}").unwrap();
                            writeln!(ctx.body, "  {c} = icmp eq {ft} {va}, {vb}").unwrap();
                            writeln!(ctx.body, "  {r} = zext i1 {c} to i8").unwrap();
                            r
                        }
                    };
                    let nxt = self.next_tmp();
                    writeln!(ctx.body, "  {nxt} = and i8 {acc}, {cmp_i8}").unwrap();
                    acc = nxt;
                }
                writeln!(ctx.body, "  ret i8 {acc}").unwrap();
                writeln!(
                    self.fns_buf,
                    "define i8 @ms_{}_eq({st_lt} %a, {st_lt} %b) {{\nentry:\n{}{} }}\n",
                    sd.name, ctx.entry_allocas, ctx.body
                )
                .unwrap();
            }
        }
    }

    fn emit_lambdas(&mut self, _program: &Program) {
        let lams = self.info.lambdas.clone();
        for lam in lams {
            let fn_sym = format!("@mlambda_{}", lam.expr_id);
            let ret_lt = llvm_ty(&lam.ret);
            let mut p_sig = Vec::new();
            for (pn, pt) in &lam.params {
                p_sig.push(format!("{} %p_{}", llvm_ty(pt), sanitize_ident(pn)));
            }
            let mut ctx = FnCtx::new(lam.ret.clone(), fn_sym.clone(), None, self.level.is_overboost());
            for (pn, pt) in &lam.params {
                let slot = self.alloca_slot(&mut ctx, pt, &format!("lv_{}", sanitize_ident(pn)));
                let lt = llvm_ty(pt);
                writeln!(ctx.body, "  store {lt} %p_{}, ptr {slot}", sanitize_ident(pn)).unwrap();
                ctx.local_slots.insert(pn.clone(), (slot, pt.clone()));
                ctx.local_order.push(pn.clone());
            }
            let (val, vty) = self.emit_expr(&mut ctx, &lam.body);
            let coerced = self.coerce_val(&mut ctx, val, &vty, &lam.ret);
            if lam.ret == Type::Void || lam.ret == Type::NoneType {
                writeln!(ctx.body, "  ret void").unwrap();
            } else {
                writeln!(ctx.body, "  ret {ret_lt} {coerced}").unwrap();
            }
            writeln!(
                self.fns_buf,
                "define {ret_lt} {fn_sym}({}) {{\nentry:\n{}{} }}\n",
                p_sig.join(", "),
                ctx.entry_allocas,
                ctx.body
            )
            .unwrap();
        }
    }

    fn emit_memo_globals(&mut self, program: &Program) {
        let linkage = if self.sharded { "dso_local " } else { "internal " };
        for item in &program.items {
            if let Item::Fn(fd) = item {
                if self.memo_set.contains(&fd.name) && (fd.params.len() == 1 || fd.params.len() == 2) {
                    writeln!(self.globals_buf, "@memo_map_{} = {linkage}global ptr null", fd.name).unwrap();
                }
            }
        }
    }

    fn emit_inline_fn_defs(&mut self, program: &Program) {
        for item in &program.items {
            if let Item::Fn(fd) = item {
                if fd.is_inline {
                    self.emit_function(fd, true);
                }
            }
        }
    }

    fn emit_extern_fn_decls(&mut self, program: &Program, owned: &[(Option<String>, &FnDef)]) {
        let mut owned_set: HashSet<String> = HashSet::new();
        for (owner, fd) in owned {
            if let Some(sn) = owner {
                owned_set.insert(format!("mm_{}_{}", sn, fd.name));
            } else {
                owned_set.insert(format!("mf_{}", fd.name));
            }
        }
        for item in &program.items {
            match item {
                Item::Enum(ed) if !owned.is_empty() => {
                    writeln!(self.globals_buf, "declare void @me_{}_to_str(i64, ptr)", ed.name).unwrap();
                }
                Item::Struct(sd) => {
                    if sd.has_eq && !owned.is_empty() {
                        writeln!(
                            self.globals_buf,
                            "declare i8 @ms_{}_eq(%ms_{}, %ms_{})",
                            sd.name, sd.name, sd.name
                        )
                        .unwrap();
                    }
                    let sinfo = &self.info.structs[&sd.name];
                    for m in &sd.methods {
                        let key = format!("mm_{}_{}", sd.name, m.name);
                        if owned_set.contains(&key) {
                            continue;
                        }
                        if let Some(sig) = sinfo.methods.get(&m.name) {
                            let ret_lt = llvm_ty(&sig.ret);
                            let mut ps = Vec::new();
                            for (i, (_, pt, _)) in sig.params.iter().enumerate() {
                                if i == 0 && sig.has_self && sig.self_mut {
                                    ps.push("ptr".to_string());
                                } else {
                                    ps.push(llvm_ty(pt));
                                }
                            }
                            writeln!(self.globals_buf, "declare {ret_lt} @{key}({})", ps.join(", ")).unwrap();
                        }
                    }
                }
                Item::Fn(fd) if !fd.is_inline => {
                    let key = format!("mf_{}", fd.name);
                    if owned_set.contains(&key) {
                        continue;
                    }
                    if let Some(sig) = self.info.fns.get(&fd.name) {
                        let ret_lt = llvm_ty(&sig.ret);
                        let ps: Vec<String> = sig.params.iter().map(|(_, pt, _)| llvm_ty(pt)).collect();
                        writeln!(self.globals_buf, "declare {ret_lt} @{key}({})", ps.join(", ")).unwrap();
                    }
                }
                _ => {}
            }
        }
        // In shard units, declare memo globals & lambdas referenced from sharded functions
        if !owned.is_empty() {
            for item in &program.items {
                if let Item::Fn(fd) = item {
                    if self.memo_set.contains(&fd.name) && (fd.params.len() == 1 || fd.params.len() == 2) {
                        writeln!(self.globals_buf, "@memo_map_{} = external global ptr", fd.name).unwrap();
                    }
                }
            }
            for lam in &self.info.lambdas {
                let ret_lt = llvm_ty(&lam.ret);
                let ps: Vec<String> = lam.params.iter().map(|(_, pt)| llvm_ty(pt)).collect();
                writeln!(
                    self.globals_buf,
                    "declare {ret_lt} @mlambda_{}({})",
                    lam.expr_id,
                    ps.join(", ")
                )
                .unwrap();
            }
        }
    }

    fn emit_all_methods(&mut self, program: &Program, filter: Option<&HashSet<String>>) {
        for item in &program.items {
            if let Item::Struct(sd) = item {
                for m in &sd.methods {
                    let key = format!("{}::{}", sd.name, m.name);
                    if let Some(f) = filter {
                        if !f.contains(&key) {
                            continue;
                        }
                    }
                    self.emit_method(sd, m);
                }
            }
        }
    }

    fn emit_all_functions(&mut self, program: &Program, filter: Option<&HashSet<String>>) {
        for item in &program.items {
            if let Item::Fn(fd) = item {
                if let Some(f) = filter {
                    if !f.contains(&fd.name) {
                        continue;
                    }
                }
                self.emit_function(fd, false);
            }
        }
    }

    fn emit_method(&mut self, sd: &StructDef, m: &FnDef) {
        let sig = self.info.structs[&sd.name].methods[&m.name].clone();
        let fn_sym = format!("@mm_{}_{}", sd.name, m.name);
        let ret_lt = llvm_ty(&sig.ret);
        let mut p_sig = Vec::new();
        for (i, (pn, pt, _)) in sig.params.iter().enumerate() {
            let lt = if i == 0 && sig.has_self && sig.self_mut {
                "ptr".to_string()
            } else {
                llvm_ty(pt)
            };
            p_sig.push(format!("{lt} %p_{}", sanitize_ident(pn)));
        }

        let mut ctx = FnCtx::new(
            sig.ret.clone(),
            fn_sym.clone(),
            Some(format!("{}::{}", sd.name, m.name)),
            self.level.is_overboost() || m.is_overboost || sd.is_overboost,
        );
        ctx.self_mut = sig.self_mut;
        ctx.self_struct = Some(sd.name.clone());

        for (i, (pn, pt, _)) in sig.params.iter().enumerate() {
            let is_mut_self = i == 0 && sig.has_self && sig.self_mut;
            if is_mut_self {
                // `self` is already a pointer to caller's struct; store pointer in a local slot
                let slot = self.next_tmp();
                writeln!(ctx.entry_allocas, "  {slot} = alloca ptr").unwrap();
                writeln!(ctx.body, "  store ptr %p_{}, ptr {slot}", sanitize_ident(pn)).unwrap();
                ctx.local_slots.insert(pn.clone(), (slot, pt.clone()));
                ctx.local_order.push(pn.clone());
            } else {
                let slot = self.alloca_slot(&mut ctx, pt, &format!("lv_{}", sanitize_ident(pn)));
                let lt = llvm_ty(pt);
                writeln!(ctx.body, "  store {lt} %p_{}, ptr {slot}", sanitize_ident(pn)).unwrap();
                ctx.local_slots.insert(pn.clone(), (slot, pt.clone()));
                ctx.local_order.push(pn.clone());
            }
        }

        self.emit_block(&mut ctx, &m.body);
        if !ctx.terminated {
            self.emit_defers(&mut ctx);
            self.emit_default_ret(&mut ctx);
        }

        let attrs = self.fn_attrs(m);
        writeln!(
            self.fns_buf,
            "define {ret_lt} {fn_sym}({}) {attrs}{{\nentry:\n{}{} }}\n",
            p_sig.join(", "),
            ctx.entry_allocas,
            ctx.body
        )
        .unwrap();
    }

    fn emit_function(&mut self, fd: &FnDef, as_linkonce: bool) {
        if fd.is_meta {
            return;
        }
        let sig: FnSig = match self.info.fns.get(&fd.name) {
            Some(s) => s.clone(),
            None => return,
        };
        let fn_sym = format!("@mf_{}", fd.name);
        let ret_lt = llvm_ty(&sig.ret);
        let p_types: Vec<Type> = sig.params.iter().map(|(_, t, _)| t.clone()).collect();
        self.fn_param_types.insert(fd.name.clone(), p_types);

        let mut p_sig = Vec::new();
        for (pn, pt, _) in &sig.params {
            p_sig.push(format!("{} %p_{}", llvm_ty(pt), sanitize_ident(pn)));
        }

        let mut ctx = FnCtx::new(
            sig.ret.clone(),
            fn_sym.clone(),
            Some(fd.name.clone()),
            self.level.is_overboost() || fd.is_overboost,
        );

        for (pn, pt, _) in &sig.params {
            let slot = self.alloca_slot(&mut ctx, pt, &format!("lv_{}", sanitize_ident(pn)));
            let lt = llvm_ty(pt);
            writeln!(ctx.body, "  store {lt} %p_{}, ptr {slot}", sanitize_ident(pn)).unwrap();
            ctx.local_slots.insert(pn.clone(), (slot, pt.clone()));
            ctx.local_order.push(pn.clone());
        }

        let use_memo = self.memo_set.contains(&fd.name)
            && (sig.params.len() == 1 || sig.params.len() == 2)
            && sig.ret != Type::Void
            && sig.ret != Type::NoneType;

        if use_memo {
            let key_ty = if sig.params.len() == 1 {
                sig.params[0].1.clone()
            } else {
                Type::Tuple(vec![sig.params[0].1.clone(), sig.params[1].1.clone()])
            };
            let key_lt = llvm_ty(&key_ty);
            let k_code = key_kind_code(&key_ty);
            let k_sz = self.emit_sizeof_val(&mut ctx, &key_ty);
            let v_sz = self.emit_sizeof_val(&mut ctx, &sig.ret);
            let map_glob = format!("@memo_map_{}", fd.name);
            let mp = self.next_tmp();
            let is_null = self.next_tmp();
            let l_init = self.next_lbl("memo_init");
            let l_check = self.next_lbl("memo_chk");
            let l_hit = self.next_lbl("memo_hit");
            let l_miss = self.next_lbl("memo_miss");
            writeln!(ctx.body, "  {mp} = load ptr, ptr {map_glob}").unwrap();
            writeln!(ctx.body, "  {is_null} = icmp eq ptr {mp}, null").unwrap();
            writeln!(ctx.body, "  br i1 {is_null}, label %{l_init}, label %{l_check}").unwrap();
            writeln!(ctx.body, "{l_init}:").unwrap();
            let nmp = self.next_tmp();
            writeln!(
                ctx.body,
                "  {nmp} = call ptr @muss_rt_map_new(i32 {k_code}, i64 {k_sz}, i64 {v_sz}, i64 64)"
            )
            .unwrap();
            writeln!(ctx.body, "  store ptr {nmp}, ptr {map_glob}").unwrap();
            writeln!(ctx.body, "  br label %{l_check}").unwrap();
            writeln!(ctx.body, "{l_check}:").unwrap();
            let mp2 = self.next_tmp();
            writeln!(ctx.body, "  {mp2} = load ptr, ptr {map_glob}").unwrap();
            let kslot = self.alloca_slot(&mut ctx, &key_ty, "memo_k");
            if sig.params.len() == 1 {
                let p0 = &sig.params[0].0;
                let (pslot, plt) = (ctx.local_slots[p0].0.clone(), llvm_ty(&sig.params[0].1));
                let pv = self.next_tmp();
                writeln!(ctx.body, "  {pv} = load {plt}, ptr {pslot}").unwrap();
                writeln!(ctx.body, "  store {plt} {pv}, ptr {kslot}").unwrap();
            } else {
                let p0 = &sig.params[0].0;
                let p1 = &sig.params[1].0;
                let s0 = ctx.local_slots[p0].0.clone();
                let s1 = ctx.local_slots[p1].0.clone();
                let lt0 = llvm_ty(&sig.params[0].1);
                let lt1 = llvm_ty(&sig.params[1].1);
                let v0 = self.next_tmp();
                let v1 = self.next_tmp();
                let kp0 = self.next_tmp();
                let kp1 = self.next_tmp();
                writeln!(ctx.body, "  {v0} = load {lt0}, ptr {s0}").unwrap();
                writeln!(ctx.body, "  {v1} = load {lt1}, ptr {s1}").unwrap();
                writeln!(ctx.body, "  {kp0} = getelementptr inbounds {key_lt}, ptr {kslot}, i32 0, i32 0").unwrap();
                writeln!(ctx.body, "  {kp1} = getelementptr inbounds {key_lt}, ptr {kslot}, i32 0, i32 1").unwrap();
                writeln!(ctx.body, "  store {lt0} {v0}, ptr {kp0}").unwrap();
                writeln!(ctx.body, "  store {lt1} {v1}, ptr {kp1}").unwrap();
            }
            let vslot = self.alloca_slot(&mut ctx, &sig.ret, "memo_v");
            let found = self.next_tmp();
            writeln!(ctx.body, "  {found} = call i8 @muss_rt_map_try_get(ptr {mp2}, ptr {kslot}, ptr {vslot})").unwrap();
            let f_b = self.next_tmp();
            writeln!(ctx.body, "  {f_b} = icmp ne i8 {found}, 0").unwrap();
            writeln!(ctx.body, "  br i1 {f_b}, label %{l_hit}, label %{l_miss}").unwrap();
            writeln!(ctx.body, "{l_hit}:").unwrap();
            let hv = self.next_tmp();
            writeln!(ctx.body, "  {hv} = load {ret_lt}, ptr {vslot}").unwrap();
            writeln!(ctx.body, "  ret {ret_lt} {hv}").unwrap();
            writeln!(ctx.body, "{l_miss}:").unwrap();
            ctx.current_label = l_miss;
            ctx.memo_ctx = Some(MemoCtx {
                fn_name: fd.name.clone(),
                params: sig.params.iter().map(|(n, t, _)| (n.clone(), t.clone())).collect(),
                ret_ty: sig.ret.clone(),
            });
        }

        if fd.is_tco && !use_memo {
            let tco_lbl = self.next_lbl("tco_entry");
            writeln!(ctx.body, "  br label %{tco_lbl}").unwrap();
            writeln!(ctx.body, "{tco_lbl}:").unwrap();
            ctx.current_label = tco_lbl.clone();
            ctx.tco_enabled = true;
            ctx.tco_label = Some(tco_lbl);
            ctx.tco_params = sig.params.iter().map(|(n, t, _)| (n.clone(), t.clone())).collect();
        }

        self.emit_block(&mut ctx, &fd.body);
        if !ctx.terminated {
            self.emit_defers(&mut ctx);
            self.emit_default_ret(&mut ctx);
        }

        let linkage = if as_linkonce { "linkonce_odr " } else { "" };
        let attrs = self.fn_attrs(fd);
        writeln!(
            self.fns_buf,
            "define {linkage}{ret_lt} {fn_sym}({}) {attrs}{{\nentry:\n{}{} }}\n",
            p_sig.join(", "),
            ctx.entry_allocas,
            ctx.body
        )
        .unwrap();
    }

    fn fn_attrs(&self, fd: &FnDef) -> String {
        let mut attrs = Vec::new();
        if fd.is_inline {
            attrs.push("alwaysinline");
        }
        if fd.is_hot || self.level.is_overboost() {
            attrs.push("hot");
        }
        if attrs.is_empty() {
            String::new()
        } else {
            format!("{} ", attrs.join(" "))
        }
    }

    fn emit_main(&mut self, program: &Program) {
        let mut ctx = FnCtx::new(Type::Int, "@main".to_string(), None, self.level.is_overboost());
        ctx.is_main = true;
        writeln!(ctx.body, "  call void @muss_rt_init(i32 %argc, ptr %argv)").unwrap();
        for item in &program.items {
            if let Item::Stmt(st) = item {
                self.emit_stmt(&mut ctx, st);
            }
        }
        if let Some(sig) = self.info.fns.get("main") {
            let ret_t = sig.ret.clone();
            let call_sym = "@mf_main";
            if sig.params.is_empty() {
                if ret_t == Type::Void || ret_t == Type::NoneType {
                    writeln!(ctx.body, "  call void {call_sym}()").unwrap();
                } else {
                    let r = self.next_tmp();
                    let lt = llvm_ty(&ret_t);
                    writeln!(ctx.body, "  {r} = call {lt} {call_sym}()").unwrap();
                }
            }
        }
        if !ctx.terminated {
            self.emit_defers(&mut ctx);
            writeln!(ctx.body, "  ret i32 0").unwrap();
        }
        writeln!(
            self.fns_buf,
            "define i32 @main(i32 %argc, ptr %argv) {{\nentry:\n{}{} }}\n",
            ctx.entry_allocas, ctx.body
        )
        .unwrap();
    }

    fn finish(self) -> String {
        let mut out = String::with_capacity(
            self.header_buf.len()
                + self.globals_buf.len()
                + self.fns_buf.len()
                + self.extra_fns_buf.len()
                + self.str_order.len() * 64,
        );
        out.push_str(&self.header_buf);
        if !self.str_order.is_empty() {
            out.push_str("; === String Constants ===\n");
            for (sym, bytes) in &self.str_order {
                let n = bytes.len() + 1;
                let esc = escape_llvm_bytes(bytes);
                writeln!(out, "{sym} = private unnamed_addr constant [{n} x i8] c\"{esc}\\00\"").unwrap();
            }
            out.push('\n');
        }
        out.push_str(&self.globals_buf);
        out.push('\n');
        out.push_str(&self.fns_buf);
        out.push_str(&self.extra_fns_buf);
        if !self.metadata_defs.is_empty() {
            out.push_str("\n; === Loop Metadata ===\n");
            for md in &self.metadata_defs {
                out.push_str(md);
                out.push('\n');
            }
        }
        out
    }

    /* ============ Type / Slot Helpers ============ */
    fn expr_type(&self, expr: &Expr) -> Type {
        self.info.expr_types.get(&expr.id).cloned().unwrap_or(Type::Int)
    }

    fn alloca_slot(&mut self, ctx: &mut FnCtx, ty: &Type, hint: &str) -> String {
        let n = self.tmp_counter;
        self.tmp_counter += 1;
        let name = format!("%{}_{}", sanitize_ident(hint), n);
        let lt = llvm_ty(ty);
        let lt = if lt == "void" { "i64".to_string() } else { lt };
        writeln!(ctx.entry_allocas, "  {name} = alloca {lt}").unwrap();
        name
    }

    fn spill_to_ptr(&mut self, ctx: &mut FnCtx, val: &str, ty: &Type) -> String {
        let slot = self.alloca_slot(ctx, ty, "sp");
        let lt = llvm_ty(ty);
        let lt = if lt == "void" { "i64".to_string() } else { lt };
        writeln!(ctx.body, "  store {lt} {val}, ptr {slot}").unwrap();
        slot
    }

    fn emit_sizeof_val(&mut self, ctx: &mut FnCtx, ty: &Type) -> String {
        let lt = llvm_ty(ty);
        let lt = if lt == "void" { "i64".to_string() } else { lt };
        let p = self.next_tmp();
        let sz = self.next_tmp();
        writeln!(ctx.body, "  {p} = getelementptr {lt}, ptr null, i32 1").unwrap();
        writeln!(ctx.body, "  {sz} = ptrtoint ptr {p} to i64").unwrap();
        if let Type::Struct(sn) = ty {
            if let Some(&a) = self.struct_aligns.get(sn) {
                if a > 1 && (a as u64).is_power_of_two() {
                    let add = self.next_tmp();
                    let aligned = self.next_tmp();
                    let mask = !(a - 1);
                    writeln!(ctx.body, "  {add} = add i64 {sz}, {}", a - 1).unwrap();
                    writeln!(ctx.body, "  {aligned} = and i64 {add}, {mask}").unwrap();
                    return aligned;
                }
            }
        }
        sz
    }

    fn zero_val(&self, ty: &Type) -> String {
        match ty {
            Type::Int | Type::Enum(_) | Type::Unknown => "0".to_string(),
            Type::Float => "0.0".to_string(),
            Type::Bool => "0".to_string(),
            Type::Map(_, _) | Type::Set(_) | Type::Fn(_, _) => "null".to_string(),
            _ => "zeroinitializer".to_string(),
        }
    }

    fn emit_default_ret(&mut self, ctx: &mut FnCtx) {
        if ctx.is_outlined_void || ctx.ret_ty == Type::Void || ctx.ret_ty == Type::NoneType {
            writeln!(ctx.body, "  ret void").unwrap();
        } else {
            let lt = llvm_ty(&ctx.ret_ty);
            let z = self.zero_val(&ctx.ret_ty);
            writeln!(ctx.body, "  ret {lt} {z}").unwrap();
        }
        ctx.terminated = true;
    }

    fn get_or_create_var_ptr(&mut self, ctx: &mut FnCtx, name: &str, ty: &Type) -> String {
        if let Some((p, _)) = ctx.par_red_override.get(name) {
            return p.clone();
        }
        if let Some((p, _)) = ctx.ext_ptr_override.get(name) {
            return p.clone();
        }
        if let Some((p, _)) = ctx.local_slots.get(name) {
            return p.clone();
        }
        if ctx.fn_key.is_none() && self.info.global_vars.contains_key(name) {
            return format!("@gv_{}", name);
        }
        let slot = self.alloca_slot(ctx, ty, &format!("lv_{}", name));
        ctx.local_slots.insert(name.to_string(), (slot.clone(), ty.clone()));
        ctx.local_order.push(name.to_string());
        slot
    }

    fn lookup_var_ptr(&self, ctx: &FnCtx, name: &str) -> Option<(String, Type)> {
        if let Some(p) = ctx.par_red_override.get(name) {
            return Some(p.clone());
        }
        if let Some(p) = ctx.ext_ptr_override.get(name) {
            return Some(p.clone());
        }
        if let Some(p) = ctx.local_slots.get(name) {
            return Some(p.clone());
        }
        if let Some(gt) = self.info.global_vars.get(name) {
            return Some((format!("@gv_{}", name), gt.clone()));
        }
        None
    }

    fn coerce_val(&mut self, ctx: &mut FnCtx, val: String, from: &Type, to: &Type) -> String {
        if from == to || *to == Type::Unknown || *from == Type::Unknown {
            return val;
        }
        if let Type::Optional(inner) = to {
            if *from == Type::NoneType {
                return "zeroinitializer".to_string();
            }
            if !matches!(from, Type::Optional(_)) {
                let inner_val = self.coerce_val(ctx, val, from, inner);
                let opt_lt = llvm_ty(to);
                let t1 = self.next_tmp();
                let t2 = self.next_tmp();
                writeln!(ctx.body, "  {t1} = insertvalue {opt_lt} undef, i8 1, 0").unwrap();
                writeln!(ctx.body, "  {t2} = insertvalue {opt_lt} {t1}, {} {inner_val}, 1", llvm_ty(inner)).unwrap();
                return t2;
            }
        }
        if *from == Type::Int && *to == Type::Float {
            let t = self.next_tmp();
            writeln!(ctx.body, "  {t} = sitofp i64 {val} to double").unwrap();
            return t;
        }
        if *from == Type::Float && *to == Type::Int {
            let t = self.next_tmp();
            writeln!(ctx.body, "  {t} = fptosi double {val} to i64").unwrap();
            return t;
        }
        if matches!(from, Type::Enum(_)) && *to == Type::Int {
            return val;
        }
        if *from == Type::Int && matches!(to, Type::Enum(_)) {
            return val;
        }
        val
    }

    fn emit_to_str(&mut self, ctx: &mut FnCtx, val: &str, ty: &Type) -> String {
        let out_p = self.alloca_slot(ctx, &Type::Str, "tostr");
        match ty {
            Type::Str => return val.to_string(),
            Type::Int => {
                writeln!(ctx.body, "  call void @muss_rt_i64_to_str(i64 {val}, ptr {out_p})").unwrap();
            }
            Type::Float => {
                writeln!(ctx.body, "  call void @muss_rt_f64_to_str(double {val}, ptr {out_p})").unwrap();
            }
            Type::Bool => {
                writeln!(ctx.body, "  call void @muss_rt_bool_to_str(i8 {val}, ptr {out_p})").unwrap();
            }
            Type::Enum(en) => {
                writeln!(ctx.body, "  call void @me_{en}_to_str(i64 {val}, ptr {out_p})").unwrap();
            }
            Type::NoneType => {
                let (sym, len) = self.intern_str("none");
                return self.make_str_val(ctx, &sym, len);
            }
            Type::List(inner) => {
                let lp = self.spill_to_ptr(ctx, val, ty);
                match inner.as_ref() {
                    Type::Int => writeln!(ctx.body, "  call void @muss_rt_list_format_i64(ptr {lp}, ptr {out_p})").unwrap(),
                    Type::Float => writeln!(ctx.body, "  call void @muss_rt_list_format_f64(ptr {lp}, ptr {out_p})").unwrap(),
                    Type::Bool => writeln!(ctx.body, "  call void @muss_rt_list_format_bool(ptr {lp}, ptr {out_p})").unwrap(),
                    Type::Str => writeln!(ctx.body, "  call void @muss_rt_list_format_str(ptr {lp}, ptr {out_p})").unwrap(),
                    _ => {
                        let (sym, len) = self.intern_str("[...]");
                        return self.make_str_val(ctx, &sym, len);
                    }
                }
            }
            Type::Struct(sn) => {
                if self.info.structs.get(sn).map(|s| s.methods.contains_key("to_str")).unwrap_or(false) {
                    let sig = &self.info.structs[sn].methods["to_str"];
                    let arg = if sig.self_mut {
                        self.spill_to_ptr(ctx, val, ty)
                    } else {
                        val.to_string()
                    };
                    let r = self.next_tmp();
                    let at = if sig.self_mut { "ptr".to_string() } else { llvm_ty(ty) };
                    writeln!(ctx.body, "  {r} = call %MussStr @mm_{sn}_to_str({at} {arg})").unwrap();
                    return r;
                }
                let (sym, len) = self.intern_str(&format!("<{sn}>"));
                return self.make_str_val(ctx, &sym, len);
            }
            Type::Optional(inner) => {
                let opt_lt = llvm_ty(ty);
                let has = self.next_tmp();
                let cond = self.next_tmp();
                let l_some = self.next_lbl("opt_s");
                let l_none = self.next_lbl("opt_n");
                let l_end = self.next_lbl("opt_e");
                writeln!(ctx.body, "  {has} = extractvalue {opt_lt} {val}, 0").unwrap();
                writeln!(ctx.body, "  {cond} = icmp ne i8 {has}, 0").unwrap();
                writeln!(ctx.body, "  br i1 {cond}, label %{l_some}, label %{l_none}").unwrap();
                writeln!(ctx.body, "{l_some}:").unwrap();
                let iv = self.next_tmp();
                writeln!(ctx.body, "  {iv} = extractvalue {opt_lt} {val}, 1").unwrap();
                let sv = self.emit_to_str(ctx, &iv, inner);
                writeln!(ctx.body, "  store %MussStr {sv}, ptr {out_p}").unwrap();
                writeln!(ctx.body, "  br label %{l_end}").unwrap();
                writeln!(ctx.body, "{l_none}:").unwrap();
                let (sym, len) = self.intern_str("none");
                let nv = self.make_str_val(ctx, &sym, len);
                writeln!(ctx.body, "  store %MussStr {nv}, ptr {out_p}").unwrap();
                writeln!(ctx.body, "  br label %{l_end}").unwrap();
                writeln!(ctx.body, "{l_end}:").unwrap();
            }
            _ => {
                let (sym, len) = self.intern_str("<val>");
                return self.make_str_val(ctx, &sym, len);
            }
        }
        let r = self.next_tmp();
        writeln!(ctx.body, "  {r} = load %MussStr, ptr {out_p}").unwrap();
        r
    }

    fn make_str_val(&mut self, ctx: &mut FnCtx, sym: &str, len: usize) -> String {
        let t1 = self.next_tmp();
        let t2 = self.next_tmp();
        writeln!(ctx.body, "  {t1} = insertvalue %MussStr undef, ptr {sym}, 0").unwrap();
        writeln!(ctx.body, "  {t2} = insertvalue %MussStr {t1}, i64 {len}, 1").unwrap();
        t2
    }

    fn emit_i1_cond(&mut self, ctx: &mut FnCtx, expr: &Expr) -> String {
        let (v, ty) = self.emit_expr(ctx, expr);
        match ty {
            Type::Bool => {
                let t = self.next_tmp();
                writeln!(ctx.body, "  {t} = icmp ne i8 {v}, 0").unwrap();
                t
            }
            Type::Int => {
                let t = self.next_tmp();
                writeln!(ctx.body, "  {t} = icmp ne i64 {v}, 0").unwrap();
                t
            }
            Type::Float => {
                let t = self.next_tmp();
                writeln!(ctx.body, "  {t} = fcmp one double {v}, 0.0").unwrap();
                t
            }
            Type::Str => {
                let n = self.next_tmp();
                let t = self.next_tmp();
                writeln!(ctx.body, "  {n} = extractvalue %MussStr {v}, 1").unwrap();
                writeln!(ctx.body, "  {t} = icmp sgt i64 {n}, 0").unwrap();
                t
            }
            Type::Optional(_) => {
                let lt = llvm_ty(&ty);
                let h = self.next_tmp();
                let t = self.next_tmp();
                writeln!(ctx.body, "  {h} = extractvalue {lt} {v}, 0").unwrap();
                writeln!(ctx.body, "  {t} = icmp ne i8 {h}, 0").unwrap();
                t
            }
            _ => "1".to_string(),
        }
    }

    fn emit_defers(&mut self, ctx: &mut FnCtx) {
        if ctx.deferred_stmts.is_empty() {
            return;
        }
        let saved = std::mem::take(&mut ctx.deferred_stmts);
        for s in saved.iter().rev() {
            if !ctx.terminated {
                self.emit_stmt(ctx, s);
            }
        }
        ctx.deferred_stmts = saved;
    }

    fn emit_memo_store(&mut self, ctx: &mut FnCtx, val: &str) {
        let memo = match ctx.memo_ctx.clone() {
            Some(m) => m,
            None => return,
        };
        let key_ty = if memo.params.len() == 1 {
            memo.params[0].1.clone()
        } else {
            Type::Tuple(vec![memo.params[0].1.clone(), memo.params[1].1.clone()])
        };
        let key_lt = llvm_ty(&key_ty);
        let map_glob = format!("@memo_map_{}", memo.fn_name);
        let mp = self.next_tmp();
        writeln!(ctx.body, "  {mp} = load ptr, ptr {map_glob}").unwrap();
        let kslot = self.alloca_slot(ctx, &key_ty, "memo_sk");
        if memo.params.len() == 1 {
            let p0 = &memo.params[0].0;
            if let Some((pslot, pty)) = self.lookup_var_ptr(ctx, p0) {
                let lt0 = llvm_ty(&pty);
                let pv = self.next_tmp();
                writeln!(ctx.body, "  {pv} = load {lt0}, ptr {pslot}").unwrap();
                writeln!(ctx.body, "  store {lt0} {pv}, ptr {kslot}").unwrap();
            }
        } else {
            let p0 = &memo.params[0].0;
            let p1 = &memo.params[1].0;
            if let (Some((s0, t0)), Some((s1, t1))) = (self.lookup_var_ptr(ctx, p0), self.lookup_var_ptr(ctx, p1)) {
                let lt0 = llvm_ty(&t0);
                let lt1 = llvm_ty(&t1);
                let v0 = self.next_tmp();
                let v1 = self.next_tmp();
                let kp0 = self.next_tmp();
                let kp1 = self.next_tmp();
                writeln!(ctx.body, "  {v0} = load {lt0}, ptr {s0}").unwrap();
                writeln!(ctx.body, "  {v1} = load {lt1}, ptr {s1}").unwrap();
                writeln!(ctx.body, "  {kp0} = getelementptr inbounds {key_lt}, ptr {kslot}, i32 0, i32 0").unwrap();
                writeln!(ctx.body, "  {kp1} = getelementptr inbounds {key_lt}, ptr {kslot}, i32 0, i32 1").unwrap();
                writeln!(ctx.body, "  store {lt0} {v0}, ptr {kp0}").unwrap();
                writeln!(ctx.body, "  store {lt1} {v1}, ptr {kp1}").unwrap();
            }
        }
        let vslot = self.spill_to_ptr(ctx, val, &memo.ret_ty);
        writeln!(ctx.body, "  call void @muss_rt_map_set(ptr {mp}, ptr {kslot}, ptr {vslot})").unwrap();
    }

    /* ============ Statement Lowering ============ */
    fn emit_block(&mut self, ctx: &mut FnCtx, stmts: &[Stmt]) {
        for s in stmts {
            if ctx.terminated {
                break;
            }
            self.emit_stmt(ctx, s);
        }
    }

    fn emit_stmt(&mut self, ctx: &mut FnCtx, stmt: &Stmt) {
        if ctx.terminated {
            return;
        }
        match stmt {
            Stmt::Pass(_) | Stmt::MetaWhenStmt { .. } | Stmt::MetaBlockStmt { .. } => {}
            Stmt::OverboostBlock { body, .. } => {
                let prev = ctx.in_overboost;
                ctx.in_overboost = true;
                self.emit_block(ctx, body);
                ctx.in_overboost = prev;
            }
            Stmt::Expr(e) => {
                // Handle void-producing intrinsics directly
                if let ExprKind::Intrinsic { name, args } = &e.kind {
                    if name == "assume" && args.len() == 1 {
                        let c = self.emit_i1_cond(ctx, &args[0]);
                        writeln!(ctx.body, "  call void @llvm.assume(i1 {c})").unwrap();
                        return;
                    }
                    if name == "prefetch" && args.len() == 2 {
                        let (lv, lty) = self.emit_expr(ctx, &args[0]);
                        let (iv, _) = self.emit_expr(ctx, &args[1]);
                        if let Type::List(el) = lty {
                            let d = self.next_tmp();
                            let ep = self.next_tmp();
                            let elt = llvm_ty(&el);
                            writeln!(ctx.body, "  {d} = extractvalue %MussList {lv}, 0").unwrap();
                            writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {d}, i64 {iv}").unwrap();
                            writeln!(ctx.body, "  call void @llvm.prefetch.p0(ptr {ep}, i32 0, i32 3, i32 1)").unwrap();
                        }
                        return;
                    }
                }
                let _ = self.emit_expr(ctx, e);
            }
            Stmt::Defer(s, _) => {
                ctx.deferred_stmts.push((**s).clone());
            }
            Stmt::Break(_) => {
                if let Some((_, brk)) = ctx.loop_stack.last().cloned() {
                    writeln!(ctx.body, "  br label %{brk}").unwrap();
                    ctx.terminated = true;
                }
            }
            Stmt::Continue(_) => {
                if let Some((cont, _)) = ctx.loop_stack.last().cloned() {
                    writeln!(ctx.body, "  br label %{cont}").unwrap();
                    ctx.terminated = true;
                }
            }
            Stmt::Return(val_opt, _) => {
                if let Some(e) = val_opt {
                    // Tail-Call Optimization inside LLVM IR
                    if ctx.tco_enabled && ctx.deferred_stmts.is_empty() {
                        if let ExprKind::Call { callee, args, .. } = &e.kind {
                            if let ExprKind::Ident(fname) = &callee.kind {
                                if ctx.fn_key.as_deref() == Some(fname.as_str())
                                    && args.len() == ctx.tco_params.len()
                                {
                                    let tco_params = ctx.tco_params.clone();
                                    let mut new_vals = Vec::new();
                                    for (a, (_, pt)) in args.iter().zip(tco_params.iter()) {
                                        let (av, at) = self.emit_expr(ctx, a);
                                        new_vals.push(self.coerce_val(ctx, av, &at, pt));
                                    }
                                    for ((pn, pt), nv) in tco_params.iter().zip(new_vals) {
                                        if let Some((slot, _)) = self.lookup_var_ptr(ctx, pn) {
                                            writeln!(ctx.body, "  store {} {nv}, ptr {slot}", llvm_ty(pt)).unwrap();
                                        }
                                    }
                                    let tlbl = ctx.tco_label.clone().unwrap();
                                    writeln!(ctx.body, "  br label %{tlbl}").unwrap();
                                    ctx.terminated = true;
                                    return;
                                }
                            }
                        }
                    }

                    let (rv, rt) = self.emit_expr(ctx, e);
                    let target_ret = if let Some((_, _, ref trt)) = ctx.try_ret_override {
                        trt.clone()
                    } else {
                        ctx.ret_ty.clone()
                    };
                    let coerced = self.coerce_val(ctx, rv, &rt, &target_ret);
                    if let Some((flag_p, val_p, _)) = ctx.try_ret_override.clone() {
                        if target_ret != Type::Void && target_ret != Type::NoneType {
                            writeln!(ctx.body, "  store {} {coerced}, ptr {val_p}", llvm_ty(&target_ret)).unwrap();
                        }
                        writeln!(ctx.body, "  store i8 1, ptr {flag_p}").unwrap();
                        writeln!(ctx.body, "  ret void").unwrap();
                        ctx.terminated = true;
                        return;
                    }
                    self.emit_memo_store(ctx, &coerced);
                    self.emit_defers(ctx);
                    if target_ret == Type::Void || target_ret == Type::NoneType {
                        writeln!(ctx.body, "  ret void").unwrap();
                    } else {
                        writeln!(ctx.body, "  ret {} {coerced}", llvm_ty(&target_ret)).unwrap();
                    }
                    ctx.terminated = true;
                } else {
                    if let Some((flag_p, _, _)) = ctx.try_ret_override.clone() {
                        writeln!(ctx.body, "  store i8 1, ptr {flag_p}").unwrap();
                        writeln!(ctx.body, "  ret void").unwrap();
                        ctx.terminated = true;
                        return;
                    }
                    self.emit_defers(ctx);
                    writeln!(ctx.body, "  ret void").unwrap();
                    ctx.terminated = true;
                }
            }
            Stmt::Raise(e, _) => {
                let (v, ty) = self.emit_expr(ctx, e);
                let sv = self.emit_to_str(ctx, &v, &ty);
                let sp = self.spill_to_ptr(ctx, &sv, &Type::Str);
                writeln!(ctx.body, "  call void @muss_rt_raise(ptr {sp})").unwrap();
                writeln!(ctx.body, "  unreachable").unwrap();
                ctx.terminated = true;
            }
            Stmt::Assign { target, op, value, .. } => {
                let (rv, rt) = self.emit_expr(ctx, value);
                self.emit_assign_target(ctx, target, *op, rv, &rt);
            }
            Stmt::MultiAssign { targets, values, .. } => {
                let mut evals = Vec::new();
                for v in values {
                    evals.push(self.emit_expr(ctx, v));
                }
                for (t, (rv, rt)) in targets.iter().zip(evals) {
                    self.emit_assign_target(ctx, t, AssignOp::Set, rv, &rt);
                }
            }
            Stmt::UnpackAssign { targets, value, .. } => {
                let (rv, rt) = self.emit_expr(ctx, value);
                match rt {
                    Type::Tuple(ts) => {
                        let tlt = llvm_ty(&Type::Tuple(ts.clone()));
                        for (i, (name, et)) in targets.iter().zip(ts.iter()).enumerate() {
                            let ev = self.next_tmp();
                            writeln!(ctx.body, "  {ev} = extractvalue {tlt} {rv}, {i}").unwrap();
                            let slot = self.get_or_create_var_ptr(ctx, name, et);
                            writeln!(ctx.body, "  store {} {ev}, ptr {slot}", llvm_ty(et)).unwrap();
                        }
                    }
                    Type::List(el) => {
                        let data = self.next_tmp();
                        writeln!(ctx.body, "  {data} = extractvalue %MussList {rv}, 0").unwrap();
                        let elt = llvm_ty(&el);
                        for (i, name) in targets.iter().enumerate() {
                            let ep = self.next_tmp();
                            let ev = self.next_tmp();
                            writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {data}, i64 {i}").unwrap();
                            writeln!(ctx.body, "  {ev} = load {elt}, ptr {ep}").unwrap();
                            let slot = self.get_or_create_var_ptr(ctx, name, &el);
                            writeln!(ctx.body, "  store {elt} {ev}, ptr {slot}").unwrap();
                        }
                    }
                    _ => {}
                }
            }
            Stmt::If { cond, then_body, elifs, else_body, .. } => {
                let l_end = self.next_lbl("if_end");
                let mut cur_cond = self.emit_i1_cond(ctx, cond);
                let l_then = self.next_lbl("if_then");
                let mut next_lbl = if !elifs.is_empty() || !else_body.is_empty() {
                    self.next_lbl("if_next")
                } else {
                    l_end.clone()
                };
                writeln!(ctx.body, "  br i1 {cur_cond}, label %{l_then}, label %{next_lbl}").unwrap();
                writeln!(ctx.body, "{l_then}:").unwrap();
                ctx.terminated = false;
                self.emit_block(ctx, then_body);
                if !ctx.terminated {
                    writeln!(ctx.body, "  br label %{l_end}").unwrap();
                }

                for (ei, (ec, eb)) in elifs.iter().enumerate() {
                    writeln!(ctx.body, "{next_lbl}:").unwrap();
                    ctx.terminated = false;
                    cur_cond = self.emit_i1_cond(ctx, ec);
                    let lt = self.next_lbl("elif_then");
                    let has_more = ei + 1 < elifs.len() || !else_body.is_empty();
                    let ln = if has_more { self.next_lbl("elif_next") } else { l_end.clone() };
                    writeln!(ctx.body, "  br i1 {cur_cond}, label %{lt}, label %{ln}").unwrap();
                    writeln!(ctx.body, "{lt}:").unwrap();
                    ctx.terminated = false;
                    self.emit_block(ctx, eb);
                    if !ctx.terminated {
                        writeln!(ctx.body, "  br label %{l_end}").unwrap();
                    }
                    next_lbl = ln;
                }

                if !else_body.is_empty() {
                    writeln!(ctx.body, "{next_lbl}:").unwrap();
                    ctx.terminated = false;
                    self.emit_block(ctx, else_body);
                    if !ctx.terminated {
                        writeln!(ctx.body, "  br label %{l_end}").unwrap();
                    }
                }
                writeln!(ctx.body, "{l_end}:").unwrap();
                ctx.terminated = false;
            }
            Stmt::While { cond, body, .. } => {
                let l_cond = self.next_lbl("wh_cond");
                let l_body = self.next_lbl("wh_body");
                let l_end = self.next_lbl("wh_end");
                writeln!(ctx.body, "  br label %{l_cond}").unwrap();
                writeln!(ctx.body, "{l_cond}:").unwrap();
                ctx.terminated = false;
                let c = self.emit_i1_cond(ctx, cond);
                writeln!(ctx.body, "  br i1 {c}, label %{l_body}, label %{l_end}").unwrap();
                writeln!(ctx.body, "{l_body}:").unwrap();
                ctx.terminated = false;
                ctx.loop_stack.push((l_cond.clone(), l_end.clone()));
                self.emit_block(ctx, body);
                ctx.loop_stack.pop();
                if !ctx.terminated {
                    writeln!(ctx.body, "  br label %{l_cond}").unwrap();
                }
                writeln!(ctx.body, "{l_end}:").unwrap();
                ctx.terminated = false;
            }
            Stmt::ForRange {
                var,
                start,
                end,
                inclusive,
                step,
                body,
                decorators,
                ..
            } => {
                let par_dec = decorators.iter().find(|d| {
                    d.name == "parallel"
                        || (d.name == "overboost" && d.args.iter().any(|a| a == "parallel"))
                });
                if let Some(pd) = par_dec {
                    let is_dyn = pd.args.iter().any(|a| a == "dynamic");
                    self.emit_parallel_for(ctx, var, start, end, *inclusive, step.as_ref(), body, is_dyn);
                    return;
                }

                let (sv, _) = self.emit_expr(ctx, start);
                let (ev, _) = self.emit_expr(ctx, end);
                let stv = if let Some(se) = step {
                    self.emit_expr(ctx, se).0
                } else {
                    "1".to_string()
                };
                let islot = self.get_or_create_var_ptr(ctx, var, &Type::Int);
                writeln!(ctx.body, "  store i64 {sv}, ptr {islot}").unwrap();

                let start_nonneg = matches!(start.kind, ExprKind::Int(n) if n >= 0)
                    && step.as_ref().map(|st| matches!(st.kind, ExprKind::Int(k) if k > 0)).unwrap_or(true);
                let prev_nn = if start_nonneg { ctx.nonneg_vars.insert(var.clone()) } else { false };

                let l_cond = self.next_lbl("fr_cond");
                let l_body = self.next_lbl("fr_body");
                let l_step = self.next_lbl("fr_step");
                let l_end = self.next_lbl("fr_end");

                let unroll_dec = decorators.iter().find(|d| d.name == "unroll");
                let has_simd = decorators.iter().any(|d| {
                    d.name == "simd" || d.name == "vectorize"
                        || (d.name == "overboost" && d.args.iter().any(|a| a == "simd"))
                });
                let loop_md = if let Some(ud) = unroll_dec {
                    let n = ud.int_arg.unwrap_or(8);
                    Some(self.add_loop_md(&format!("!\"llvm.loop.unroll.count\", i32 {n}")))
                } else if has_simd || ctx.in_overboost {
                    Some(self.add_loop_md("!\"llvm.loop.vectorize.enable\", i1 true"))
                } else {
                    None
                };

                writeln!(ctx.body, "  br label %{l_cond}").unwrap();
                writeln!(ctx.body, "{l_cond}:").unwrap();
                ctx.terminated = false;
                let cur = self.next_tmp();
                writeln!(ctx.body, "  {cur} = load i64, ptr {islot}").unwrap();
                let cmp = if step.is_none() {
                    let op = if *inclusive { "sle" } else { "slt" };
                    let c = self.next_tmp();
                    writeln!(ctx.body, "  {c} = icmp {op} i64 {cur}, {ev}").unwrap();
                    c
                } else {
                    let pos = self.next_tmp();
                    let cp = self.next_tmp();
                    let cn = self.next_tmp();
                    let c = self.next_tmp();
                    let opp = if *inclusive { "sle" } else { "slt" };
                    let opn = if *inclusive { "sge" } else { "sgt" };
                    writeln!(ctx.body, "  {pos} = icmp sgt i64 {stv}, 0").unwrap();
                    writeln!(ctx.body, "  {cp} = icmp {opp} i64 {cur}, {ev}").unwrap();
                    writeln!(ctx.body, "  {cn} = icmp {opn} i64 {cur}, {ev}").unwrap();
                    writeln!(ctx.body, "  {c} = select i1 {pos}, i1 {cp}, i1 {cn}").unwrap();
                    c
                };
                writeln!(ctx.body, "  br i1 {cmp}, label %{l_body}, label %{l_end}").unwrap();
                writeln!(ctx.body, "{l_body}:").unwrap();
                ctx.terminated = false;
                ctx.loop_stack.push((l_step.clone(), l_end.clone()));
                self.emit_block(ctx, body);
                ctx.loop_stack.pop();
                if !ctx.terminated {
                    writeln!(ctx.body, "  br label %{l_step}").unwrap();
                }
                writeln!(ctx.body, "{l_step}:").unwrap();
                ctx.terminated = false;
                let cur2 = self.next_tmp();
                let nxt = self.next_tmp();
                writeln!(ctx.body, "  {cur2} = load i64, ptr {islot}").unwrap();
                writeln!(ctx.body, "  {nxt} = add i64 {cur2}, {stv}").unwrap();
                writeln!(ctx.body, "  store i64 {nxt}, ptr {islot}").unwrap();
                if let Some(md) = loop_md {
                    writeln!(ctx.body, "  br label %{l_cond}{md}").unwrap();
                } else {
                    writeln!(ctx.body, "  br label %{l_cond}").unwrap();
                }
                writeln!(ctx.body, "{l_end}:").unwrap();
                ctx.terminated = false;
                if start_nonneg && !prev_nn {
                    ctx.nonneg_vars.remove(var);
                }
            }
            Stmt::ForIter { var, iter, body, .. } => {
                let (it_v, it_ty) = self.emit_expr(ctx, iter);
                let (list_v, elem_ty) = match it_ty {
                    Type::List(el) => (it_v, (*el).clone()),
                    Type::Set(el) => {
                        let out_lp = self.alloca_slot(ctx, &Type::List(el.clone()), "setl");
                        writeln!(ctx.body, "  call void @muss_rt_set_to_list(ptr {it_v}, ptr {out_lp})").unwrap();
                        let lv = self.next_tmp();
                        writeln!(ctx.body, "  {lv} = load %MussList, ptr {out_lp}").unwrap();
                        (lv, (*el).clone())
                    }
                    Type::Str => {
                        let n = self.next_tmp();
                        let data = self.next_tmp();
                        writeln!(ctx.body, "  {data} = extractvalue %MussStr {it_v}, 0").unwrap();
                        writeln!(ctx.body, "  {n} = extractvalue %MussStr {it_v}, 1").unwrap();
                        let idx_slot = self.alloca_slot(ctx, &Type::Int, "sfi");
                        writeln!(ctx.body, "  store i64 0, ptr {idx_slot}").unwrap();
                        let vslot = self.get_or_create_var_ptr(ctx, var, &Type::Str);
                        let sp = self.spill_to_ptr(ctx, &it_v, &Type::Str);
                        let _ = data;
                        let lc = self.next_lbl("sfi_c");
                        let lb = self.next_lbl("sfi_b");
                        let ls = self.next_lbl("sfi_s");
                        let le = self.next_lbl("sfi_e");
                        writeln!(ctx.body, "  br label %{lc}").unwrap();
                        writeln!(ctx.body, "{lc}:").unwrap();
                        let ci = self.next_tmp();
                        let cmp = self.next_tmp();
                        writeln!(ctx.body, "  {ci} = load i64, ptr {idx_slot}").unwrap();
                        writeln!(ctx.body, "  {cmp} = icmp slt i64 {ci}, {n}").unwrap();
                        writeln!(ctx.body, "  br i1 {cmp}, label %{lb}, label %{le}").unwrap();
                        writeln!(ctx.body, "{lb}:").unwrap();
                        ctx.terminated = false;
                        writeln!(ctx.body, "  call void @muss_rt_str_char_at(ptr {sp}, i64 {ci}, ptr {vslot})").unwrap();
                        ctx.loop_stack.push((ls.clone(), le.clone()));
                        self.emit_block(ctx, body);
                        ctx.loop_stack.pop();
                        if !ctx.terminated {
                            writeln!(ctx.body, "  br label %{ls}").unwrap();
                        }
                        writeln!(ctx.body, "{ls}:").unwrap();
                        let ni = self.next_tmp();
                        writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                        writeln!(ctx.body, "  store i64 {ni}, ptr {idx_slot}").unwrap();
                        writeln!(ctx.body, "  br label %{lc}").unwrap();
                        writeln!(ctx.body, "{le}:").unwrap();
                        ctx.terminated = false;
                        return;
                    }
                    _ => return,
                };
                let data = self.next_tmp();
                let len = self.next_tmp();
                writeln!(ctx.body, "  {data} = extractvalue %MussList {list_v}, 0").unwrap();
                writeln!(ctx.body, "  {len} = extractvalue %MussList {list_v}, 1").unwrap();
                let idx_slot = self.alloca_slot(ctx, &Type::Int, "lfi");
                writeln!(ctx.body, "  store i64 0, ptr {idx_slot}").unwrap();
                let vslot = self.get_or_create_var_ptr(ctx, var, &elem_ty);
                let elt = llvm_ty(&elem_ty);
                let lc = self.next_lbl("lfi_c");
                let lb = self.next_lbl("lfi_b");
                let ls = self.next_lbl("lfi_s");
                let le = self.next_lbl("lfi_e");
                writeln!(ctx.body, "  br label %{lc}").unwrap();
                writeln!(ctx.body, "{lc}:").unwrap();
                let ci = self.next_tmp();
                let cmp = self.next_tmp();
                writeln!(ctx.body, "  {ci} = load i64, ptr {idx_slot}").unwrap();
                writeln!(ctx.body, "  {cmp} = icmp slt i64 {ci}, {len}").unwrap();
                writeln!(ctx.body, "  br i1 {cmp}, label %{lb}, label %{le}").unwrap();
                writeln!(ctx.body, "{lb}:").unwrap();
                ctx.terminated = false;
                let ep = self.next_tmp();
                let ev = self.next_tmp();
                writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {data}, i64 {ci}").unwrap();
                writeln!(ctx.body, "  {ev} = load {elt}, ptr {ep}").unwrap();
                writeln!(ctx.body, "  store {elt} {ev}, ptr {vslot}").unwrap();
                ctx.loop_stack.push((ls.clone(), le.clone()));
                self.emit_block(ctx, body);
                ctx.loop_stack.pop();
                if !ctx.terminated {
                    writeln!(ctx.body, "  br label %{ls}").unwrap();
                }
                writeln!(ctx.body, "{ls}:").unwrap();
                let ni = self.next_tmp();
                writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                writeln!(ctx.body, "  store i64 {ni}, ptr {idx_slot}").unwrap();
                writeln!(ctx.body, "  br label %{lc}").unwrap();
                writeln!(ctx.body, "{le}:").unwrap();
                ctx.terminated = false;
            }
            Stmt::ForPair { var1, var2, iter, is_enumerate, body, .. } => {
                let (it_v, it_ty) = self.emit_expr(ctx, iter);
                if *is_enumerate {
                    if let Type::List(el) = it_ty {
                        let data = self.next_tmp();
                        let len = self.next_tmp();
                        writeln!(ctx.body, "  {data} = extractvalue %MussList {it_v}, 0").unwrap();
                        writeln!(ctx.body, "  {len} = extractvalue %MussList {it_v}, 1").unwrap();
                        let islot = self.get_or_create_var_ptr(ctx, var1, &Type::Int);
                        let vslot = self.get_or_create_var_ptr(ctx, var2, &el);
                        writeln!(ctx.body, "  store i64 0, ptr {islot}").unwrap();
                        let elt = llvm_ty(&el);
                        let lc = self.next_lbl("en_c");
                        let lb = self.next_lbl("en_b");
                        let ls = self.next_lbl("en_s");
                        let le = self.next_lbl("en_e");
                        writeln!(ctx.body, "  br label %{lc}").unwrap();
                        writeln!(ctx.body, "{lc}:").unwrap();
                        let ci = self.next_tmp();
                        let cmp = self.next_tmp();
                        writeln!(ctx.body, "  {ci} = load i64, ptr {islot}").unwrap();
                        writeln!(ctx.body, "  {cmp} = icmp slt i64 {ci}, {len}").unwrap();
                        writeln!(ctx.body, "  br i1 {cmp}, label %{lb}, label %{le}").unwrap();
                        writeln!(ctx.body, "{lb}:").unwrap();
                        ctx.terminated = false;
                        let ep = self.next_tmp();
                        let ev = self.next_tmp();
                        writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {data}, i64 {ci}").unwrap();
                        writeln!(ctx.body, "  {ev} = load {elt}, ptr {ep}").unwrap();
                        writeln!(ctx.body, "  store {elt} {ev}, ptr {vslot}").unwrap();
                        ctx.loop_stack.push((ls.clone(), le.clone()));
                        self.emit_block(ctx, body);
                        ctx.loop_stack.pop();
                        if !ctx.terminated {
                            writeln!(ctx.body, "  br label %{ls}").unwrap();
                        }
                        writeln!(ctx.body, "{ls}:").unwrap();
                        let ni = self.next_tmp();
                        writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                        writeln!(ctx.body, "  store i64 {ni}, ptr {islot}").unwrap();
                        writeln!(ctx.body, "  br label %{lc}").unwrap();
                        writeln!(ctx.body, "{le}:").unwrap();
                        ctx.terminated = false;
                    }
                } else if let Type::Map(kt, vt) = it_ty {
                    let cap = self.next_tmp();
                    writeln!(ctx.body, "  {cap} = call i64 @muss_rt_map_cap(ptr {it_v})").unwrap();
                    let islot = self.alloca_slot(ctx, &Type::Int, "mpi");
                    writeln!(ctx.body, "  store i64 0, ptr {islot}").unwrap();
                    let kslot = self.get_or_create_var_ptr(ctx, var1, &kt);
                    let vslot = self.get_or_create_var_ptr(ctx, var2, &vt);
                    let klt = llvm_ty(&kt);
                    let vlt = llvm_ty(&vt);
                    let lc = self.next_lbl("mp_c");
                    let lu = self.next_lbl("mp_u");
                    let lb = self.next_lbl("mp_b");
                    let ls = self.next_lbl("mp_s");
                    let le = self.next_lbl("mp_e");
                    writeln!(ctx.body, "  br label %{lc}").unwrap();
                    writeln!(ctx.body, "{lc}:").unwrap();
                    let ci = self.next_tmp();
                    let cmp = self.next_tmp();
                    writeln!(ctx.body, "  {ci} = load i64, ptr {islot}").unwrap();
                    writeln!(ctx.body, "  {cmp} = icmp slt i64 {ci}, {cap}").unwrap();
                    writeln!(ctx.body, "  br i1 {cmp}, label %{lu}, label %{le}").unwrap();
                    writeln!(ctx.body, "{lu}:").unwrap();
                    let used = self.next_tmp();
                    let ub = self.next_tmp();
                    writeln!(ctx.body, "  {used} = call i8 @muss_rt_map_slot_used(ptr {it_v}, i64 {ci})").unwrap();
                    writeln!(ctx.body, "  {ub} = icmp ne i8 {used}, 0").unwrap();
                    writeln!(ctx.body, "  br i1 {ub}, label %{lb}, label %{ls}").unwrap();
                    writeln!(ctx.body, "{lb}:").unwrap();
                    ctx.terminated = false;
                    let kp = self.next_tmp();
                    let vp = self.next_tmp();
                    let kv = self.next_tmp();
                    let vv = self.next_tmp();
                    writeln!(ctx.body, "  {kp} = call ptr @muss_rt_map_slot_key(ptr {it_v}, i64 {ci})").unwrap();
                    writeln!(ctx.body, "  {vp} = call ptr @muss_rt_map_slot_val(ptr {it_v}, i64 {ci})").unwrap();
                    writeln!(ctx.body, "  {kv} = load {klt}, ptr {kp}").unwrap();
                    writeln!(ctx.body, "  {vv} = load {vlt}, ptr {vp}").unwrap();
                    writeln!(ctx.body, "  store {klt} {kv}, ptr {kslot}").unwrap();
                    writeln!(ctx.body, "  store {vlt} {vv}, ptr {vslot}").unwrap();
                    ctx.loop_stack.push((ls.clone(), le.clone()));
                    self.emit_block(ctx, body);
                    ctx.loop_stack.pop();
                    if !ctx.terminated {
                        writeln!(ctx.body, "  br label %{ls}").unwrap();
                    }
                    writeln!(ctx.body, "{ls}:").unwrap();
                    let ni = self.next_tmp();
                    writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                    writeln!(ctx.body, "  store i64 {ni}, ptr {islot}").unwrap();
                    writeln!(ctx.body, "  br label %{lc}").unwrap();
                    writeln!(ctx.body, "{le}:").unwrap();
                    ctx.terminated = false;
                }
            }
            Stmt::Match { expr, arms, .. } => {
                let (tv, tt) = self.emit_expr(ctx, expr);
                let l_end = self.next_lbl("mt_end");
                let mut next_lbl = self.next_lbl("mt_chk");
                writeln!(ctx.body, "  br label %{next_lbl}").unwrap();
                for arm in arms {
                    writeln!(ctx.body, "{next_lbl}:").unwrap();
                    ctx.terminated = false;
                    if arm.is_wildcard {
                        self.emit_block(ctx, &arm.body);
                        if !ctx.terminated {
                            writeln!(ctx.body, "  br label %{l_end}").unwrap();
                        }
                        writeln!(ctx.body, "{l_end}:").unwrap();
                        ctx.terminated = false;
                        return;
                    }
                    let (pv, pt) = self.emit_expr(ctx, &arm.pattern);
                    let eq_i8 = self.emit_eq(ctx, &tv, &tt, &pv, &pt);
                    let eq_b = self.next_tmp();
                    let l_arm = self.next_lbl("mt_arm");
                    let l_nxt = self.next_lbl("mt_chk");
                    writeln!(ctx.body, "  {eq_b} = icmp ne i8 {eq_i8}, 0").unwrap();
                    writeln!(ctx.body, "  br i1 {eq_b}, label %{l_arm}, label %{l_nxt}").unwrap();
                    writeln!(ctx.body, "{l_arm}:").unwrap();
                    ctx.terminated = false;
                    self.emit_block(ctx, &arm.body);
                    if !ctx.terminated {
                        writeln!(ctx.body, "  br label %{l_end}").unwrap();
                    }
                    next_lbl = l_nxt;
                }
                writeln!(ctx.body, "{next_lbl}:").unwrap();
                writeln!(ctx.body, "  br label %{l_end}").unwrap();
                writeln!(ctx.body, "{l_end}:").unwrap();
                ctx.terminated = false;
            }
            Stmt::Try { try_body, err_var, except_body, finally_body, .. } => {
                self.emit_try_stmt(ctx, try_body, err_var.as_deref(), except_body, finally_body);
            }
        }
    }

    fn emit_try_stmt(
        &mut self,
        ctx: &mut FnCtx,
        try_body: &[Stmt],
        err_var: Option<&str>,
        except_body: &[Stmt],
        finally_body: &[Stmt],
    ) {
        // Capture all visible locals (as ptrs) + return flag + return value slot
        let mut caps: Vec<(String, String, Type)> = Vec::new();
        for name in &ctx.local_order {
            if let Some((slot, ty)) = self.lookup_var_ptr(ctx, name) {
                caps.push((name.clone(), slot, ty));
            }
        }
        let flag_p = self.alloca_slot(ctx, &Type::Bool, "try_retf");
        writeln!(ctx.body, "  store i8 0, ptr {flag_p}").unwrap();
        let ret_ty = if let Some((_, _, ref trt)) = ctx.try_ret_override {
            trt.clone()
        } else {
            ctx.ret_ty.clone()
        };
        let has_ret_val = ret_ty != Type::Void && ret_ty != Type::NoneType;
        let ret_val_p = if has_ret_val {
            let p = self.alloca_slot(ctx, &ret_ty, "try_retv");
            p
        } else {
            flag_p.clone()
        };

        let ctx_n = caps.len() + 2;
        let ctx_arr = self.next_tmp();
        writeln!(ctx.entry_allocas, "  {ctx_arr} = alloca [{ctx_n} x ptr]").unwrap();
        let fp_slot = self.next_tmp();
        let vp_slot = self.next_tmp();
        writeln!(ctx.body, "  {fp_slot} = getelementptr inbounds [{ctx_n} x ptr], ptr {ctx_arr}, i32 0, i32 0").unwrap();
        writeln!(ctx.body, "  store ptr {flag_p}, ptr {fp_slot}").unwrap();
        writeln!(ctx.body, "  {vp_slot} = getelementptr inbounds [{ctx_n} x ptr], ptr {ctx_arr}, i32 0, i32 1").unwrap();
        writeln!(ctx.body, "  store ptr {ret_val_p}, ptr {vp_slot}").unwrap();
        for (i, (_, slot, _)) in caps.iter().enumerate() {
            let idx = i + 2;
            let ep = self.next_tmp();
            writeln!(ctx.body, "  {ep} = getelementptr inbounds [{ctx_n} x ptr], ptr {ctx_arr}, i32 0, i32 {idx}").unwrap();
            writeln!(ctx.body, "  store ptr {slot}, ptr {ep}").unwrap();
        }

        // Outline try_body into @mtry_<id>(ptr %ctx)
        let try_id = self.tmp_counter;
        self.tmp_counter += 1;
        let try_sym = format!("@mtry_{}", try_id);
        let mut tctx = FnCtx::new(Type::Void, try_sym.clone(), ctx.fn_key.clone(), ctx.in_overboost);
        tctx.is_outlined_void = true;
        let tfp_p = self.next_tmp();
        let tfp = self.next_tmp();
        let tvp_p = self.next_tmp();
        let tvp = self.next_tmp();
        writeln!(tctx.body, "  {tfp_p} = getelementptr inbounds [{ctx_n} x ptr], ptr %ctx, i32 0, i32 0").unwrap();
        writeln!(tctx.body, "  {tfp} = load ptr, ptr {tfp_p}").unwrap();
        writeln!(tctx.body, "  {tvp_p} = getelementptr inbounds [{ctx_n} x ptr], ptr %ctx, i32 0, i32 1").unwrap();
        writeln!(tctx.body, "  {tvp} = load ptr, ptr {tvp_p}").unwrap();
        tctx.try_ret_override = Some((tfp, tvp, ret_ty.clone()));
        for (i, (cname, _, cty)) in caps.iter().enumerate() {
            let idx = i + 2;
            let ep = self.next_tmp();
            let ptr_v = self.next_tmp();
            writeln!(tctx.body, "  {ep} = getelementptr inbounds [{ctx_n} x ptr], ptr %ctx, i32 0, i32 {idx}").unwrap();
            writeln!(tctx.body, "  {ptr_v} = load ptr, ptr {ep}").unwrap();
            tctx.ext_ptr_override.insert(cname.clone(), (ptr_v, cty.clone()));
        }
        self.emit_block(&mut tctx, try_body);
        if !tctx.terminated {
            writeln!(tctx.body, "  ret void").unwrap();
        }
        writeln!(
            self.extra_fns_buf,
            "define internal void {try_sym}(ptr %ctx) {{\nentry:\n{}{} }}\n",
            tctx.entry_allocas, tctx.body
        )
        .unwrap();

        let caught = self.next_tmp();
        let cb = self.next_tmp();
        writeln!(ctx.body, "  {caught} = call i64 @muss_rt_try_call(ptr {try_sym}, ptr {ctx_arr})").unwrap();
        writeln!(ctx.body, "  {cb} = icmp ne i64 {caught}, 0").unwrap();
        let l_exc = self.next_lbl("try_exc");
        let l_fin = self.next_lbl("try_fin");
        writeln!(ctx.body, "  br i1 {cb}, label %{l_exc}, label %{l_fin}").unwrap();
        writeln!(ctx.body, "{l_exc}:").unwrap();
        ctx.terminated = false;
        if let Some(ev) = err_var {
            let eslot = self.get_or_create_var_ptr(ctx, ev, &Type::Str);
            writeln!(ctx.body, "  call void @muss_rt_last_err(ptr {eslot})").unwrap();
        }
        self.emit_block(ctx, except_body);
        if !ctx.terminated {
            writeln!(ctx.body, "  br label %{l_fin}").unwrap();
        }
        writeln!(ctx.body, "{l_fin}:").unwrap();
        ctx.terminated = false;
        if !finally_body.is_empty() {
            self.emit_block(ctx, finally_body);
        }
        if !ctx.terminated {
            // Propagate early return from try block after finally finishes!
            let rf = self.next_tmp();
            let rfb = self.next_tmp();
            let l_ret = self.next_lbl("try_doret");
            let l_cont = self.next_lbl("try_cont");
            writeln!(ctx.body, "  {rf} = load i8, ptr {flag_p}").unwrap();
            writeln!(ctx.body, "  {rfb} = icmp ne i8 {rf}, 0").unwrap();
            writeln!(ctx.body, "  br i1 {rfb}, label %{l_ret}, label %{l_cont}").unwrap();
            writeln!(ctx.body, "{l_ret}:").unwrap();
            if let Some((outer_f, outer_v, _)) = ctx.try_ret_override.clone() {
                if has_ret_val {
                    let rlt = llvm_ty(&ret_ty);
                    let rv = self.next_tmp();
                    writeln!(ctx.body, "  {rv} = load {rlt}, ptr {ret_val_p}").unwrap();
                    writeln!(ctx.body, "  store {rlt} {rv}, ptr {outer_v}").unwrap();
                }
                writeln!(ctx.body, "  store i8 1, ptr {outer_f}").unwrap();
                writeln!(ctx.body, "  ret void").unwrap();
            } else if ctx.is_main {
                self.emit_defers(ctx);
                writeln!(ctx.body, "  ret i32 0").unwrap();
            } else {
                self.emit_defers(ctx);
                if has_ret_val {
                    let rlt = llvm_ty(&ret_ty);
                    let rv = self.next_tmp();
                    writeln!(ctx.body, "  {rv} = load {rlt}, ptr {ret_val_p}").unwrap();
                    writeln!(ctx.body, "  ret {rlt} {rv}").unwrap();
                } else {
                    writeln!(ctx.body, "  ret void").unwrap();
                }
            }
            writeln!(ctx.body, "{l_cont}:").unwrap();
            ctx.terminated = false;
        }
    }

    fn emit_parallel_for(
        &mut self,
        ctx: &mut FnCtx,
        var: &str,
        start: &Expr,
        end: &Expr,
        inclusive: bool,
        _step: Option<&Expr>,
        body: &[Stmt],
        is_dynamic: bool,
    ) {
        let (sv, _) = self.emit_expr(ctx, start);
        let (ev_raw, _) = self.emit_expr(ctx, end);
        let ev = if inclusive {
            let t = self.next_tmp();
            writeln!(ctx.body, "  {t} = add i64 {ev_raw}, 1").unwrap();
            t
        } else {
            ev_raw
        };

        let reds = find_parallel_reductions(body, var);
        let mut red_arrays: Vec<(String, &'static str, Type, String)> = Vec::new();
        for (op, rname) in &reds {
            let rty = self
                .lookup_var_ptr(ctx, rname)
                .map(|(_, t)| t)
                .unwrap_or(Type::Int);
            let lt = llvm_ty(&rty);
            let arr = self.next_tmp();
            writeln!(ctx.entry_allocas, "  {arr} = alloca [64 x {lt}]").unwrap();
            red_arrays.push((rname.clone(), *op, rty, arr));
        }

        // Capture outer visible locals (excluding loop var & reductions)
        let red_names: HashSet<String> = red_arrays.iter().map(|(n, _, _, _)| n.clone()).collect();
        let mut caps: Vec<(String, String, Type)> = Vec::new();
        for name in &ctx.local_order {
            if name == var || red_names.contains(name) {
                continue;
            }
            if let Some((slot, ty)) = self.lookup_var_ptr(ctx, name) {
                caps.push((name.clone(), slot, ty));
            }
        }

        let ctx_n = red_arrays.len() + caps.len();
        let ctx_arr = if ctx_n > 0 {
            let a = self.next_tmp();
            writeln!(ctx.entry_allocas, "  {a} = alloca [{ctx_n} x ptr]").unwrap();
            for (i, (_, _, _, arr)) in red_arrays.iter().enumerate() {
                let ep = self.next_tmp();
                writeln!(ctx.body, "  {ep} = getelementptr inbounds [{ctx_n} x ptr], ptr {a}, i32 0, i32 {i}").unwrap();
                writeln!(ctx.body, "  store ptr {arr}, ptr {ep}").unwrap();
            }
            for (i, (_, slot, _)) in caps.iter().enumerate() {
                let idx = red_arrays.len() + i;
                let ep = self.next_tmp();
                writeln!(ctx.body, "  {ep} = getelementptr inbounds [{ctx_n} x ptr], ptr {a}, i32 0, i32 {idx}").unwrap();
                writeln!(ctx.body, "  store ptr {slot}, ptr {ep}").unwrap();
            }
            a
        } else {
            "null".to_string()
        };

        // Zero-init reduction arrays before launch
        for (_, op, rty, arr) in &red_arrays {
            let lt = llvm_ty(rty);
            let init_v = match (*op, rty) {
                ("*", Type::Float) => "1.0",
                ("*", _) => "1",
                (_, Type::Float) => "0.0",
                _ => "0",
            };
            let lp = self.next_lbl("rinit");
            let ld = self.next_lbl("rinit_d");
            let idx_p = self.alloca_slot(ctx, &Type::Int, "ri");
            writeln!(ctx.body, "  store i64 0, ptr {idx_p}").unwrap();
            writeln!(ctx.body, "  br label %{lp}").unwrap();
            writeln!(ctx.body, "{lp}:").unwrap();
            let ci = self.next_tmp();
            let ep = self.next_tmp();
            let ni = self.next_tmp();
            let c = self.next_tmp();
            writeln!(ctx.body, "  {ci} = load i64, ptr {idx_p}").unwrap();
            writeln!(ctx.body, "  {ep} = getelementptr inbounds [64 x {lt}], ptr {arr}, i32 0, i64 {ci}").unwrap();
            writeln!(ctx.body, "  store {lt} {init_v}, ptr {ep}").unwrap();
            writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
            writeln!(ctx.body, "  store i64 {ni}, ptr {idx_p}").unwrap();
            writeln!(ctx.body, "  {c} = icmp slt i64 {ni}, 64").unwrap();
            writeln!(ctx.body, "  br i1 {c}, label %{lp}, label %{ld}").unwrap();
            writeln!(ctx.body, "{ld}:").unwrap();
        }

        // Outline @mpar_<id>(i64 %tid, i64 %lo, i64 %hi, ptr %ctx)
        let pid = self.tmp_counter;
        self.tmp_counter += 1;
        let par_sym = format!("@mpar_{}", pid);
        let mut pctx = FnCtx::new(Type::Void, par_sym.clone(), ctx.fn_key.clone(), true);
        pctx.is_outlined_void = true;
        for (i, (rname, op, rty, _)) in red_arrays.iter().enumerate() {
            let lt = llvm_ty(rty);
            let ap = self.next_tmp();
            let arr_p = self.next_tmp();
            let slot_p = self.next_tmp();
            let acc = self.alloca_slot(&mut pctx, rty, &format!("pred_{}", rname));
            let init_v = match (*op, rty) {
                ("*", Type::Float) => "1.0",
                ("*", _) => "1",
                (_, Type::Float) => "0.0",
                _ => "0",
            };
            writeln!(pctx.body, "  {ap} = getelementptr inbounds [{ctx_n} x ptr], ptr %ctx, i32 0, i32 {i}").unwrap();
            writeln!(pctx.body, "  {arr_p} = load ptr, ptr {ap}").unwrap();
            writeln!(pctx.body, "  {slot_p} = getelementptr inbounds [64 x {lt}], ptr {arr_p}, i32 0, i64 %tid").unwrap();
            writeln!(pctx.body, "  store {lt} {init_v}, ptr {acc}").unwrap();
            pctx.par_red_override.insert(rname.clone(), (acc, rty.clone()));
            let _ = slot_p;
        }
        for (i, (cname, _, cty)) in caps.iter().enumerate() {
            let idx = red_arrays.len() + i;
            let ep = self.next_tmp();
            let ptr_v = self.next_tmp();
            writeln!(pctx.body, "  {ep} = getelementptr inbounds [{ctx_n} x ptr], ptr %ctx, i32 0, i32 {idx}").unwrap();
            writeln!(pctx.body, "  {ptr_v} = load ptr, ptr {ep}").unwrap();
            pctx.ext_ptr_override.insert(cname.clone(), (ptr_v, cty.clone()));
        }

        let islot = self.alloca_slot(&mut pctx, &Type::Int, &format!("pv_{}", var));
        pctx.local_slots.insert(var.to_string(), (islot.clone(), Type::Int));
        writeln!(pctx.body, "  store i64 %lo, ptr {islot}").unwrap();
        let lc = self.next_lbl("par_c");
        let lb = self.next_lbl("par_b");
        let ls = self.next_lbl("par_s");
        let le = self.next_lbl("par_e");
        writeln!(pctx.body, "  br label %{lc}").unwrap();
        writeln!(pctx.body, "{lc}:").unwrap();
        let ci = self.next_tmp();
        let cmp = self.next_tmp();
        writeln!(pctx.body, "  {ci} = load i64, ptr {islot}").unwrap();
        writeln!(pctx.body, "  {cmp} = icmp slt i64 {ci}, %hi").unwrap();
        writeln!(pctx.body, "  br i1 {cmp}, label %{lb}, label %{le}").unwrap();
        writeln!(pctx.body, "{lb}:").unwrap();
        pctx.terminated = false;
        self.emit_block(&mut pctx, body);
        if !pctx.terminated {
            writeln!(pctx.body, "  br label %{ls}").unwrap();
        }
        writeln!(pctx.body, "{ls}:").unwrap();
        let ni = self.next_tmp();
        writeln!(pctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
        writeln!(pctx.body, "  store i64 {ni}, ptr {islot}").unwrap();
        writeln!(pctx.body, "  br label %{lc}").unwrap();
        writeln!(pctx.body, "{le}:").unwrap();

        // Store per-thread accumulators into red_arrays[i][tid]
        for (i, (rname, _, rty, _)) in red_arrays.iter().enumerate() {
            let lt = llvm_ty(rty);
            let ap = self.next_tmp();
            let arr_p = self.next_tmp();
            let slot_p = self.next_tmp();
            let acc_p = pctx.par_red_override[rname].0.clone();
            let av = self.next_tmp();
            writeln!(pctx.body, "  {ap} = getelementptr inbounds [{ctx_n} x ptr], ptr %ctx, i32 0, i32 {i}").unwrap();
            writeln!(pctx.body, "  {arr_p} = load ptr, ptr {ap}").unwrap();
            writeln!(pctx.body, "  {slot_p} = getelementptr inbounds [64 x {lt}], ptr {arr_p}, i32 0, i64 %tid").unwrap();
            writeln!(pctx.body, "  {av} = load {lt}, ptr {acc_p}").unwrap();
            writeln!(pctx.body, "  store {lt} {av}, ptr {slot_p}").unwrap();
        }
        writeln!(pctx.body, "  ret void").unwrap();
        writeln!(
            self.extra_fns_buf,
            "define internal void {par_sym}(i64 %tid, i64 %lo, i64 %hi, ptr %ctx) {{\nentry:\n{}{} }}\n",
            pctx.entry_allocas, pctx.body
        )
        .unwrap();

        let dyn_i64 = if is_dynamic { 1 } else { 0 };
        let nt = self.next_tmp();
        writeln!(
            ctx.body,
            "  {nt} = call i64 @muss_rt_parallel_for(i64 {sv}, i64 {ev}, i64 {dyn_i64}, ptr {par_sym}, ptr {ctx_arr})"
        )
        .unwrap();

        // Combine thread-local reductions back into outer variables
        for (rname, op, rty, arr) in &red_arrays {
            let lt = llvm_ty(rty);
            let outer_p = match self.lookup_var_ptr(ctx, rname) {
                Some((p, _)) => p,
                None => continue,
            };
            let lp = self.next_lbl("rcomb");
            let ld = self.next_lbl("rcomb_d");
            let idx_p = self.alloca_slot(ctx, &Type::Int, "rc");
            writeln!(ctx.body, "  store i64 0, ptr {idx_p}").unwrap();
            writeln!(ctx.body, "  br label %{lp}").unwrap();
            writeln!(ctx.body, "{lp}:").unwrap();
            let ci = self.next_tmp();
            let ep = self.next_tmp();
            let tv = self.next_tmp();
            let ov = self.next_tmp();
            let nv = self.next_tmp();
            writeln!(ctx.body, "  {ci} = load i64, ptr {idx_p}").unwrap();
            writeln!(ctx.body, "  {ep} = getelementptr inbounds [64 x {lt}], ptr {arr}, i32 0, i64 {ci}").unwrap();
            writeln!(ctx.body, "  {tv} = load {lt}, ptr {ep}").unwrap();
            writeln!(ctx.body, "  {ov} = load {lt}, ptr {outer_p}").unwrap();
            let inst = match (*op, rty) {
                ("*", Type::Float) => "fmul double",
                ("*", _) => "mul i64",
                (_, Type::Float) => "fadd double",
                _ => "add i64",
            };
            writeln!(ctx.body, "  {nv} = {inst} {ov}, {tv}").unwrap();
            writeln!(ctx.body, "  store {lt} {nv}, ptr {outer_p}").unwrap();
            let ni = self.next_tmp();
            let c = self.next_tmp();
            writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
            writeln!(ctx.body, "  store i64 {ni}, ptr {idx_p}").unwrap();
            writeln!(ctx.body, "  {c} = icmp slt i64 {ni}, 64").unwrap();
            writeln!(ctx.body, "  br i1 {c}, label %{lp}, label %{ld}").unwrap();
            writeln!(ctx.body, "{ld}:").unwrap();
        }
    }

    fn emit_assign_target(
        &mut self,
        ctx: &mut FnCtx,
        target: &AssignTarget,
        op: AssignOp,
        rv: String,
        rt: &Type,
    ) {
        match target {
            AssignTarget::Var(name) => {
                let existing = if ctx.fn_key.is_some() {
                    ctx.par_red_override
                        .get(name)
                        .or_else(|| ctx.ext_ptr_override.get(name))
                        .or_else(|| ctx.local_slots.get(name))
                        .map(|(_, t)| t.clone())
                } else {
                    self.lookup_var_ptr(ctx, name).map(|(_, t)| t)
                };
                let target_ty = existing.unwrap_or_else(|| rt.clone());
                let ptr = self.get_or_create_var_ptr(ctx, name, &target_ty);
                let coerced = self.coerce_val(ctx, rv, rt, &target_ty);
                if op == AssignOp::Set {
                    writeln!(ctx.body, "  store {} {coerced}, ptr {ptr}", llvm_ty(&target_ty)).unwrap();
                } else {
                    let lt = llvm_ty(&target_ty);
                    let cur = self.next_tmp();
                    writeln!(ctx.body, "  {cur} = load {lt}, ptr {ptr}").unwrap();
                    let (nv, _) = self.emit_compound(ctx, op, cur, &target_ty, coerced, rt);
                    writeln!(ctx.body, "  store {lt} {nv}, ptr {ptr}").unwrap();
                }
            }
            AssignTarget::Field { object, field } => {
                if let Some((fp, fty)) = self.emit_field_ptr(ctx, object, field) {
                    let coerced = self.coerce_val(ctx, rv, rt, &fty);
                    let lt = llvm_ty(&fty);
                    if op == AssignOp::Set {
                        writeln!(ctx.body, "  store {lt} {coerced}, ptr {fp}").unwrap();
                    } else {
                        let cur = self.next_tmp();
                        writeln!(ctx.body, "  {cur} = load {lt}, ptr {fp}").unwrap();
                        let (nv, _) = self.emit_compound(ctx, op, cur, &fty, coerced, rt);
                        writeln!(ctx.body, "  store {lt} {nv}, ptr {fp}").unwrap();
                    }
                }
            }
            AssignTarget::Index { object, index } => {
                let ot = self.expr_type(object);
                let (iv, it) = self.emit_expr(ctx, index);
                match ot {
                    Type::List(el) => {
                        let obj_p = self.emit_lvalue_ptr(ctx, object);
                        let list_v = self.next_tmp();
                        let data = self.next_tmp();
                        writeln!(ctx.body, "  {list_v} = load %MussList, ptr {obj_p}").unwrap();
                        writeln!(ctx.body, "  {data} = extractvalue %MussList {list_v}, 0").unwrap();
                        let nidx = if (ctx.in_overboost || self.level.is_overboost()) && self.is_nonneg_idx(ctx, index) {
                            iv
                        } else {
                            let ni = self.next_tmp();
                            writeln!(ctx.body, "  {ni} = call i64 @muss_rt_list_norm_idx(ptr {obj_p}, i64 {iv})").unwrap();
                            ni
                        };
                        let elt = llvm_ty(&el);
                        let ep = self.next_tmp();
                        writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {data}, i64 {nidx}").unwrap();
                        let coerced = self.coerce_val(ctx, rv, rt, &el);
                        if op == AssignOp::Set {
                            writeln!(ctx.body, "  store {elt} {coerced}, ptr {ep}").unwrap();
                        } else {
                            let cur = self.next_tmp();
                            writeln!(ctx.body, "  {cur} = load {elt}, ptr {ep}").unwrap();
                            let (nv, _) = self.emit_compound(ctx, op, cur, &el, coerced, rt);
                            writeln!(ctx.body, "  store {elt} {nv}, ptr {ep}").unwrap();
                        }
                    }
                    Type::Map(kt, vt) => {
                        let (mv, _) = self.emit_expr(ctx, object);
                        let kc = self.coerce_val(ctx, iv, &it, &kt);
                        let kp = self.spill_to_ptr(ctx, &kc, &kt);
                        let vc = self.coerce_val(ctx, rv, rt, &vt);
                        if op == AssignOp::Set {
                            let vp = self.spill_to_ptr(ctx, &vc, &vt);
                            writeln!(ctx.body, "  call void @muss_rt_map_set(ptr {mv}, ptr {kp}, ptr {vp})").unwrap();
                        } else {
                            let cur_slot = self.alloca_slot(ctx, &vt, "mv_old");
                            let vlt = llvm_ty(&vt);
                            writeln!(ctx.body, "  store {vlt} {}, ptr {cur_slot}", self.zero_val(&vt)).unwrap();
                            let _ = self.next_tmp();
                            writeln!(ctx.body, "  call i8 @muss_rt_map_try_get(ptr {mv}, ptr {kp}, ptr {cur_slot})").unwrap();
                            let cur = self.next_tmp();
                            writeln!(ctx.body, "  {cur} = load {vlt}, ptr {cur_slot}").unwrap();
                            let (nv, _) = self.emit_compound(ctx, op, cur, &vt, vc, rt);
                            let vp = self.spill_to_ptr(ctx, &nv, &vt);
                            writeln!(ctx.body, "  call void @muss_rt_map_set(ptr {mv}, ptr {kp}, ptr {vp})").unwrap();
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn emit_compound(
        &mut self,
        ctx: &mut FnCtx,
        op: AssignOp,
        lhs: String,
        lty: &Type,
        rhs: String,
        rty: &Type,
    ) -> (String, Type) {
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
            AssignOp::Set => return (rhs, rty.clone()),
        };
        self.emit_binop_vals(ctx, bop, lhs, lty, rhs, rty)
    }

    fn is_nonneg_idx(&self, ctx: &FnCtx, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Int(n) => *n >= 0,
            ExprKind::Ident(s) => ctx.nonneg_vars.contains(s),
            _ => false,
        }
    }

    fn emit_lvalue_ptr(&mut self, ctx: &mut FnCtx, expr: &Expr) -> String {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if name == "self" && ctx.self_mut {
                    if let Some((slot, _)) = self.lookup_var_ptr(ctx, name) {
                        let p = self.next_tmp();
                        writeln!(ctx.body, "  {p} = load ptr, ptr {slot}").unwrap();
                        return p;
                    }
                }
                if let Some((p, _)) = self.lookup_var_ptr(ctx, name) {
                    return p;
                }
                let ty = self.expr_type(expr);
                self.get_or_create_var_ptr(ctx, name, &ty)
            }
            ExprKind::Field { object, field } => {
                if let Some((fp, _)) = self.emit_field_ptr(ctx, object, field) {
                    return fp;
                }
                let (v, ty) = self.emit_expr(ctx, expr);
                self.spill_to_ptr(ctx, &v, &ty)
            }
            ExprKind::Index { object, index } => {
                let ot = self.expr_type(object);
                if let Type::List(el) = ot {
                    let obj_p = self.emit_lvalue_ptr(ctx, object);
                    let (iv, _) = self.emit_expr(ctx, index);
                    let lv = self.next_tmp();
                    let data = self.next_tmp();
                    writeln!(ctx.body, "  {lv} = load %MussList, ptr {obj_p}").unwrap();
                    writeln!(ctx.body, "  {data} = extractvalue %MussList {lv}, 0").unwrap();
                    let nidx = if (ctx.in_overboost || self.level.is_overboost()) && self.is_nonneg_idx(ctx, index) {
                        iv
                    } else {
                        let ni = self.next_tmp();
                        writeln!(ctx.body, "  {ni} = call i64 @muss_rt_list_norm_idx(ptr {obj_p}, i64 {iv})").unwrap();
                        ni
                    };
                    let elt = llvm_ty(&el);
                    let ep = self.next_tmp();
                    writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {data}, i64 {nidx}").unwrap();
                    return ep;
                }
                let (v, ty) = self.emit_expr(ctx, expr);
                self.spill_to_ptr(ctx, &v, &ty)
            }
            _ => {
                let (v, ty) = self.emit_expr(ctx, expr);
                self.spill_to_ptr(ctx, &v, &ty)
            }
        }
    }

    fn emit_field_ptr(&mut self, ctx: &mut FnCtx, object: &Expr, field: &str) -> Option<(String, Type)> {
        let ot = self.expr_type(object);
        let sname = match ot {
            Type::Struct(s) => s,
            _ => return None,
        };
        let sinfo = self.info.structs.get(&sname)?;
        let (idx, (_, fty)) = sinfo.fields.iter().enumerate().find(|(_, (fn_, _))| fn_ == field)?;
        let fty = fty.clone();
        let base_p = self.emit_lvalue_ptr(ctx, object);
        let fp = self.next_tmp();
        writeln!(ctx.body, "  {fp} = getelementptr inbounds %ms_{sname}, ptr {base_p}, i32 0, i32 {idx}").unwrap();
        Some((fp, fty))
    }

    /* ============ Expression Lowering ============ */
    fn emit_expr(&mut self, ctx: &mut FnCtx, expr: &Expr) -> (String, Type) {
        let ety = self.expr_type(expr);
        match &expr.kind {
            ExprKind::Int(n) => (n.to_string(), Type::Int),
            ExprKind::Float(f) => (llvm_float_lit(*f), Type::Float),
            ExprKind::Bool(b) => ((if *b { "1" } else { "0" }).to_string(), Type::Bool),
            ExprKind::NoneLit => ("zeroinitializer".to_string(), ety),
            ExprKind::Str(s) => {
                let (sym, len) = self.intern_str(s);
                (self.make_str_val(ctx, &sym, len), Type::Str)
            }
            ExprKind::FString(parts) => {
                let (esym, elen) = self.intern_str("");
                let mut acc = self.make_str_val(ctx, &esym, elen);
                for part in parts {
                    let pv = match part {
                        FExprPart::Literal(lit) => {
                            let (sym, len) = self.intern_str(lit);
                            self.make_str_val(ctx, &sym, len)
                        }
                        FExprPart::Expr(ex) => {
                            let (v, t) = self.emit_expr(ctx, ex);
                            self.emit_to_str(ctx, &v, &t)
                        }
                    };
                    let ap = self.spill_to_ptr(ctx, &acc, &Type::Str);
                    let bp = self.spill_to_ptr(ctx, &pv, &Type::Str);
                    let outp = self.alloca_slot(ctx, &Type::Str, "fcat");
                    writeln!(ctx.body, "  call void @muss_rt_str_concat(ptr {ap}, ptr {bp}, ptr {outp})").unwrap();
                    let nv = self.next_tmp();
                    writeln!(ctx.body, "  {nv} = load %MussStr, ptr {outp}").unwrap();
                    acc = nv;
                }
                (acc, Type::Str)
            }
            ExprKind::Ident(name) => {
                if name == "self" && ctx.self_mut {
                    if let Some((slot, ty)) = self.lookup_var_ptr(ctx, name) {
                        let ptr = self.next_tmp();
                        let lt = llvm_ty(&ty);
                        let v = self.next_tmp();
                        writeln!(ctx.body, "  {ptr} = load ptr, ptr {slot}").unwrap();
                        writeln!(ctx.body, "  {v} = load {lt}, ptr {ptr}").unwrap();
                        return (v, ty);
                    }
                }
                if let Some((slot, ty)) = self.lookup_var_ptr(ctx, name) {
                    let lt = llvm_ty(&ty);
                    let v = self.next_tmp();
                    writeln!(ctx.body, "  {v} = load {lt}, ptr {slot}").unwrap();
                    return (v, ty);
                }
                if self.info.fns.contains_key(name) {
                    return (format!("@mf_{}", name), ety);
                }
                ("0".to_string(), Type::Int)
            }
            ExprKind::Lambda { .. } => {
                let sym = self
                    .lambda_map
                    .get(&expr.id)
                    .cloned()
                    .unwrap_or_else(|| format!("@mlambda_{}", expr.id));
                (sym, ety)
            }
            ExprKind::List(elems) => {
                let elem_ty = match &ety {
                    Type::List(t) => (**t).clone(),
                    _ => elems.first().map(|e| self.expr_type(e)).unwrap_or(Type::Int),
                };
                let lt = Type::List(Box::new(elem_ty.clone()));
                let lp = self.alloca_slot(ctx, &lt, "list");
                let esz = self.emit_sizeof_val(ctx, &elem_ty);
                let cap = (elems.len().max(4)) as i64;
                writeln!(ctx.body, "  call void @muss_rt_list_new(ptr {lp}, i64 {esz}, i64 {cap})").unwrap();
                for el in elems {
                    let (ev, et) = self.emit_expr(ctx, el);
                    let ec = self.coerce_val(ctx, ev, &et, &elem_ty);
                    let ep = self.spill_to_ptr(ctx, &ec, &elem_ty);
                    writeln!(ctx.body, "  call void @muss_rt_list_push_bytes(ptr {lp}, i64 {esz}, ptr {ep})").unwrap();
                }
                let lv = self.next_tmp();
                writeln!(ctx.body, "  {lv} = load %MussList, ptr {lp}").unwrap();
                (lv, lt)
            }
            ExprKind::Map(pairs) => {
                let (kt, vt) = match &ety {
                    Type::Map(k, v) => ((**k).clone(), (**v).clone()),
                    _ => (Type::Str, Type::Int),
                };
                let kc = key_kind_code(&kt);
                let ksz = self.emit_sizeof_val(ctx, &kt);
                let vsz = self.emit_sizeof_val(ctx, &vt);
                let cap = (pairs.len().max(8)) as i64;
                let mp = self.next_tmp();
                writeln!(ctx.body, "  {mp} = call ptr @muss_rt_map_new(i32 {kc}, i64 {ksz}, i64 {vsz}, i64 {cap})").unwrap();
                for (ke, ve) in pairs {
                    let (kv, kvt) = self.emit_expr(ctx, ke);
                    let (vv, vvt) = self.emit_expr(ctx, ve);
                    let kv2 = self.coerce_val(ctx, kv, &kvt, &kt);
                    let vv2 = self.coerce_val(ctx, vv, &vvt, &vt);
                    let kp = self.spill_to_ptr(ctx, &kv2, &kt);
                    let vp = self.spill_to_ptr(ctx, &vv2, &vt);
                    writeln!(ctx.body, "  call void @muss_rt_map_set(ptr {mp}, ptr {kp}, ptr {vp})").unwrap();
                }
                (mp, Type::Map(Box::new(kt), Box::new(vt)))
            }
            ExprKind::Set(elems) => {
                let el_ty = match &ety {
                    Type::Set(t) => (**t).clone(),
                    _ => elems.first().map(|e| self.expr_type(e)).unwrap_or(Type::Int),
                };
                let kc = key_kind_code(&el_ty);
                let esz = self.emit_sizeof_val(ctx, &el_ty);
                let cap = (elems.len().max(8)) as i64;
                let sp = self.next_tmp();
                writeln!(ctx.body, "  {sp} = call ptr @muss_rt_set_new(i32 {kc}, i64 {esz}, i64 {cap})").unwrap();
                for el in elems {
                    let (ev, evt) = self.emit_expr(ctx, el);
                    let ec = self.coerce_val(ctx, ev, &evt, &el_ty);
                    let ep = self.spill_to_ptr(ctx, &ec, &el_ty);
                    writeln!(ctx.body, "  call void @muss_rt_set_add(ptr {sp}, ptr {ep})").unwrap();
                }
                (sp, Type::Set(Box::new(el_ty)))
            }
            ExprKind::Tuple(elems) => {
                let ts: Vec<Type> = elems.iter().map(|e| self.expr_type(e)).collect();
                let tlt = llvm_ty(&Type::Tuple(ts.clone()));
                let mut acc = "undef".to_string();
                for (i, (e, t)) in elems.iter().zip(ts.iter()).enumerate() {
                    let (v, vt) = self.emit_expr(ctx, e);
                    let vc = self.coerce_val(ctx, v, &vt, t);
                    let nxt = self.next_tmp();
                    writeln!(ctx.body, "  {nxt} = insertvalue {tlt} {acc}, {} {vc}, {i}", llvm_ty(t)).unwrap();
                    acc = nxt;
                }
                (acc, Type::Tuple(ts))
            }
            ExprKind::TupleIndex { object, index } => {
                let (ov, ot) = self.emit_expr(ctx, object);
                let lt = llvm_ty(&ot);
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = extractvalue {lt} {ov}, {index}").unwrap();
                (r, ety)
            }
            ExprKind::ListComp { expr: body_e, var, start, end, inclusive, iter, cond } => {
                let elem_ty = match &ety {
                    Type::List(t) => (**t).clone(),
                    _ => self.expr_type(body_e),
                };
                let lt = Type::List(Box::new(elem_ty.clone()));
                let out_lp = self.alloca_slot(ctx, &lt, "lcomp");
                let esz = self.emit_sizeof_val(ctx, &elem_ty);
                writeln!(ctx.body, "  call void @muss_rt_list_new(ptr {out_lp}, i64 {esz}, i64 8)").unwrap();

                let prev_slot = ctx.local_slots.get(var).cloned();
                let vslot = self.alloca_slot(ctx, &Type::Int, &format!("lc_{}", var));
                let lc = self.next_lbl("lc_c");
                let lb = self.next_lbl("lc_b");
                let ls = self.next_lbl("lc_s");
                let le = self.next_lbl("lc_e");

                if let (Some(se), Some(ee)) = (start, end) {
                    let (sv, _) = self.emit_expr(ctx, se);
                    let (ev, _) = self.emit_expr(ctx, ee);
                    writeln!(ctx.body, "  store i64 {sv}, ptr {vslot}").unwrap();
                    ctx.local_slots.insert(var.clone(), (vslot.clone(), Type::Int));
                    writeln!(ctx.body, "  br label %{lc}").unwrap();
                    writeln!(ctx.body, "{lc}:").unwrap();
                    let ci = self.next_tmp();
                    let cmp = self.next_tmp();
                    let op = if *inclusive { "sle" } else { "slt" };
                    writeln!(ctx.body, "  {ci} = load i64, ptr {vslot}").unwrap();
                    writeln!(ctx.body, "  {cmp} = icmp {op} i64 {ci}, {ev}").unwrap();
                    writeln!(ctx.body, "  br i1 {cmp}, label %{lb}, label %{le}").unwrap();
                    writeln!(ctx.body, "{lb}:").unwrap();
                    if let Some(ce) = cond {
                        let c1 = self.emit_i1_cond(ctx, ce);
                        let lp = self.next_lbl("lc_push");
                        writeln!(ctx.body, "  br i1 {c1}, label %{lp}, label %{ls}").unwrap();
                        writeln!(ctx.body, "{lp}:").unwrap();
                    }
                    let (bv, bt) = self.emit_expr(ctx, body_e);
                    let bc = self.coerce_val(ctx, bv, &bt, &elem_ty);
                    let bp = self.spill_to_ptr(ctx, &bc, &elem_ty);
                    writeln!(ctx.body, "  call void @muss_rt_list_push_bytes(ptr {out_lp}, i64 {esz}, ptr {bp})").unwrap();
                    writeln!(ctx.body, "  br label %{ls}").unwrap();
                    writeln!(ctx.body, "{ls}:").unwrap();
                    let ni = self.next_tmp();
                    writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                    writeln!(ctx.body, "  store i64 {ni}, ptr {vslot}").unwrap();
                    writeln!(ctx.body, "  br label %{lc}").unwrap();
                    writeln!(ctx.body, "{le}:").unwrap();
                } else if let Some(it_e) = iter {
                    let (iv, ity) = self.emit_expr(ctx, it_e);
                    if let Type::List(iel) = ity {
                        let data = self.next_tmp();
                        let len = self.next_tmp();
                        writeln!(ctx.body, "  {data} = extractvalue %MussList {iv}, 0").unwrap();
                        writeln!(ctx.body, "  {len} = extractvalue %MussList {iv}, 1").unwrap();
                        let idx_p = self.alloca_slot(ctx, &Type::Int, "lci");
                        writeln!(ctx.body, "  store i64 0, ptr {idx_p}").unwrap();
                        let ev_slot = self.alloca_slot(ctx, &iel, &format!("lc_{}", var));
                        let ielt = llvm_ty(&iel);
                        ctx.local_slots.insert(var.clone(), (ev_slot.clone(), (*iel).clone()));
                        writeln!(ctx.body, "  br label %{lc}").unwrap();
                        writeln!(ctx.body, "{lc}:").unwrap();
                        let ci = self.next_tmp();
                        let cmp = self.next_tmp();
                        writeln!(ctx.body, "  {ci} = load i64, ptr {idx_p}").unwrap();
                        writeln!(ctx.body, "  {cmp} = icmp slt i64 {ci}, {len}").unwrap();
                        writeln!(ctx.body, "  br i1 {cmp}, label %{lb}, label %{le}").unwrap();
                        writeln!(ctx.body, "{lb}:").unwrap();
                        let ep = self.next_tmp();
                        let ev = self.next_tmp();
                        writeln!(ctx.body, "  {ep} = getelementptr inbounds {ielt}, ptr {data}, i64 {ci}").unwrap();
                        writeln!(ctx.body, "  {ev} = load {ielt}, ptr {ep}").unwrap();
                        writeln!(ctx.body, "  store {ielt} {ev}, ptr {ev_slot}").unwrap();
                        if let Some(ce) = cond {
                            let c1 = self.emit_i1_cond(ctx, ce);
                            let lp = self.next_lbl("lc_push");
                            writeln!(ctx.body, "  br i1 {c1}, label %{lp}, label %{ls}").unwrap();
                            writeln!(ctx.body, "{lp}:").unwrap();
                        }
                        let (bv, bt) = self.emit_expr(ctx, body_e);
                        let bc = self.coerce_val(ctx, bv, &bt, &elem_ty);
                        let bp = self.spill_to_ptr(ctx, &bc, &elem_ty);
                        writeln!(ctx.body, "  call void @muss_rt_list_push_bytes(ptr {out_lp}, i64 {esz}, ptr {bp})").unwrap();
                        writeln!(ctx.body, "  br label %{ls}").unwrap();
                        writeln!(ctx.body, "{ls}:").unwrap();
                        let ni = self.next_tmp();
                        writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                        writeln!(ctx.body, "  store i64 {ni}, ptr {idx_p}").unwrap();
                        writeln!(ctx.body, "  br label %{lc}").unwrap();
                        writeln!(ctx.body, "{le}:").unwrap();
                    }
                }
                if let Some(ps) = prev_slot {
                    ctx.local_slots.insert(var.clone(), ps);
                } else {
                    ctx.local_slots.remove(var);
                }
                let lv = self.next_tmp();
                writeln!(ctx.body, "  {lv} = load %MussList, ptr {out_lp}").unwrap();
                (lv, lt)
            }
            ExprKind::Unary { op, expr: inner } => {
                let (v, t) = self.emit_expr(ctx, inner);
                match op {
                    UnaryOp::Neg => {
                        let r = self.next_tmp();
                        if t == Type::Float {
                            writeln!(ctx.body, "  {r} = fneg double {v}").unwrap();
                            (r, Type::Float)
                        } else {
                            writeln!(ctx.body, "  {r} = sub i64 0, {v}").unwrap();
                            (r, Type::Int)
                        }
                    }
                    UnaryOp::Not => {
                        let c = self.next_tmp();
                        let z = self.next_tmp();
                        let cmp_v = match t {
                            Type::Bool => format!("icmp eq i8 {v}, 0"),
                            Type::Int => format!("icmp eq i64 {v}, 0"),
                            Type::Float => format!("fcmp oeq double {v}, 0.0"),
                            _ => "icmp eq i8 1, 0".to_string(),
                        };
                        writeln!(ctx.body, "  {c} = {cmp_v}").unwrap();
                        writeln!(ctx.body, "  {z} = zext i1 {c} to i8").unwrap();
                        (z, Type::Bool)
                    }
                    UnaryOp::BitNot => {
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {r} = xor i64 {v}, -1").unwrap();
                        (r, Type::Int)
                    }
                }
            }
            ExprKind::Binary { op, left, right } => self.emit_binary(ctx, *op, left, right, &ety),
            ExprKind::Ternary { cond, then_expr, else_expr } => {
                let c = self.emit_i1_cond(ctx, cond);
                let l_t = self.next_lbl("tern_t");
                let l_e = self.next_lbl("tern_e");
                let l_j = self.next_lbl("tern_j");
                let slot = self.alloca_slot(ctx, &ety, "tern");
                writeln!(ctx.body, "  br i1 {c}, label %{l_t}, label %{l_e}").unwrap();
                writeln!(ctx.body, "{l_t}:").unwrap();
                let (tv, tt) = self.emit_expr(ctx, then_expr);
                let tc = self.coerce_val(ctx, tv, &tt, &ety);
                writeln!(ctx.body, "  store {} {tc}, ptr {slot}", llvm_ty(&ety)).unwrap();
                writeln!(ctx.body, "  br label %{l_j}").unwrap();
                writeln!(ctx.body, "{l_e}:").unwrap();
                let (ev, et) = self.emit_expr(ctx, else_expr);
                let ec = self.coerce_val(ctx, ev, &et, &ety);
                writeln!(ctx.body, "  store {} {ec}, ptr {slot}", llvm_ty(&ety)).unwrap();
                writeln!(ctx.body, "  br label %{l_j}").unwrap();
                writeln!(ctx.body, "{l_j}:").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load {}, ptr {slot}", llvm_ty(&ety)).unwrap();
                (r, ety)
            }
            ExprKind::Field { object, field } => {
                let ot = self.expr_type(object);
                if let Type::Module(mname) = ot {
                    if let Some(cval) = stdlib::module_const_c(&mname, field) {
                        let fv: f64 = match cval {
                            "INFINITY" => f64::INFINITY,
                            "NAN" => f64::NAN,
                            other => other.parse().unwrap_or(0.0),
                        };
                        return (llvm_float_lit(fv), Type::Float);
                    }
                }
                if let ExprKind::Ident(ename) = &object.kind {
                    if let Some(variants) = self.info.enums.get(ename) {
                        if let Some(idx) = variants.iter().position(|v| v == field) {
                            return (idx.to_string(), Type::Enum(ename.clone()));
                        }
                    }
                }
                if let Some((fp, fty)) = self.emit_field_ptr(ctx, object, field) {
                    let v = self.next_tmp();
                    writeln!(ctx.body, "  {v} = load {}, ptr {fp}", llvm_ty(&fty)).unwrap();
                    return (v, fty);
                }
                ("0".to_string(), ety)
            }
            ExprKind::Index { object, index } => {
                let (ov, ot) = self.emit_expr(ctx, object);
                let (iv, it) = self.emit_expr(ctx, index);
                match ot {
                    Type::Str => {
                        let sp = self.spill_to_ptr(ctx, &ov, &Type::Str);
                        let outp = self.alloca_slot(ctx, &Type::Str, "ch");
                        writeln!(ctx.body, "  call void @muss_rt_str_char_at(ptr {sp}, i64 {iv}, ptr {outp})").unwrap();
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                        (r, Type::Str)
                    }
                    Type::List(el) => {
                        let data = self.next_tmp();
                        writeln!(ctx.body, "  {data} = extractvalue %MussList {ov}, 0").unwrap();
                        let nidx = if (ctx.in_overboost || self.level.is_overboost()) && self.is_nonneg_idx(ctx, index) {
                            iv
                        } else {
                            let lp = self.spill_to_ptr(ctx, &ov, &Type::List(el.clone()));
                            let ni = self.next_tmp();
                            writeln!(ctx.body, "  {ni} = call i64 @muss_rt_list_norm_idx(ptr {lp}, i64 {iv})").unwrap();
                            ni
                        };
                        let elt = llvm_ty(&el);
                        let ep = self.next_tmp();
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {data}, i64 {nidx}").unwrap();
                        writeln!(ctx.body, "  {r} = load {elt}, ptr {ep}").unwrap();
                        (r, (*el).clone())
                    }
                    Type::Map(kt, vt) => {
                        let kc = self.coerce_val(ctx, iv, &it, &kt);
                        let kp = self.spill_to_ptr(ctx, &kc, &kt);
                        let outp = self.alloca_slot(ctx, &vt, "mget");
                        let vlt = llvm_ty(&vt);
                        writeln!(ctx.body, "  store {vlt} {}, ptr {outp}", self.zero_val(&vt)).unwrap();
                        let _ = self.next_tmp();
                        writeln!(ctx.body, "  call i8 @muss_rt_map_try_get(ptr {ov}, ptr {kp}, ptr {outp})").unwrap();
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {r} = load {vlt}, ptr {outp}").unwrap();
                        (r, (*vt).clone())
                    }
                    _ => ("0".to_string(), ety),
                }
            }
            ExprKind::Slice { object, start, end } => {
                let (ov, ot) = self.emit_expr(ctx, object);
                let sv = start.as_ref().map(|e| self.emit_expr(ctx, e).0).unwrap_or_else(|| "0".to_string());
                let ev = end.as_ref().map(|e| self.emit_expr(ctx, e).0).unwrap_or_else(|| "9223372036854775807".to_string());
                match ot {
                    Type::Str => {
                        let sp = self.spill_to_ptr(ctx, &ov, &Type::Str);
                        let outp = self.alloca_slot(ctx, &Type::Str, "ssl");
                        writeln!(ctx.body, "  call void @muss_rt_str_slice(ptr {sp}, i64 {sv}, i64 {ev}, ptr {outp})").unwrap();
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                        (r, Type::Str)
                    }
                    Type::List(el) => {
                        let lp = self.spill_to_ptr(ctx, &ov, &Type::List(el.clone()));
                        let outp = self.alloca_slot(ctx, &Type::List(el.clone()), "lsl");
                        let esz = self.emit_sizeof_val(ctx, &el);
                        writeln!(ctx.body, "  call void @muss_rt_list_slice(ptr {lp}, i64 {esz}, i64 {sv}, i64 {ev}, ptr {outp})").unwrap();
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {r} = load %MussList, ptr {outp}").unwrap();
                        (r, Type::List(el))
                    }
                    _ => (ov, ot),
                }
            }
            ExprKind::Intrinsic { name, args } => match name.as_str() {
                "type_of" => {
                    let s = self.info.typeof_strings.get(&expr.id).cloned().unwrap_or_else(|| "unknown".to_string());
                    let (sym, len) = self.intern_str(&s);
                    (self.make_str_val(ctx, &sym, len), Type::Str)
                }
                "sizeof" => {
                    let t = self.info.sizeof_types.get(&expr.id).cloned().unwrap_or(Type::Int);
                    (self.emit_sizeof_val(ctx, &t), Type::Int)
                }
                "likely" if args.len() == 1 => {
                    let c = self.emit_i1_cond(ctx, &args[0]);
                    let e = self.next_tmp();
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {e} = call i1 @llvm.expect.i1(i1 {c}, i1 true)").unwrap();
                    writeln!(ctx.body, "  {r} = zext i1 {e} to i8").unwrap();
                    (r, Type::Bool)
                }
                "unlikely" if args.len() == 1 => {
                    let c = self.emit_i1_cond(ctx, &args[0]);
                    let e = self.next_tmp();
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {e} = call i1 @llvm.expect.i1(i1 {c}, i1 false)").unwrap();
                    writeln!(ctx.body, "  {r} = zext i1 {e} to i8").unwrap();
                    (r, Type::Bool)
                }
                _ => ("0".to_string(), Type::Int),
            },
            ExprKind::Call { callee, args, named_args } => self.emit_call(ctx, callee, args, named_args, &ety),
        }
    }

    fn emit_eq(&mut self, ctx: &mut FnCtx, lv: &str, lt: &Type, rv: &str, rt: &Type) -> String {
        if *lt == Type::Str && *rt == Type::Str {
            let lp = self.spill_to_ptr(ctx, lv, &Type::Str);
            let rp = self.spill_to_ptr(ctx, rv, &Type::Str);
            let r = self.next_tmp();
            writeln!(ctx.body, "  {r} = call i8 @muss_rt_str_eq(ptr {lp}, ptr {rp})").unwrap();
            return r;
        }
        if let (Type::Struct(sa), Type::Struct(sb)) = (lt, rt) {
            if sa == sb {
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call i8 @ms_{sa}_eq(%ms_{sa} {lv}, %ms_{sa} {rv})").unwrap();
                return r;
            }
        }
        if *lt == Type::Float || *rt == Type::Float {
            let l2 = self.coerce_val(ctx, lv.to_string(), lt, &Type::Float);
            let r2 = self.coerce_val(ctx, rv.to_string(), rt, &Type::Float);
            let c = self.next_tmp();
            let z = self.next_tmp();
            writeln!(ctx.body, "  {c} = fcmp oeq double {l2}, {r2}").unwrap();
            writeln!(ctx.body, "  {z} = zext i1 {c} to i8").unwrap();
            return z;
        }
        if *lt == Type::Bool && *rt == Type::Bool {
            let c = self.next_tmp();
            let z = self.next_tmp();
            writeln!(ctx.body, "  {c} = icmp eq i8 {lv}, {rv}").unwrap();
            writeln!(ctx.body, "  {z} = zext i1 {c} to i8").unwrap();
            return z;
        }
        if let Type::Optional(_) = lt {
            let olt = llvm_ty(lt);
            let h = self.next_tmp();
            let c = self.next_tmp();
            let z = self.next_tmp();
            writeln!(ctx.body, "  {h} = extractvalue {olt} {lv}, 0").unwrap();
            if *rt == Type::NoneType {
                writeln!(ctx.body, "  {c} = icmp eq i8 {h}, 0").unwrap();
            } else {
                let rh = self.next_tmp();
                writeln!(ctx.body, "  {rh} = extractvalue {olt} {rv}, 0").unwrap();
                writeln!(ctx.body, "  {c} = icmp eq i8 {h}, {rh}").unwrap();
            }
            writeln!(ctx.body, "  {z} = zext i1 {c} to i8").unwrap();
            return z;
        }
        let c = self.next_tmp();
        let z = self.next_tmp();
        let llt = llvm_ty(lt);
        writeln!(ctx.body, "  {c} = icmp eq {llt} {lv}, {rv}").unwrap();
        writeln!(ctx.body, "  {z} = zext i1 {c} to i8").unwrap();
        z
    }

    fn emit_binary(
        &mut self,
        ctx: &mut FnCtx,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        ety: &Type,
    ) -> (String, Type) {
        if op == BinOp::And || op == BinOp::Or {
            let l_c = self.emit_i1_cond(ctx, left);
            let slot = self.alloca_slot(ctx, &Type::Bool, "logic");
            let l_rhs = self.next_lbl("lg_rhs");
            let l_short = self.next_lbl("lg_sh");
            let l_end = self.next_lbl("lg_end");
            if op == BinOp::And {
                writeln!(ctx.body, "  br i1 {l_c}, label %{l_rhs}, label %{l_short}").unwrap();
                writeln!(ctx.body, "{l_short}:").unwrap();
                writeln!(ctx.body, "  store i8 0, ptr {slot}").unwrap();
                writeln!(ctx.body, "  br label %{l_end}").unwrap();
            } else {
                writeln!(ctx.body, "  br i1 {l_c}, label %{l_short}, label %{l_rhs}").unwrap();
                writeln!(ctx.body, "{l_short}:").unwrap();
                writeln!(ctx.body, "  store i8 1, ptr {slot}").unwrap();
                writeln!(ctx.body, "  br label %{l_end}").unwrap();
            }
            writeln!(ctx.body, "{l_rhs}:").unwrap();
            let rc = self.emit_i1_cond(ctx, right);
            let rz = self.next_tmp();
            writeln!(ctx.body, "  {rz} = zext i1 {rc} to i8").unwrap();
            writeln!(ctx.body, "  store i8 {rz}, ptr {slot}").unwrap();
            writeln!(ctx.body, "  br label %{l_end}").unwrap();
            writeln!(ctx.body, "{l_end}:").unwrap();
            let res = self.next_tmp();
            writeln!(ctx.body, "  {res} = load i8, ptr {slot}").unwrap();
            return (res, Type::Bool);
        }

        if op == BinOp::Coalesce {
            let (lv, lt) = self.emit_expr(ctx, left);
            let olt = llvm_ty(&lt);
            let slot = self.alloca_slot(ctx, ety, "coal");
            let has = self.next_tmp();
            let cb = self.next_tmp();
            let l_s = self.next_lbl("cl_s");
            let l_n = self.next_lbl("cl_n");
            let l_e = self.next_lbl("cl_e");
            writeln!(ctx.body, "  {has} = extractvalue {olt} {lv}, 0").unwrap();
            writeln!(ctx.body, "  {cb} = icmp ne i8 {has}, 0").unwrap();
            writeln!(ctx.body, "  br i1 {cb}, label %{l_s}, label %{l_n}").unwrap();
            writeln!(ctx.body, "{l_s}:").unwrap();
            let iv = self.next_tmp();
            writeln!(ctx.body, "  {iv} = extractvalue {olt} {lv}, 1").unwrap();
            writeln!(ctx.body, "  store {} {iv}, ptr {slot}", llvm_ty(ety)).unwrap();
            writeln!(ctx.body, "  br label %{l_e}").unwrap();
            writeln!(ctx.body, "{l_n}:").unwrap();
            let (rv, rt) = self.emit_expr(ctx, right);
            let rc = self.coerce_val(ctx, rv, &rt, ety);
            writeln!(ctx.body, "  store {} {rc}, ptr {slot}", llvm_ty(ety)).unwrap();
            writeln!(ctx.body, "  br label %{l_e}").unwrap();
            writeln!(ctx.body, "{l_e}:").unwrap();
            let res = self.next_tmp();
            writeln!(ctx.body, "  {res} = load {}, ptr {slot}", llvm_ty(ety)).unwrap();
            return (res, ety.clone());
        }

        let (lv, lt) = self.emit_expr(ctx, left);
        let (rv, rt) = self.emit_expr(ctx, right);

        if op == BinOp::In || op == BinOp::NotIn {
            let found = match rt {
                Type::Str => {
                    let sp = self.spill_to_ptr(ctx, &rv, &Type::Str);
                    let lp = self.spill_to_ptr(ctx, &lv, &Type::Str);
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = call i8 @muss_rt_str_contains(ptr {sp}, ptr {lp})").unwrap();
                    r
                }
                Type::List(el) => {
                    let lp = self.spill_to_ptr(ctx, &rv, &Type::List(el.clone()));
                    if *el == Type::Str {
                        let ep = self.spill_to_ptr(ctx, &lv, &Type::Str);
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {r} = call i8 @muss_rt_list_contains_str(ptr {lp}, ptr {ep})").unwrap();
                        r
                    } else {
                        let ec = self.coerce_val(ctx, lv, &lt, &el);
                        let ep = self.spill_to_ptr(ctx, &ec, &el);
                        let esz = self.emit_sizeof_val(ctx, &el);
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {r} = call i8 @muss_rt_list_contains_bytes(ptr {lp}, i64 {esz}, ptr {ep})").unwrap();
                        r
                    }
                }
                Type::Set(el) => {
                    let ec = self.coerce_val(ctx, lv, &lt, &el);
                    let ep = self.spill_to_ptr(ctx, &ec, &el);
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = call i8 @muss_rt_set_has(ptr {rv}, ptr {ep})").unwrap();
                    r
                }
                Type::Map(kt, _) => {
                    let kc = self.coerce_val(ctx, lv, &lt, &kt);
                    let kp = self.spill_to_ptr(ctx, &kc, &kt);
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = call i8 @muss_rt_map_has(ptr {rv}, ptr {kp})").unwrap();
                    r
                }
                _ => "0".to_string(),
            };
            if op == BinOp::NotIn {
                let x = self.next_tmp();
                writeln!(ctx.body, "  {x} = xor i8 {found}, 1").unwrap();
                return (x, Type::Bool);
            }
            return (found, Type::Bool);
        }

        self.emit_binop_vals(ctx, op, lv, &lt, rv, &rt)
    }

    fn emit_binop_vals(
        &mut self,
        ctx: &mut FnCtx,
        op: BinOp,
        lv: String,
        lt: &Type,
        rv: String,
        rt: &Type,
    ) -> (String, Type) {
        let fast = if self.level == OptLevel::Ultra { "fast " } else { "" };
        if op == BinOp::Add && (*lt == Type::Str || *rt == Type::Str) {
            let ls = self.emit_to_str(ctx, &lv, lt);
            let rs = self.emit_to_str(ctx, &rv, rt);
            let lp = self.spill_to_ptr(ctx, &ls, &Type::Str);
            let rp = self.spill_to_ptr(ctx, &rs, &Type::Str);
            let outp = self.alloca_slot(ctx, &Type::Str, "scat");
            writeln!(ctx.body, "  call void @muss_rt_str_concat(ptr {lp}, ptr {rp}, ptr {outp})").unwrap();
            let r = self.next_tmp();
            writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
            return (r, Type::Str);
        }
        if op == BinOp::Mul && *lt == Type::Str && *rt == Type::Int {
            let sp = self.spill_to_ptr(ctx, &lv, &Type::Str);
            let outp = self.alloca_slot(ctx, &Type::Str, "srep");
            writeln!(ctx.body, "  call void @muss_rt_str_repeat(ptr {sp}, i64 {rv}, ptr {outp})").unwrap();
            let r = self.next_tmp();
            writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
            return (r, Type::Str);
        }
        if op == BinOp::Eq {
            return (self.emit_eq(ctx, &lv, lt, &rv, rt), Type::Bool);
        }
        if op == BinOp::Neq {
            let eq = self.emit_eq(ctx, &lv, lt, &rv, rt);
            let ne = self.next_tmp();
            writeln!(ctx.body, "  {ne} = xor i8 {eq}, 1").unwrap();
            return (ne, Type::Bool);
        }
        if *lt == Type::Str && *rt == Type::Str {
            let lp = self.spill_to_ptr(ctx, &lv, &Type::Str);
            let rp = self.spill_to_ptr(ctx, &rv, &Type::Str);
            let cmp = self.next_tmp();
            writeln!(ctx.body, "  {cmp} = call i64 @muss_rt_str_cmp(ptr {lp}, ptr {rp})").unwrap();
            let pred = match op {
                BinOp::Lt => "slt",
                BinOp::Le => "sle",
                BinOp::Gt => "sgt",
                BinOp::Ge => "sge",
                _ => "eq",
            };
            let c = self.next_tmp();
            let z = self.next_tmp();
            writeln!(ctx.body, "  {c} = icmp {pred} i64 {cmp}, 0").unwrap();
            writeln!(ctx.body, "  {z} = zext i1 {c} to i8").unwrap();
            return (z, Type::Bool);
        }

        let is_float = *lt == Type::Float || *rt == Type::Float || op == BinOp::Div;
        if is_float {
            let l2 = self.coerce_val(ctx, lv, lt, &Type::Float);
            let r2 = self.coerce_val(ctx, rv, rt, &Type::Float);
            let r = self.next_tmp();
            match op {
                BinOp::Add => { writeln!(ctx.body, "  {r} = fadd {fast}double {l2}, {r2}").unwrap(); (r, Type::Float) }
                BinOp::Sub => { writeln!(ctx.body, "  {r} = fsub {fast}double {l2}, {r2}").unwrap(); (r, Type::Float) }
                BinOp::Mul => { writeln!(ctx.body, "  {r} = fmul {fast}double {l2}, {r2}").unwrap(); (r, Type::Float) }
                BinOp::Div => { writeln!(ctx.body, "  {r} = fdiv {fast}double {l2}, {r2}").unwrap(); (r, Type::Float) }
                BinOp::FloorDiv => {
                    let q = self.next_tmp();
                    writeln!(ctx.body, "  {q} = fdiv {fast}double {l2}, {r2}").unwrap();
                    writeln!(ctx.body, "  {r} = call double @floor(double {q})").unwrap();
                    (r, Type::Float)
                }
                BinOp::Mod => { writeln!(ctx.body, "  {r} = frem {fast}double {l2}, {r2}").unwrap(); (r, Type::Float) }
                BinOp::Pow => { writeln!(ctx.body, "  {r} = call double @pow(double {l2}, double {r2})").unwrap(); (r, Type::Float) }
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let pred = match op { BinOp::Lt => "olt", BinOp::Le => "ole", BinOp::Gt => "ogt", _ => "oge" };
                    let z = self.next_tmp();
                    writeln!(ctx.body, "  {r} = fcmp {pred} double {l2}, {r2}").unwrap();
                    writeln!(ctx.body, "  {z} = zext i1 {r} to i8").unwrap();
                    (z, Type::Bool)
                }
                _ => ("0.0".to_string(), Type::Float),
            }
        } else {
            let r = self.next_tmp();
            match op {
                BinOp::Add => { writeln!(ctx.body, "  {r} = add i64 {lv}, {rv}").unwrap(); (r, Type::Int) }
                BinOp::Sub => { writeln!(ctx.body, "  {r} = sub i64 {lv}, {rv}").unwrap(); (r, Type::Int) }
                BinOp::Mul => { writeln!(ctx.body, "  {r} = mul i64 {lv}, {rv}").unwrap(); (r, Type::Int) }
                BinOp::FloorDiv => { writeln!(ctx.body, "  {r} = call i64 @muss_rt_floordiv_i64(i64 {lv}, i64 {rv})").unwrap(); (r, Type::Int) }
                BinOp::Mod => { writeln!(ctx.body, "  {r} = call i64 @muss_rt_mod_i64(i64 {lv}, i64 {rv})").unwrap(); (r, Type::Int) }
                BinOp::Pow => { writeln!(ctx.body, "  {r} = call i64 @muss_rt_pow_i64(i64 {lv}, i64 {rv})").unwrap(); (r, Type::Int) }
                BinOp::BitAnd => { writeln!(ctx.body, "  {r} = and i64 {lv}, {rv}").unwrap(); (r, Type::Int) }
                BinOp::BitOr => { writeln!(ctx.body, "  {r} = or i64 {lv}, {rv}").unwrap(); (r, Type::Int) }
                BinOp::BitXor => { writeln!(ctx.body, "  {r} = xor i64 {lv}, {rv}").unwrap(); (r, Type::Int) }
                BinOp::Shl => { writeln!(ctx.body, "  {r} = shl i64 {lv}, {rv}").unwrap(); (r, Type::Int) }
                BinOp::Shr => { writeln!(ctx.body, "  {r} = ashr i64 {lv}, {rv}").unwrap(); (r, Type::Int) }
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let pred = match op { BinOp::Lt => "slt", BinOp::Le => "sle", BinOp::Gt => "sgt", _ => "sge" };
                    let z = self.next_tmp();
                    writeln!(ctx.body, "  {r} = icmp {pred} i64 {lv}, {rv}").unwrap();
                    writeln!(ctx.body, "  {z} = zext i1 {r} to i8").unwrap();
                    (z, Type::Bool)
                }
                _ => ("0".to_string(), Type::Int),
            }
        }
    }

    fn emit_call(
        &mut self,
        ctx: &mut FnCtx,
        callee: &Expr,
        args: &[Expr],
        named_args: &[(String, Expr)],
        ret_hint: &Type,
    ) -> (String, Type) {
        if let ExprKind::Field { object, field } = &callee.kind {
            let ot = self.expr_type(object);
            match ot {
                Type::Module(mname) => {
                    return self.emit_module_call(ctx, &mname, field, args, ret_hint);
                }
                Type::Struct(sname) => {
                    let sig = self.info.structs[&sname].methods[field].clone();
                    let mut cargs = Vec::new();
                    if sig.has_self {
                        if sig.self_mut {
                            let sp = self.emit_lvalue_ptr(ctx, object);
                            cargs.push(format!("ptr {sp}"));
                        } else {
                            let (sv, _) = self.emit_expr(ctx, object);
                            cargs.push(format!("%ms_{sname} {sv}"));
                        }
                    }
                    let param_offset = if sig.has_self { 1 } else { 0 };
                    for (i, a) in args.iter().enumerate() {
                        let (av, at) = self.emit_expr(ctx, a);
                        let pt = &sig.params[param_offset + i].1;
                        let ac = self.coerce_val(ctx, av, &at, pt);
                        cargs.push(format!("{} {ac}", llvm_ty(pt)));
                    }
                    let rlt = llvm_ty(&sig.ret);
                    if sig.ret == Type::Void || sig.ret == Type::NoneType {
                        writeln!(ctx.body, "  call void @mm_{sname}_{field}({})", cargs.join(", ")).unwrap();
                        return ("0".to_string(), Type::Void);
                    }
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = call {rlt} @mm_{sname}_{field}({})", cargs.join(", ")).unwrap();
                    return (r, sig.ret);
                }
                Type::Str => return self.emit_str_method(ctx, object, field, args),
                Type::List(el) => return self.emit_list_method(ctx, object, &el, field, args),
                Type::Set(el) => return self.emit_set_method(ctx, object, &el, field, args),
                Type::Map(kt, vt) => return self.emit_map_method(ctx, object, &kt, &vt, field, args),
                _ => {}
            }
        }

        if let ExprKind::Ident(name) = &callee.kind {
            // Struct constructor
            if let Some(sinfo) = self.info.structs.get(name).cloned() {
                let st_lt = format!("%ms_{name}");
                let mut acc = "undef".to_string();
                for (i, (fname, fty)) in sinfo.fields.iter().enumerate() {
                    let val = if let Some((_, nv)) = named_args.iter().find(|(k, _)| k == fname) {
                        let (v, vt) = self.emit_expr(ctx, nv);
                        self.coerce_val(ctx, v, &vt, fty)
                    } else if i < args.len() {
                        let (v, vt) = self.emit_expr(ctx, &args[i]);
                        self.coerce_val(ctx, v, &vt, fty)
                    } else {
                        self.zero_val(fty)
                    };
                    let nxt = self.next_tmp();
                    writeln!(ctx.body, "  {nxt} = insertvalue {st_lt} {acc}, {} {val}, {i}", llvm_ty(fty)).unwrap();
                    acc = nxt;
                }
                if sinfo.fields.is_empty() {
                    acc = "zeroinitializer".to_string();
                }
                return (acc, Type::Struct(name.clone()));
            }

            // Builtins
            match name.as_str() {
                "print" | "eprint" => {
                    let pfx = if name == "eprint" { "muss_rt_eprint" } else { "muss_rt_print" };
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            writeln!(ctx.body, "  call void @{pfx}_space()").unwrap();
                        }
                        let (av, at) = self.emit_expr(ctx, a);
                        match at {
                            Type::Int => writeln!(ctx.body, "  call void @{pfx}_i64(i64 {av})").unwrap(),
                            Type::Float => writeln!(ctx.body, "  call void @{pfx}_f64(double {av})").unwrap(),
                            Type::Bool => writeln!(ctx.body, "  call void @{pfx}_bool(i8 {av})").unwrap(),
                            Type::Str => {
                                let sp = self.spill_to_ptr(ctx, &av, &Type::Str);
                                writeln!(ctx.body, "  call void @{pfx}_str(ptr {sp})").unwrap();
                            }
                            other => {
                                let sv = self.emit_to_str(ctx, &av, &other);
                                let sp = self.spill_to_ptr(ctx, &sv, &Type::Str);
                                writeln!(ctx.body, "  call void @{pfx}_str(ptr {sp})").unwrap();
                            }
                        }
                    }
                    writeln!(ctx.body, "  call void @{pfx}_nl()").unwrap();
                    return ("0".to_string(), Type::Void);
                }
                "panic" => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    let sv = self.emit_to_str(ctx, &av, &at);
                    let sp = self.spill_to_ptr(ctx, &sv, &Type::Str);
                    writeln!(ctx.body, "  call void @muss_rt_panic(ptr {sp})").unwrap();
                    writeln!(ctx.body, "  unreachable").unwrap();
                    ctx.terminated = true;
                    return ("0".to_string(), Type::Void);
                }
                "assert" => {
                    let c = self.emit_i1_cond(ctx, &args[0]);
                    let cz = self.next_tmp();
                    writeln!(ctx.body, "  {cz} = zext i1 {c} to i8").unwrap();
                    let msg = if let Some(me) = args.get(1) {
                        let (mv, mt) = self.emit_expr(ctx, me);
                        self.emit_to_str(ctx, &mv, &mt)
                    } else {
                        let (sym, len) = self.intern_str("assertion failed");
                        self.make_str_val(ctx, &sym, len)
                    };
                    let mp = self.spill_to_ptr(ctx, &msg, &Type::Str);
                    writeln!(ctx.body, "  call void @muss_rt_assert(i8 {cz}, ptr {mp})").unwrap();
                    return ("0".to_string(), Type::Void);
                }
                "len" if args.len() == 1 => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    let r = self.next_tmp();
                    match at {
                        Type::Str => writeln!(ctx.body, "  {r} = extractvalue %MussStr {av}, 1").unwrap(),
                        Type::List(_) => writeln!(ctx.body, "  {r} = extractvalue %MussList {av}, 1").unwrap(),
                        Type::Map(_, _) => writeln!(ctx.body, "  {r} = call i64 @muss_rt_map_len(ptr {av})").unwrap(),
                        Type::Set(_) => writeln!(ctx.body, "  {r} = call i64 @muss_rt_set_len(ptr {av})").unwrap(),
                        _ => return ("0".to_string(), Type::Int),
                    }
                    return (r, Type::Int);
                }
                "str" if args.len() == 1 => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    return (self.emit_to_str(ctx, &av, &at), Type::Str);
                }
                "int" if args.len() == 1 => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    let r = self.next_tmp();
                    match at {
                        Type::Str => {
                            let sp = self.spill_to_ptr(ctx, &av, &Type::Str);
                            writeln!(ctx.body, "  {r} = call i64 @muss_rt_str_to_i64(ptr {sp})").unwrap();
                        }
                        Type::Float => writeln!(ctx.body, "  {r} = fptosi double {av} to i64").unwrap(),
                        Type::Bool => writeln!(ctx.body, "  {r} = zext i8 {av} to i64").unwrap(),
                        _ => return (av, Type::Int),
                    }
                    return (r, Type::Int);
                }
                "float" if args.len() == 1 => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    let r = self.next_tmp();
                    match at {
                        Type::Str => {
                            let sp = self.spill_to_ptr(ctx, &av, &Type::Str);
                            writeln!(ctx.body, "  {r} = call double @muss_rt_str_to_f64(ptr {sp})").unwrap();
                        }
                        Type::Int => writeln!(ctx.body, "  {r} = sitofp i64 {av} to double").unwrap(),
                        Type::Bool => writeln!(ctx.body, "  {r} = uitofp i8 {av} to double").unwrap(),
                        _ => return (av, Type::Float),
                    }
                    return (r, Type::Float);
                }
                "bool" if args.len() == 1 => {
                    let c = self.emit_i1_cond(ctx, &args[0]);
                    let z = self.next_tmp();
                    writeln!(ctx.body, "  {z} = zext i1 {c} to i8").unwrap();
                    return (z, Type::Bool);
                }
                "input" => {
                    let outp = self.alloca_slot(ctx, &Type::Str, "inp");
                    if let Some(pe) = args.first() {
                        let (pv, pt) = self.emit_expr(ctx, pe);
                        let ps = self.emit_to_str(ctx, &pv, &pt);
                        let pp = self.spill_to_ptr(ctx, &ps, &Type::Str);
                        writeln!(ctx.body, "  call void @muss_rt_input(ptr {pp}, ptr {outp})").unwrap();
                    } else {
                        writeln!(ctx.body, "  call void @muss_rt_input(ptr null, ptr {outp})").unwrap();
                    }
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                    return (r, Type::Str);
                }
                "abs" if args.len() == 1 => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    let r = self.next_tmp();
                    if at == Type::Float {
                        writeln!(ctx.body, "  {r} = call double @fabs(double {av})").unwrap();
                        return (r, Type::Float);
                    }
                    let c = self.next_tmp();
                    let neg = self.next_tmp();
                    writeln!(ctx.body, "  {c} = icmp slt i64 {av}, 0").unwrap();
                    writeln!(ctx.body, "  {neg} = sub i64 0, {av}").unwrap();
                    writeln!(ctx.body, "  {r} = select i1 {c}, i64 {neg}, i64 {av}").unwrap();
                    return (r, Type::Int);
                }
                "min" | "max" if args.len() == 2 => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    let (bv, bt) = self.emit_expr(ctx, &args[1]);
                    let is_min = name == "min";
                    if at == Type::Float || bt == Type::Float {
                        let a2 = self.coerce_val(ctx, av, &at, &Type::Float);
                        let b2 = self.coerce_val(ctx, bv, &bt, &Type::Float);
                        let c = self.next_tmp();
                        let r = self.next_tmp();
                        let pred = if is_min { "olt" } else { "ogt" };
                        writeln!(ctx.body, "  {c} = fcmp {pred} double {a2}, {b2}").unwrap();
                        writeln!(ctx.body, "  {r} = select i1 {c}, double {a2}, double {b2}").unwrap();
                        return (r, Type::Float);
                    }
                    let c = self.next_tmp();
                    let r = self.next_tmp();
                    let pred = if is_min { "slt" } else { "sgt" };
                    writeln!(ctx.body, "  {c} = icmp {pred} i64 {av}, {bv}").unwrap();
                    writeln!(ctx.body, "  {r} = select i1 {c}, i64 {av}, i64 {bv}").unwrap();
                    return (r, Type::Int);
                }
                "sum" if args.len() == 1 => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    let lp = self.spill_to_ptr(ctx, &av, &at);
                    let r = self.next_tmp();
                    if matches!(at, Type::List(ref el) if **el == Type::Float) {
                        writeln!(ctx.body, "  {r} = call double @muss_rt_boost_sum_float(ptr {lp})").unwrap();
                        return (r, Type::Float);
                    }
                    writeln!(ctx.body, "  {r} = call i64 @muss_rt_boost_sum_int(ptr {lp})").unwrap();
                    return (r, Type::Int);
                }
                "any" | "all" if args.len() == 1 => {
                    let is_any = name == "any";
                    let (av, _) = self.emit_expr(ctx, &args[0]);
                    let data = self.next_tmp();
                    let len = self.next_tmp();
                    writeln!(ctx.body, "  {data} = extractvalue %MussList {av}, 0").unwrap();
                    writeln!(ctx.body, "  {len} = extractvalue %MussList {av}, 1").unwrap();
                    let res_p = self.alloca_slot(ctx, &Type::Bool, "aa_r");
                    let idx_p = self.alloca_slot(ctx, &Type::Int, "aa_i");
                    writeln!(ctx.body, "  store i8 {}, ptr {res_p}", if is_any { 0 } else { 1 }).unwrap();
                    writeln!(ctx.body, "  store i64 0, ptr {idx_p}").unwrap();
                    let lc = self.next_lbl("aa_c");
                    let lb = self.next_lbl("aa_b");
                    let ls = self.next_lbl("aa_s");
                    let lt = self.next_lbl("aa_t");
                    let le = self.next_lbl("aa_e");
                    writeln!(ctx.body, "  br label %{lc}").unwrap();
                    writeln!(ctx.body, "{lc}:").unwrap();
                    let ci = self.next_tmp();
                    let c = self.next_tmp();
                    writeln!(ctx.body, "  {ci} = load i64, ptr {idx_p}").unwrap();
                    writeln!(ctx.body, "  {c} = icmp slt i64 {ci}, {len}").unwrap();
                    writeln!(ctx.body, "  br i1 {c}, label %{lb}, label %{le}").unwrap();
                    writeln!(ctx.body, "{lb}:").unwrap();
                    let ep = self.next_tmp();
                    let ev = self.next_tmp();
                    let eb = self.next_tmp();
                    writeln!(ctx.body, "  {ep} = getelementptr inbounds i8, ptr {data}, i64 {ci}").unwrap();
                    writeln!(ctx.body, "  {ev} = load i8, ptr {ep}").unwrap();
                    writeln!(ctx.body, "  {eb} = icmp {} i8 {ev}, 0", if is_any { "ne" } else { "eq" }).unwrap();
                    writeln!(ctx.body, "  br i1 {eb}, label %{lt}, label %{ls}").unwrap();
                    writeln!(ctx.body, "{lt}:").unwrap();
                    writeln!(ctx.body, "  store i8 {}, ptr {res_p}", if is_any { 1 } else { 0 }).unwrap();
                    writeln!(ctx.body, "  br label %{le}").unwrap();
                    writeln!(ctx.body, "{ls}:").unwrap();
                    let ni = self.next_tmp();
                    writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                    writeln!(ctx.body, "  store i64 {ni}, ptr {idx_p}").unwrap();
                    writeln!(ctx.body, "  br label %{lc}").unwrap();
                    writeln!(ctx.body, "{le}:").unwrap();
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = load i8, ptr {res_p}").unwrap();
                    return (r, Type::Bool);
                }
                "sorted" if args.len() == 1 => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    if let Type::List(el) = at.clone() {
                        let lp = self.spill_to_ptr(ctx, &av, &at);
                        let outp = self.alloca_slot(ctx, &at, "srtd");
                        match el.as_ref() {
                            Type::Float => writeln!(ctx.body, "  call void @muss_rt_list_sorted_f64(ptr {lp}, ptr {outp})").unwrap(),
                            Type::Str => writeln!(ctx.body, "  call void @muss_rt_list_sorted_str(ptr {lp}, ptr {outp})").unwrap(),
                            _ => writeln!(ctx.body, "  call void @muss_rt_list_sorted_i64(ptr {lp}, ptr {outp})").unwrap(),
                        }
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {r} = load %MussList, ptr {outp}").unwrap();
                        return (r, at);
                    }
                }
                "reversed" if args.len() == 1 => {
                    let (av, at) = self.emit_expr(ctx, &args[0]);
                    if let Type::List(el) = at.clone() {
                        let lp = self.spill_to_ptr(ctx, &av, &at);
                        let outp = self.alloca_slot(ctx, &at, "revd");
                        let esz = self.emit_sizeof_val(ctx, &el);
                        writeln!(ctx.body, "  call void @muss_rt_list_reversed(ptr {lp}, i64 {esz}, ptr {outp})").unwrap();
                        let r = self.next_tmp();
                        writeln!(ctx.body, "  {r} = load %MussList, ptr {outp}").unwrap();
                        return (r, at);
                    }
                }
                "chr" if args.len() == 1 => {
                    let (av, _) = self.emit_expr(ctx, &args[0]);
                    let outp = self.alloca_slot(ctx, &Type::Str, "chr");
                    writeln!(ctx.body, "  call void @muss_rt_chr(i64 {av}, ptr {outp})").unwrap();
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                    return (r, Type::Str);
                }
                "ord" if args.len() == 1 => {
                    let (av, _) = self.emit_expr(ctx, &args[0]);
                    let sp = self.spill_to_ptr(ctx, &av, &Type::Str);
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = call i64 @muss_rt_ord(ptr {sp})").unwrap();
                    return (r, Type::Int);
                }
                "hex" if args.len() == 1 => {
                    let (av, _) = self.emit_expr(ctx, &args[0]);
                    let outp = self.alloca_slot(ctx, &Type::Str, "hex");
                    writeln!(ctx.body, "  call void @muss_rt_hex(i64 {av}, ptr {outp})").unwrap();
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                    return (r, Type::Str);
                }
                "bin" if args.len() == 1 => {
                    let (av, _) = self.emit_expr(ctx, &args[0]);
                    let outp = self.alloca_slot(ctx, &Type::Str, "bin");
                    writeln!(ctx.body, "  call void @muss_rt_bin(i64 {av}, ptr {outp})").unwrap();
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                    return (r, Type::Str);
                }
                "set" => {
                    let el_ty = match ret_hint {
                        Type::Set(t) if **t != Type::Unknown => (**t).clone(),
                        _ => Type::Int,
                    };
                    let kc = key_kind_code(&el_ty);
                    let esz = self.emit_sizeof_val(ctx, &el_ty);
                    let r = self.next_tmp();
                    writeln!(ctx.body, "  {r} = call ptr @muss_rt_set_new(i32 {kc}, i64 {esz}, i64 8)").unwrap();
                    if let Some(a0) = args.first() {
                        let (av, at) = self.emit_expr(ctx, a0);
                        if let Type::List(iel) = at {
                            let data = self.next_tmp();
                            let len = self.next_tmp();
                            writeln!(ctx.body, "  {data} = extractvalue %MussList {av}, 0").unwrap();
                            writeln!(ctx.body, "  {len} = extractvalue %MussList {av}, 1").unwrap();
                            let ip = self.alloca_slot(ctx, &Type::Int, "si");
                            writeln!(ctx.body, "  store i64 0, ptr {ip}").unwrap();
                            let lc = self.next_lbl("sl_c");
                            let lb = self.next_lbl("sl_b");
                            let le = self.next_lbl("sl_e");
                            writeln!(ctx.body, "  br label %{lc}").unwrap();
                            writeln!(ctx.body, "{lc}:").unwrap();
                            let ci = self.next_tmp();
                            let cmp = self.next_tmp();
                            writeln!(ctx.body, "  {ci} = load i64, ptr {ip}").unwrap();
                            writeln!(ctx.body, "  {cmp} = icmp slt i64 {ci}, {len}").unwrap();
                            writeln!(ctx.body, "  br i1 {cmp}, label %{lb}, label %{le}").unwrap();
                            writeln!(ctx.body, "{lb}:").unwrap();
                            let ielt = llvm_ty(&iel);
                            let ep = self.next_tmp();
                            writeln!(ctx.body, "  {ep} = getelementptr inbounds {ielt}, ptr {data}, i64 {ci}").unwrap();
                            writeln!(ctx.body, "  call void @muss_rt_set_add(ptr {r}, ptr {ep})").unwrap();
                            let ni = self.next_tmp();
                            writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                            writeln!(ctx.body, "  store i64 {ni}, ptr {ip}").unwrap();
                            writeln!(ctx.body, "  br label %{lc}").unwrap();
                            writeln!(ctx.body, "{le}:").unwrap();
                        }
                    }
                    return (r, Type::Set(Box::new(el_ty)));
                }
                _ => {}
            }

            // Direct call to known Muss function (with default parameter filling!)
            if let Some(sig) = self.info.fns.get(name).cloned() {
                let mut cargs = Vec::new();
                for (i, (_, pt, _)) in sig.params.iter().enumerate() {
                    let arg_expr = if i < args.len() {
                        Some(&args[i])
                    } else {
                        sig.defaults.get(i).and_then(|d| d.as_ref())
                    };
                    if let Some(ae) = arg_expr {
                        let (av, at) = self.emit_expr(ctx, ae);
                        let ac = self.coerce_val(ctx, av, &at, pt);
                        cargs.push(format!("{} {ac}", llvm_ty(pt)));
                    } else {
                        cargs.push(format!("{} {}", llvm_ty(pt), self.zero_val(pt)));
                    }
                }
                let rlt = llvm_ty(&sig.ret);
                if sig.ret == Type::Void || sig.ret == Type::NoneType {
                    writeln!(ctx.body, "  call void @mf_{name}({})", cargs.join(", ")).unwrap();
                    return ("0".to_string(), Type::Void);
                }
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call {rlt} @mf_{name}({})", cargs.join(", ")).unwrap();
                return (r, sig.ret);
            }
        }

        // Indirect call through first-class function variable / lambda expression
        let (fv, ft) = self.emit_expr(ctx, callee);
        let (pts, ret_t) = match ft {
            Type::Fn(ps, r) => (ps, *r),
            _ => (vec![], ret_hint.clone()),
        };
        let mut cargs = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let (av, at) = self.emit_expr(ctx, a);
            let pt = pts.get(i).unwrap_or(&at);
            let ac = self.coerce_val(ctx, av, &at, pt);
            cargs.push(format!("{} {ac}", llvm_ty(pt)));
        }
        let rlt = llvm_ty(&ret_t);
        if ret_t == Type::Void || ret_t == Type::NoneType {
            writeln!(ctx.body, "  call void {fv}({})", cargs.join(", ")).unwrap();
            return ("0".to_string(), Type::Void);
        }
        let r = self.next_tmp();
        writeln!(ctx.body, "  {r} = call {rlt} {fv}({})", cargs.join(", ")).unwrap();
        (r, ret_t)
    }

    fn emit_str_method(
        &mut self,
        ctx: &mut FnCtx,
        object: &Expr,
        field: &str,
        args: &[Expr],
    ) -> (String, Type) {
        let (ov, _) = self.emit_expr(ctx, object);
        let sp = self.spill_to_ptr(ctx, &ov, &Type::Str);
        match field {
            "len" => {
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = extractvalue %MussStr {ov}, 1").unwrap();
                (r, Type::Int)
            }
            "upper" | "lower" | "trim" | "reverse" => {
                let outp = self.alloca_slot(ctx, &Type::Str, "sm");
                writeln!(ctx.body, "  call void @muss_rt_str_{field}(ptr {sp}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                (r, Type::Str)
            }
            "contains" | "starts_with" | "ends_with" => {
                let (av, _) = self.emit_expr(ctx, &args[0]);
                let ap = self.spill_to_ptr(ctx, &av, &Type::Str);
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call i8 @muss_rt_str_{field}(ptr {sp}, ptr {ap})").unwrap();
                (r, Type::Bool)
            }
            "index_of" => {
                let (av, _) = self.emit_expr(ctx, &args[0]);
                let ap = self.spill_to_ptr(ctx, &av, &Type::Str);
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call i64 @muss_rt_str_index_of(ptr {sp}, ptr {ap})").unwrap();
                (r, Type::Int)
            }
            "repeat" => {
                let (n, _) = self.emit_expr(ctx, &args[0]);
                let outp = self.alloca_slot(ctx, &Type::Str, "srp");
                writeln!(ctx.body, "  call void @muss_rt_str_repeat(ptr {sp}, i64 {n}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                (r, Type::Str)
            }
            "slice" => {
                let (a, _) = self.emit_expr(ctx, &args[0]);
                let (b, _) = self.emit_expr(ctx, &args[1]);
                let outp = self.alloca_slot(ctx, &Type::Str, "ssl");
                writeln!(ctx.body, "  call void @muss_rt_str_slice(ptr {sp}, i64 {a}, i64 {b}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                (r, Type::Str)
            }
            "replace" => {
                let (a, _) = self.emit_expr(ctx, &args[0]);
                let (b, _) = self.emit_expr(ctx, &args[1]);
                let ap = self.spill_to_ptr(ctx, &a, &Type::Str);
                let bp = self.spill_to_ptr(ctx, &b, &Type::Str);
                let outp = self.alloca_slot(ctx, &Type::Str, "srpl");
                writeln!(ctx.body, "  call void @muss_rt_str_replace(ptr {sp}, ptr {ap}, ptr {bp}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                (r, Type::Str)
            }
            "split" => {
                let (a, _) = self.emit_expr(ctx, &args[0]);
                let ap = self.spill_to_ptr(ctx, &a, &Type::Str);
                let lt = Type::List(Box::new(Type::Str));
                let outp = self.alloca_slot(ctx, &lt, "sspl");
                writeln!(ctx.body, "  call void @muss_rt_str_split(ptr {sp}, ptr {ap}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussList, ptr {outp}").unwrap();
                (r, lt)
            }
            _ => (ov, Type::Str),
        }
    }

    fn emit_list_method(
        &mut self,
        ctx: &mut FnCtx,
        object: &Expr,
        el: &Type,
        field: &str,
        args: &[Expr],
    ) -> (String, Type) {
        let lt = Type::List(Box::new(el.clone()));
        let elt = llvm_ty(el);
        match field {
            "push" => {
                let lp = self.emit_lvalue_ptr(ctx, object);
                let (v, vt) = self.emit_expr(ctx, &args[0]);
                let vc = self.coerce_val(ctx, v, &vt, el);
                let vp = self.spill_to_ptr(ctx, &vc, el);
                let esz = self.emit_sizeof_val(ctx, el);
                writeln!(ctx.body, "  call void @muss_rt_list_push_bytes(ptr {lp}, i64 {esz}, ptr {vp})").unwrap();
                ("0".to_string(), Type::Void)
            }
            "pop" => {
                let lp = self.emit_lvalue_ptr(ctx, object);
                let lv = self.next_tmp();
                let len = self.next_tmp();
                let nl = self.next_tmp();
                let data = self.next_tmp();
                let ep = self.next_tmp();
                let res = self.next_tmp();
                let lv2 = self.next_tmp();
                writeln!(ctx.body, "  {lv} = load %MussList, ptr {lp}").unwrap();
                writeln!(ctx.body, "  {len} = extractvalue %MussList {lv}, 1").unwrap();
                writeln!(ctx.body, "  {nl} = sub i64 {len}, 1").unwrap();
                writeln!(ctx.body, "  {data} = extractvalue %MussList {lv}, 0").unwrap();
                writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {data}, i64 {nl}").unwrap();
                writeln!(ctx.body, "  {res} = load {elt}, ptr {ep}").unwrap();
                writeln!(ctx.body, "  {lv2} = insertvalue %MussList {lv}, i64 {nl}, 1").unwrap();
                writeln!(ctx.body, "  store %MussList {lv2}, ptr {lp}").unwrap();
                (res, el.clone())
            }
            "clear" => {
                let lp = self.emit_lvalue_ptr(ctx, object);
                let lv = self.next_tmp();
                let lv2 = self.next_tmp();
                writeln!(ctx.body, "  {lv} = load %MussList, ptr {lp}").unwrap();
                writeln!(ctx.body, "  {lv2} = insertvalue %MussList {lv}, i64 0, 1").unwrap();
                writeln!(ctx.body, "  store %MussList {lv2}, ptr {lp}").unwrap();
                ("0".to_string(), Type::Void)
            }
            "len" => {
                let (lv, _) = self.emit_expr(ctx, object);
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = extractvalue %MussList {lv}, 1").unwrap();
                (r, Type::Int)
            }
            "is_empty" => {
                let (lv, _) = self.emit_expr(ctx, object);
                let n = self.next_tmp();
                let c = self.next_tmp();
                let z = self.next_tmp();
                writeln!(ctx.body, "  {n} = extractvalue %MussList {lv}, 1").unwrap();
                writeln!(ctx.body, "  {c} = icmp eq i64 {n}, 0").unwrap();
                writeln!(ctx.body, "  {z} = zext i1 {c} to i8").unwrap();
                (z, Type::Bool)
            }
            "reverse" => {
                let lp = self.emit_lvalue_ptr(ctx, object);
                let esz = self.emit_sizeof_val(ctx, el);
                writeln!(ctx.body, "  call void @muss_rt_list_reverse(ptr {lp}, i64 {esz})").unwrap();
                ("0".to_string(), Type::Void)
            }
            "sort" => {
                let lp = self.emit_lvalue_ptr(ctx, object);
                match el {
                    Type::Float => writeln!(ctx.body, "  call void @muss_rt_list_sort_f64(ptr {lp})").unwrap(),
                    Type::Str => writeln!(ctx.body, "  call void @muss_rt_list_sort_str(ptr {lp})").unwrap(),
                    _ => writeln!(ctx.body, "  call void @muss_rt_list_sort_i64(ptr {lp})").unwrap(),
                }
                ("0".to_string(), Type::Void)
            }
            "contains" => {
                let (lv, _) = self.emit_expr(ctx, object);
                let lp = self.spill_to_ptr(ctx, &lv, &lt);
                let (v, vt) = self.emit_expr(ctx, &args[0]);
                let r = self.next_tmp();
                if *el == Type::Str {
                    let vp = self.spill_to_ptr(ctx, &v, &Type::Str);
                    writeln!(ctx.body, "  {r} = call i8 @muss_rt_list_contains_str(ptr {lp}, ptr {vp})").unwrap();
                } else {
                    let vc = self.coerce_val(ctx, v, &vt, el);
                    let vp = self.spill_to_ptr(ctx, &vc, el);
                    let esz = self.emit_sizeof_val(ctx, el);
                    writeln!(ctx.body, "  {r} = call i8 @muss_rt_list_contains_bytes(ptr {lp}, i64 {esz}, ptr {vp})").unwrap();
                }
                (r, Type::Bool)
            }
            "join" => {
                let (lv, _) = self.emit_expr(ctx, object);
                let (sep, _) = self.emit_expr(ctx, &args[0]);
                let lp = self.spill_to_ptr(ctx, &lv, &lt);
                let sepp = self.spill_to_ptr(ctx, &sep, &Type::Str);
                let outp = self.alloca_slot(ctx, &Type::Str, "ljoin");
                writeln!(ctx.body, "  call void @muss_rt_str_join(ptr {sepp}, ptr {lp}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussStr, ptr {outp}").unwrap();
                (r, Type::Str)
            }
            "map" => {
                let (lv, _) = self.emit_expr(ctx, object);
                let (fv, ft) = self.emit_expr(ctx, &args[0]);
                let out_el = match ft {
                    Type::Fn(_, r) => *r,
                    _ => el.clone(),
                };
                let out_lt = Type::List(Box::new(out_el.clone()));
                let out_lp = self.alloca_slot(ctx, &out_lt, "lmap");
                let out_esz = self.emit_sizeof_val(ctx, &out_el);
                let len = self.next_tmp();
                let data = self.next_tmp();
                writeln!(ctx.body, "  {data} = extractvalue %MussList {lv}, 0").unwrap();
                writeln!(ctx.body, "  {len} = extractvalue %MussList {lv}, 1").unwrap();
                writeln!(ctx.body, "  call void @muss_rt_list_new(ptr {out_lp}, i64 {out_esz}, i64 {len})").unwrap();
                let ip = self.alloca_slot(ctx, &Type::Int, "lmi");
                writeln!(ctx.body, "  store i64 0, ptr {ip}").unwrap();
                let lc = self.next_lbl("lm_c");
                let lb = self.next_lbl("lm_b");
                let le = self.next_lbl("lm_e");
                writeln!(ctx.body, "  br label %{lc}").unwrap();
                writeln!(ctx.body, "{lc}:").unwrap();
                let ci = self.next_tmp();
                let c = self.next_tmp();
                writeln!(ctx.body, "  {ci} = load i64, ptr {ip}").unwrap();
                writeln!(ctx.body, "  {c} = icmp slt i64 {ci}, {len}").unwrap();
                writeln!(ctx.body, "  br i1 {c}, label %{lb}, label %{le}").unwrap();
                writeln!(ctx.body, "{lb}:").unwrap();
                let ep = self.next_tmp();
                let ev = self.next_tmp();
                let mv = self.next_tmp();
                writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {data}, i64 {ci}").unwrap();
                writeln!(ctx.body, "  {ev} = load {elt}, ptr {ep}").unwrap();
                writeln!(ctx.body, "  {mv} = call {} {fv}({elt} {ev})", llvm_ty(&out_el)).unwrap();
                let mp = self.spill_to_ptr(ctx, &mv, &out_el);
                writeln!(ctx.body, "  call void @muss_rt_list_push_bytes(ptr {out_lp}, i64 {out_esz}, ptr {mp})").unwrap();
                let ni = self.next_tmp();
                writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                writeln!(ctx.body, "  store i64 {ni}, ptr {ip}").unwrap();
                writeln!(ctx.body, "  br label %{lc}").unwrap();
                writeln!(ctx.body, "{le}:").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussList, ptr {out_lp}").unwrap();
                (r, out_lt)
            }
            "filter" => {
                let (lv, _) = self.emit_expr(ctx, object);
                let (fv, _) = self.emit_expr(ctx, &args[0]);
                let out_lp = self.alloca_slot(ctx, &lt, "lflt");
                let esz = self.emit_sizeof_val(ctx, el);
                let len = self.next_tmp();
                let data = self.next_tmp();
                writeln!(ctx.body, "  {data} = extractvalue %MussList {lv}, 0").unwrap();
                writeln!(ctx.body, "  {len} = extractvalue %MussList {lv}, 1").unwrap();
                writeln!(ctx.body, "  call void @muss_rt_list_new(ptr {out_lp}, i64 {esz}, i64 {len})").unwrap();
                let ip = self.alloca_slot(ctx, &Type::Int, "lfi");
                writeln!(ctx.body, "  store i64 0, ptr {ip}").unwrap();
                let lc = self.next_lbl("lf_c");
                let lb = self.next_lbl("lf_b");
                let lp = self.next_lbl("lf_p");
                let ls = self.next_lbl("lf_s");
                let le = self.next_lbl("lf_e");
                writeln!(ctx.body, "  br label %{lc}").unwrap();
                writeln!(ctx.body, "{lc}:").unwrap();
                let ci = self.next_tmp();
                let c = self.next_tmp();
                writeln!(ctx.body, "  {ci} = load i64, ptr {ip}").unwrap();
                writeln!(ctx.body, "  {c} = icmp slt i64 {ci}, {len}").unwrap();
                writeln!(ctx.body, "  br i1 {c}, label %{lb}, label %{le}").unwrap();
                writeln!(ctx.body, "{lb}:").unwrap();
                let ep = self.next_tmp();
                let ev = self.next_tmp();
                let keep = self.next_tmp();
                let kb = self.next_tmp();
                writeln!(ctx.body, "  {ep} = getelementptr inbounds {elt}, ptr {data}, i64 {ci}").unwrap();
                writeln!(ctx.body, "  {ev} = load {elt}, ptr {ep}").unwrap();
                writeln!(ctx.body, "  {keep} = call i8 {fv}({elt} {ev})").unwrap();
                writeln!(ctx.body, "  {kb} = icmp ne i8 {keep}, 0").unwrap();
                writeln!(ctx.body, "  br i1 {kb}, label %{lp}, label %{ls}").unwrap();
                writeln!(ctx.body, "{lp}:").unwrap();
                writeln!(ctx.body, "  call void @muss_rt_list_push_bytes(ptr {out_lp}, i64 {esz}, ptr {ep})").unwrap();
                writeln!(ctx.body, "  br label %{ls}").unwrap();
                writeln!(ctx.body, "{ls}:").unwrap();
                let ni = self.next_tmp();
                writeln!(ctx.body, "  {ni} = add i64 {ci}, 1").unwrap();
                writeln!(ctx.body, "  store i64 {ni}, ptr {ip}").unwrap();
                writeln!(ctx.body, "  br label %{lc}").unwrap();
                writeln!(ctx.body, "{le}:").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussList, ptr {out_lp}").unwrap();
                (r, lt)
            }
            _ => ("0".to_string(), Type::Void),
        }
    }

    fn emit_set_method(
        &mut self,
        ctx: &mut FnCtx,
        object: &Expr,
        el: &Type,
        field: &str,
        args: &[Expr],
    ) -> (String, Type) {
        let (sv, _) = self.emit_expr(ctx, object);
        match field {
            "add" => {
                let (v, vt) = self.emit_expr(ctx, &args[0]);
                let vc = self.coerce_val(ctx, v, &vt, el);
                let vp = self.spill_to_ptr(ctx, &vc, el);
                writeln!(ctx.body, "  call void @muss_rt_set_add(ptr {sv}, ptr {vp})").unwrap();
                ("0".to_string(), Type::Void)
            }
            "remove" => {
                let (v, vt) = self.emit_expr(ctx, &args[0]);
                let vc = self.coerce_val(ctx, v, &vt, el);
                let vp = self.spill_to_ptr(ctx, &vc, el);
                writeln!(ctx.body, "  call void @muss_rt_set_remove(ptr {sv}, ptr {vp})").unwrap();
                ("0".to_string(), Type::Void)
            }
            "has" | "contains" => {
                let (v, vt) = self.emit_expr(ctx, &args[0]);
                let vc = self.coerce_val(ctx, v, &vt, el);
                let vp = self.spill_to_ptr(ctx, &vc, el);
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call i8 @muss_rt_set_has(ptr {sv}, ptr {vp})").unwrap();
                (r, Type::Bool)
            }
            "len" => {
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call i64 @muss_rt_set_len(ptr {sv})").unwrap();
                (r, Type::Int)
            }
            "is_empty" => {
                let n = self.next_tmp();
                let c = self.next_tmp();
                let z = self.next_tmp();
                writeln!(ctx.body, "  {n} = call i64 @muss_rt_set_len(ptr {sv})").unwrap();
                writeln!(ctx.body, "  {c} = icmp eq i64 {n}, 0").unwrap();
                writeln!(ctx.body, "  {z} = zext i1 {c} to i8").unwrap();
                (z, Type::Bool)
            }
            "clear" => {
                writeln!(ctx.body, "  call void @muss_rt_set_clear(ptr {sv})").unwrap();
                ("0".to_string(), Type::Void)
            }
            "to_list" => {
                let lt = Type::List(Box::new(el.clone()));
                let outp = self.alloca_slot(ctx, &lt, "s2l");
                writeln!(ctx.body, "  call void @muss_rt_set_to_list(ptr {sv}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussList, ptr {outp}").unwrap();
                (r, lt)
            }
            "union" => {
                let (bv, _) = self.emit_expr(ctx, &args[0]);
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call ptr @muss_rt_set_union(ptr {sv}, ptr {bv})").unwrap();
                (r, Type::Set(Box::new(el.clone())))
            }
            "intersect" => {
                let (bv, _) = self.emit_expr(ctx, &args[0]);
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call ptr @muss_rt_set_intersect(ptr {sv}, ptr {bv})").unwrap();
                (r, Type::Set(Box::new(el.clone())))
            }
            _ => ("0".to_string(), Type::Void),
        }
    }

    fn emit_map_method(
        &mut self,
        ctx: &mut FnCtx,
        object: &Expr,
        kt: &Type,
        vt: &Type,
        field: &str,
        args: &[Expr],
    ) -> (String, Type) {
        let (mv, _) = self.emit_expr(ctx, object);
        match field {
            "has" | "contains" => {
                let (k, kty) = self.emit_expr(ctx, &args[0]);
                let kc = self.coerce_val(ctx, k, &kty, kt);
                let kp = self.spill_to_ptr(ctx, &kc, kt);
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call i8 @muss_rt_map_has(ptr {mv}, ptr {kp})").unwrap();
                (r, Type::Bool)
            }
            "get" => {
                let (k, kty) = self.emit_expr(ctx, &args[0]);
                let kc = self.coerce_val(ctx, k, &kty, kt);
                let kp = self.spill_to_ptr(ctx, &kc, kt);
                let outp = self.alloca_slot(ctx, vt, "mget");
                let vlt = llvm_ty(vt);
                writeln!(ctx.body, "  store {vlt} {}, ptr {outp}", self.zero_val(vt)).unwrap();
                writeln!(ctx.body, "  call i8 @muss_rt_map_try_get(ptr {mv}, ptr {kp}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load {vlt}, ptr {outp}").unwrap();
                (r, vt.clone())
            }
            "get_or" => {
                let (k, kty) = self.emit_expr(ctx, &args[0]);
                let (fb, fbt) = self.emit_expr(ctx, &args[1]);
                let kc = self.coerce_val(ctx, k, &kty, kt);
                let fbc = self.coerce_val(ctx, fb, &fbt, vt);
                let kp = self.spill_to_ptr(ctx, &kc, kt);
                let outp = self.spill_to_ptr(ctx, &fbc, vt);
                writeln!(ctx.body, "  call i8 @muss_rt_map_try_get(ptr {mv}, ptr {kp}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load {}, ptr {outp}", llvm_ty(vt)).unwrap();
                (r, vt.clone())
            }
            "set" => {
                let (k, kty) = self.emit_expr(ctx, &args[0]);
                let (v, vty) = self.emit_expr(ctx, &args[1]);
                let kc = self.coerce_val(ctx, k, &kty, kt);
                let vc = self.coerce_val(ctx, v, &vty, vt);
                let kp = self.spill_to_ptr(ctx, &kc, kt);
                let vp = self.spill_to_ptr(ctx, &vc, vt);
                writeln!(ctx.body, "  call void @muss_rt_map_set(ptr {mv}, ptr {kp}, ptr {vp})").unwrap();
                ("0".to_string(), Type::Void)
            }
            "remove" => {
                let (k, kty) = self.emit_expr(ctx, &args[0]);
                let kc = self.coerce_val(ctx, k, &kty, kt);
                let kp = self.spill_to_ptr(ctx, &kc, kt);
                writeln!(ctx.body, "  call void @muss_rt_map_remove(ptr {mv}, ptr {kp})").unwrap();
                ("0".to_string(), Type::Void)
            }
            "len" => {
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call i64 @muss_rt_map_len(ptr {mv})").unwrap();
                (r, Type::Int)
            }
            "clear" => {
                writeln!(ctx.body, "  call void @muss_rt_map_clear(ptr {mv})").unwrap();
                ("0".to_string(), Type::Void)
            }
            "keys" => {
                let lt = Type::List(Box::new(kt.clone()));
                let outp = self.alloca_slot(ctx, &lt, "mkeys");
                writeln!(ctx.body, "  call void @muss_rt_map_keys(ptr {mv}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussList, ptr {outp}").unwrap();
                (r, lt)
            }
            "values" => {
                let lt = Type::List(Box::new(vt.clone()));
                let outp = self.alloca_slot(ctx, &lt, "mvals");
                writeln!(ctx.body, "  call void @muss_rt_map_values(ptr {mv}, ptr {outp})").unwrap();
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = load %MussList, ptr {outp}").unwrap();
                (r, lt)
            }
            _ => ("0".to_string(), Type::Void),
        }
    }

    fn emit_module_call(
        &mut self,
        ctx: &mut FnCtx,
        module: &str,
        func: &str,
        args: &[Expr],
        ret_hint: &Type,
    ) -> (String, Type) {
        let (ret_ty, c_fn) = stdlib::resolve_module_fn(module, func, &[], Span { line: 0, col: 0 })
            .unwrap_or_else(|_| (ret_hint.clone(), "muss_rt_noop"));

        // Direct libm scalar calls for math.*
        if module == "math" {
            let direct = matches!(
                func,
                "sqrt" | "pow" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "atan2"
                    | "hypot" | "floor" | "ceil" | "round" | "log" | "log2" | "log10" | "exp" | "abs"
            );
            if direct {
                let mut cargs = Vec::new();
                for a in args {
                    let (v, t) = self.emit_expr(ctx, a);
                    let vc = self.coerce_val(ctx, v, &t, &Type::Float);
                    cargs.push(format!("double {vc}"));
                }
                let r = self.next_tmp();
                writeln!(ctx.body, "  {r} = call double @{c_fn}({})", cargs.join(", ")).unwrap();
                return (r, Type::Float);
            }
        }

        let rt_sym = match (module, func) {
            ("str", f) => format!("@muss_rt_str_{f}"),
            ("encoding", f) => format!("@muss_rt_enc_{f}"),
            ("sys", "args") => "@muss_rt_sys_args".to_string(),
            ("sys", "env") => "@muss_rt_os_env".to_string(),
            ("sys", "cwd") => "@muss_rt_os_cwd".to_string(),
            ("sys", "exec") => "@muss_rt_os_exec".to_string(),
            ("sys", "exit") => "@muss_rt_os_exit".to_string(),
            ("sys", "os_name") => "@muss_rt_os_name".to_string(),
            ("sys", "cpu_count") => "@muss_rt_os_cpu_count".to_string(),
            ("os", "args") => "@muss_rt_sys_args".to_string(),
            (m, f) => format!("@muss_rt_{m}_{f}"),
        };

        let mut cargs = Vec::new();
        for a in args {
            let (v, t) = self.emit_expr(ctx, a);
            match t {
                Type::Int | Type::Enum(_) => cargs.push(format!("i64 {v}")),
                Type::Float => cargs.push(format!("double {v}")),
                Type::Bool => cargs.push(format!("i8 {v}")),
                Type::Str => {
                    let sp = self.spill_to_ptr(ctx, &v, &Type::Str);
                    cargs.push(format!("ptr {sp}"));
                }
                Type::List(_) => {
                    let lp = self.spill_to_ptr(ctx, &v, &t);
                    cargs.push(format!("ptr {lp}"));
                }
                Type::Map(_, _) | Type::Set(_) => cargs.push(format!("ptr {v}")),
                _ => {
                    let p = self.spill_to_ptr(ctx, &v, &t);
                    cargs.push(format!("ptr {p}"));
                }
            }
        }

        if is_agg_or_str(&ret_ty) {
            let outp = self.alloca_slot(ctx, &ret_ty, "mret");
            cargs.push(format!("ptr {outp}"));
            writeln!(ctx.body, "  call void {rt_sym}({})", cargs.join(", ")).unwrap();
            let r = self.next_tmp();
            writeln!(ctx.body, "  {r} = load {}, ptr {outp}", llvm_ty(&ret_ty)).unwrap();
            (r, ret_ty)
        } else if ret_ty == Type::Void || ret_ty == Type::NoneType {
            writeln!(ctx.body, "  call void {rt_sym}({})", cargs.join(", ")).unwrap();
            ("0".to_string(), Type::Void)
        } else {
            let r = self.next_tmp();
            writeln!(ctx.body, "  {r} = call {} {rt_sym}({})", llvm_ty(&ret_ty), cargs.join(", ")).unwrap();
            (r, ret_ty)
        }
    }
}

/* ============ Reduction Scanner (shared semantics with C backend) ============ */
fn find_parallel_reductions(stmts: &[Stmt], loop_var: &str) -> Vec<(&'static str, String)> {
    let mut locals: HashSet<String> = HashSet::new();
    locals.insert(loop_var.to_string());
    let mut reds: HashMap<String, &'static str> = HashMap::new();
    scan_reductions(stmts, &mut locals, &mut reds);
    let mut out: Vec<(&'static str, String)> = reds.into_iter().map(|(k, op)| (op, k)).collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

fn scan_reductions(
    stmts: &[Stmt],
    locals: &mut HashSet<String>,
    reds: &mut HashMap<String, &'static str>,
) {
    for s in stmts {
        match s {
            Stmt::Assign { target: AssignTarget::Var(name), op, .. } => {
                if *op == AssignOp::Set {
                    locals.insert(name.clone());
                } else if !locals.contains(name) {
                    match op {
                        AssignOp::Add => { reds.entry(name.clone()).or_insert("+"); }
                        AssignOp::Mul => { reds.entry(name.clone()).or_insert("*"); }
                        _ => {}
                    }
                }
            }
            Stmt::If { then_body, elifs, else_body, .. } => {
                let mut l1 = locals.clone();
                scan_reductions(then_body, &mut l1, reds);
                for (_, b) in elifs {
                    let mut l2 = locals.clone();
                    scan_reductions(b, &mut l2, reds);
                }
                let mut l3 = locals.clone();
                scan_reductions(else_body, &mut l3, reds);
            }
            Stmt::OverboostBlock { body, .. } => scan_reductions(body, locals, reds),
            Stmt::Match { arms, .. } => {
                for a in arms {
                    let mut la = locals.clone();
                    scan_reductions(&a.body, &mut la, reds);
                }
            }
            _ => {}
        }
    }
}

const LLVM_RT_DECLS: &str = r#"; === LLVM Intrinsics ===
declare i1 @llvm.expect.i1(i1, i1)
declare void @llvm.assume(i1)
declare void @llvm.prefetch.p0(ptr, i32, i32, i32)

; === libm ===
declare double @sqrt(double)
declare double @pow(double, double)
declare double @sin(double)
declare double @cos(double)
declare double @tan(double)
declare double @asin(double)
declare double @acos(double)
declare double @atan(double)
declare double @atan2(double, double)
declare double @hypot(double, double)
declare double @floor(double)
declare double @ceil(double)
declare double @round(double)
declare double @log(double)
declare double @log2(double)
declare double @log10(double)
declare double @exp(double)
declare double @fabs(double)

; === Muss Native Runtime (Scalar / Pointer-Only ABI) ===
declare void @muss_rt_init(i32, ptr)
declare void @muss_rt_panic(ptr)
declare void @muss_rt_assert(i8, ptr)
declare void @muss_rt_print_i64(i64)
declare void @muss_rt_print_f64(double)
declare void @muss_rt_print_bool(i8)
declare void @muss_rt_print_str(ptr)
declare void @muss_rt_print_space()
declare void @muss_rt_print_nl()
declare void @muss_rt_eprint_i64(i64)
declare void @muss_rt_eprint_f64(double)
declare void @muss_rt_eprint_bool(i8)
declare void @muss_rt_eprint_str(ptr)
declare void @muss_rt_eprint_space()
declare void @muss_rt_eprint_nl()
declare void @muss_rt_input(ptr, ptr)

declare i64 @muss_rt_try_call(ptr, ptr)
declare void @muss_rt_raise(ptr)
declare void @muss_rt_last_err(ptr)
declare i64 @muss_rt_parallel_for(i64, i64, i64, ptr, ptr)

declare void @muss_rt_str_copy(ptr, ptr)
declare void @muss_rt_str_concat(ptr, ptr, ptr)
declare i8 @muss_rt_str_eq(ptr, ptr)
declare i64 @muss_rt_str_cmp(ptr, ptr)
declare void @muss_rt_str_char_at(ptr, i64, ptr)
declare void @muss_rt_str_slice(ptr, i64, i64, ptr)
declare void @muss_rt_str_upper(ptr, ptr)
declare void @muss_rt_str_lower(ptr, ptr)
declare void @muss_rt_str_trim(ptr, ptr)
declare void @muss_rt_str_reverse(ptr, ptr)
declare void @muss_rt_str_replace(ptr, ptr, ptr, ptr)
declare void @muss_rt_str_repeat(ptr, i64, ptr)
declare i8 @muss_rt_str_contains(ptr, ptr)
declare i8 @muss_rt_str_starts_with(ptr, ptr)
declare i8 @muss_rt_str_ends_with(ptr, ptr)
declare i64 @muss_rt_str_index_of(ptr, ptr)
declare i64 @muss_rt_str_len(ptr)
declare void @muss_rt_str_split(ptr, ptr, ptr)
declare void @muss_rt_str_join(ptr, ptr, ptr)

declare void @muss_rt_i64_to_str(i64, ptr)
declare void @muss_rt_f64_to_str(double, ptr)
declare void @muss_rt_bool_to_str(i8, ptr)
declare i64 @muss_rt_str_to_i64(ptr)
declare double @muss_rt_str_to_f64(ptr)
declare void @muss_rt_chr(i64, ptr)
declare i64 @muss_rt_ord(ptr)
declare void @muss_rt_hex(i64, ptr)
declare void @muss_rt_bin(i64, ptr)
declare i64 @muss_rt_pow_i64(i64, i64)
declare i64 @muss_rt_floordiv_i64(i64, i64)
declare i64 @muss_rt_mod_i64(i64, i64)

declare void @muss_rt_list_new(ptr, i64, i64)
declare void @muss_rt_list_reserve(ptr, i64, i64)
declare void @muss_rt_list_push_bytes(ptr, i64, ptr)
declare i64 @muss_rt_list_norm_idx(ptr, i64)
declare void @muss_rt_list_slice(ptr, i64, i64, i64, ptr)
declare void @muss_rt_list_reverse(ptr, i64)
declare void @muss_rt_list_reversed(ptr, i64, ptr)
declare void @muss_rt_list_sort_i64(ptr)
declare void @muss_rt_list_sorted_i64(ptr, ptr)
declare void @muss_rt_list_sort_f64(ptr)
declare void @muss_rt_list_sorted_f64(ptr, ptr)
declare void @muss_rt_list_sort_str(ptr)
declare void @muss_rt_list_sorted_str(ptr, ptr)
declare i8 @muss_rt_list_contains_bytes(ptr, i64, ptr)
declare i8 @muss_rt_list_contains_str(ptr, ptr)
declare void @muss_rt_list_format_i64(ptr, ptr)
declare void @muss_rt_list_format_f64(ptr, ptr)
declare void @muss_rt_list_format_bool(ptr, ptr)
declare void @muss_rt_list_format_str(ptr, ptr)

declare ptr @muss_rt_map_new(i32, i64, i64, i64)
declare void @muss_rt_map_set(ptr, ptr, ptr)
declare ptr @muss_rt_map_get_ptr(ptr, ptr)
declare i8 @muss_rt_map_try_get(ptr, ptr, ptr)
declare i8 @muss_rt_map_has(ptr, ptr)
declare void @muss_rt_map_remove(ptr, ptr)
declare i64 @muss_rt_map_len(ptr)
declare i64 @muss_rt_map_cap(ptr)
declare i8 @muss_rt_map_slot_used(ptr, i64)
declare ptr @muss_rt_map_slot_key(ptr, i64)
declare ptr @muss_rt_map_slot_val(ptr, i64)
declare void @muss_rt_map_clear(ptr)
declare void @muss_rt_map_keys(ptr, ptr)
declare void @muss_rt_map_values(ptr, ptr)

declare ptr @muss_rt_set_new(i32, i64, i64)
declare void @muss_rt_set_add(ptr, ptr)
declare i8 @muss_rt_set_has(ptr, ptr)
declare void @muss_rt_set_remove(ptr, ptr)
declare i64 @muss_rt_set_len(ptr)
declare i64 @muss_rt_set_cap(ptr)
declare i8 @muss_rt_set_slot_used(ptr, i64)
declare ptr @muss_rt_set_slot_elem(ptr, i64)
declare void @muss_rt_set_clear(ptr)
declare void @muss_rt_set_to_list(ptr, ptr)
declare ptr @muss_rt_set_union(ptr, ptr)
declare ptr @muss_rt_set_intersect(ptr, ptr)

declare double @muss_rt_math_clamp(double, double, double)
declare double @muss_rt_math_lerp(double, double, double)
declare double @muss_rt_math_degrees(double)
declare double @muss_rt_math_radians(double)
declare double @muss_rt_math_sign(double)
declare i8 @muss_rt_math_is_nan(double)
declare i8 @muss_rt_math_is_inf(double)
declare i64 @muss_rt_math_gcd(i64, i64)
declare i64 @muss_rt_math_lcm(i64, i64)
declare i8 @muss_rt_math_is_prime(i64)

declare void @muss_rt_io_read_line(ptr)
declare void @muss_rt_io_write(ptr)
declare void @muss_rt_io_writeln(ptr)
declare void @muss_rt_io_eprintln(ptr)
declare void @muss_rt_io_flush()

declare void @muss_rt_fs_read_file(ptr, ptr)
declare i8 @muss_rt_fs_write_file(ptr, ptr)
declare i8 @muss_rt_fs_append_file(ptr, ptr)
declare i8 @muss_rt_fs_exists(ptr)
declare i8 @muss_rt_fs_is_file(ptr)
declare i8 @muss_rt_fs_remove_file(ptr)
declare void @muss_rt_fs_list_dir(ptr, ptr)
declare i8 @muss_rt_fs_mkdir(ptr)
declare i8 @muss_rt_fs_mkdir_all(ptr)
declare i8 @muss_rt_fs_rmdir(ptr)
declare i8 @muss_rt_fs_rename(ptr, ptr)
declare i8 @muss_rt_fs_is_dir(ptr)
declare i64 @muss_rt_fs_file_size(ptr)
declare i8 @muss_rt_fs_copy_file(ptr, ptr)
declare void @muss_rt_fs_read_lines(ptr, ptr)
declare i8 @muss_rt_fs_write_lines(ptr, ptr)

declare void @muss_rt_path_join(ptr, ptr, ptr)
declare void @muss_rt_path_basename(ptr, ptr)
declare void @muss_rt_path_dirname(ptr, ptr)
declare void @muss_rt_path_ext(ptr, ptr)
declare void @muss_rt_path_stem(ptr, ptr)
declare i8 @muss_rt_path_is_abs(ptr)
declare void @muss_rt_path_normalize(ptr, ptr)
declare void @muss_rt_path_to_posix(ptr, ptr)
declare void @muss_rt_path_with_ext(ptr, ptr, ptr)

declare void @muss_rt_os_name(ptr)
declare void @muss_rt_os_arch(ptr)
declare i8 @muss_rt_os_is_windows()
declare i8 @muss_rt_os_is_macos()
declare i8 @muss_rt_os_is_linux()
declare i8 @muss_rt_os_is_unix()
declare void @muss_rt_os_path_sep(ptr)
declare void @muss_rt_os_line_ending(ptr)
declare i64 @muss_rt_os_pid()
declare i64 @muss_rt_os_cpu_count()
declare void @muss_rt_os_cwd(ptr)
declare i8 @muss_rt_os_chdir(ptr)
declare void @muss_rt_os_home_dir(ptr)
declare void @muss_rt_os_temp_dir(ptr)
declare void @muss_rt_os_env(ptr, ptr)
declare void @muss_rt_os_env_or(ptr, ptr, ptr)
declare i8 @muss_rt_os_set_env(ptr, ptr)
declare i64 @muss_rt_os_exec(ptr)
declare void @muss_rt_os_exec_output(ptr, ptr)
declare void @muss_rt_os_exit(i64)
declare void @muss_rt_sys_args(ptr)

declare void @muss_rt_crypto_sha256(ptr, ptr)
declare i64 @muss_rt_crypto_crc32(ptr)
declare i64 @muss_rt_crypto_fnv1a(ptr)
declare void @muss_rt_crypto_uuid4(ptr)
declare void @muss_rt_crypto_random_hex(i64, ptr)

declare void @muss_rt_enc_base64_encode(ptr, ptr)
declare void @muss_rt_enc_base64_decode(ptr, ptr)
declare void @muss_rt_enc_hex_encode(ptr, ptr)
declare void @muss_rt_enc_hex_decode(ptr, ptr)
declare void @muss_rt_enc_url_encode(ptr, ptr)
declare void @muss_rt_enc_url_decode(ptr, ptr)

declare i8 @muss_rt_term_enable_ansi()
declare i8 @muss_rt_term_is_tty()
declare void @muss_rt_term_red(ptr, ptr)
declare void @muss_rt_term_green(ptr, ptr)
declare void @muss_rt_term_yellow(ptr, ptr)
declare void @muss_rt_term_blue(ptr, ptr)
declare void @muss_rt_term_magenta(ptr, ptr)
declare void @muss_rt_term_cyan(ptr, ptr)
declare void @muss_rt_term_gray(ptr, ptr)
declare void @muss_rt_term_bold(ptr, ptr)
declare void @muss_rt_term_dim(ptr, ptr)
declare void @muss_rt_term_underline(ptr, ptr)
declare void @muss_rt_term_strip_ansi(ptr, ptr)

declare void @muss_rt_csv_parse_line(ptr, ptr)
declare void @muss_rt_csv_stringify_line(ptr, ptr)

declare void @muss_rt_json_escape(ptr, ptr)
declare i8 @muss_rt_json_is_valid(ptr)
declare void @muss_rt_json_get(ptr, ptr, ptr)
declare ptr @muss_rt_json_parse_map(ptr)
declare void @muss_rt_json_stringify_map(ptr, ptr)
declare void @muss_rt_json_stringify_list_int(ptr, ptr)
declare void @muss_rt_json_stringify_list_str(ptr, ptr)

declare double @muss_rt_time_now_ms()
declare double @muss_rt_time_now_us()
declare i64 @muss_rt_time_now_ns()
declare i64 @muss_rt_time_epoch_sec()
declare void @muss_rt_time_iso_utc(ptr)
declare void @muss_rt_time_format_duration(double, ptr)
declare void @muss_rt_time_sleep_ms(i64)

declare void @muss_rt_rand_seed(i64)
declare i64 @muss_rt_rand_int_range(i64, i64)
declare double @muss_rt_rand_float01()
declare i8 @muss_rt_rand_chance(double)

declare i64 @muss_rt_boost_sum_int(ptr)
declare double @muss_rt_boost_sum_float(ptr)
declare double @muss_rt_boost_dot(ptr, ptr)
declare void @muss_rt_boost_scale(ptr, double, ptr)
declare void @muss_rt_boost_fill_int(i64, i64, ptr)
declare void @muss_rt_boost_fill_float(i64, double, ptr)
declare void @muss_rt_boost_range_list(i64, i64, ptr)
declare void @muss_rt_boost_add_vec(ptr, ptr, ptr)
declare void @muss_rt_boost_mul_vec(ptr, ptr, ptr)
declare void @muss_rt_boost_fma_vec(ptr, ptr, ptr, ptr)
declare double @muss_rt_boost_norm(ptr)
declare double @muss_rt_boost_min_float(ptr)
declare double @muss_rt_boost_max_float(ptr)
declare i64 @muss_rt_boost_min_int(ptr)
declare i64 @muss_rt_boost_max_int(ptr)
declare void @muss_rt_boost_matmul(ptr, ptr, i64, ptr)
declare i64 @muss_rt_boost_threads()
"#;
