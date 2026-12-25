use crate::ast::*;
use crate::optimize::OptLevel;
use crate::runtime;
use crate::stdlib;
use crate::types::{Type, TypeInfo};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

pub struct ShardedC {
    pub header: String,
    pub units: Vec<(String, String)>, // (unit_filename, c_source)
}

pub fn generate_c(program: &Program, info: &TypeInfo, level: OptLevel) -> String {
    let mut cg = Codegen {
        out: String::with_capacity(16 * 1024),
        info,
        level,
        sharded: false,
        tmp_counter: 0,
        declared_locals: HashSet::new(),
        nonneg_vars: HashSet::new(),
        current_fn: None,
        current_fn_tco: false,
        current_struct: None,
        current_self_mut: false,
        in_overboost_region: level.is_overboost(),
        local_types: HashMap::new(),
        deferred_stmts: Vec::new(),
    };

    cg.emit_header(false);
    cg.emit_structs_and_containers(program);
    cg.emit_globals(false);
    cg.emit_fn_forward_decls(program, false);
    cg.emit_struct_methods(program, None);
    cg.emit_functions(program, None);
    cg.emit_top_level_and_main(program);

    cg.out
}

pub fn count_shardable_units(program: &Program) -> usize {
    let mut n = 0usize;
    for item in &program.items {
        match item {
            Item::Fn(fd) if !fd.is_inline => n += 1,
            Item::Struct(sd) => n += sd.methods.len(),
            _ => {}
        }
    }
    n
}

pub fn generate_sharded_c(
    program: &Program,
    info: &TypeInfo,
    level: OptLevel,
    max_shards: usize,
) -> ShardedC {
    // 1. Collect all shardable items: (is_method, owner_name, fn_def)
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

    // 2. Build common header
    let mut hdr = Codegen {
        out: String::with_capacity(16 * 1024),
        info,
        level,
        sharded: true,
        tmp_counter: 0,
        declared_locals: HashSet::new(),
        nonneg_vars: HashSet::new(),
        current_fn: None,
        current_fn_tco: false,
        current_struct: None,
        current_self_mut: false,
        in_overboost_region: level.is_overboost(),
        local_types: HashMap::new(),
        deferred_stmts: Vec::new(),
    };
    hdr.out.push_str("#pragma once\n");
    hdr.emit_header(true);
    hdr.emit_structs_and_containers(program);
    hdr.emit_globals(true);
    hdr.emit_fn_forward_decls(program, true);
    // Emit @inline functions directly in header as static inline so every shard can inline them!
    hdr.out.push_str("\n/* ============ Header Inline Functions ============ */\n");
    for item in &program.items {
        if let Item::Fn(fd) = item {
            if fd.is_inline {
                hdr.emit_single_fn(fd);
            }
        }
    }
    let header = hdr.out;

    // 3. Partition non-inline functions & methods round-robin across k shards
    let mut buckets: Vec<Vec<(Option<String>, &FnDef)>> = vec![Vec::new(); k];
    for (idx, entry) in shard_items.into_iter().enumerate() {
        buckets[idx % k].push(entry);
    }

    let mut units = Vec::with_capacity(k + 1);
    for (si, bucket) in buckets.into_iter().enumerate() {
        if bucket.is_empty() {
            continue;
        }
        let mut cg = Codegen {
            out: String::with_capacity(4 * 1024),
            info,
            level,
            sharded: true,
            tmp_counter: si * 10000,
            declared_locals: HashSet::new(),
            nonneg_vars: HashSet::new(),
            current_fn: None,
            current_fn_tco: false,
            current_struct: None,
            current_self_mut: false,
            in_overboost_region: level.is_overboost(),
            local_types: HashMap::new(),
            deferred_stmts: Vec::new(),
        };
        cg.out.push_str("#include \"muss_common.h\"\n\n");
        for (owner, fd) in bucket {
            if let Some(sname) = owner {
                let sd_opt = program.items.iter().find_map(|it| match it {
                    Item::Struct(sd) if sd.name == sname => Some(sd),
                    _ => None,
                });
                if let Some(sd) = sd_opt {
                    cg.emit_single_method(sd, fd);
                }
            } else {
                cg.emit_single_fn(fd);
            }
        }
        units.push((format!("unit_{}.c", si), cg.out));
    }

    // 4. Emit main unit with shared runtime state + global definitions + entrypoint
    let mut main_cg = Codegen {
        out: String::with_capacity(4 * 1024),
        info,
        level,
        sharded: true,
        tmp_counter: 900_000,
        declared_locals: HashSet::new(),
        nonneg_vars: HashSet::new(),
        current_fn: None,
        current_fn_tco: false,
        current_struct: None,
        current_self_mut: false,
        in_overboost_region: level.is_overboost(),
        local_types: HashMap::new(),
        deferred_stmts: Vec::new(),
    };
    main_cg.out.push_str("#include \"muss_common.h\"\n");
    main_cg.out.push_str(runtime::MUSS_SHARED_STATE_DEF);
    main_cg.out.push_str("\n/* ============ Global Definitions ============ */\n");
    for gname in &info.global_order {
        if let Some(ty) = info.global_vars.get(gname) {
            if ty.is_concrete() && !matches!(ty, Type::Void | Type::Module(_)) {
                writeln!(main_cg.out, "{} mv_{};", ty.c_type(), gname).unwrap();
            }
        }
    }
    main_cg.emit_top_level_and_main(program);
    units.push(("unit_main.c".to_string(), main_cg.out));

    ShardedC { header, units }
}

struct Codegen<'a> {
    out: String,
    info: &'a TypeInfo,
    level: OptLevel,
    sharded: bool,
    tmp_counter: usize,
    declared_locals: HashSet<String>,
    nonneg_vars: HashSet<String>,
    current_fn: Option<String>,
    current_fn_tco: bool,
    current_struct: Option<String>,
    current_self_mut: bool,
    in_overboost_region: bool,
    local_types: HashMap<String, Type>,
    deferred_stmts: Vec<Stmt>,
}

impl<'a> Codegen<'a> {
    fn next_tmp(&mut self) -> String {
        self.tmp_counter += 1;
        format!("_muss_t{}", self.tmp_counter)
    }

    fn emit_header(&mut self, sharded: bool) {
        if sharded {
            self.out.push_str("#define MUSS_SHARDED 1\n");
        }
        if self.level.is_overboost() {
            self.out.push_str("#define MUSS_OVERBOOST 1\n");
        }
        if self.level == OptLevel::Ultra {
            self.out.push_str("#define MUSS_ULTRA 1\n");
        }
        self.out.push_str(runtime::MUSS_RUNTIME_HEADER);
        self.out.push('\n');
    }

    fn emit_structs_and_containers(&mut self, program: &Program) {
        // 0. Enum definitions
        for item in &program.items {
            if let Item::Enum(ed) = item {
                writeln!(self.out, "typedef enum {{").unwrap();
                for (i, v) in ed.variants.iter().enumerate() {
                    writeln!(self.out, "    mev_{}_{} = {},", ed.name, v, i).unwrap();
                }
                writeln!(self.out, "}} me_{};", ed.name).unwrap();
                writeln!(
                    self.out,
                    "static inline MussStr me_{}_to_str(me_{} v) {{",
                    ed.name, ed.name
                )
                .unwrap();
                self.out.push_str("    switch (v) {\n");
                for v in &ed.variants {
                    writeln!(
                        self.out,
                        "        case mev_{}_{}: return muss_str_lit(\"{}\", {});",
                        ed.name,
                        v,
                        escape_c_str(&format!("{}.{}", ed.name, v)),
                        ed.name.len() + 1 + v.len()
                    )
                    .unwrap();
                }
                writeln!(
                    self.out,
                    "        default: return muss_str_lit(\"{}\", {});\n    }}\n}}",
                    escape_c_str(&ed.name),
                    ed.name.len()
                )
                .unwrap();
            }
        }

        // 1. Struct forward declarations
        for item in &program.items {
            if let Item::Struct(sd) = item {
                writeln!(self.out, "typedef struct ms_{} ms_{};", sd.name, sd.name).unwrap();
            }
        }

        // 2. Determine all required container types
        let mut lists: BTreeSet<Type> = self.info.used_list_types.clone();
        lists.insert(Type::Str);
        lists.insert(Type::Int);
        lists.insert(Type::Float);
        for (k, _) in &self.info.used_map_types {
            lists.insert(k.clone());
        }
        for t in &self.info.used_set_types {
            lists.insert(t.clone());
        }

        let mut emitted_lists: BTreeSet<Type> = BTreeSet::new();
        for ty in [Type::Int, Type::Float, Type::Bool, Type::Str] {
            if lists.contains(&ty) {
                self.out.push_str(&runtime::emit_list_type(&ty));
                emitted_lists.insert(ty);
            }
        }

        self.out.push_str(runtime::MUSS_RUNTIME_STR_SPLIT_AND_SYS);
        self.out.push_str(runtime::MUSS_RUNTIME_BOOST);

        // Emit map types before structs so structs can contain `map[K, V]` fields!
        let mut maps: Vec<(Type, Type)> = self.info.used_map_types.iter().cloned().collect();
        if self.info.used_modules.contains("json")
            && !maps.contains(&(Type::Str, Type::Str))
        {
            maps.push((Type::Str, Type::Str));
        }
        let mut prim_maps = Vec::new();
        let mut other_maps = Vec::new();
        for (k, v) in maps {
            if matches!(k, Type::Int | Type::Float | Type::Bool | Type::Str)
                && matches!(v, Type::Int | Type::Float | Type::Bool | Type::Str)
            {
                prim_maps.push((k, v));
            } else {
                other_maps.push((k, v));
            }
        }
        for (k, v) in prim_maps {
            self.out.push_str(&runtime::emit_map_type(&k, &v));
        }

        // Emit struct definitions with optional @align / @packed attributes
        for item in &program.items {
            if let Item::Struct(sd) = item {
                let mut attrs = Vec::new();
                if let Some(a) = sd.align {
                    attrs.push(format!("aligned({})", a));
                }
                if sd.is_packed {
                    attrs.push("packed".to_string());
                }
                let attr_str = if attrs.is_empty() {
                    String::new()
                } else {
                    format!(" __attribute__(({}))", attrs.join(", "))
                };
                writeln!(self.out, "struct{} ms_{} {{", attr_str, sd.name).unwrap();
                let sinfo = &self.info.structs[&sd.name];
                if sinfo.fields.is_empty() {
                    self.out.push_str("    int64_t _empty;\n");
                } else {
                    for (fname, fty) in &sinfo.fields {
                        writeln!(self.out, "    {} mfld_{};", fty.c_type(), fname).unwrap();
                    }
                }
                self.out.push_str("};\n");

                if sd.has_eq {
                    writeln!(
                        self.out,
                        "static inline bool ms_{}_eq(ms_{} a, ms_{} b) {{",
                        sd.name, sd.name, sd.name
                    )
                    .unwrap();
                    let mut conds = Vec::new();
                    for (fname, fty) in &sinfo.fields {
                        let cmp = match fty {
                            Type::Str => format!("muss_str_eq(a.mfld_{}, b.mfld_{})", fname, fname),
                            Type::Struct(sn) => {
                                format!("ms_{}_eq(a.mfld_{}, b.mfld_{})", sn, fname, fname)
                            }
                            _ => format!("(a.mfld_{} == b.mfld_{})", fname, fname),
                        };
                        conds.push(cmp);
                    }
                    if conds.is_empty() {
                        self.out.push_str("    return true;\n}\n");
                    } else {
                        writeln!(self.out, "    return {};\n}}", conds.join(" && ")).unwrap();
                    }
                }
            }
        }

        // Emit optionals, tuples, sets, remaining lists, maps ordered by nesting depth
        let mut opts: Vec<Type> = self.info.used_opt_types.iter().cloned().collect();
        opts.sort_by_key(type_depth);
        for ty in opts {
            self.out.push_str(&runtime::emit_opt_type(&ty));
        }

        let mut tuples: Vec<Vec<Type>> = self.info.used_tuple_types.iter().cloned().collect();
        tuples.sort_by_key(|ts| ts.iter().map(type_depth).max().unwrap_or(0));
        for ts in tuples {
            self.out.push_str(&runtime::emit_tuple_type(&ts));
        }

        let mut sets: Vec<Type> = self.info.used_set_types.iter().cloned().collect();
        sets.sort_by_key(type_depth);
        for ty in sets {
            self.out.push_str(&runtime::emit_set_type(&ty));
        }

        let mut remaining: Vec<Type> = lists
            .into_iter()
            .filter(|t| !emitted_lists.contains(t))
            .collect();
        remaining.sort_by_key(type_depth);
        for ty in remaining {
            self.out.push_str(&runtime::emit_list_type(&ty));
        }

        for (k, v) in other_maps {
            self.out.push_str(&runtime::emit_map_type(&k, &v));
        }

        if self.info.used_modules.contains("json") {
            self.out.push_str(runtime::MUSS_RUNTIME_JSON);
        }

        // Function pointer typedefs (after all value/container types are declared!)
        for (ps, ret) in &self.info.used_fn_types {
            self.out.push_str(&runtime::emit_fn_typedef(ps, ret));
        }

        // Emit lifted lambdas as static inline C functions so every shard can call them
        if !self.info.lambdas.is_empty() {
            self.out.push_str("\n/* ============ Lambdas ============ */\n");
            let lambdas = self.info.lambdas.clone();
            for lam in lambdas {
                let pstr = if lam.params.is_empty() {
                    "void".to_string()
                } else {
                    lam.params
                        .iter()
                        .map(|(n, t)| format!("{} mv_{}", t.c_type(), n))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let prev_locals = std::mem::take(&mut self.declared_locals);
                let prev_types = std::mem::take(&mut self.local_types);
                for (n, t) in &lam.params {
                    self.declared_locals.insert(n.clone());
                    self.local_types.insert(n.clone(), t.clone());
                }
                let body_c = self.emit_expr(&lam.body);
                self.declared_locals = prev_locals;
                self.local_types = prev_types;
                if lam.ret == Type::Void {
                    writeln!(
                        self.out,
                        "static inline void _muss_lam_{}({}) {{ {}; }}",
                        lam.expr_id, pstr, body_c
                    )
                    .unwrap();
                } else {
                    writeln!(
                        self.out,
                        "static inline {} _muss_lam_{}({}) {{ return {}; }}",
                        lam.ret.c_type(),
                        lam.expr_id,
                        pstr,
                        body_c
                    )
                    .unwrap();
                }
            }
        }
    }

    fn emit_globals(&mut self, is_extern: bool) {
        self.out.push_str("\n/* ============ Globals ============ */\n");
        let kw = if is_extern { "extern" } else { "static" };
        for gname in &self.info.global_order {
            if let Some(ty) = self.info.global_vars.get(gname) {
                if ty.is_concrete() && !matches!(ty, Type::Void | Type::Module(_)) {
                    writeln!(self.out, "{} {} mv_{};", kw, ty.c_type(), gname).unwrap();
                }
            }
        }
    }

    fn emit_fn_forward_decls(&mut self, program: &Program, sharded: bool) {
        self.out.push_str("\n/* ============ Declarations ============ */\n");
        let link = if sharded { "" } else { "static " };
        for item in &program.items {
            match item {
                Item::Struct(sd) => {
                    let sinfo = &self.info.structs[&sd.name];
                    for m in &sd.methods {
                        let sig = &sinfo.methods[&m.name];
                        let params = self.format_method_params(sd, sig);
                        let attr = self.method_attr(sd, m);
                        writeln!(
                            self.out,
                            "{}{}{} mm_{}_{}({});",
                            attr,
                            link,
                            sig.ret.c_type(),
                            sd.name,
                            m.name,
                            params
                        )
                        .unwrap();
                    }
                }
                Item::Fn(fd) => {
                    let sig = &self.info.fns[&fd.name];
                    let params = self.format_fn_params(sig);
                    let attr = self.fn_attr(fd, sharded);
                    writeln!(
                        self.out,
                        "{} {} mf_{}({});",
                        attr,
                        sig.ret.c_type(),
                        fd.name,
                        params
                    )
                    .unwrap();
                }
                _ => {}
            }
        }
    }

    fn method_attr(&self, sd: &StructDef, m: &FnDef) -> String {
        let mut attrs = Vec::new();
        if m.is_pure {
            attrs.push("pure");
        }
        if m.is_hot || m.is_overboost || sd.is_overboost || self.level.is_overboost() {
            attrs.push("hot");
        }
        if attrs.is_empty() {
            String::new()
        } else {
            format!("__attribute__(({})) ", attrs.join(", "))
        }
    }

    fn fn_attr(&self, fd: &FnDef, sharded: bool) -> String {
        if fd.is_inline {
            return "static inline __attribute__((always_inline))".to_string();
        }
        let mut attrs = Vec::new();
        if fd.is_pure {
            attrs.push("pure");
        }
        if fd.is_hot || fd.is_overboost || self.level.is_overboost() {
            attrs.push("hot");
        }
        let link = if sharded { "" } else { "static" };
        if attrs.is_empty() {
            if link.is_empty() {
                String::new()
            } else {
                link.to_string()
            }
        } else if link.is_empty() {
            format!("__attribute__(({}))", attrs.join(", "))
        } else {
            format!("__attribute__(({})) {}", attrs.join(", "), link)
        }
    }

    fn format_fn_params(&self, sig: &crate::types::FnSig) -> String {
        if sig.params.is_empty() {
            return "void".to_string();
        }
        sig.params
            .iter()
            .map(|(n, t, _)| format!("{} mv_{}", t.c_type(), n))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn format_method_params(&self, sd: &StructDef, sig: &crate::types::FnSig) -> String {
        let mut parts = Vec::new();
        for (n, t, is_mut) in &sig.params {
            if n == "self" {
                if *is_mut {
                    parts.push(format!("ms_{}* mv_self", sd.name));
                } else {
                    parts.push(format!("ms_{} mv_self", sd.name));
                }
            } else {
                parts.push(format!("{} mv_{}", t.c_type(), n));
            }
        }
        if parts.is_empty() {
            "void".to_string()
        } else {
            parts.join(", ")
        }
    }

    fn emit_struct_methods(&mut self, program: &Program, _filter: Option<&HashSet<String>>) {
        self.out.push_str("\n/* ============ Struct Methods ============ */\n");
        for item in &program.items {
            if let Item::Struct(sd) = item {
                for m in &sd.methods {
                    self.emit_single_method(sd, m);
                }
            }
        }
    }

    fn emit_single_method(&mut self, sd: &StructDef, m: &FnDef) {
        let sinfo = &self.info.structs[&sd.name];
        let sig = &sinfo.methods[&m.name];
        let params = self.format_method_params(sd, sig);
        let link = if self.sharded { "" } else { "static " };
        let attr = self.method_attr(sd, m);
        writeln!(
            self.out,
            "{}{}{} mm_{}_{}({}) {{",
            attr,
            link,
            sig.ret.c_type(),
            sd.name,
            m.name,
            params
        )
        .unwrap();
        self.current_fn = Some(format!("{}::{}", sd.name, m.name));
        self.current_fn_tco = false;
        self.current_struct = Some(sd.name.clone());
        self.current_self_mut = sig.self_mut;
        let prev_ob = self.in_overboost_region;
        if m.is_overboost || sd.is_overboost {
            self.in_overboost_region = true;
        }
        self.declared_locals.clear();
        self.nonneg_vars.clear();
        self.local_types.clear();
        self.deferred_stmts.clear();
        for (pname, pty, _) in &sig.params {
            self.declared_locals.insert(pname.clone());
            self.local_types.insert(pname.clone(), pty.clone());
        }
        self.emit_block(&m.body, 1);
        self.flush_defers(1);
        self.out.push_str("}\n");
        self.in_overboost_region = prev_ob;
        self.current_fn = None;
        self.current_struct = None;
        self.current_self_mut = false;
    }

    fn emit_functions(&mut self, program: &Program, _filter: Option<&HashSet<String>>) {
        self.out.push_str("\n/* ============ Functions ============ */\n");
        for item in &program.items {
            if let Item::Fn(fd) = item {
                self.emit_single_fn(fd);
            }
        }
    }

    fn emit_single_fn(&mut self, fd: &FnDef) {
        let sig = &self.info.fns[&fd.name];
        let params = self.format_fn_params(sig);
        let attr = self.fn_attr(fd, self.sharded);

        // Emit @memo cache table for 1-arg AND 2-arg int functions!
        let use_memo_1 = fd.is_memo
            && sig.params.len() == 1
            && sig.params[0].1 == Type::Int
            && sig.ret != Type::Void;
        let use_memo_2 = fd.is_memo
            && sig.params.len() == 2
            && sig.params[0].1 == Type::Int
            && sig.params[1].1 == Type::Int
            && sig.ret != Type::Void;

        if use_memo_1 {
            let ptype = sig.ret.c_type();
            writeln!(
                self.out,
                "static bool _memo_{}_set[65536];\nstatic int64_t _memo_{}_key[65536];\nstatic {} _memo_{}_val[65536];",
                fd.name, fd.name, ptype, fd.name
            )
            .unwrap();
        } else if use_memo_2 {
            let ptype = sig.ret.c_type();
            writeln!(
                self.out,
                "static bool _memo2_{}_set[65536];\nstatic int64_t _memo2_{}_k1[65536];\nstatic int64_t _memo2_{}_k2[65536];\nstatic {} _memo2_{}_val[65536];",
                fd.name, fd.name, fd.name, ptype, fd.name
            )
            .unwrap();
        }

        let sep = if attr.is_empty() { "" } else { " " };
        writeln!(
            self.out,
            "{}{}{} mf_{}({}) {{",
            attr,
            sep,
            sig.ret.c_type(),
            fd.name,
            params
        )
        .unwrap();

        self.current_fn = Some(fd.name.clone());
        self.current_fn_tco = fd.is_tco && !use_memo_1 && !use_memo_2;
        self.current_struct = None;
        self.current_self_mut = false;
        let prev_ob = self.in_overboost_region;
        if fd.is_overboost {
            self.in_overboost_region = true;
        }
        self.declared_locals.clear();
        self.nonneg_vars.clear();
        self.local_types.clear();
        self.deferred_stmts.clear();
        for (pname, pty, _) in &sig.params {
            self.declared_locals.insert(pname.clone());
            self.local_types.insert(pname.clone(), pty.clone());
        }

        if use_memo_1 {
            let pname = &sig.params[0].0;
            writeln!(
                self.out,
                "    uint64_t _mk = (uint64_t)mv_{} & 65535ULL;\n    if (_memo_{}_set[_mk] && _memo_{}_key[_mk] == mv_{}) return _memo_{}_val[_mk];",
                pname, fd.name, fd.name, pname, fd.name
            )
            .unwrap();
            let ctx = MemoCtx {
                fname: fd.name.clone(),
                p1: pname.clone(),
                p2: None,
                ret_ty: sig.ret.clone(),
            };
            for s in &fd.body {
                self.emit_stmt(s, 1, Some(&ctx));
            }
        } else if use_memo_2 {
            let p1 = &sig.params[0].0;
            let p2 = &sig.params[1].0;
            writeln!(
                self.out,
                "    uint64_t _mk = (((uint64_t)mv_{} * 0x9E3779B97F4A7C15ULL) ^ ((uint64_t)mv_{} * 0xBF58476D1CE4E5B9ULL)) & 65535ULL;\n    if (_memo2_{}_set[_mk] && _memo2_{}_k1[_mk] == mv_{} && _memo2_{}_k2[_mk] == mv_{}) return _memo2_{}_val[_mk];",
                p1, p2, fd.name, fd.name, p1, fd.name, p2, fd.name
            )
            .unwrap();
            let ctx = MemoCtx {
                fname: fd.name.clone(),
                p1: p1.clone(),
                p2: Some(p2.clone()),
                ret_ty: sig.ret.clone(),
            };
            for s in &fd.body {
                self.emit_stmt(s, 1, Some(&ctx));
            }
        } else if self.current_fn_tco {
            self.out.push_str("    while (1) {\n");
            self.emit_block(&fd.body, 2);
            self.out.push_str("        break;\n    }\n");
        } else {
            self.emit_block(&fd.body, 1);
            self.flush_defers(1);
        }

        if sig.ret != Type::Void && !ends_with_return(&fd.body) {
            writeln!(self.out, "    return {};", self.zero_value(&sig.ret)).unwrap();
        }

        self.out.push_str("}\n");
        self.in_overboost_region = prev_ob;
        self.current_fn = None;
        self.current_fn_tco = false;
    }

    fn emit_top_level_and_main(&mut self, program: &Program) {
        let has_user_main = self.info.fns.contains_key("main");
        self.out.push_str("\n/* ============ Entrypoint ============ */\n");
        self.out.push_str("int main(int argc, char** argv) {\n");
        self.out.push_str("    muss_g_argc = argc;\n");
        self.out.push_str("    muss_g_argv = argv;\n");
        self.current_fn = None;
        self.current_fn_tco = false;
        self.current_struct = None;
        self.declared_locals = self.info.global_order.iter().cloned().collect();
        self.nonneg_vars.clear();
        self.deferred_stmts.clear();
        self.local_types = self.info.global_vars.clone();

        for item in &program.items {
            if let Item::Stmt(s) = item {
                self.emit_stmt(s, 1, None);
            }
        }
        self.flush_defers(1);

        if has_user_main {
            let ret = &self.info.fns["main"].ret;
            if *ret == Type::Int {
                self.out.push_str("    return (int)mf_main();\n");
            } else {
                self.out.push_str("    mf_main();\n    return 0;\n");
            }
        } else {
            self.out.push_str("    return 0;\n");
        }
        self.out.push_str("}\n");
    }

    fn flush_defers(&mut self, indent: usize) {
        if self.deferred_stmts.is_empty() {
            return;
        }
        let stmts: Vec<Stmt> = std::mem::take(&mut self.deferred_stmts);
        for s in stmts.iter().rev() {
            self.emit_stmt(s, indent, None);
        }
    }

    fn emit_block(&mut self, stmts: &[Stmt], indent: usize) {
        for s in stmts {
            self.emit_stmt(s, indent, None);
        }
    }

    fn ind(&self, indent: usize) -> String {
        "    ".repeat(indent)
    }

    fn emit_stmt(&mut self, stmt: &Stmt, indent: usize, memo: Option<&MemoCtx>) {
        let pad = self.ind(indent);
        match stmt {
            Stmt::Pass(_) => {}
            Stmt::Break(_) => {
                writeln!(self.out, "{}break;", pad).unwrap();
            }
            Stmt::Continue(_) => {
                writeln!(self.out, "{}continue;", pad).unwrap();
            }
            Stmt::OverboostBlock { body, .. } => {
                let prev = self.in_overboost_region;
                self.in_overboost_region = true;
                writeln!(self.out, "{}{{ /* overboost */", pad).unwrap();
                self.emit_block_or_memo(body, indent + 1, memo);
                writeln!(self.out, "{}}}", pad).unwrap();
                self.in_overboost_region = prev;
            }
            Stmt::Return(val, _) => {
                if let Some(e) = val {
                    if self.current_fn_tco {
                        if let (Some(fname), ExprKind::Call { callee, args, .. }) =
                            (&self.current_fn.clone(), &e.kind)
                        {
                            if let ExprKind::Ident(cname) = &callee.kind {
                                if cname == fname {
                                    let sig = &self.info.fns[fname];
                                    let mut tmps = Vec::new();
                                    for (a, (_, pty, _)) in args.iter().zip(sig.params.iter()) {
                                        let t = self.next_tmp();
                                        let ae = self.emit_expr(a);
                                        writeln!(
                                            self.out,
                                            "{}{} {} = {};",
                                            pad,
                                            pty.c_type(),
                                            t,
                                            ae
                                        )
                                        .unwrap();
                                        tmps.push(t);
                                    }
                                    for (t, (pname, _, _)) in tmps.iter().zip(sig.params.iter()) {
                                        writeln!(self.out, "{}mv_{} = {};", pad, pname, t).unwrap();
                                    }
                                    writeln!(self.out, "{}continue;", pad).unwrap();
                                    return;
                                }
                            }
                        }
                    }
                    let expr_c = self.emit_expr(e);
                    let ret_ty = self.current_ret_type();
                    let expr_ty = self.expr_type(e);
                    let final_c = self.coerce_opt_expr(expr_c, &expr_ty, ret_ty.as_ref());
                    if let Some(mc) = memo {
                        if let Some(ref p2) = mc.p2 {
                            writeln!(
                                self.out,
                                "{}{{ {} _mr = {}; _memo2_{}_set[_mk] = true; _memo2_{}_k1[_mk] = mv_{}; _memo2_{}_k2[_mk] = mv_{}; _memo2_{}_val[_mk] = _mr; return _mr; }}",
                                pad,
                                mc.ret_ty.c_type(),
                                final_c,
                                mc.fname,
                                mc.fname,
                                mc.p1,
                                mc.fname,
                                p2,
                                mc.fname
                            )
                            .unwrap();
                        } else {
                            writeln!(
                                self.out,
                                "{}{{ {} _mr = {}; _memo_{}_set[_mk] = true; _memo_{}_key[_mk] = mv_{}; _memo_{}_val[_mk] = _mr; return _mr; }}",
                                pad,
                                mc.ret_ty.c_type(),
                                final_c,
                                mc.fname,
                                mc.fname,
                                mc.p1,
                                mc.fname
                            )
                            .unwrap();
                        }
                    } else if !self.deferred_stmts.is_empty() {
                        let tmp = self.next_tmp();
                        let rct = ret_ty.unwrap_or(expr_ty).c_type();
                        writeln!(self.out, "{}{} {} = {};", pad, rct, tmp, final_c).unwrap();
                        let saved = self.deferred_stmts.clone();
                        self.deferred_stmts.clear();
                        for ds in saved.iter().rev() {
                            self.emit_stmt(ds, indent, None);
                        }
                        self.deferred_stmts = saved;
                        writeln!(self.out, "{}return {};", pad, tmp).unwrap();
                    } else {
                        writeln!(self.out, "{}return {};", pad, final_c).unwrap();
                    }
                } else {
                    if !self.deferred_stmts.is_empty() {
                        let saved = self.deferred_stmts.clone();
                        self.deferred_stmts.clear();
                        for ds in saved.iter().rev() {
                            self.emit_stmt(ds, indent, None);
                        }
                        self.deferred_stmts = saved;
                    }
                    writeln!(self.out, "{}return;", pad).unwrap();
                }
            }
            Stmt::Expr(e) => {
                if let ExprKind::Intrinsic { name, args } = &e.kind {
                    if name == "assume" && args.len() == 1 {
                        let cond = self.emit_expr(&args[0]);
                        if self.in_overboost_region || self.level.is_overboost() {
                            writeln!(
                                self.out,
                                "{}if (!({})) __builtin_unreachable();",
                                pad, cond
                            )
                            .unwrap();
                        } else {
                            writeln!(self.out, "{}(void)({});", pad, cond).unwrap();
                        }
                        return;
                    }
                    if name == "prefetch" && args.len() == 2 {
                        let list_c = self.emit_expr(&args[0]);
                        let idx_c = self.emit_expr(&args[1]);
                        writeln!(
                            self.out,
                            "{}__builtin_prefetch(&(({}).data[{}]), 0, 3);",
                            pad, list_c, idx_c
                        )
                        .unwrap();
                        return;
                    }
                }
                if let ExprKind::Call { callee, args, .. } = &e.kind {
                    if let ExprKind::Ident(name) = &callee.kind {
                        if name == "print" || name == "eprint" {
                            self.emit_print(name == "eprint", args, indent);
                            return;
                        }
                        if name == "assert" {
                            self.emit_assert(args, indent);
                            return;
                        }
                        if name == "panic" {
                            let msg = if let Some(a) = args.first() {
                                self.emit_to_str(a)
                            } else {
                                "muss_str_lit(\"panic\", 5)".to_string()
                            };
                            writeln!(
                                self.out,
                                "{}{{ fprintf(stderr, \"Muss panic: %s\\n\", ({}).data); exit(1); }}",
                                pad, msg
                            )
                            .unwrap();
                            return;
                        }
                    }
                }
                let expr_c = self.emit_expr(e);
                writeln!(self.out, "{}{};", pad, expr_c).unwrap();
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let rhs = self.emit_expr(value);
                match target {
                    AssignTarget::Var(name) => {
                        let is_global = self.current_fn.is_none();
                        if !is_global && !self.declared_locals.contains(name) {
                            let vty = self
                                .current_fn
                                .as_ref()
                                .and_then(|fk| self.info.fn_vars.get(fk))
                                .and_then(|m| m.get(name))
                                .cloned()
                                .unwrap_or_else(|| self.expr_type(value));
                            let ety = self.expr_type(value);
                            let rhs_c = self.coerce_opt_expr(rhs, &ety, Some(&vty));
                            self.declared_locals.insert(name.clone());
                            self.local_types.insert(name.clone(), vty.clone());
                            writeln!(self.out, "{}{} mv_{} = {};", pad, vty.c_type(), name, rhs_c)
                                .unwrap();
                        } else {
                            let vty = self
                                .local_types
                                .get(name)
                                .or_else(|| self.info.global_vars.get(name))
                                .cloned()
                                .unwrap_or(Type::Int);
                            let ety = self.expr_type(value);
                            let rhs_c = if *op == AssignOp::Set {
                                self.coerce_opt_expr(rhs, &ety, Some(&vty))
                            } else {
                                rhs
                            };
                            self.emit_assign_op(
                                &pad,
                                &format!("mv_{}", name),
                                &vty,
                                *op,
                                &rhs_c,
                            );
                        }
                    }
                    AssignTarget::Field { object, field } => {
                        let obj_c = self.emit_expr(object);
                        let sep = if matches!(&object.kind, ExprKind::Ident(s) if s == "self")
                            && self.current_self_mut
                        {
                            "->"
                        } else {
                            "."
                        };
                        let lhs = format!("{}{}mfld_{}", obj_c, sep, field);
                        let fty = self.expr_type(value);
                        self.emit_assign_op(&pad, &lhs, &fty, *op, &rhs);
                    }
                    AssignTarget::Index { object, index } => {
                        let ot = self.expr_type(object);
                        let obj_c = self.emit_expr(object);
                        let idx_c = self.emit_expr(index);
                        match ot {
                            Type::List(elem) => {
                                let m = elem.c_mangle();
                                let fast_idx = (self.in_overboost_region || self.level.is_overboost())
                                    && self.is_nonneg_index(index);
                                if fast_idx {
                                    if *op == AssignOp::Set {
                                        writeln!(
                                            self.out,
                                            "{}({}).data[{}] = {};",
                                            pad, obj_c, idx_c, rhs
                                        )
                                        .unwrap();
                                    } else {
                                        writeln!(
                                            self.out,
                                            "{}({}).data[{}] {}= ({});",
                                            pad,
                                            obj_c,
                                            idx_c,
                                            assign_op_sym(*op),
                                            rhs
                                        )
                                        .unwrap();
                                    }
                                } else if *op == AssignOp::Set {
                                    writeln!(
                                        self.out,
                                        "{}muss_list_{}_set(&{}, {}, {});",
                                        pad, m, obj_c, idx_c, rhs
                                    )
                                    .unwrap();
                                } else {
                                    let tmp_i = self.next_tmp();
                                    writeln!(
                                        self.out,
                                        "{}{{ int64_t {} = {}; muss_list_{}_set(&{}, {}, muss_list_{}_get({}, {}) {} ({})); }}",
                                        pad,
                                        tmp_i,
                                        idx_c,
                                        m,
                                        obj_c,
                                        tmp_i,
                                        m,
                                        obj_c,
                                        tmp_i,
                                        assign_op_sym(*op),
                                        rhs
                                    )
                                    .unwrap();
                                }
                            }
                            Type::Map(k, v) => {
                                let km = k.c_mangle();
                                let vm = v.c_mangle();
                                if *op == AssignOp::Set {
                                    writeln!(
                                        self.out,
                                        "{}muss_map_{}_{}_set(&{}, {}, {});",
                                        pad, km, vm, obj_c, idx_c, rhs
                                    )
                                    .unwrap();
                                } else {
                                    writeln!(
                                        self.out,
                                        "{}muss_map_{}_{}_set(&{}, {}, muss_map_{}_{}_get({}, {}) {} ({}));",
                                        pad,
                                        km,
                                        vm,
                                        obj_c,
                                        idx_c,
                                        km,
                                        vm,
                                        obj_c,
                                        idx_c,
                                        assign_op_sym(*op),
                                        rhs
                                    )
                                    .unwrap();
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Stmt::If {
                cond,
                then_body,
                elifs,
                else_body,
                ..
            } => {
                let c = self.emit_expr(cond);
                writeln!(self.out, "{}if ({}) {{", pad, c).unwrap();
                self.emit_block_or_memo(then_body, indent + 1, memo);
                for (ec, eb) in elifs {
                    let ecc = self.emit_expr(ec);
                    writeln!(self.out, "{}}} else if ({}) {{", pad, ecc).unwrap();
                    self.emit_block_or_memo(eb, indent + 1, memo);
                }
                if !else_body.is_empty() {
                    writeln!(self.out, "{}}} else {{", pad).unwrap();
                    self.emit_block_or_memo(else_body, indent + 1, memo);
                }
                writeln!(self.out, "{}}}", pad).unwrap();
            }
            Stmt::While { cond, body, .. } => {
                let c = self.emit_expr(cond);
                writeln!(self.out, "{}while ({}) {{", pad, c).unwrap();
                self.emit_block_or_memo(body, indent + 1, memo);
                writeln!(self.out, "{}}}", pad).unwrap();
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
                let s = self.emit_expr(start);
                let e = self.emit_expr(end);
                let cmp = if *inclusive { "<=" } else { "<" };
                let end_tmp = self.next_tmp();
                let par_dec = decorators.iter().find(|d| {
                    d.name == "parallel"
                        || (d.name == "overboost" && d.args.iter().any(|a| a == "parallel"))
                });
                let is_parallel = par_dec.is_some();
                let is_dynamic = par_dec
                    .map(|d| d.args.iter().any(|a| a == "dynamic"))
                    .unwrap_or(false);
                let unroll_dec = decorators.iter().find(|d| d.name == "unroll");
                let has_simd = decorators
                    .iter()
                    .any(|d| d.name == "simd" || d.name == "vectorize" || (d.name == "overboost" && d.args.iter().any(|a| a == "simd")));

                writeln!(self.out, "{}int64_t {} = {};", pad, end_tmp, e).unwrap();
                if is_parallel {
                    let sched = if is_dynamic {
                        "schedule(dynamic, 64)"
                    } else {
                        "schedule(static)"
                    };
                    let reductions = find_parallel_reductions(body, var);
                    if reductions.is_empty() {
                        writeln!(self.out, "{}#pragma omp parallel for {}", pad, sched).unwrap();
                    } else {
                        let red_clauses: Vec<String> = reductions
                            .into_iter()
                            .map(|(op, name)| format!("reduction({}:mv_{})", op, name))
                            .collect();
                        writeln!(
                            self.out,
                            "{}#pragma omp parallel for {} {}",
                            pad,
                            sched,
                            red_clauses.join(" ")
                        )
                        .unwrap();
                    }
                } else if let Some(ud) = unroll_dec {
                    if let Some(n) = ud.int_arg {
                        writeln!(self.out, "{}#if defined(__clang__)\n{}#pragma clang loop unroll_count({})\n{}#elif defined(__GNUC__)\n{}#pragma GCC unroll {}\n{}#endif", pad, pad, n, pad, pad, n, pad).unwrap();
                    } else {
                        writeln!(self.out, "{}#if defined(__clang__)\n{}#pragma clang loop unroll_count(8)\n{}#elif defined(__GNUC__)\n{}#pragma GCC unroll 8\n{}#endif", pad, pad, pad, pad, pad).unwrap();
                    }
                } else if has_simd || self.in_overboost_region || self.level.is_overboost() {
                    writeln!(self.out, "{}MUSS_SIMD_HINT", pad).unwrap();
                }

                let start_nonneg = matches!(start.kind, ExprKind::Int(n) if n >= 0)
                    && step.as_ref().map(|st| matches!(st.kind, ExprKind::Int(k) if k > 0)).unwrap_or(true);
                let prev_nonneg = if start_nonneg {
                    self.nonneg_vars.insert(var.clone())
                } else {
                    false
                };
                let prev_declared = self.declared_locals.insert(var.clone());
                let prev_ty = self.local_types.insert(var.clone(), Type::Int);
                if let Some(st_expr) = step {
                    let st = self.emit_expr(st_expr);
                    let st_tmp = self.next_tmp();
                    writeln!(self.out, "{}int64_t {} = {};", pad, st_tmp, st).unwrap();
                    writeln!(
                        self.out,
                        "{}for (int64_t mv_{} = {}; ({} > 0 ? mv_{} {} {} : mv_{} {} {}); mv_{} += {}) {{",
                        pad,
                        var,
                        s,
                        st_tmp,
                        var,
                        cmp,
                        end_tmp,
                        var,
                        if *inclusive { ">=" } else { ">" },
                        end_tmp,
                        var,
                        st_tmp
                    )
                    .unwrap();
                } else {
                    writeln!(
                        self.out,
                        "{}for (int64_t mv_{} = {}; mv_{} {} {}; mv_{}++) {{",
                        pad, var, s, var, cmp, end_tmp, var
                    )
                    .unwrap();
                }
                self.emit_block_or_memo(body, indent + 1, memo);
                writeln!(self.out, "{}}}", pad).unwrap();
                if start_nonneg && !prev_nonneg {
                    self.nonneg_vars.remove(var);
                }
                if !prev_declared {
                    self.declared_locals.remove(var);
                }
                if let Some(pt) = prev_ty {
                    self.local_types.insert(var.clone(), pt);
                }
            }
            Stmt::ForIter {
                var,
                iter,
                body,
                decorators,
                ..
            } => {
                let it_ty = self.expr_type(iter);
                let it_c = self.emit_expr(iter);
                let col_tmp = self.next_tmp();
                let idx_tmp = self.next_tmp();
                let par_dec = decorators.iter().find(|d| {
                    d.name == "parallel"
                        || (d.name == "overboost" && d.args.iter().any(|a| a == "parallel"))
                });
                let is_parallel = par_dec.is_some();

                writeln!(self.out, "{}{} {} = {};", pad, it_ty.c_type(), col_tmp, it_c).unwrap();
                if is_parallel {
                    let reductions = find_parallel_reductions(body, var);
                    if reductions.is_empty() {
                        writeln!(self.out, "{}#pragma omp parallel for schedule(static)", pad)
                            .unwrap();
                    } else {
                        let red_clauses: Vec<String> = reductions
                            .into_iter()
                            .map(|(op, name)| format!("reduction({}:mv_{})", op, name))
                            .collect();
                        writeln!(
                            self.out,
                            "{}#pragma omp parallel for schedule(static) {}",
                            pad,
                            red_clauses.join(" ")
                        )
                        .unwrap();
                    }
                }
                writeln!(
                    self.out,
                    "{}for (int64_t {} = 0; {} < {}.len; {}++) {{",
                    pad, idx_tmp, idx_tmp, col_tmp, idx_tmp
                )
                .unwrap();
                let elem_ty = match &it_ty {
                    Type::List(t) => (**t).clone(),
                    Type::Str => Type::Str,
                    _ => Type::Int,
                };
                let prev_declared = self.declared_locals.insert(var.clone());
                let prev_ty = self.local_types.insert(var.clone(), elem_ty.clone());
                match it_ty {
                    Type::List(_) => {
                        writeln!(
                            self.out,
                            "{}    {} mv_{} = {}.data[{}];",
                            pad,
                            elem_ty.c_type(),
                            var,
                            col_tmp,
                            idx_tmp
                        )
                        .unwrap();
                    }
                    Type::Str => {
                        writeln!(
                            self.out,
                            "{}    MussStr mv_{} = muss_str_copy_len({}.data + {}, 1);",
                            pad, var, col_tmp, idx_tmp
                        )
                        .unwrap();
                    }
                    _ => {}
                }
                self.emit_block_or_memo(body, indent + 1, memo);
                writeln!(self.out, "{}}}", pad).unwrap();
                if !prev_declared {
                    self.declared_locals.remove(var);
                }
                if let Some(pt) = prev_ty {
                    self.local_types.insert(var.clone(), pt);
                }
            }
            Stmt::Match { expr, arms, .. } => {
                let target_ty = self.expr_type(expr);
                let target_c = self.emit_expr(expr);
                let tmp = self.next_tmp();
                writeln!(
                    self.out,
                    "{}{{ {} {} = {};",
                    pad,
                    target_ty.c_type(),
                    tmp,
                    target_c
                )
                .unwrap();
                let mut first = true;
                for arm in arms {
                    if arm.is_wildcard {
                        if first {
                            writeln!(self.out, "{}    {{", pad).unwrap();
                        } else {
                            writeln!(self.out, "{}    else {{", pad).unwrap();
                        }
                    } else {
                        let pat_c = self.emit_expr(&arm.pattern);
                        let cond = if target_ty == Type::Str {
                            format!("muss_str_eq({}, {})", tmp, pat_c)
                        } else if let Type::Struct(sn) = &target_ty {
                            format!("ms_{}_eq({}, {})", sn, tmp, pat_c)
                        } else {
                            format!("({} == {})", tmp, pat_c)
                        };
                        if first {
                            writeln!(self.out, "{}    if ({}) {{", pad, cond).unwrap();
                        } else {
                            writeln!(self.out, "{}    else if ({}) {{", pad, cond).unwrap();
                        }
                    }
                    first = false;
                    self.emit_block_or_memo(&arm.body, indent + 2, memo);
                    writeln!(self.out, "{}    }}", pad).unwrap();
                }
                writeln!(self.out, "{}}}", pad).unwrap();
            }
            Stmt::MultiAssign {
                targets, values, ..
            } => {
                let mut tmps = Vec::with_capacity(values.len());
                for v in values {
                    let vty = self.expr_type(v);
                    let vc = self.emit_expr(v);
                    let t = self.next_tmp();
                    writeln!(self.out, "{}{} {} = {};", pad, vty.c_type(), t, vc).unwrap();
                    tmps.push((t, vty));
                }
                for (tgt, (t, vty)) in targets.iter().zip(tmps.into_iter()) {
                    match tgt {
                        AssignTarget::Var(name) => {
                            if self.current_fn.is_some() && !self.declared_locals.contains(name) {
                                self.declared_locals.insert(name.clone());
                                self.local_types.insert(name.clone(), vty.clone());
                                writeln!(
                                    self.out,
                                    "{}{} mv_{} = {};",
                                    pad,
                                    vty.c_type(),
                                    name,
                                    t
                                )
                                .unwrap();
                            } else {
                                writeln!(self.out, "{}mv_{} = {};", pad, name, t).unwrap();
                            }
                        }
                        AssignTarget::Field { object, field } => {
                            let oc = self.emit_expr(object);
                            writeln!(self.out, "{}{}.mfld_{} = {};", pad, oc, field, t).unwrap();
                        }
                        AssignTarget::Index { object, index } => {
                            let ot = self.expr_type(object);
                            let oc = self.emit_expr(object);
                            let ic = self.emit_expr(index);
                            if let Type::List(e) = ot {
                                writeln!(
                                    self.out,
                                    "{}muss_list_{}_set(&{}, {}, {});",
                                    pad,
                                    e.c_mangle(),
                                    oc,
                                    ic,
                                    t
                                )
                                .unwrap();
                            }
                        }
                    }
                }
            }
            Stmt::UnpackAssign { targets, value, .. } => {
                let vt = self.expr_type(value);
                let vc = self.emit_expr(value);
                let tmp = self.next_tmp();
                writeln!(self.out, "{}{} {} = {};", pad, vt.c_type(), tmp, vc).unwrap();
                if let Type::Tuple(ts) = vt {
                    for (i, (name, ety)) in targets.iter().zip(ts.iter()).enumerate() {
                        if self.current_fn.is_some() && !self.declared_locals.contains(name) {
                            self.declared_locals.insert(name.clone());
                            self.local_types.insert(name.clone(), ety.clone());
                            writeln!(
                                self.out,
                                "{}{} mv_{} = {}.f{};",
                                pad,
                                ety.c_type(),
                                name,
                                tmp,
                                i
                            )
                            .unwrap();
                        } else {
                            writeln!(self.out, "{}mv_{} = {}.f{};", pad, name, tmp, i).unwrap();
                        }
                    }
                }
            }
            Stmt::ForPair {
                var1,
                var2,
                iter,
                is_enumerate,
                body,
                ..
            } => {
                let it_ty = self.expr_type(iter);
                let it_c = self.emit_expr(iter);
                let col_tmp = self.next_tmp();
                let idx_tmp = self.next_tmp();
                writeln!(
                    self.out,
                    "{}{} {} = {};",
                    pad,
                    it_ty.c_type(),
                    col_tmp,
                    it_c
                )
                .unwrap();
                if *is_enumerate {
                    let elem_ty = match &it_ty {
                        Type::List(t) => (**t).clone(),
                        Type::Str => Type::Str,
                        _ => Type::Int,
                    };
                    let prev1 = self.declared_locals.insert(var1.clone());
                    let prev2 = self.declared_locals.insert(var2.clone());
                    self.local_types.insert(var1.clone(), Type::Int);
                    self.local_types.insert(var2.clone(), elem_ty.clone());
                    writeln!(
                        self.out,
                        "{}for (int64_t {} = 0; {} < {}.len; {}++) {{",
                        pad, idx_tmp, idx_tmp, col_tmp, idx_tmp
                    )
                    .unwrap();
                    writeln!(self.out, "{}    int64_t mv_{} = {};", pad, var1, idx_tmp).unwrap();
                    if it_ty == Type::Str {
                        writeln!(
                            self.out,
                            "{}    MussStr mv_{} = muss_str_copy_len({}.data + {}, 1);",
                            pad, var2, col_tmp, idx_tmp
                        )
                        .unwrap();
                    } else {
                        writeln!(
                            self.out,
                            "{}    {} mv_{} = {}.data[{}];",
                            pad,
                            elem_ty.c_type(),
                            var2,
                            col_tmp,
                            idx_tmp
                        )
                        .unwrap();
                    }
                    self.emit_block_or_memo(body, indent + 1, memo);
                    writeln!(self.out, "{}}}", pad).unwrap();
                    if !prev1 {
                        self.declared_locals.remove(var1);
                    }
                    if !prev2 {
                        self.declared_locals.remove(var2);
                    }
                } else if let Type::Map(k, v) = it_ty {
                    let prev1 = self.declared_locals.insert(var1.clone());
                    let prev2 = self.declared_locals.insert(var2.clone());
                    self.local_types.insert(var1.clone(), (*k).clone());
                    self.local_types.insert(var2.clone(), (*v).clone());
                    writeln!(
                        self.out,
                        "{}for (int64_t {} = 0; {} < {}.cap; {}++) {{",
                        pad, idx_tmp, idx_tmp, col_tmp, idx_tmp
                    )
                    .unwrap();
                    writeln!(
                        self.out,
                        "{}    if ({}.states[{}] != 1) continue;",
                        pad, col_tmp, idx_tmp
                    )
                    .unwrap();
                    writeln!(
                        self.out,
                        "{}    {} mv_{} = {}.keys[{}];",
                        pad,
                        k.c_type(),
                        var1,
                        col_tmp,
                        idx_tmp
                    )
                    .unwrap();
                    writeln!(
                        self.out,
                        "{}    {} mv_{} = {}.vals[{}];",
                        pad,
                        v.c_type(),
                        var2,
                        col_tmp,
                        idx_tmp
                    )
                    .unwrap();
                    self.emit_block_or_memo(body, indent + 1, memo);
                    writeln!(self.out, "{}}}", pad).unwrap();
                    if !prev1 {
                        self.declared_locals.remove(var1);
                    }
                    if !prev2 {
                        self.declared_locals.remove(var2);
                    }
                }
            }
            Stmt::Try {
                try_body,
                err_var,
                except_body,
                finally_body,
                ..
            } => {
                writeln!(
                    self.out,
                    "{}if (muss_exc.depth < MUSS_MAX_TRY_DEPTH && setjmp(muss_exc.frames[muss_exc.depth++]) == 0) {{",
                    pad
                )
                .unwrap();
                self.emit_block_or_memo(try_body, indent + 1, memo);
                writeln!(self.out, "{}    muss_exc.depth--;", pad).unwrap();
                writeln!(self.out, "{}}} else {{", pad).unwrap();
                writeln!(self.out, "{}    muss_exc.depth--;", pad).unwrap();
                if let Some(ev) = err_var {
                    if !self.declared_locals.contains(ev) {
                        self.declared_locals.insert(ev.clone());
                        self.local_types.insert(ev.clone(), Type::Str);
                        writeln!(self.out, "{}    MussStr mv_{} = muss_exc.msg;", pad, ev).unwrap();
                    } else {
                        writeln!(self.out, "{}    mv_{} = muss_exc.msg;", pad, ev).unwrap();
                    }
                }
                self.emit_block_or_memo(except_body, indent + 1, memo);
                writeln!(self.out, "{}}}", pad).unwrap();
                if !finally_body.is_empty() {
                    self.emit_block_or_memo(finally_body, indent, memo);
                }
            }
            Stmt::Raise(e, _) => {
                let msg = self.emit_to_str(e);
                writeln!(self.out, "{}muss_raise({});", pad, msg).unwrap();
            }
            Stmt::Defer(s, _) => {
                self.deferred_stmts.push((**s).clone());
            }
            Stmt::MetaWhenStmt { .. } | Stmt::MetaBlockStmt { .. } => {}
        }
    }

    fn emit_block_or_memo(&mut self, body: &[Stmt], indent: usize, memo: Option<&MemoCtx>) {
        for s in body {
            self.emit_stmt(s, indent, memo);
        }
    }

    fn is_nonneg_index(&self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Int(n) => *n >= 0,
            ExprKind::Ident(s) => self.nonneg_vars.contains(s),
            _ => false,
        }
    }

    fn emit_assign_op(&mut self, pad: &str, lhs: &str, lhs_ty: &Type, op: AssignOp, rhs: &str) {
        match op {
            AssignOp::Set => {
                writeln!(self.out, "{}{} = {};", pad, lhs, rhs).unwrap();
            }
            AssignOp::Add if *lhs_ty == Type::Str => {
                writeln!(self.out, "{}{} = muss_str_concat({}, {});", pad, lhs, lhs, rhs).unwrap();
            }
            AssignOp::Add => {
                writeln!(self.out, "{}{} += ({});", pad, lhs, rhs).unwrap();
            }
            AssignOp::Sub => {
                writeln!(self.out, "{}{} -= ({});", pad, lhs, rhs).unwrap();
            }
            AssignOp::Mul => {
                writeln!(self.out, "{}{} *= ({});", pad, lhs, rhs).unwrap();
            }
            AssignOp::Div => {
                writeln!(self.out, "{}{} /= ({});", pad, lhs, rhs).unwrap();
            }
            AssignOp::FloorDiv => {
                if *lhs_ty == Type::Int {
                    writeln!(self.out, "{}{} = muss_floordiv({}, {});", pad, lhs, lhs, rhs)
                        .unwrap();
                } else {
                    writeln!(self.out, "{}{} = floor({} / ({}));", pad, lhs, lhs, rhs).unwrap();
                }
            }
            AssignOp::Mod => {
                if *lhs_ty == Type::Int {
                    writeln!(self.out, "{}{} = muss_imod({}, {});", pad, lhs, lhs, rhs).unwrap();
                } else {
                    writeln!(self.out, "{}{} = fmod({}, {});", pad, lhs, lhs, rhs).unwrap();
                }
            }
            AssignOp::BitAnd => writeln!(self.out, "{}{} &= ({});", pad, lhs, rhs).unwrap(),
            AssignOp::BitOr => writeln!(self.out, "{}{} |= ({});", pad, lhs, rhs).unwrap(),
            AssignOp::BitXor => writeln!(self.out, "{}{} ^= ({});", pad, lhs, rhs).unwrap(),
            AssignOp::Shl => writeln!(self.out, "{}{} <<= ({});", pad, lhs, rhs).unwrap(),
            AssignOp::Shr => writeln!(self.out, "{}{} >>= ({});", pad, lhs, rhs).unwrap(),
        }
    }

    fn emit_print(&mut self, to_stderr: bool, args: &[Expr], indent: usize) {
        let pad = self.ind(indent);
        let stream = if to_stderr { "stderr" } else { "stdout" };
        for (i, a) in args.iter().enumerate() {
            if i > 0 {
                writeln!(self.out, "{}fputc(' ', {});", pad, stream).unwrap();
            }
            let ty = self.expr_type(a);
            let ac = self.emit_expr(a);
            match ty {
                Type::Int => {
                    writeln!(self.out, "{}fprintf({}, \"%lld\", (long long)({}));", pad, stream, ac)
                        .unwrap();
                }
                Type::Float => {
                    writeln!(self.out, "{}fprintf({}, \"%.6g\", (double)({}));", pad, stream, ac)
                        .unwrap();
                }
                Type::Bool => {
                    writeln!(
                        self.out,
                        "{}fputs(({}) ? \"true\" : \"false\", {});",
                        pad, ac, stream
                    )
                    .unwrap();
                }
                Type::Str => {
                    let t = self.next_tmp();
                    writeln!(
                        self.out,
                        "{}{{ MussStr {} = {}; fwrite({}.data, 1, (size_t){}.len, {}); }}",
                        pad, t, ac, t, t, stream
                    )
                    .unwrap();
                }
                Type::Struct(sn)
                    if self.info.structs.get(&sn).map(|s| s.has_show).unwrap_or(false) =>
                {
                    let t = self.next_tmp();
                    writeln!(
                        self.out,
                        "{}{{ MussStr {} = mm_{}_to_str({}); fwrite({}.data, 1, (size_t){}.len, {}); }}",
                        pad, t, sn, ac, t, t, stream
                    )
                    .unwrap();
                }
                _ => {
                    let s = self.emit_to_str(a);
                    let t = self.next_tmp();
                    writeln!(
                        self.out,
                        "{}{{ MussStr {} = {}; fwrite({}.data, 1, (size_t){}.len, {}); }}",
                        pad, t, s, t, t, stream
                    )
                    .unwrap();
                }
            }
        }
        writeln!(self.out, "{}fputc('\\n', {});", pad, stream).unwrap();
    }

    fn emit_assert(&mut self, args: &[Expr], indent: usize) {
        let pad = self.ind(indent);
        if args.is_empty() {
            return;
        }
        let cond = self.emit_expr(&args[0]);
        let msg = if args.len() >= 2 {
            self.emit_to_str(&args[1])
        } else {
            "muss_str_lit(\"assertion failed\", 16)".to_string()
        };
        writeln!(
            self.out,
            "{}if (!({})) {{ fprintf(stderr, \"Muss assert failed: %s\\n\", ({}).data); exit(1); }}",
            pad, cond, msg
        )
        .unwrap();
    }

    fn emit_to_str(&mut self, expr: &Expr) -> String {
        let ty = self.expr_type(expr);
        let c = self.emit_expr(expr);
        match ty {
            Type::Str => c,
            Type::Int => format!("muss_i64_to_str({})", c),
            Type::Float => format!("muss_f64_to_str({})", c),
            Type::Bool => format!("muss_bool_to_str({})", c),
            Type::Enum(en) => format!("me_{}_to_str({})", en, c),
            Type::Struct(sn)
                if self
                    .info
                    .structs
                    .get(&sn)
                    .map(|s| s.has_show || s.methods.contains_key("to_str"))
                    .unwrap_or(false) =>
            {
                format!("mm_{}_to_str({})", sn, c)
            }
            _ => "muss_str_lit(\"<object>\", 8)".to_string(),
        }
    }

    fn expr_type(&self, expr: &Expr) -> Type {
        self.info
            .expr_types
            .get(&expr.id)
            .cloned()
            .unwrap_or_else(|| match &expr.kind {
                ExprKind::Int(_) => Type::Int,
                ExprKind::Float(_) => Type::Float,
                ExprKind::Bool(_) => Type::Bool,
                ExprKind::Str(_) | ExprKind::FString(_) => Type::Str,
                ExprKind::Ident(n) => self
                    .local_types
                    .get(n)
                    .or_else(|| self.info.global_vars.get(n))
                    .cloned()
                    .unwrap_or(Type::Int),
                _ => Type::Int,
            })
    }

    fn emit_expr(&mut self, expr: &Expr) -> String {
        match &expr.kind {
            ExprKind::Int(n) => {
                if *n == i64::MIN {
                    "(-9223372036854775807LL - 1LL)".to_string()
                } else {
                    format!("{}LL", n)
                }
            }
            ExprKind::Float(f) => {
                if f.is_nan() {
                    "NAN".to_string()
                } else if f.is_infinite() {
                    if *f > 0.0 {
                        "INFINITY".to_string()
                    } else {
                        "(-INFINITY)".to_string()
                    }
                } else {
                    let s = format!("{:?}", f);
                    if s.contains('.') || s.contains('e') || s.contains('E') {
                        s
                    } else {
                        format!("{}.0", s)
                    }
                }
            }
            ExprKind::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            ExprKind::NoneLit => {
                if let Type::Optional(inner) = self.expr_type(expr) {
                    format!("muss_opt_{}_none()", inner.c_mangle())
                } else {
                    "0LL".to_string()
                }
            }
            ExprKind::Tuple(items) => {
                let tt = self.expr_type(expr);
                let fields: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(i, it)| format!(".f{} = {}", i, self.emit_expr(it)))
                    .collect();
                if fields.is_empty() {
                    format!("(({}){{ ._unit = 0 }})", tt.c_type())
                } else {
                    format!("(({}){{ {} }})", tt.c_type(), fields.join(", "))
                }
            }
            ExprKind::TupleIndex { object, index } => {
                let oc = self.emit_expr(object);
                format!("({}).f{}", oc, index)
            }
            ExprKind::Set(items) => {
                let st = self.expr_type(expr);
                let elem = match st {
                    Type::Set(inner) if inner.is_concrete() => *inner,
                    _ => items
                        .first()
                        .map(|f| self.expr_type(f))
                        .unwrap_or(Type::Int),
                };
                let m = elem.c_mangle();
                if items.is_empty() {
                    return format!("muss_set_{}_new(8)", m);
                }
                let mut stmts = format!(
                    "MussSet_{m} _s = muss_set_{m}_new({}); ",
                    items.len().max(4)
                );
                for it in items {
                    let ic = self.emit_expr(it);
                    write!(stmts, "muss_set_{m}_add(&_s, {}); ", ic).unwrap();
                }
                format!("({{ {}_s; }})", stmts)
            }
            ExprKind::ListComp {
                expr: body,
                var,
                start,
                end,
                inclusive,
                iter,
                cond,
            } => {
                let lt = self.expr_type(expr);
                let elem = match lt {
                    Type::List(inner) if inner.is_concrete() => *inner,
                    _ => Type::Int,
                };
                let m = elem.c_mangle();
                let mut code = format!("MussList_{m} _lc = muss_list_{m}_new(16); ");
                if let (Some(s), Some(e)) = (start, end) {
                    let sc = self.emit_expr(s);
                    let ec = self.emit_expr(e);
                    let cmp = if *inclusive { "<=" } else { "<" };
                    let prev_decl = self.declared_locals.insert(var.clone());
                    let prev_ty = self.local_types.insert(var.clone(), Type::Int);
                    let body_c = self.emit_expr(body);
                    write!(
                        code,
                        "for (int64_t mv_{var} = {sc}; mv_{var} {cmp} ({ec}); mv_{var}++) {{ "
                    )
                    .unwrap();
                    if let Some(c) = cond {
                        let cc = self.emit_expr(c);
                        write!(code, "if ({cc}) ").unwrap();
                    }
                    write!(code, "muss_list_{m}_push(&_lc, {body_c}); }} ").unwrap();
                    if !prev_decl {
                        self.declared_locals.remove(var);
                    }
                    if let Some(pt) = prev_ty {
                        self.local_types.insert(var.clone(), pt);
                    }
                } else if let Some(it) = iter {
                    let it_ty = self.expr_type(it);
                    let it_c = self.emit_expr(it);
                    let it_elem = match &it_ty {
                        Type::List(t) | Type::Set(t) => (**t).clone(),
                        _ => Type::Int,
                    };
                    let col_t = self.next_tmp();
                    let idx_t = self.next_tmp();
                    let prev_decl = self.declared_locals.insert(var.clone());
                    let prev_ty = self.local_types.insert(var.clone(), it_elem.clone());
                    if matches!(it_ty, Type::Set(_)) {
                        write!(
                            code,
                            "{} {} = {}; for (int64_t {} = 0; {} < {}.cap; {}++) {{ if ({}.states[{}] != 1) continue; {} mv_{} = {}.items[{}]; ",
                            it_ty.c_type(),
                            col_t,
                            it_c,
                            idx_t,
                            idx_t,
                            col_t,
                            idx_t,
                            col_t,
                            idx_t,
                            it_elem.c_type(),
                            var,
                            col_t,
                            idx_t
                        )
                        .unwrap();
                    } else {
                        write!(
                            code,
                            "{} {} = {}; for (int64_t {} = 0; {} < {}.len; {}++) {{ {} mv_{} = {}.data[{}]; ",
                            it_ty.c_type(),
                            col_t,
                            it_c,
                            idx_t,
                            idx_t,
                            col_t,
                            idx_t,
                            it_elem.c_type(),
                            var,
                            col_t,
                            idx_t
                        )
                        .unwrap();
                    }
                    if let Some(c) = cond {
                        let cc = self.emit_expr(c);
                        write!(code, "if ({cc}) ").unwrap();
                    }
                    let body_c = self.emit_expr(body);
                    write!(code, "muss_list_{m}_push(&_lc, {body_c}); }} ").unwrap();
                    if !prev_decl {
                        self.declared_locals.remove(var);
                    }
                    if let Some(pt) = prev_ty {
                        self.local_types.insert(var.clone(), pt);
                    }
                }
                format!("({{ {}_lc; }})", code)
            }
            ExprKind::Lambda { .. } => format!("_muss_lam_{}", expr.id),
            ExprKind::Str(s) => format!("muss_str_lit(\"{}\", {})", escape_c_str(s), s.len()),
            ExprKind::FString(parts) => {
                if parts.is_empty() {
                    return "muss_str_lit(\"\", 0)".to_string();
                }
                let mut acc = match &parts[0] {
                    FExprPart::Literal(l) => {
                        format!("muss_str_lit(\"{}\", {})", escape_c_str(l), l.len())
                    }
                    FExprPart::Expr(e) => self.emit_to_str(e),
                };
                for p in &parts[1..] {
                    let rhs = match p {
                        FExprPart::Literal(l) => {
                            format!("muss_str_lit(\"{}\", {})", escape_c_str(l), l.len())
                        }
                        FExprPart::Expr(e) => self.emit_to_str(e),
                    };
                    acc = format!("muss_str_concat({}, {})", acc, rhs);
                }
                acc
            }
            ExprKind::Ident(name) => {
                if self.local_types.contains_key(name) || self.info.global_vars.contains_key(name) {
                    format!("mv_{}", name)
                } else if self.info.fns.contains_key(name) {
                    format!("mf_{}", name)
                } else {
                    format!("mv_{}", name)
                }
            }
            ExprKind::List(items) => {
                let lt = self.expr_type(expr);
                let elem = match lt {
                    Type::List(inner) if inner.is_concrete() => *inner,
                    _ => {
                        if let Some(first) = items.first() {
                            self.expr_type(first)
                        } else {
                            Type::Int
                        }
                    }
                };
                let m = elem.c_mangle();
                if items.is_empty() {
                    return format!("muss_list_{}_new(8)", m);
                }
                let mut stmts = format!(
                    "MussList_{m} _l = muss_list_{m}_new({}); ",
                    items.len().max(4)
                );
                for it in items {
                    let ic = self.emit_expr(it);
                    write!(stmts, "muss_list_{m}_push(&_l, {}); ", ic).unwrap();
                }
                format!("({{ {}_l; }})", stmts)
            }
            ExprKind::Map(pairs) => {
                let mt = self.expr_type(expr);
                let (k, v) = match mt {
                    Type::Map(k, v) if k.is_concrete() && v.is_concrete() => (*k, *v),
                    _ => {
                        if let Some((pk, pv)) = pairs.first() {
                            (self.expr_type(pk), self.expr_type(pv))
                        } else {
                            (Type::Str, Type::Int)
                        }
                    }
                };
                let km = k.c_mangle();
                let vm = v.c_mangle();
                if pairs.is_empty() {
                    return format!("muss_map_{}_{}_new(16)", km, vm);
                }
                let mut stmts = format!(
                    "MussMap_{km}_{vm} _m = muss_map_{km}_{vm}_new({}); ",
                    pairs.len()
                );
                for (pk, pv) in pairs {
                    let kc = self.emit_expr(pk);
                    let vc = self.emit_expr(pv);
                    write!(stmts, "muss_map_{km}_{vm}_set(&_m, {}, {}); ", kc, vc).unwrap();
                }
                format!("({{ {}_m; }})", stmts)
            }
            ExprKind::Unary { op, expr: inner } => {
                let ic = self.emit_expr(inner);
                match op {
                    UnaryOp::Neg => format!("(-({}))", ic),
                    UnaryOp::Not => format!("(!({}))", ic),
                    UnaryOp::BitNot => format!("(~({}))", ic),
                }
            }
            ExprKind::Binary { op, left, right } => {
                let lt = self.expr_type(left);
                let rt = self.expr_type(right);
                let lc = self.emit_expr(left);
                let rc = self.emit_expr(right);

                if *op == BinOp::Coalesce {
                    if let Type::Optional(_) = lt {
                        let t = self.next_tmp();
                        return format!("({{ {} {} = {}; {}.has_val ? {}.val : ({}); }})", lt.c_type(), t, lc, t, t, rc);
                    }
                    return lc;
                }
                if matches!(op, BinOp::In | BinOp::NotIn) {
                    let check = match &rt {
                        Type::Str => format!("muss_str_contains({}, {})", rc, lc),
                        Type::List(e) => format!("muss_list_{}_contains({}, {})", e.c_mangle(), rc, lc),
                        Type::Set(e) => format!("muss_set_{}_has({}, {})", e.c_mangle(), rc, lc),
                        Type::Map(k, v) => format!("muss_map_{}_{}_has({}, {})", k.c_mangle(), v.c_mangle(), rc, lc),
                        _ => "false".to_string(),
                    };
                    return if *op == BinOp::NotIn {
                        format!("(!({}))", check)
                    } else {
                        check
                    };
                }
                // Optional == none / != none comparisons
                if matches!(op, BinOp::Eq | BinOp::Neq) {
                    if matches!(lt, Type::Optional(_)) && rt == Type::NoneType {
                        return if *op == BinOp::Eq {
                            format!("(!({}).has_val)", lc)
                        } else {
                            format!("(({}).has_val)", lc)
                        };
                    }
                    if lt == Type::NoneType && matches!(rt, Type::Optional(_)) {
                        return if *op == BinOp::Eq {
                            format!("(!({}).has_val)", rc)
                        } else {
                            format!("(({}).has_val)", rc)
                        };
                    }
                }

                if lt == Type::Str && rt == Type::Str {
                    return match op {
                        BinOp::Add => format!("muss_str_concat({}, {})", lc, rc),
                        BinOp::Eq => format!("muss_str_eq({}, {})", lc, rc),
                        BinOp::Neq => format!("(!muss_str_eq({}, {}))", lc, rc),
                        BinOp::Lt => format!("(muss_str_cmp({}, {}) < 0)", lc, rc),
                        BinOp::Le => format!("(muss_str_cmp({}, {}) <= 0)", lc, rc),
                        BinOp::Gt => format!("(muss_str_cmp({}, {}) > 0)", lc, rc),
                        BinOp::Ge => format!("(muss_str_cmp({}, {}) >= 0)", lc, rc),
                        _ => format!("({} + {})", lc, rc),
                    };
                }
                if lt == Type::Str && rt == Type::Int && *op == BinOp::Mul {
                    return format!("muss_str_repeat({}, {})", lc, rc);
                }
                if let (Type::Struct(a), Type::Struct(b)) = (&lt, &rt) {
                    if a == b {
                        if *op == BinOp::Eq {
                            return format!("ms_{}_eq({}, {})", a, lc, rc);
                        } else if *op == BinOp::Neq {
                            return format!("(!ms_{}_eq({}, {}))", a, lc, rc);
                        }
                    }
                }

                match op {
                    BinOp::Div => format!("((double)({}) / (double)({}))", lc, rc),
                    BinOp::FloorDiv => {
                        if lt == Type::Float || rt == Type::Float {
                            format!("floor((double)({}) / (double)({}))", lc, rc)
                        } else {
                            format!("muss_floordiv({}, {})", lc, rc)
                        }
                    }
                    BinOp::Mod => {
                        if lt == Type::Float || rt == Type::Float {
                            format!("fmod((double)({}), (double)({}))", lc, rc)
                        } else {
                            format!("muss_imod({}, {})", lc, rc)
                        }
                    }
                    BinOp::Pow => {
                        if lt == Type::Float || rt == Type::Float {
                            format!("pow((double)({}), (double)({}))", lc, rc)
                        } else {
                            format!("muss_ipow({}, {})", lc, rc)
                        }
                    }
                    BinOp::Add => format!("(({}) + ({}))", lc, rc),
                    BinOp::Sub => format!("(({}) - ({}))", lc, rc),
                    BinOp::Mul => format!("(({}) * ({}))", lc, rc),
                    BinOp::Eq => format!("(({}) == ({}))", lc, rc),
                    BinOp::Neq => format!("(({}) != ({}))", lc, rc),
                    BinOp::Lt => format!("(({}) < ({}))", lc, rc),
                    BinOp::Le => format!("(({}) <= ({}))", lc, rc),
                    BinOp::Gt => format!("(({}) > ({}))", lc, rc),
                    BinOp::Ge => format!("(({}) >= ({}))", lc, rc),
                    BinOp::And => format!("(({}) && ({}))", lc, rc),
                    BinOp::Or => format!("(({}) || ({}))", lc, rc),
                    BinOp::BitAnd => format!("(({}) & ({}))", lc, rc),
                    BinOp::BitOr => format!("(({}) | ({}))", lc, rc),
                    BinOp::BitXor => format!("(({}) ^ ({}))", lc, rc),
                    BinOp::Shl => format!("(({}) << ({}))", lc, rc),
                    BinOp::Shr => format!("(({}) >> ({}))", lc, rc),
                    BinOp::In | BinOp::NotIn | BinOp::Coalesce => "false".to_string(),
                }
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.emit_expr(cond);
                let t = self.emit_expr(then_expr);
                let e = self.emit_expr(else_expr);
                format!("(({}) ? ({}) : ({}))", c, t, e)
            }
            ExprKind::Field { object, field } => {
                let ot = self.expr_type(object);
                if let Type::Module(ref mname) = ot {
                    if let Some(c) = stdlib::module_const_c(mname, field) {
                        return c.to_string();
                    }
                }
                if let Type::Enum(ref ename) = ot {
                    return format!("mev_{}_{}", ename, field);
                }
                let oc = self.emit_expr(object);
                let sep = if matches!(&object.kind, ExprKind::Ident(s) if s == "self")
                    && self.current_self_mut
                {
                    "->"
                } else {
                    "."
                };
                format!("{}{}mfld_{}", oc, sep, field)
            }
            ExprKind::Index { object, index } => {
                let ot = self.expr_type(object);
                let oc = self.emit_expr(object);
                let ic = self.emit_expr(index);
                match ot {
                    Type::List(elem) => {
                        if (self.in_overboost_region || self.level.is_overboost())
                            && self.is_nonneg_index(index)
                        {
                            format!("(({}).data[{}])", oc, ic)
                        } else {
                            format!("muss_list_{}_get({}, {})", elem.c_mangle(), oc, ic)
                        }
                    }
                    Type::Str => format!("muss_str_index({}, {})", oc, ic),
                    Type::Map(k, v) => {
                        format!("muss_map_{}_{}_get({}, {})", k.c_mangle(), v.c_mangle(), oc, ic)
                    }
                    _ => format!("({}[{}])", oc, ic),
                }
            }
            ExprKind::Slice { object, start, end } => {
                let ot = self.expr_type(object);
                let oc = self.emit_expr(object);
                let sc = start
                    .as_ref()
                    .map(|s| self.emit_expr(s))
                    .unwrap_or_else(|| "0LL".to_string());
                match ot {
                    Type::Str => {
                        let ec = end
                            .as_ref()
                            .map(|e| self.emit_expr(e))
                            .unwrap_or_else(|| "9223372036854775807LL".to_string());
                        format!("muss_str_slice({}, {}, {})", oc, sc, ec)
                    }
                    Type::List(elem) => {
                        let ec = end
                            .as_ref()
                            .map(|e| self.emit_expr(e))
                            .unwrap_or_else(|| "9223372036854775807LL".to_string());
                        format!("muss_list_{}_slice({}, {}, {})", elem.c_mangle(), oc, sc, ec)
                    }
                    _ => oc,
                }
            }
            ExprKind::Intrinsic { name, args } => match name.as_str() {
                "type_of" => {
                    let s = self
                        .info
                        .typeof_strings
                        .get(&expr.id)
                        .cloned()
                        .unwrap_or_else(|| "unknown".to_string());
                    format!("muss_str_lit(\"{}\", {})", escape_c_str(&s), s.len())
                }
                "sizeof" => {
                    let t = self
                        .info
                        .sizeof_types
                        .get(&expr.id)
                        .cloned()
                        .unwrap_or(Type::Int);
                    format!("((int64_t)sizeof({}))", t.c_type())
                }
                "likely" if args.len() == 1 => {
                    let a = self.emit_expr(&args[0]);
                    format!("(__builtin_expect(!!({}), 1))", a)
                }
                "unlikely" if args.len() == 1 => {
                    let a = self.emit_expr(&args[0]);
                    format!("(__builtin_expect(!!({}), 0))", a)
                }
                _ => "0LL".to_string(),
            },
            ExprKind::Call {
                callee,
                args,
                named_args,
            } => self.emit_call(callee, args, named_args),
        }
    }

    fn current_ret_type(&self) -> Option<Type> {
        let fk = self.current_fn.as_ref()?;
        if let Some((sn, mn)) = fk.split_once("::") {
            self.info
                .structs
                .get(sn)
                .and_then(|s| s.methods.get(mn))
                .map(|sig| sig.ret.clone())
        } else {
            self.info.fns.get(fk).map(|sig| sig.ret.clone())
        }
    }

    fn coerce_opt_expr(&self, expr_c: String, expr_ty: &Type, target_ty: Option<&Type>) -> String {
        if let Some(Type::Optional(inner)) = target_ty {
            if *expr_ty == Type::NoneType {
                return format!("muss_opt_{}_none()", inner.c_mangle());
            }
            if !matches!(expr_ty, Type::Optional(_)) {
                return format!("muss_opt_{}_some({})", inner.c_mangle(), expr_c);
            }
        }
        expr_c
    }

    fn emit_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        named_args: &[(String, Expr)],
    ) -> String {
        if let ExprKind::Field { object, field } = &callee.kind {
            let ot = self.expr_type(object);
            let argc: Vec<String> = args.iter().map(|a| self.emit_expr(a)).collect();
            match ot {
                Type::Module(mname) => {
                    let sp = callee.span;
                    if let Ok((_, c_fn)) = stdlib::resolve_module_fn(&mname, field, &[], sp) {
                        return format!("{}({})", c_fn, argc.join(", "));
                    }
                }
                Type::Struct(sname) => {
                    let sig = &self.info.structs[&sname].methods[field];
                    let oc = self.emit_expr(object);
                    let mut all_args = Vec::new();
                    if sig.has_self {
                        if sig.self_mut {
                            if matches!(&object.kind, ExprKind::Ident(s) if s == "self")
                                && self.current_self_mut
                            {
                                all_args.push(oc);
                            } else {
                                all_args.push(format!("&{}", oc));
                            }
                        } else if matches!(&object.kind, ExprKind::Ident(s) if s == "self")
                            && self.current_self_mut
                        {
                            all_args.push(format!("(*{})", oc));
                        } else {
                            all_args.push(oc);
                        }
                    }
                    all_args.extend(argc);
                    return format!("mm_{}_{}({})", sname, field, all_args.join(", "));
                }
                Type::Str => {
                    let oc = self.emit_expr(object);
                    let sp = callee.span;
                    if let Ok((_, c_fn)) = stdlib::resolve_str_method(field, &[], sp) {
                        let mut all = vec![oc];
                        all.extend(argc);
                        return format!("{}({})", c_fn, all.join(", "));
                    }
                }
                Type::List(elem) => {
                    let oc = self.emit_expr(object);
                    let m = elem.c_mangle();
                    if field == "map" && args.len() == 1 {
                        let fc = self.emit_expr(&args[0]);
                        let ret_elem = match self.expr_type(&args[0]) {
                            Type::Fn(_, r) => *r,
                            _ => (*elem).clone(),
                        };
                        let rm = ret_elem.c_mangle();
                        return format!(
                            "({{ {} _sl = {}; MussList_{rm} _out = muss_list_{rm}_new(_sl.len); for (int64_t _i = 0; _i < _sl.len; _i++) muss_list_{rm}_push(&_out, ({fc})(_sl.data[_i])); _out; }})",
                            Type::List(elem.clone()).c_type(),
                            oc
                        );
                    }
                    if field == "filter" && args.len() == 1 {
                        let fc = self.emit_expr(&args[0]);
                        return format!(
                            "({{ {} _sl = {}; MussList_{m} _out = muss_list_{m}_new(_sl.len); for (int64_t _i = 0; _i < _sl.len; _i++) if (({fc})(_sl.data[_i])) muss_list_{m}_push(&_out, _sl.data[_i]); _out; }})",
                            Type::List(elem.clone()).c_type(),
                            oc
                        );
                    }
                    let is_mut =
                        matches!(field.as_str(), "push" | "pop" | "clear" | "reverse" | "sort");
                    let recv = if is_mut { format!("&{}", oc) } else { oc };
                    let mut all = vec![recv];
                    all.extend(argc);
                    return format!("muss_list_{}_{}({})", m, field, all.join(", "));
                }
                Type::Set(elem) => {
                    let oc = self.emit_expr(object);
                    let m = elem.c_mangle();
                    let is_mut = matches!(field.as_str(), "add" | "remove" | "clear");
                    let recv = if is_mut { format!("&{}", oc) } else { oc };
                    let mut all = vec![recv];
                    all.extend(argc);
                    return format!("muss_set_{}_{}({})", m, field, all.join(", "));
                }
                Type::Map(k, v) => {
                    let oc = self.emit_expr(object);
                    let km = k.c_mangle();
                    let vm = v.c_mangle();
                    let is_mut = matches!(field.as_str(), "remove" | "clear");
                    let recv = if is_mut { format!("&{}", oc) } else { oc };
                    let mut all = vec![recv];
                    all.extend(argc);
                    return format!("muss_map_{}_{}_{}({})", km, vm, field, all.join(", "));
                }
                _ => {}
            }
        }

        if let ExprKind::Ident(name) = &callee.kind {
            if let Some(sinfo) = self.info.structs.get(name) {
                let mut field_inits = Vec::new();
                for (i, (fname, fty)) in sinfo.fields.iter().enumerate() {
                    let val_c = if let Some((_, nv)) = named_args.iter().find(|(k, _)| k == fname) {
                        self.emit_expr(nv)
                    } else if i < args.len() {
                        self.emit_expr(&args[i])
                    } else {
                        self.zero_value(fty)
                    };
                    field_inits.push(format!(".mfld_{} = {}", fname, val_c));
                }
                if field_inits.is_empty() {
                    field_inits.push("._empty = 0".to_string());
                }
                return format!("((ms_{}){{ {} }})", name, field_inits.join(", "));
            }

            match name.as_str() {
                "len" if args.len() == 1 => {
                    let ty = self.expr_type(&args[0]);
                    let ac = self.emit_expr(&args[0]);
                    return match ty {
                        Type::Str => format!("muss_str_len({})", ac),
                        Type::List(e) => format!("muss_list_{}_len({})", e.c_mangle(), ac),
                        Type::Set(e) => format!("muss_set_{}_len({})", e.c_mangle(), ac),
                        Type::Map(k, v) => {
                            format!("muss_map_{}_{}_len({})", k.c_mangle(), v.c_mangle(), ac)
                        }
                        _ => "0LL".to_string(),
                    };
                }
                "str" if args.len() == 1 => return self.emit_to_str(&args[0]),
                "int" if args.len() == 1 => {
                    let ty = self.expr_type(&args[0]);
                    let ac = self.emit_expr(&args[0]);
                    return match ty {
                        Type::Str => format!("muss_str_to_i64({})", ac),
                        _ => format!("((int64_t)({}))", ac),
                    };
                }
                "float" if args.len() == 1 => {
                    let ty = self.expr_type(&args[0]);
                    let ac = self.emit_expr(&args[0]);
                    return match ty {
                        Type::Str => format!("muss_str_to_f64({})", ac),
                        _ => format!("((double)({}))", ac),
                    };
                }
                "bool" if args.len() == 1 => {
                    let ty = self.expr_type(&args[0]);
                    let ac = self.emit_expr(&args[0]);
                    return match ty {
                        Type::Str => format!("(({}).len > 0)", ac),
                        _ => format!("((bool)({}))", ac),
                    };
                }
                "input" => {
                    if let Some(prompt) = args.first() {
                        let pc = self.emit_to_str(prompt);
                        return format!(
                            "({{ muss_io_write({}); muss_io_flush(); muss_io_read_line(); }})",
                            pc
                        );
                    }
                    return "muss_io_read_line()".to_string();
                }
                "abs" if args.len() == 1 => {
                    let ty = self.expr_type(&args[0]);
                    let ac = self.emit_expr(&args[0]);
                    return if ty == Type::Float {
                        format!("fabs({})", ac)
                    } else {
                        format!("llabs({})", ac)
                    };
                }
                "min" if args.len() == 2 => {
                    let a = self.emit_expr(&args[0]);
                    let b = self.emit_expr(&args[1]);
                    return format!("(({}) < ({}) ? ({}) : ({}))", a, b, a, b);
                }
                "max" if args.len() == 2 => {
                    let a = self.emit_expr(&args[0]);
                    let b = self.emit_expr(&args[1]);
                    return format!("(({}) > ({}) ? ({}) : ({}))", a, b, a, b);
                }
                "sum" if args.len() == 1 => {
                    let ty = self.expr_type(&args[0]);
                    let ac = self.emit_expr(&args[0]);
                    return match ty {
                        Type::List(e) if *e == Type::Float => format!("muss_boost_sum_float({})", ac),
                        _ => format!("muss_boost_sum_int({})", ac),
                    };
                }
                "any" if args.len() == 1 => {
                    let ac = self.emit_expr(&args[0]);
                    return format!(
                        "({{ MussList_bool _bl = {}; bool _r = false; for (int64_t _i = 0; _i < _bl.len; _i++) if (_bl.data[_i]) {{ _r = true; break; }} _r; }})",
                        ac
                    );
                }
                "all" if args.len() == 1 => {
                    let ac = self.emit_expr(&args[0]);
                    return format!(
                        "({{ MussList_bool _bl = {}; bool _r = true; for (int64_t _i = 0; _i < _bl.len; _i++) if (!_bl.data[_i]) {{ _r = false; break; }} _r; }})",
                        ac
                    );
                }
                "sorted" if args.len() == 1 => {
                    let ty = self.expr_type(&args[0]);
                    let ac = self.emit_expr(&args[0]);
                    if let Type::List(e) = ty {
                        let m = e.c_mangle();
                        return format!(
                            "({{ MussList_{m} _cp = muss_list_{m}_slice({}, 0, 9223372036854775807LL); muss_list_{m}_sort(&_cp); _cp; }})",
                            ac
                        );
                    }
                }
                "reversed" if args.len() == 1 => {
                    let ty = self.expr_type(&args[0]);
                    let ac = self.emit_expr(&args[0]);
                    if let Type::List(e) = ty {
                        let m = e.c_mangle();
                        return format!(
                            "({{ MussList_{m} _cp = muss_list_{m}_slice({}, 0, 9223372036854775807LL); muss_list_{m}_reverse(&_cp); _cp; }})",
                            ac
                        );
                    }
                }
                "chr" if args.len() == 1 => return format!("muss_chr({})", self.emit_expr(&args[0])),
                "ord" if args.len() == 1 => return format!("muss_ord({})", self.emit_expr(&args[0])),
                "hex" if args.len() == 1 => return format!("muss_hex({})", self.emit_expr(&args[0])),
                "bin" if args.len() == 1 => return format!("muss_bin({})", self.emit_expr(&args[0])),
                "set" if args.is_empty() => {
                    return "muss_set_i64_new(8)".to_string();
                }
                _ => {}
            }

            if matches!(
                self.local_types
                    .get(name)
                    .or_else(|| self.info.global_vars.get(name)),
                Some(Type::Fn(_, _))
            ) {
                let argc: Vec<String> = args.iter().map(|a| self.emit_expr(a)).collect();
                return format!("mv_{}({})", name, argc.join(", "));
            }

            let mut argc: Vec<String> = Vec::new();
            if let Some(sig) = self.info.fns.get(name).cloned() {
                for (i, a) in args.iter().enumerate() {
                    let ac = self.emit_expr(a);
                    let at = self.expr_type(a);
                    let pt = sig.params.get(i).map(|(_, t, _)| t);
                    argc.push(self.coerce_opt_expr(ac, &at, pt));
                }
                if args.len() < sig.params.len() {
                    for i in args.len()..sig.params.len() {
                        if let Some(Some(def_expr)) = sig.defaults.get(i) {
                            let dc = self.emit_expr(def_expr);
                            let dt = self.expr_type(def_expr);
                            let pt = Some(&sig.params[i].1);
                            argc.push(self.coerce_opt_expr(dc, &dt, pt));
                        }
                    }
                }
            } else {
                for a in args {
                    argc.push(self.emit_expr(a));
                }
            }
            return format!("mf_{}({})", name, argc.join(", "));
        }

        // Calling a function-typed expression directly (e.g., an inlined lambda `(_muss_lam_X)(v)`)
        if matches!(self.expr_type(callee), Type::Fn(_, _)) {
            let cc = self.emit_expr(callee);
            let argc: Vec<String> = args.iter().map(|a| self.emit_expr(a)).collect();
            return format!("({})({})", cc, argc.join(", "));
        }

        "0LL".to_string()
    }

    fn zero_value(&self, ty: &Type) -> String {
        match ty {
            Type::Int => "0LL".to_string(),
            Type::Float => "0.0".to_string(),
            Type::Bool => "false".to_string(),
            Type::Str => "muss_str_lit(\"\", 0)".to_string(),
            Type::List(e) => format!("muss_list_{}_new(4)", e.c_mangle()),
            Type::Set(e) => format!("muss_set_{}_new(8)", e.c_mangle()),
            Type::Map(k, v) => format!("muss_map_{}_{}_new(8)", k.c_mangle(), v.c_mangle()),
            Type::Optional(e) => format!("muss_opt_{}_none()", e.c_mangle()),
            Type::Tuple(_) => format!("(({}){{0}})", ty.c_type()),
            Type::Struct(sn) => format!("((ms_{}){{0}})", sn),
            Type::Enum(_) => format!("(({})0)", ty.c_type()),
            _ => "0LL".to_string(),
        }
    }
}

struct MemoCtx {
    fname: String,
    p1: String,
    p2: Option<String>,
    ret_ty: Type,
}

fn type_depth(ty: &Type) -> usize {
    match ty {
        Type::List(t) | Type::Set(t) | Type::Optional(t) => 1 + type_depth(t),
        Type::Map(k, v) => 1 + type_depth(k).max(type_depth(v)),
        Type::Tuple(ts) => 1 + ts.iter().map(type_depth).max().unwrap_or(0),
        _ => 0,
    }
}

fn assign_op_sym(op: AssignOp) -> &'static str {
    match op {
        AssignOp::Add => "+",
        AssignOp::Sub => "-",
        AssignOp::Mul => "*",
        AssignOp::Div => "/",
        AssignOp::FloorDiv => "/",
        AssignOp::Mod => "%",
        AssignOp::BitAnd => "&",
        AssignOp::BitOr => "|",
        AssignOp::BitXor => "^",
        AssignOp::Shl => "<<",
        AssignOp::Shr => ">>",
        AssignOp::Set => "=",
    }
}

fn ends_with_return(stmts: &[Stmt]) -> bool {
    matches!(stmts.last(), Some(Stmt::Return(_, _)))
}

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
            Stmt::Assign {
                target: AssignTarget::Var(name),
                op,
                ..
            } => {
                if *op == AssignOp::Set {
                    locals.insert(name.clone());
                } else if !locals.contains(name) {
                    match op {
                        AssignOp::Add => {
                            reds.entry(name.clone()).or_insert("+");
                        }
                        AssignOp::Mul => {
                            reds.entry(name.clone()).or_insert("*");
                        }
                        _ => {}
                    }
                }
            }
            Stmt::If {
                then_body,
                elifs,
                else_body,
                ..
            } => {
                let mut l1 = locals.clone();
                scan_reductions(then_body, &mut l1, reds);
                for (_, b) in elifs {
                    let mut l2 = locals.clone();
                    scan_reductions(b, &mut l2, reds);
                }
                let mut l3 = locals.clone();
                scan_reductions(else_body, &mut l3, reds);
            }
            Stmt::OverboostBlock { body, .. } => {
                scan_reductions(body, locals, reds);
            }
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

fn escape_c_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            b'\0' => out.push_str("\\0"),
            32..=126 => out.push(b as char),
            _ => {
                write!(out, "\\{:03o}", b).unwrap();
            }
        }
    }
    out
}
