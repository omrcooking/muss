use crate::ast::*;
use crate::types::{Type, TypeInfo};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OptLevel {
    Boost0,
    Boost1,
    Boost2,
    Overboost,
    Ultra,
}

impl OptLevel {
    pub fn as_u8(self) -> u8 {
        match self {
            OptLevel::Boost0 => 0,
            OptLevel::Boost1 => 1,
            OptLevel::Boost2 => 2,
            OptLevel::Overboost => 3,
            OptLevel::Ultra => 4,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OptLevel::Boost0 => "boost=0 (debug)",
            OptLevel::Boost1 => "boost=1 (default)",
            OptLevel::Boost2 => "boost=2 (fast)",
            OptLevel::Overboost => "OVERBOOST (-O!)",
            OptLevel::Ultra => "ULTRA OVERBOOST (-O!!)",
        }
    }

    pub fn is_overboost(self) -> bool {
        matches!(self, OptLevel::Overboost | OptLevel::Ultra)
    }
}

#[derive(Debug, Clone, Default)]
pub struct OptStats {
    pub constants_folded: usize,
    pub constants_propagated: usize,
    pub algebraic_simplifications: usize,
    pub strength_reductions: usize,
    pub invariants_hoisted: usize,
    pub dead_stmts_removed: usize,
    pub functions_inlined: usize,
    pub loops_unrolled: usize,
    pub tail_calls_optimized: usize,
    pub parallel_opt_threads: usize,
}

impl OptStats {
    pub fn any_change(&self) -> bool {
        self.constants_folded > 0
            || self.constants_propagated > 0
            || self.algebraic_simplifications > 0
            || self.strength_reductions > 0
            || self.invariants_hoisted > 0
            || self.dead_stmts_removed > 0
            || self.functions_inlined > 0
            || self.loops_unrolled > 0
    }

    pub fn merge(&mut self, other: &OptStats) {
        self.constants_folded += other.constants_folded;
        self.constants_propagated += other.constants_propagated;
        self.algebraic_simplifications += other.algebraic_simplifications;
        self.strength_reductions += other.strength_reductions;
        self.invariants_hoisted += other.invariants_hoisted;
        self.dead_stmts_removed += other.dead_stmts_removed;
        self.functions_inlined += other.functions_inlined;
        self.loops_unrolled += other.loops_unrolled;
        self.tail_calls_optimized += other.tail_calls_optimized;
    }
}

pub fn optimize(program: &mut Program, level: OptLevel) -> OptStats {
    optimize_parallel(program, level, 1, None)
}

pub fn optimize_with_types(
    program: &mut Program,
    level: OptLevel,
    jobs: usize,
    type_info: &TypeInfo,
) -> OptStats {
    optimize_parallel(program, level, jobs, Some(type_info))
}

pub fn optimize_parallel(
    program: &mut Program,
    level: OptLevel,
    jobs: usize,
    type_info: Option<&TypeInfo>,
) -> OptStats {
    let mut stats = OptStats::default();
    if level == OptLevel::Boost0 {
        return stats;
    }

    let passes = match level {
        OptLevel::Boost0 => 0,
        OptLevel::Boost1 => 2,
        OptLevel::Boost2 => 3,
        OptLevel::Overboost | OptLevel::Ultra => 4,
    };

    let pure_fns: HashSet<String> = program
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Fn(fd) if fd.is_pure => Some(fd.name.clone()),
            _ => None,
        })
        .collect();

    let fn_count = program
        .items
        .iter()
        .filter(|it| matches!(it, Item::Fn(_) | Item::Struct(_)))
        .count();
    let use_threads = jobs.max(1).min(fn_count.max(1));
    stats.parallel_opt_threads = if fn_count >= 2 { use_threads } else { 1 };

    let expr_types = type_info.map(|ti| ti.expr_types.clone());

    for pass_idx in 0..passes {
        let inline_map = collect_inlineable(&program.items, level);
        let id_base = 2_000_000 + pass_idx * 10_000_000;

        if stats.parallel_opt_threads > 1 && program.items.len() >= 2 {
            let items = &mut program.items;
            let inline_ref = &inline_map;
            let pure_ref = &pure_fns;
            let etypes_ref = &expr_types;
            let n_threads = stats.parallel_opt_threads;
            let chunk_size = (items.len() + n_threads - 1) / n_threads;

            let partial_stats: Vec<OptStats> = std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for (tid, chunk) in items.chunks_mut(chunk_size).enumerate() {
                    let t_id_base = id_base + tid * 500_000;
                    handles.push(scope.spawn(move || {
                        let mut local_stats = OptStats::default();
                        let mut id_gen = IdGen::new(t_id_base);
                        let mut opt = OptCtx {
                            level,
                            in_overboost: level.is_overboost(),
                            stats: &mut local_stats,
                            inline_map: inline_ref,
                            pure_fns: pure_ref,
                            expr_types: etypes_ref.as_ref(),
                            id_gen: &mut id_gen,
                            const_env: HashMap::new(),
                        };
                        for item in chunk {
                            optimize_item(item, &mut opt);
                        }
                        local_stats
                    }));
                }
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });

            for ps in partial_stats {
                stats.merge(&ps);
            }
        } else {
            let mut id_gen = IdGen::new(id_base);
            let mut opt = OptCtx {
                level,
                in_overboost: level.is_overboost(),
                stats: &mut stats,
                inline_map: &inline_map,
                pure_fns: &pure_fns,
                expr_types: expr_types.as_ref(),
                id_gen: &mut id_gen,
                const_env: HashMap::new(),
            };
            for item in &mut program.items {
                optimize_item(item, &mut opt);
            }
        }
    }

    // Tail-call optimization detection
    for item in &mut program.items {
        if let Item::Fn(fd) = item {
            if !fd.is_memo && is_self_tail_recursive(fd) {
                fd.is_tco = true;
                stats.tail_calls_optimized += 1;
            }
        }
    }

    // Always reassign fresh IDs when AST was modified so typechecker gets clean unique IDs
    if stats.any_change() {
        let mut fresh = IdGen::new(1);
        fresh.reassign_program(program);
    }

    stats
}

fn optimize_item(item: &mut Item, opt: &mut OptCtx<'_>) {
    match item {
        Item::Fn(fd) => {
            let prev_ob = opt.in_overboost;
            if fd.is_overboost {
                opt.in_overboost = true;
            }
            opt.const_env.clear();
            fd.body = opt.opt_stmts(std::mem::take(&mut fd.body));
            opt.in_overboost = prev_ob;
        }
        Item::Struct(sd) => {
            for m in &mut sd.methods {
                let prev_ob = opt.in_overboost;
                if m.is_overboost || sd.is_overboost {
                    opt.in_overboost = true;
                }
                opt.const_env.clear();
                m.body = opt.opt_stmts(std::mem::take(&mut m.body));
                opt.in_overboost = prev_ob;
            }
        }
        Item::Stmt(s) => {
            let v = opt.opt_stmt(s.clone());
            if let Some(first) = v.into_iter().next() {
                *s = first;
            }
        }
        _ => {}
    }
}

struct InlineCandidate {
    params: Vec<String>,
    body_expr: Expr,
}

fn collect_inlineable(items: &[Item], level: OptLevel) -> HashMap<String, InlineCandidate> {
    let mut map = HashMap::new();
    for item in items {
        if let Item::Fn(fd) = item {
            if fd.is_meta || fd.is_memo {
                continue;
            }
            let allow = fd.is_inline
                || (matches!(level, OptLevel::Boost2 | OptLevel::Overboost | OptLevel::Ultra)
                    && fd.body.len() == 1);
            if !allow || fd.body.len() != 1 {
                continue;
            }
            if let Stmt::Return(Some(expr), _) = &fd.body[0] {
                if expr_contains_call_to(expr, &fd.name) {
                    continue;
                }
                let node_count = expr_size(expr);
                let max_size = if fd.is_inline {
                    48
                } else if level == OptLevel::Ultra {
                    28
                } else if level == OptLevel::Overboost {
                    20
                } else {
                    12
                };
                if node_count <= max_size {
                    map.insert(
                        fd.name.clone(),
                        InlineCandidate {
                            params: fd.params.iter().map(|p| p.name.clone()).collect(),
                            body_expr: expr.clone(),
                        },
                    );
                }
            }
        }
    }
    map
}

fn expr_size(expr: &Expr) -> usize {
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Ident(_) => 1,
        ExprKind::Unary { expr, .. } => 1 + expr_size(expr),
        ExprKind::Binary { left, right, .. } => 1 + expr_size(left) + expr_size(right),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => 1 + expr_size(cond) + expr_size(then_expr) + expr_size(else_expr),
        ExprKind::Call { callee, args, .. } => {
            1 + expr_size(callee) + args.iter().map(expr_size).sum::<usize>()
        }
        ExprKind::Field { object, .. } => 1 + expr_size(object),
        ExprKind::Index { object, index } => 1 + expr_size(object) + expr_size(index),
        _ => 100,
    }
}

fn expr_contains_call_to(expr: &Expr, name: &str) -> bool {
    match &expr.kind {
        ExprKind::Call { callee, args, .. } => {
            if let ExprKind::Ident(s) = &callee.kind {
                if s == name {
                    return true;
                }
            }
            expr_contains_call_to(callee, name)
                || args.iter().any(|a| expr_contains_call_to(a, name))
        }
        ExprKind::Unary { expr, .. } => expr_contains_call_to(expr, name),
        ExprKind::Binary { left, right, .. } => {
            expr_contains_call_to(left, name) || expr_contains_call_to(right, name)
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_contains_call_to(cond, name)
                || expr_contains_call_to(then_expr, name)
                || expr_contains_call_to(else_expr, name)
        }
        _ => false,
    }
}

fn count_ident_uses(expr: &Expr, name: &str) -> usize {
    match &expr.kind {
        ExprKind::Ident(s) => usize::from(s == name),
        ExprKind::Unary { expr, .. } => count_ident_uses(expr, name),
        ExprKind::Binary { left, right, .. } => {
            count_ident_uses(left, name) + count_ident_uses(right, name)
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            count_ident_uses(cond, name)
                + count_ident_uses(then_expr, name)
                + count_ident_uses(else_expr, name)
        }
        ExprKind::Call { callee, args, .. } => {
            count_ident_uses(callee, name)
                + args.iter().map(|a| count_ident_uses(a, name)).sum::<usize>()
        }
        ExprKind::Field { object, .. } => count_ident_uses(object, name),
        ExprKind::Index { object, index } => {
            count_ident_uses(object, name) + count_ident_uses(index, name)
        }
        _ => 0,
    }
}

fn is_scalar_lit(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_)
    )
}

fn is_pure_cheap(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Ident(_)
    )
}

fn is_pure_expr(expr: &Expr, pure_fns: &HashSet<String>) -> bool {
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Ident(_) => true,
        ExprKind::Unary { expr, .. } => is_pure_expr(expr, pure_fns),
        ExprKind::Binary { left, right, .. } => {
            is_pure_expr(left, pure_fns) && is_pure_expr(right, pure_fns)
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            is_pure_expr(cond, pure_fns)
                && is_pure_expr(then_expr, pure_fns)
                && is_pure_expr(else_expr, pure_fns)
        }
        ExprKind::Call {
            callee,
            args,
            named_args,
        } => {
            if !named_args.is_empty() {
                return false;
            }
            let callee_pure = match &callee.kind {
                ExprKind::Ident(n) => pure_fns.contains(n),
                ExprKind::Field { object, field } => {
                    matches!(&object.kind, ExprKind::Ident(m) if m == "math" && field != "random")
                }
                _ => false,
            };
            callee_pure && args.iter().all(|a| is_pure_expr(a, pure_fns))
        }
        _ => false,
    }
}

fn collect_expr_idents(expr: &Expr, out: &mut HashSet<String>) {
    match &expr.kind {
        ExprKind::Ident(s) => {
            out.insert(s.clone());
        }
        ExprKind::Unary { expr, .. } => collect_expr_idents(expr, out),
        ExprKind::Binary { left, right, .. } => {
            collect_expr_idents(left, out);
            collect_expr_idents(right, out);
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            collect_expr_idents(cond, out);
            collect_expr_idents(then_expr, out);
            collect_expr_idents(else_expr, out);
        }
        ExprKind::Call { callee, args, .. } => {
            if !matches!(&callee.kind, ExprKind::Ident(_)) {
                collect_expr_idents(callee, out);
            }
            for a in args {
                collect_expr_idents(a, out);
            }
        }
        ExprKind::Field { object, .. } => collect_expr_idents(object, out),
        ExprKind::Index { object, index } => {
            collect_expr_idents(object, out);
            collect_expr_idents(index, out);
        }
        _ => {}
    }
}

fn collect_assigned_vars(stmts: &[Stmt], out: &mut HashMap<String, usize>) {
    for s in stmts {
        match s {
            Stmt::Assign {
                target: AssignTarget::Var(v),
                ..
            } => {
                *out.entry(v.clone()).or_insert(0) += 1;
            }
            Stmt::Assign {
                target: AssignTarget::Index { object, .. },
                ..
            } => {
                if let ExprKind::Ident(v) = &object.kind {
                    *out.entry(v.clone()).or_insert(0) += 2;
                }
            }
            Stmt::If {
                then_body,
                elifs,
                else_body,
                ..
            } => {
                collect_assigned_vars(then_body, out);
                for (_, b) in elifs {
                    collect_assigned_vars(b, out);
                }
                collect_assigned_vars(else_body, out);
            }
            Stmt::While { body, .. }
            | Stmt::OverboostBlock { body, .. } => {
                collect_assigned_vars(body, out);
            }
            Stmt::ForRange { var, body, .. } | Stmt::ForIter { var, body, .. } => {
                *out.entry(var.clone()).or_insert(0) += 2;
                collect_assigned_vars(body, out);
            }
            Stmt::ForPair {
                var1, var2, body, ..
            } => {
                *out.entry(var1.clone()).or_insert(0) += 2;
                *out.entry(var2.clone()).or_insert(0) += 2;
                collect_assigned_vars(body, out);
            }
            Stmt::MultiAssign { targets, .. } => {
                for t in targets {
                    if let AssignTarget::Var(v) = t {
                        *out.entry(v.clone()).or_insert(0) += 1;
                    }
                }
            }
            Stmt::UnpackAssign { targets, .. } => {
                for v in targets {
                    *out.entry(v.clone()).or_insert(0) += 1;
                }
            }
            Stmt::Try {
                try_body,
                err_var,
                except_body,
                finally_body,
                ..
            } => {
                collect_assigned_vars(try_body, out);
                if let Some(ev) = err_var {
                    *out.entry(ev.clone()).or_insert(0) += 2;
                }
                collect_assigned_vars(except_body, out);
                collect_assigned_vars(finally_body, out);
            }
            Stmt::Defer(s, _) => {
                collect_assigned_vars(&[(**s).clone()], out);
            }
            Stmt::Match { arms, .. } => {
                for a in arms {
                    collect_assigned_vars(&a.body, out);
                }
            }
            _ => {}
        }
    }
}

fn hoist_loop_invariants(
    loop_var: Option<&str>,
    body: Vec<Stmt>,
    pure_fns: &HashSet<String>,
) -> (Vec<Stmt>, Vec<Stmt>) {
    let mut assign_counts: HashMap<String, usize> = HashMap::new();
    collect_assigned_vars(&body, &mut assign_counts);
    if let Some(lv) = loop_var {
        *assign_counts.entry(lv.to_string()).or_insert(0) += 2;
    }

    let mut hoisted = Vec::new();
    let mut hoisted_names = HashSet::new();
    let mut remaining = Vec::new();
    let mut mutated_vars: HashSet<String> = assign_counts.keys().cloned().collect();

    for s in body {
        if let Stmt::Assign {
            target: AssignTarget::Var(ref v),
            op: AssignOp::Set,
            ref value,
            ..
        } = s
        {
            let count = assign_counts.get(v).copied().unwrap_or(0);
            if count == 1 && !matches!(value.kind, ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_)) && is_pure_expr(value, pure_fns) {
                let mut used = HashSet::new();
                collect_expr_idents(value, &mut used);
                let depends_on_loop = used.iter().any(|u| {
                    if hoisted_names.contains(u) {
                        false
                    } else {
                        mutated_vars.contains(u)
                    }
                });
                if !depends_on_loop {
                    hoisted_names.insert(v.clone());
                    mutated_vars.remove(v);
                    hoisted.push(s);
                    continue;
                }
            }
        }
        remaining.push(s);
    }

    (hoisted, remaining)
}

fn subst_expr(expr: &Expr, map: &HashMap<String, Expr>, id_gen: &mut IdGen) -> Expr {
    let sp = expr.span;
    let kind = match &expr.kind {
        ExprKind::Ident(name) => {
            if let Some(rep) = map.get(name) {
                let mut cloned = rep.clone();
                id_gen.reassign_expr(&mut cloned);
                return cloned;
            }
            expr.kind.clone()
        }
        ExprKind::Unary { op, expr: inner } => ExprKind::Unary {
            op: *op,
            expr: Box::new(subst_expr(inner, map, id_gen)),
        },
        ExprKind::Binary { op, left, right } => ExprKind::Binary {
            op: *op,
            left: Box::new(subst_expr(left, map, id_gen)),
            right: Box::new(subst_expr(right, map, id_gen)),
        },
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => ExprKind::Ternary {
            cond: Box::new(subst_expr(cond, map, id_gen)),
            then_expr: Box::new(subst_expr(then_expr, map, id_gen)),
            else_expr: Box::new(subst_expr(else_expr, map, id_gen)),
        },
        ExprKind::Call {
            callee,
            args,
            named_args,
        } => ExprKind::Call {
            callee: Box::new(subst_expr(callee, map, id_gen)),
            args: args.iter().map(|a| subst_expr(a, map, id_gen)).collect(),
            named_args: named_args
                .iter()
                .map(|(k, v)| (k.clone(), subst_expr(v, map, id_gen)))
                .collect(),
        },
        ExprKind::Field { object, field } => ExprKind::Field {
            object: Box::new(subst_expr(object, map, id_gen)),
            field: field.clone(),
        },
        ExprKind::Index { object, index } => ExprKind::Index {
            object: Box::new(subst_expr(object, map, id_gen)),
            index: Box::new(subst_expr(index, map, id_gen)),
        },
        _ => expr.kind.clone(),
    };
    Expr {
        id: id_gen.next_id(),
        kind,
        span: sp,
    }
}

fn subst_stmt(stmt: &Stmt, map: &HashMap<String, Expr>, id_gen: &mut IdGen) -> Stmt {
    match stmt {
        Stmt::Assign {
            target,
            ty,
            op,
            value,
            span,
        } => {
            let new_target = match target {
                AssignTarget::Var(v) => AssignTarget::Var(v.clone()),
                AssignTarget::Field { object, field } => AssignTarget::Field {
                    object: subst_expr(object, map, id_gen),
                    field: field.clone(),
                },
                AssignTarget::Index { object, index } => AssignTarget::Index {
                    object: subst_expr(object, map, id_gen),
                    index: subst_expr(index, map, id_gen),
                },
            };
            Stmt::Assign {
                target: new_target,
                ty: ty.clone(),
                op: *op,
                value: subst_expr(value, map, id_gen),
                span: *span,
            }
        }
        Stmt::Expr(e) => Stmt::Expr(subst_expr(e, map, id_gen)),
        Stmt::If {
            cond,
            then_body,
            elifs,
            else_body,
            span,
        } => Stmt::If {
            cond: subst_expr(cond, map, id_gen),
            then_body: then_body.iter().map(|s| subst_stmt(s, map, id_gen)).collect(),
            elifs: elifs
                .iter()
                .map(|(c, b)| {
                    (
                        subst_expr(c, map, id_gen),
                        b.iter().map(|s| subst_stmt(s, map, id_gen)).collect(),
                    )
                })
                .collect(),
            else_body: else_body.iter().map(|s| subst_stmt(s, map, id_gen)).collect(),
            span: *span,
        },
        Stmt::OverboostBlock { body, span } => Stmt::OverboostBlock {
            body: body.iter().map(|s| subst_stmt(s, map, id_gen)).collect(),
            span: *span,
        },
        Stmt::Return(v, sp) => Stmt::Return(v.as_ref().map(|e| subst_expr(e, map, id_gen)), *sp),
        other => other.clone(),
    }
}

fn has_break_or_continue(stmts: &[Stmt]) -> bool {
    for s in stmts {
        match s {
            Stmt::Break(_) | Stmt::Continue(_) => return true,
            Stmt::If {
                then_body,
                elifs,
                else_body,
                ..
            } => {
                if has_break_or_continue(then_body)
                    || elifs.iter().any(|(_, b)| has_break_or_continue(b))
                    || has_break_or_continue(else_body)
                {
                    return true;
                }
            }
            Stmt::OverboostBlock { body, .. } => {
                if has_break_or_continue(body) {
                    return true;
                }
            }
            Stmt::Match { arms, .. } => {
                if arms.iter().any(|a| has_break_or_continue(&a.body)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn has_nested_control(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| {
        matches!(
            s,
            Stmt::While { .. } | Stmt::ForRange { .. } | Stmt::ForIter { .. }
        )
    })
}

fn is_self_tail_recursive(fd: &FnDef) -> bool {
    let mut found = false;
    check_tco_stmts(&fd.body, &fd.name, &mut found);
    found
}

fn check_tco_stmts(stmts: &[Stmt], fname: &str, found: &mut bool) {
    for s in stmts {
        match s {
            Stmt::Return(Some(e), _) => {
                if let ExprKind::Call { callee, .. } = &e.kind {
                    if let ExprKind::Ident(n) = &callee.kind {
                        if n == fname {
                            *found = true;
                        }
                    }
                }
            }
            Stmt::If {
                then_body,
                elifs,
                else_body,
                ..
            } => {
                check_tco_stmts(then_body, fname, found);
                for (_, b) in elifs {
                    check_tco_stmts(b, fname, found);
                }
                check_tco_stmts(else_body, fname, found);
            }
            Stmt::OverboostBlock { body, .. } => {
                check_tco_stmts(body, fname, found);
            }
            Stmt::Match { arms, .. } => {
                for a in arms {
                    check_tco_stmts(&a.body, fname, found);
                }
            }
            _ => {}
        }
    }
}

fn pow2_shift(n: i64) -> Option<i64> {
    if n >= 2 && (n & (n - 1)) == 0 && n <= (1i64 << 30) {
        Some(n.trailing_zeros() as i64)
    } else {
        None
    }
}

struct OptCtx<'a> {
    level: OptLevel,
    in_overboost: bool,
    stats: &'a mut OptStats,
    inline_map: &'a HashMap<String, InlineCandidate>,
    pure_fns: &'a HashSet<String>,
    expr_types: Option<&'a HashMap<usize, Type>>,
    id_gen: &'a mut IdGen,
    const_env: HashMap<String, Expr>,
}

impl<'a> OptCtx<'a> {
    fn is_definitely_int(&self, expr: &Expr) -> bool {
        if matches!(expr.kind, ExprKind::Int(_)) {
            return true;
        }
        if let Some(et) = self.expr_types {
            return et.get(&expr.id) == Some(&Type::Int);
        }
        false
    }

    fn is_definitely_float(&self, expr: &Expr) -> bool {
        if matches!(expr.kind, ExprKind::Float(_)) {
            return true;
        }
        if let Some(et) = self.expr_types {
            return et.get(&expr.id) == Some(&Type::Float);
        }
        false
    }

    fn prop_enabled(&self) -> bool {
        self.in_overboost || matches!(self.level, OptLevel::Boost2 | OptLevel::Overboost | OptLevel::Ultra)
    }

    fn invalidate_assigned(&mut self, stmts: &[Stmt]) {
        let mut counts = HashMap::new();
        collect_assigned_vars(stmts, &mut counts);
        for k in counts.keys() {
            self.const_env.remove(k);
        }
    }

    fn opt_stmts(&mut self, stmts: Vec<Stmt>) -> Vec<Stmt> {
        let mut out = Vec::new();
        let mut terminated = false;
        for s in stmts {
            if terminated {
                self.stats.dead_stmts_removed += 1;
                continue;
            }
            let expanded = self.opt_stmt(s);
            for es in expanded {
                if matches!(es, Stmt::Return(_, _) | Stmt::Break(_) | Stmt::Continue(_)) {
                    terminated = true;
                }
                if !matches!(es, Stmt::Pass(_)) {
                    out.push(es);
                }
            }
        }
        out
    }

    fn opt_stmt(&mut self, stmt: Stmt) -> Vec<Stmt> {
        match stmt {
            Stmt::OverboostBlock { body, span } => {
                let prev = self.in_overboost;
                self.in_overboost = true;
                let opt_body = self.opt_stmts(body);
                self.in_overboost = prev;
                vec![Stmt::OverboostBlock {
                    body: opt_body,
                    span,
                }]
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
                        *object = self.opt_expr(object.clone());
                    }
                    AssignTarget::Index { object, index } => {
                        *object = self.opt_expr(object.clone());
                        *index = self.opt_expr(index.clone());
                    }
                }
                let v = self.opt_expr(value);
                if let AssignTarget::Var(ref name) = target {
                    if op == AssignOp::Set && is_scalar_lit(&v) && self.prop_enabled() {
                        // Only propagate scalar literals safely
                        if ty.is_none() || matches!(ty.as_ref().map(|t| t.name.as_str()), Some("int" | "bool" | "str")) {
                            self.const_env.insert(name.clone(), v.clone());
                        } else {
                            self.const_env.remove(name);
                        }
                    } else {
                        self.const_env.remove(name);
                    }
                }
                vec![Stmt::Assign {
                    target,
                    ty,
                    op,
                    value: v,
                    span,
                }]
            }
            Stmt::Expr(e) => vec![Stmt::Expr(self.opt_expr(e))],
            Stmt::Return(val, sp) => vec![Stmt::Return(val.map(|e| self.opt_expr(e)), sp)],
            Stmt::If {
                cond,
                then_body,
                elifs,
                else_body,
                span,
            } => {
                let c = self.opt_expr(cond);
                if let ExprKind::Bool(b) = c.kind {
                    self.stats.dead_stmts_removed += 1;
                    if b {
                        return self.opt_stmts(then_body);
                    } else {
                        for (ec, eb) in elifs {
                            let oc = self.opt_expr(ec);
                            if let ExprKind::Bool(eb_val) = oc.kind {
                                if eb_val {
                                    return self.opt_stmts(eb);
                                }
                            } else {
                                let saved = self.const_env.clone();
                                let tb = self.opt_stmts(eb);
                                self.const_env = saved.clone();
                                let ebody = self.opt_stmts(else_body);
                                self.const_env = saved;
                                self.invalidate_assigned(&tb);
                                self.invalidate_assigned(&ebody);
                                return vec![Stmt::If {
                                    cond: oc,
                                    then_body: tb,
                                    elifs: Vec::new(),
                                    else_body: ebody,
                                    span,
                                }];
                            }
                        }
                        return self.opt_stmts(else_body);
                    }
                }
                let saved = self.const_env.clone();
                let tb = self.opt_stmts(then_body);
                let mut new_elifs = Vec::new();
                for (ec, eb) in elifs {
                    self.const_env = saved.clone();
                    let oc = self.opt_expr(ec);
                    let ob = self.opt_stmts(eb);
                    new_elifs.push((oc, ob));
                }
                self.const_env = saved.clone();
                let ebody = self.opt_stmts(else_body);
                self.const_env = saved;
                self.invalidate_assigned(&tb);
                for (_, ob) in &new_elifs {
                    self.invalidate_assigned(ob);
                }
                self.invalidate_assigned(&ebody);
                vec![Stmt::If {
                    cond: c,
                    then_body: tb,
                    elifs: new_elifs,
                    else_body: ebody,
                    span,
                }]
            }
            Stmt::While { cond, body, span } => {
                self.invalidate_assigned(&body);
                let c = self.opt_expr(cond);
                if let ExprKind::Bool(false) = c.kind {
                    self.stats.dead_stmts_removed += 1;
                    return Vec::new();
                }
                let saved = self.const_env.clone();
                self.const_env.clear();
                let mut b = self.opt_stmts(body);
                self.const_env = saved;

                let mut out = Vec::new();
                if self.in_overboost {
                    let (hoisted, rem) = hoist_loop_invariants(None, b, self.pure_fns);
                    if !hoisted.is_empty() {
                        self.stats.invariants_hoisted += hoisted.len();
                        out.extend(hoisted);
                    }
                    b = rem;
                }
                out.push(Stmt::While {
                    cond: c,
                    body: b,
                    span,
                });
                out
            }
            Stmt::ForRange {
                var,
                start,
                end,
                inclusive,
                step,
                body,
                decorators,
                span,
            } => {
                let s = self.opt_expr(start);
                let e = self.opt_expr(end);
                let st = step.map(|x| self.opt_expr(x));
                let saved = self.const_env.clone();
                self.const_env.remove(&var);
                self.invalidate_assigned(&body);
                let mut b = self.opt_stmts(body);
                self.const_env = saved;
                self.const_env.remove(&var);
                self.invalidate_assigned(&b);

                let has_unroll_dec = decorators.iter().any(|d| d.name == "unroll");
                let has_parallel_dec = decorators
                    .iter()
                    .any(|d| d.name == "parallel" || (d.name == "overboost" && d.args.iter().any(|a| a == "parallel")));
                let step_is_one =
                    st.is_none() || matches!(st, Some(Expr { kind: ExprKind::Int(1), .. }));

                if !has_parallel_dec && step_is_one && !has_break_or_continue(&b) {
                    if let (ExprKind::Int(sv), ExprKind::Int(ev)) = (&s.kind, &e.kind) {
                        let count = if inclusive { ev - sv + 1 } else { ev - sv };
                        let max_auto = if self.level == OptLevel::Ultra { 16 } else { 8 };
                        let can_unroll = if has_unroll_dec {
                            count >= 0 && count <= 32
                        } else {
                            self.in_overboost
                                && count >= 0
                                && count <= max_auto
                                && b.len() <= 4
                                && !has_nested_control(&b)
                        };
                        if can_unroll {
                            self.stats.loops_unrolled += 1;
                            let mut unrolled = Vec::new();
                            for idx in 0..count {
                                let mut sub_map = HashMap::new();
                                sub_map.insert(
                                    var.clone(),
                                    Expr {
                                        id: self.id_gen.next_id(),
                                        kind: ExprKind::Int(sv + idx),
                                        span,
                                    },
                                );
                                for stmt in &b {
                                    unrolled.push(subst_stmt(stmt, &sub_map, self.id_gen));
                                }
                            }
                            return unrolled;
                        }
                    }
                }

                let mut out = Vec::new();
                if self.in_overboost && !has_parallel_dec {
                    let (hoisted, rem) = hoist_loop_invariants(Some(&var), b, self.pure_fns);
                    if !hoisted.is_empty() {
                        self.stats.invariants_hoisted += hoisted.len();
                        out.extend(hoisted);
                    }
                    b = rem;
                }

                out.push(Stmt::ForRange {
                    var,
                    start: s,
                    end: e,
                    inclusive,
                    step: st,
                    body: b,
                    decorators,
                    span,
                });
                out
            }
            Stmt::ForIter {
                var,
                iter,
                body,
                decorators,
                span,
            } => {
                let it = self.opt_expr(iter);
                let saved = self.const_env.clone();
                self.const_env.remove(&var);
                self.invalidate_assigned(&body);
                let mut b = self.opt_stmts(body);
                self.const_env = saved;
                self.const_env.remove(&var);
                self.invalidate_assigned(&b);

                let has_parallel_dec = decorators.iter().any(|d| d.name == "parallel");
                let mut out = Vec::new();
                if self.in_overboost && !has_parallel_dec {
                    let (hoisted, rem) = hoist_loop_invariants(Some(&var), b, self.pure_fns);
                    if !hoisted.is_empty() {
                        self.stats.invariants_hoisted += hoisted.len();
                        out.extend(hoisted);
                    }
                    b = rem;
                }
                out.push(Stmt::ForIter {
                    var,
                    iter: it,
                    body: b,
                    decorators,
                    span,
                });
                out
            }
            Stmt::Match { expr, arms, span } => {
                let e = self.opt_expr(expr);
                let saved = self.const_env.clone();
                let mut new_arms = Vec::new();
                for a in arms {
                    self.const_env = saved.clone();
                    let pat = if a.is_wildcard {
                        a.pattern
                    } else {
                        self.opt_expr(a.pattern)
                    };
                    let body = self.opt_stmts(a.body);
                    new_arms.push(MatchArm {
                        pattern: pat,
                        is_wildcard: a.is_wildcard,
                        body,
                        span: a.span,
                    });
                }
                self.const_env = saved;
                for a in &new_arms {
                    self.invalidate_assigned(&a.body);
                }
                vec![Stmt::Match {
                    expr: e,
                    arms: new_arms,
                    span,
                }]
            }
            Stmt::MultiAssign {
                targets,
                values,
                span,
            } => {
                let new_vals: Vec<Expr> = values.into_iter().map(|v| self.opt_expr(v)).collect();
                for t in &targets {
                    if let AssignTarget::Var(v) = t {
                        self.const_env.remove(v);
                    }
                }
                vec![Stmt::MultiAssign {
                    targets,
                    values: new_vals,
                    span,
                }]
            }
            Stmt::UnpackAssign {
                targets,
                value,
                span,
            } => {
                let v = self.opt_expr(value);
                for t in &targets {
                    self.const_env.remove(t);
                }
                vec![Stmt::UnpackAssign {
                    targets,
                    value: v,
                    span,
                }]
            }
            Stmt::ForPair {
                var1,
                var2,
                iter,
                is_enumerate,
                body,
                decorators,
                span,
            } => {
                let it = self.opt_expr(iter);
                let saved = self.const_env.clone();
                self.const_env.remove(&var1);
                self.const_env.remove(&var2);
                self.invalidate_assigned(&body);
                let b = self.opt_stmts(body);
                self.const_env = saved;
                self.const_env.remove(&var1);
                self.const_env.remove(&var2);
                self.invalidate_assigned(&b);
                vec![Stmt::ForPair {
                    var1,
                    var2,
                    iter: it,
                    is_enumerate,
                    body: b,
                    decorators,
                    span,
                }]
            }
            Stmt::Try {
                try_body,
                err_var,
                except_body,
                finally_body,
                span,
            } => {
                let saved = self.const_env.clone();
                self.const_env.clear();
                let tb = self.opt_stmts(try_body);
                self.const_env.clear();
                let eb = self.opt_stmts(except_body);
                self.const_env.clear();
                let fb = self.opt_stmts(finally_body);
                self.const_env = saved;
                self.invalidate_assigned(&tb);
                self.invalidate_assigned(&eb);
                self.invalidate_assigned(&fb);
                vec![Stmt::Try {
                    try_body: tb,
                    err_var,
                    except_body: eb,
                    finally_body: fb,
                    span,
                }]
            }
            Stmt::Raise(e, sp) => vec![Stmt::Raise(self.opt_expr(e), sp)],
            Stmt::Defer(s, sp) => {
                let saved = self.const_env.clone();
                self.const_env.clear();
                let mut v = self.opt_stmt(*s);
                self.const_env = saved;
                if let Some(first) = v.pop() {
                    vec![Stmt::Defer(Box::new(first), sp)]
                } else {
                    Vec::new()
                }
            }
            other => vec![other],
        }
    }

    fn opt_expr(&mut self, expr: Expr) -> Expr {
        let sp = expr.span;
        let id = expr.id;
        match expr.kind {
            ExprKind::Ident(ref name) => {
                if self.prop_enabled() {
                    if let Some(c) = self.const_env.get(name).cloned() {
                        self.stats.constants_propagated += 1;
                        return Expr {
                            id,
                            kind: c.kind,
                            span: sp,
                        };
                    }
                }
                expr
            }
            ExprKind::FString(parts) => Expr {
                id,
                kind: ExprKind::FString(
                    parts
                        .into_iter()
                        .map(|p| match p {
                            FExprPart::Literal(l) => FExprPart::Literal(l),
                            FExprPart::Expr(e) => FExprPart::Expr(self.opt_expr(e)),
                        })
                        .collect(),
                ),
                span: sp,
            },
            ExprKind::List(items) => Expr {
                id,
                kind: ExprKind::List(items.into_iter().map(|i| self.opt_expr(i)).collect()),
                span: sp,
            },
            ExprKind::Tuple(items) => Expr {
                id,
                kind: ExprKind::Tuple(items.into_iter().map(|i| self.opt_expr(i)).collect()),
                span: sp,
            },
            ExprKind::TupleIndex { object, index } => Expr {
                id,
                kind: ExprKind::TupleIndex {
                    object: Box::new(self.opt_expr(*object)),
                    index,
                },
                span: sp,
            },
            ExprKind::Set(items) => Expr {
                id,
                kind: ExprKind::Set(items.into_iter().map(|i| self.opt_expr(i)).collect()),
                span: sp,
            },
            ExprKind::ListComp {
                expr: body,
                var,
                start,
                end,
                inclusive,
                iter,
                cond,
            } => {
                let s = start.map(|x| Box::new(self.opt_expr(*x)));
                let e = end.map(|x| Box::new(self.opt_expr(*x)));
                let it = iter.map(|x| Box::new(self.opt_expr(*x)));
                let saved = self.const_env.remove(&var);
                let b = Box::new(self.opt_expr(*body));
                let c = cond.map(|x| Box::new(self.opt_expr(*x)));
                if let Some(prev) = saved {
                    self.const_env.insert(var.clone(), prev);
                }
                Expr {
                    id,
                    kind: ExprKind::ListComp {
                        expr: b,
                        var,
                        start: s,
                        end: e,
                        inclusive,
                        iter: it,
                        cond: c,
                    },
                    span: sp,
                }
            }
            ExprKind::Lambda {
                params,
                ret_ty,
                body,
            } => {
                let saved = self.const_env.clone();
                for p in &params {
                    self.const_env.remove(&p.name);
                }
                let b = Box::new(self.opt_expr(*body));
                self.const_env = saved;
                Expr {
                    id,
                    kind: ExprKind::Lambda {
                        params,
                        ret_ty,
                        body: b,
                    },
                    span: sp,
                }
            }
            ExprKind::Map(pairs) => Expr {
                id,
                kind: ExprKind::Map(
                    pairs
                        .into_iter()
                        .map(|(k, v)| (self.opt_expr(k), self.opt_expr(v)))
                        .collect(),
                ),
                span: sp,
            },
            ExprKind::Unary { op, expr: inner } => {
                let i = self.opt_expr(*inner);
                match (op, &i.kind) {
                    (UnaryOp::Neg, ExprKind::Int(n)) => {
                        self.stats.constants_folded += 1;
                        return Expr {
                            id,
                            kind: ExprKind::Int(n.wrapping_neg()),
                            span: sp,
                        };
                    }
                    (UnaryOp::Neg, ExprKind::Float(f)) => {
                        self.stats.constants_folded += 1;
                        return Expr {
                            id,
                            kind: ExprKind::Float(-f),
                            span: sp,
                        };
                    }
                    (UnaryOp::Not, ExprKind::Bool(b)) => {
                        self.stats.constants_folded += 1;
                        return Expr {
                            id,
                            kind: ExprKind::Bool(!b),
                            span: sp,
                        };
                    }
                    (UnaryOp::BitNot, ExprKind::Int(n)) => {
                        self.stats.constants_folded += 1;
                        return Expr {
                            id,
                            kind: ExprKind::Int(!n),
                            span: sp,
                        };
                    }
                    _ => Expr {
                        id,
                        kind: ExprKind::Unary {
                            op,
                            expr: Box::new(i),
                        },
                        span: sp,
                    },
                }
            }
            ExprKind::Binary { op, left, right } => {
                let l = self.opt_expr(*left);
                let r = self.opt_expr(*right);

                // Constant folding
                if let Some(folded) = self.fold_binary(op, &l.kind, &r.kind, id, sp) {
                    self.stats.constants_folded += 1;
                    return folded;
                }

                // Type-aware strength reduction (int mul 2^k -> shift, float div 2^k -> mul inv)
                if self.prop_enabled() {
                    if let Some(sr) = self.strength_reduce(op, &l, &r, id, sp) {
                        self.stats.strength_reductions += 1;
                        return sr;
                    }
                }

                // Algebraic simplifications
                if let Some(simp) = self.simplify_binary(op, &l, &r, id, sp) {
                    self.stats.algebraic_simplifications += 1;
                    return simp;
                }

                Expr {
                    id,
                    kind: ExprKind::Binary {
                        op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    span: sp,
                }
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.opt_expr(*cond);
                let t = self.opt_expr(*then_expr);
                let e = self.opt_expr(*else_expr);
                if let ExprKind::Bool(b) = c.kind {
                    self.stats.constants_folded += 1;
                    return if b { t } else { e };
                }
                Expr {
                    id,
                    kind: ExprKind::Ternary {
                        cond: Box::new(c),
                        then_expr: Box::new(t),
                        else_expr: Box::new(e),
                    },
                    span: sp,
                }
            }
            ExprKind::Call {
                callee,
                args,
                named_args,
            } => {
                let c = self.opt_expr(*callee);
                let args: Vec<Expr> = args.into_iter().map(|a| self.opt_expr(a)).collect();
                let named_args: Vec<(String, Expr)> = named_args
                    .into_iter()
                    .map(|(k, v)| (k, self.opt_expr(v)))
                    .collect();

                if named_args.is_empty() {
                    if let ExprKind::Ident(ref fname) = c.kind {
                        if let Some(cand) = self.inline_map.get(fname) {
                            if cand.params.len() == args.len() {
                                let safe = cand.params.iter().zip(args.iter()).all(|(p, a)| {
                                    is_pure_cheap(a) || count_ident_uses(&cand.body_expr, p) <= 1
                                });
                                if safe {
                                    let mut map = HashMap::new();
                                    for (p, a) in cand.params.iter().zip(args.into_iter()) {
                                        map.insert(p.clone(), a);
                                    }
                                    self.stats.functions_inlined += 1;
                                    return subst_expr(&cand.body_expr, &map, self.id_gen);
                                }
                            }
                        }
                    }
                }

                Expr {
                    id,
                    kind: ExprKind::Call {
                        callee: Box::new(c),
                        args,
                        named_args,
                    },
                    span: sp,
                }
            }
            ExprKind::Field { object, field } => Expr {
                id,
                kind: ExprKind::Field {
                    object: Box::new(self.opt_expr(*object)),
                    field,
                },
                span: sp,
            },
            ExprKind::Index { object, index } => Expr {
                id,
                kind: ExprKind::Index {
                    object: Box::new(self.opt_expr(*object)),
                    index: Box::new(self.opt_expr(*index)),
                },
                span: sp,
            },
            ExprKind::Slice { object, start, end } => Expr {
                id,
                kind: ExprKind::Slice {
                    object: Box::new(self.opt_expr(*object)),
                    start: start.map(|s| Box::new(self.opt_expr(*s))),
                    end: end.map(|e| Box::new(self.opt_expr(*e))),
                },
                span: sp,
            },
            ExprKind::Intrinsic { name, args } => Expr {
                id,
                kind: ExprKind::Intrinsic {
                    name,
                    args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
                },
                span: sp,
            },
            _ => expr,
        }
    }

    fn strength_reduce(
        &mut self,
        op: BinOp,
        l: &Expr,
        r: &Expr,
        id: usize,
        span: crate::token::Span,
    ) -> Option<Expr> {
        // Integer multiply by power of 2 -> left shift
        if op == BinOp::Mul && self.is_definitely_int(l) {
            if let ExprKind::Int(n) = r.kind {
                if let Some(sh) = pow2_shift(n) {
                    return Some(Expr {
                        id,
                        kind: ExprKind::Binary {
                            op: BinOp::Shl,
                            left: Box::new(l.clone()),
                            right: Box::new(Expr {
                                id: self.id_gen.next_id(),
                                kind: ExprKind::Int(sh),
                                span,
                            }),
                        },
                        span,
                    });
                }
            }
        }
        if op == BinOp::Mul && self.is_definitely_int(r) {
            if let ExprKind::Int(n) = l.kind {
                if let Some(sh) = pow2_shift(n) {
                    return Some(Expr {
                        id,
                        kind: ExprKind::Binary {
                            op: BinOp::Shl,
                            left: Box::new(r.clone()),
                            right: Box::new(Expr {
                                id: self.id_gen.next_id(),
                                kind: ExprKind::Int(sh),
                                span,
                            }),
                        },
                        span,
                    });
                }
            }
        }
        // Float divide by exact power of 2 -> multiply by reciprocal
        if op == BinOp::Div && self.is_definitely_float(l) {
            if let ExprKind::Float(f) = r.kind {
                if f == 2.0 || f == 4.0 || f == 8.0 || f == 16.0 || f == 32.0 {
                    return Some(Expr {
                        id,
                        kind: ExprKind::Binary {
                            op: BinOp::Mul,
                            left: Box::new(l.clone()),
                            right: Box::new(Expr {
                                id: self.id_gen.next_id(),
                                kind: ExprKind::Float(1.0 / f),
                                span,
                            }),
                        },
                        span,
                    });
                }
            }
        }
        // x ** 4 -> (x * x) * (x * x)
        if op == BinOp::Pow && matches!(r.kind, ExprKind::Int(4)) && is_pure_cheap(l) {
            let mut l2 = l.clone();
            let mut l3 = l.clone();
            let mut l4 = l.clone();
            self.id_gen.reassign_expr(&mut l2);
            self.id_gen.reassign_expr(&mut l3);
            self.id_gen.reassign_expr(&mut l4);
            let sq1 = Expr {
                id: self.id_gen.next_id(),
                kind: ExprKind::Binary {
                    op: BinOp::Mul,
                    left: Box::new(l.clone()),
                    right: Box::new(l2),
                },
                span,
            };
            let sq2 = Expr {
                id: self.id_gen.next_id(),
                kind: ExprKind::Binary {
                    op: BinOp::Mul,
                    left: Box::new(l3),
                    right: Box::new(l4),
                },
                span,
            };
            return Some(Expr {
                id,
                kind: ExprKind::Binary {
                    op: BinOp::Mul,
                    left: Box::new(sq1),
                    right: Box::new(sq2),
                },
                span,
            });
        }
        None
    }

    fn fold_binary(
        &self,
        op: BinOp,
        l: &ExprKind,
        r: &ExprKind,
        id: usize,
        span: crate::token::Span,
    ) -> Option<Expr> {
        let kind = match (op, l, r) {
            (BinOp::Add, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Int(a.wrapping_add(*b)),
            (BinOp::Sub, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Int(a.wrapping_sub(*b)),
            (BinOp::Mul, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Int(a.wrapping_mul(*b)),
            (BinOp::Div, ExprKind::Int(a), ExprKind::Int(b)) if *b != 0 => {
                ExprKind::Float(*a as f64 / *b as f64)
            }
            (BinOp::FloorDiv, ExprKind::Int(a), ExprKind::Int(b)) if *b != 0 => {
                ExprKind::Int(a.div_euclid(*b))
            }
            (BinOp::Mod, ExprKind::Int(a), ExprKind::Int(b)) if *b != 0 => {
                ExprKind::Int(a.rem_euclid(*b))
            }
            (BinOp::Pow, ExprKind::Int(a), ExprKind::Int(b)) if *b >= 0 && *b <= 30 => {
                ExprKind::Int(a.wrapping_pow(*b as u32))
            }
            (BinOp::BitAnd, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Int(a & b),
            (BinOp::BitOr, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Int(a | b),
            (BinOp::BitXor, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Int(a ^ b),
            (BinOp::Shl, ExprKind::Int(a), ExprKind::Int(b)) if *b >= 0 && *b < 64 => {
                ExprKind::Int(a << b)
            }
            (BinOp::Shr, ExprKind::Int(a), ExprKind::Int(b)) if *b >= 0 && *b < 64 => {
                ExprKind::Int(a >> b)
            }
            (BinOp::Eq, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Bool(a == b),
            (BinOp::Neq, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Bool(a != b),
            (BinOp::Lt, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Bool(a < b),
            (BinOp::Le, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Bool(a <= b),
            (BinOp::Gt, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Bool(a > b),
            (BinOp::Ge, ExprKind::Int(a), ExprKind::Int(b)) => ExprKind::Bool(a >= b),

            (BinOp::Add, ExprKind::Float(a), ExprKind::Float(b)) => ExprKind::Float(a + b),
            (BinOp::Sub, ExprKind::Float(a), ExprKind::Float(b)) => ExprKind::Float(a - b),
            (BinOp::Mul, ExprKind::Float(a), ExprKind::Float(b)) => ExprKind::Float(a * b),
            (BinOp::Div, ExprKind::Float(a), ExprKind::Float(b)) if *b != 0.0 => {
                ExprKind::Float(a / b)
            }
            (BinOp::And, ExprKind::Bool(a), ExprKind::Bool(b)) => ExprKind::Bool(*a && *b),
            (BinOp::Or, ExprKind::Bool(a), ExprKind::Bool(b)) => ExprKind::Bool(*a || *b),
            (BinOp::Eq, ExprKind::Bool(a), ExprKind::Bool(b)) => ExprKind::Bool(a == b),
            (BinOp::Neq, ExprKind::Bool(a), ExprKind::Bool(b)) => ExprKind::Bool(a != b),
            (BinOp::Add, ExprKind::Str(a), ExprKind::Str(b)) => {
                ExprKind::Str(format!("{}{}", a, b))
            }
            _ => return None,
        };
        Some(Expr { id, kind, span })
    }

    fn simplify_binary(
        &mut self,
        op: BinOp,
        l: &Expr,
        r: &Expr,
        id: usize,
        span: crate::token::Span,
    ) -> Option<Expr> {
        match (op, &l.kind, &r.kind) {
            (BinOp::Add, _, ExprKind::Int(0)) | (BinOp::Sub, _, ExprKind::Int(0)) => {
                Some(l.clone())
            }
            (BinOp::Add, ExprKind::Int(0), _) => Some(r.clone()),
            (BinOp::Mul, _, ExprKind::Int(1)) => Some(l.clone()),
            (BinOp::Div, _, ExprKind::Float(f)) if *f == 1.0 => Some(l.clone()),
            (BinOp::Mul, ExprKind::Int(1), _) => Some(r.clone()),
            (BinOp::Mul, _, ExprKind::Int(0)) if is_pure_cheap(l) => Some(Expr {
                id,
                kind: ExprKind::Int(0),
                span,
            }),
            (BinOp::Mul, ExprKind::Int(0), _) if is_pure_cheap(r) => Some(Expr {
                id,
                kind: ExprKind::Int(0),
                span,
            }),
            (BinOp::Pow, _, ExprKind::Int(0)) if is_pure_cheap(l) => Some(Expr {
                id,
                kind: ExprKind::Int(1),
                span,
            }),
            (BinOp::Pow, _, ExprKind::Int(1)) => Some(l.clone()),
            (BinOp::Pow, _, ExprKind::Int(2)) if is_pure_cheap(l) => {
                let mut l2 = l.clone();
                self.id_gen.reassign_expr(&mut l2);
                Some(Expr {
                    id,
                    kind: ExprKind::Binary {
                        op: BinOp::Mul,
                        left: Box::new(l.clone()),
                        right: Box::new(l2),
                    },
                    span,
                })
            }
            (BinOp::Pow, _, ExprKind::Int(3)) if is_pure_cheap(l) => {
                let mut l2 = l.clone();
                let mut l3 = l.clone();
                self.id_gen.reassign_expr(&mut l2);
                self.id_gen.reassign_expr(&mut l3);
                let sq = Expr {
                    id: self.id_gen.next_id(),
                    kind: ExprKind::Binary {
                        op: BinOp::Mul,
                        left: Box::new(l.clone()),
                        right: Box::new(l2),
                    },
                    span,
                };
                Some(Expr {
                    id,
                    kind: ExprKind::Binary {
                        op: BinOp::Mul,
                        left: Box::new(sq),
                        right: Box::new(l3),
                    },
                    span,
                })
            }
            (BinOp::And, ExprKind::Bool(true), _) => Some(r.clone()),
            (BinOp::And, ExprKind::Bool(false), _) => Some(Expr {
                id,
                kind: ExprKind::Bool(false),
                span,
            }),
            (BinOp::Or, ExprKind::Bool(false), _) => Some(r.clone()),
            (BinOp::Or, ExprKind::Bool(true), _) => Some(Expr {
                id,
                kind: ExprKind::Bool(true),
                span,
            }),
            _ => None,
        }
    }
}
