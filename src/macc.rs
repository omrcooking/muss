use crate::ast::*;
use crate::types::{Type, TypeInfo};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub line: usize,
    pub col: usize,
    pub message: String,
    pub hint: String,
}

#[derive(Debug, Clone)]
pub struct MaccReport {
    pub file: PathBuf,
    pub diagnostics: Vec<Diagnostic>,
    pub checks_run: usize,
    pub functions_checked: usize,
    pub structs_checked: usize,
}

impl MaccReport {
    pub fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }

    pub fn warning_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count()
    }

    pub fn has_errors(&self) -> bool {
        self.error_count() > 0
    }

    pub fn score(&self) -> u32 {
        if self.has_errors() {
            return 0;
        }
        let penalty = (self.warning_count() as u32).saturating_mul(5);
        100u32.saturating_sub(penalty).max(50)
    }

    pub fn format_human(&self, use_color: bool) -> String {
        let mut out = String::new();
        let (red, yellow, green, cyan, bold, reset) = if use_color {
            ("\x1b[31m", "\x1b[33m", "\x1b[32m", "\x1b[36m", "\x1b[1m", "\x1b[0m")
        } else {
            ("", "", "", "", "", "")
        };
        for d in &self.diagnostics {
            let (sev_color, sev_label) = match d.severity {
                Severity::Error => (red, "HATA"),
                Severity::Warning => (yellow, "UYARI"),
            };
            writeln!(
                out,
                "  {bold}{sev_color}[{} {sev_label}]{reset} {}:{}: {}",
                d.code,
                d.line,
                d.col,
                d.message
            )
            .unwrap();
            if !d.hint.is_empty() {
                writeln!(out, "      {cyan}ipucu:{reset} {}", d.hint).unwrap();
            }
        }
        if !self.has_errors() {
            writeln!(
                out,
                "{bold}{green}MACC: TEMİZ [{}/100]{reset} {} ({} fonksiyon, {} struct, {} kontrol, {} uyarı)",
                self.score(),
                self.file.display(),
                self.functions_checked,
                self.structs_checked,
                self.checks_run,
                self.warning_count()
            )
            .unwrap();
        } else {
            writeln!(
                out,
                "{bold}{red}MACC: BAŞARISIZ [0/100]{reset} {} ({} hata, {} uyarı, {} kontrol)",
                self.file.display(),
                self.error_count(),
                self.warning_count(),
                self.checks_run
            )
            .unwrap();
        }
        out
    }

    pub fn format_json(&self) -> String {
        let mut diags = Vec::with_capacity(self.diagnostics.len());
        for d in &self.diagnostics {
            let sev = match d.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            };
            diags.push(format!(
                "{{\"code\":\"{}\",\"severity\":\"{}\",\"line\":{},\"col\":{},\"message\":\"{}\",\"hint\":\"{}\"}}",
                d.code,
                sev,
                d.line,
                d.col,
                json_escape(&d.message),
                json_escape(&d.hint)
            ));
        }
        format!(
            "{{\"file\":\"{}\",\"score\":{},\"errors\":{},\"warnings\":{},\"checks_run\":{},\"functions\":{},\"structs\":{},\"diagnostics\":[{}]}}",
            json_escape(&self.file.display().to_string()),
            self.score(),
            self.error_count(),
            self.warning_count(),
            self.checks_run,
            self.functions_checked,
            self.structs_checked,
            diags.join(",")
        )
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

pub fn all_rules() -> &'static [(&'static str, &'static str, &'static str)] {
    &[
        ("MACC-E001", "error", "Dizi/liste/string sınır dışı bellek erişimi (ve overboost negatif indeks)"),
        ("MACC-E002", "error", "none değer üzerinde indeksleme, alan erişimi veya metot çağrısı"),
        ("MACC-E003", "error", "Kesinlikle boş olduğu bilinen listede .pop() veya indeksleme"),
        ("MACC-E004", "error", "Geçersiz @align(N) struct hizalaması (1..=4096 ve 2'nin kuvveti olmalı)"),
        ("MACC-E005", "error", "Çıkış koşulu olmayan sonsuz özyineleme (stack overflow riski)"),
        ("MACC-E006", "error", "Sıfıra bölme veya sıfıra göre mod alma (/, //, %, /=, //=, %=)"),
        ("MACC-E007", "error", "Tanımsız bit kaydırma sayısı (<< veya >> için < 0 ya da >= 64)"),
        ("MACC-E008", "error", "Değer döndürmesi gereken fonksiyon/metotta eksik return yolu"),
        ("MACC-E009", "error", "Döngü dışında break veya continue kullanımı"),
        ("MACC-E010", "error", "@parallel döngüsünde veri yarışı (data race), return veya break"),
        ("MACC-E011", "error", "Değişmez (self) struct metodunda self alan/koleksiyon mutasyonu"),
        ("MACC-E012", "error", "@pure fonksiyon içinde yan etki (I/O, rastgelelik, global yazım)"),
        ("MACC-E013", "error", "Çıkışsız sonsuz 'while true:' döngüsü"),
        ("MACC-E014", "error", "Overboost UB: @assume(false) veya sabit 0 varsayımı"),
        ("MACC-E015", "error", "finally bloğu içinde doğrudan return (istisnayı yutar)"),
        ("MACC-W001", "warning", "Erişilemeyen (unreachable) kod"),
        ("MACC-W002", "warning", "Değişkenin kendisiyle karşılaştırılması (x == x vb.)"),
        ("MACC-W003", "warning", "Sabit if koşulu (if true / if false)"),
        ("MACC-W004", "warning", "Boş except bloğu (hatayı sessizce yutar)"),
        ("MACC-W005", "warning", "Kullanılmayan saf ifade deyimi"),
    ]
}

#[derive(Clone, Default)]
struct FlowState {
    const_ints: HashMap<String, i64>,
    list_lens: HashMap<String, usize>,
    str_lens: HashMap<String, usize>,
    known_none: HashSet<String>,
    declared_vars: HashSet<String>,
}

impl FlowState {
    fn invalidate_var(&mut self, name: &str) {
        self.const_ints.remove(name);
        self.list_lens.remove(name);
        self.str_lens.remove(name);
        self.known_none.remove(name);
    }

    fn clear_facts(&mut self) {
        self.const_ints.clear();
        self.list_lens.clear();
        self.str_lens.clear();
        self.known_none.clear();
    }

    fn merge_with(&mut self, other: &FlowState) {
        self.const_ints.retain(|k, v| other.const_ints.get(k) == Some(v));
        self.list_lens.retain(|k, v| other.list_lens.get(k) == Some(v));
        self.str_lens.retain(|k, v| other.str_lens.get(k) == Some(v));
        self.known_none.retain(|k| other.known_none.contains(k));
        for v in &other.declared_vars {
            self.declared_vars.insert(v.clone());
        }
    }
}

struct Analyzer<'a> {
    info: &'a TypeInfo,
    report: MaccReport,
    loop_depth: usize,
    in_overboost: bool,
    in_pure: bool,
    current_struct: Option<String>,
    current_self_mut: bool,
    current_local_params: HashSet<String>,
    in_finally: bool,
    in_parallel_outer: Option<HashSet<String>>,
    parallel_loop_var: Option<String>,
    parallel_loop_depth: Option<usize>,
}

pub fn analyze(program: &Program, info: &TypeInfo, source_path: &Path) -> MaccReport {
    let mut a = Analyzer {
        info,
        report: MaccReport {
            file: source_path.to_path_buf(),
            diagnostics: Vec::new(),
            checks_run: 0,
            functions_checked: 0,
            structs_checked: 0,
        },
        loop_depth: 0,
        in_overboost: false,
        in_pure: false,
        current_struct: None,
        current_self_mut: false,
        current_local_params: HashSet::new(),
        in_finally: false,
        in_parallel_outer: None,
        parallel_loop_var: None,
        parallel_loop_depth: None,
    };

    let mut top_state = FlowState::default();
    for item in &program.items {
        match item {
            Item::Struct(sd) => a.check_struct(sd),
            Item::Fn(fd) => a.check_fn(fd, None),
            Item::Stmt(st) => a.check_stmt(st, &mut top_state),
            _ => {}
        }
    }
    a.report
}

impl<'a> Analyzer<'a> {
    fn err(&mut self, code: &'static str, line: usize, col: usize, message: String, hint: &str) {
        self.report.diagnostics.push(Diagnostic {
            code,
            severity: Severity::Error,
            line,
            col,
            message,
            hint: hint.to_string(),
        });
    }

    fn warn(&mut self, code: &'static str, line: usize, col: usize, message: String, hint: &str) {
        self.report.diagnostics.push(Diagnostic {
            code,
            severity: Severity::Warning,
            line,
            col,
            message,
            hint: hint.to_string(),
        });
    }

    fn check_struct(&mut self, sd: &StructDef) {
        self.report.structs_checked += 1;
        self.report.checks_run += 1;
        if let Some(a) = sd.align {
            if a < 1 || a > 4096 || !(a as u64).is_power_of_two() {
                self.err(
                    "MACC-E004",
                    sd.span.line,
                    sd.span.col,
                    format!("Geçersiz @align({}) değeri: '{}' struct'ı için hizalama 1..=4096 arasında 2'nin kuvveti olmalıdır", a, sd.name),
                    "@align(8), @align(16), @align(32) veya @align(64) kullanın",
                );
            }
        }
        for m in &sd.methods {
            self.check_fn(m, Some(&sd.name));
        }
    }

    fn check_fn(&mut self, fd: &FnDef, owner_struct: Option<&str>) {
        if fd.is_meta {
            return;
        }
        self.report.functions_checked += 1;

        let prev_struct = self.current_struct.take();
        let prev_self_mut = self.current_self_mut;
        let prev_pure = self.in_pure;
        let prev_ob = self.in_overboost;
        let prev_loop = self.loop_depth;
        let prev_params = std::mem::take(&mut self.current_local_params);

        self.current_struct = owner_struct.map(|s| s.to_string());
        self.in_pure = fd.is_pure;
        self.in_overboost = fd.is_overboost;
        self.loop_depth = 0;

        let sig = if let Some(sn) = owner_struct {
            self.info.structs.get(sn).and_then(|s| s.methods.get(&fd.name))
        } else {
            self.info.fns.get(&fd.name)
        };

        self.current_self_mut = sig.map(|s| s.self_mut).unwrap_or(false);

        let mut st = FlowState::default();
        for p in &fd.params {
            self.current_local_params.insert(p.name.clone());
            st.declared_vars.insert(p.name.clone());
        }

        // MACC-E005: Guaranteed infinite recursion (non-TCO)
        if owner_struct.is_none() && !fd.is_tco {
            self.report.checks_run += 1;
            if always_self_calls(&fd.body, &fd.name) {
                self.err(
                    "MACC-E005",
                    fd.span.line,
                    fd.span.col,
                    format!("'{}' fonksiyonunda çıkış koşulu olmayan sonsuz özyineleme (stack overflow riski)", fd.name),
                    "Özyinelemeli çağrıdan önce bir temel durum (if ...: return ...) ekleyin",
                );
            }
        }

        // MACC-E008: Missing return path
        if let Some(s) = sig {
            if s.ret.is_concrete() && !matches!(s.ret, Type::Void | Type::NoneType | Type::Unknown) {
                self.report.checks_run += 1;
                if !always_returns(&fd.body) {
                    let kind = if owner_struct.is_some() { "metod" } else { "fonksiyon" };
                    self.err(
                        "MACC-E008",
                        fd.span.line,
                        fd.span.col,
                        format!("'{}' {}u '{}' döndürmeli ama tüm dallar return ile bitmiyor", fd.name, kind, s.ret.display()),
                        "Eksik kalan dallara veya fonksiyon sonuna 'return ...' ekleyin",
                    );
                }
            }
        }

        self.check_block(&fd.body, &mut st);

        self.current_struct = prev_struct;
        self.current_self_mut = prev_self_mut;
        self.in_pure = prev_pure;
        self.in_overboost = prev_ob;
        self.loop_depth = prev_loop;
        self.current_local_params = prev_params;
    }

    fn check_block(&mut self, stmts: &[Stmt], st: &mut FlowState) {
        let mut terminated = false;
        for s in stmts {
            if terminated {
                self.report.checks_run += 1;
                let sp = stmt_span(s);
                self.warn(
                    "MACC-W001",
                    sp.line,
                    sp.col,
                    "Erişilemeyen (unreachable) kod parçası".to_string(),
                    "return/break/continue/raise/panic sonrasındaki gereksiz satırı kaldırın",
                );
                break;
            }
            self.check_stmt(s, st);
            if stmt_always_terminates(s) {
                terminated = true;
            }
        }
    }

    fn check_stmt(&mut self, stmt: &Stmt, st: &mut FlowState) {
        match stmt {
            Stmt::Pass(_) | Stmt::MetaWhenStmt { .. } | Stmt::MetaBlockStmt { .. } => {}
            Stmt::OverboostBlock { body, .. } => {
                let prev = self.in_overboost;
                self.in_overboost = true;
                self.check_block(body, st);
                self.in_overboost = prev;
            }
            Stmt::Defer(inner, _) => {
                self.check_stmt(inner, st);
            }
            Stmt::Break(sp) => {
                self.report.checks_run += 1;
                if self.parallel_loop_depth == Some(self.loop_depth) {
                    self.err(
                        "MACC-E010",
                        sp.line,
                        sp.col,
                        "@parallel döngüsü içinde 'break' kullanılamaz".to_string(),
                        "Paralel döngüden erken çıkma yerine koşul (if) ile atlayın",
                    );
                } else if self.loop_depth == 0 {
                    self.err(
                        "MACC-E009",
                        sp.line,
                        sp.col,
                        "Döngü dışında 'break' kullanımı".to_string(),
                        "'break' yalnızca for veya while döngüsü içinde kullanılabilir",
                    );
                }
            }
            Stmt::Continue(sp) => {
                self.report.checks_run += 1;
                if self.loop_depth == 0 {
                    self.err(
                        "MACC-E009",
                        sp.line,
                        sp.col,
                        "Döngü dışında 'continue' kullanımı".to_string(),
                        "'continue' yalnızca for veya while döngüsü içinde kullanılabilir",
                    );
                }
            }
            Stmt::Return(val_opt, sp) => {
                self.report.checks_run += 1;
                if self.in_finally {
                    self.err(
                        "MACC-E015",
                        sp.line,
                        sp.col,
                        "'finally' bloğu içinde doğrudan 'return' istisnayı sessizce yutar".to_string(),
                        "'return' ifadesini try/except dışına taşıyın",
                    );
                }
                if self.in_parallel_outer.is_some() {
                    self.err(
                        "MACC-E010",
                        sp.line,
                        sp.col,
                        "@parallel döngüsü içinde 'return' kullanılamaz".to_string(),
                        "Sonucu bir reduction değişkeninde toplayıp döngüden sonra döndürün",
                    );
                }
                if let Some(e) = val_opt {
                    self.check_expr(e, st);
                }
            }
            Stmt::Raise(e, _) => {
                self.check_expr(e, st);
            }
            Stmt::Expr(e) => {
                if let ExprKind::Intrinsic { name, args } = &e.kind {
                    if name == "assume" && args.len() == 1 {
                        self.report.checks_run += 1;
                        if matches!(args[0].kind, ExprKind::Bool(false) | ExprKind::Int(0)) {
                            self.err(
                                "MACC-E014",
                                e.span.line,
                                e.span.col,
                                "@assume(false) tanımsız davranış (UB) oluşturur".to_string(),
                                "Yalnızca her zaman doğru olduğu kanıtlanmış koşullar için @assume kullanın",
                            );
                        }
                    }
                }
                self.check_expr(e, st);
                if is_pure_unused_expr(&e.kind) {
                    self.report.checks_run += 1;
                    self.warn(
                        "MACC-W005",
                        e.span.line,
                        e.span.col,
                        "Kullanılmayan saf ifade sonucu".to_string(),
                        "Sonucu bir değişkene atayın veya gereksiz ifadeyi silin",
                    );
                }
            }
            Stmt::Assign { target, op, value, span, .. } => {
                self.check_expr(value, st);

                // MACC-E006 / MACC-E007 on compound assignment
                if matches!(op, AssignOp::Div | AssignOp::FloorDiv | AssignOp::Mod) {
                    self.report.checks_run += 1;
                    if is_const_zero(value, st) {
                        self.err(
                            "MACC-E006",
                            span.line,
                            span.col,
                            "Sıfıra bölme/mod ataması".to_string(),
                            "Bölen değerin 0 olmadığından emin olun",
                        );
                    }
                }
                if matches!(op, AssignOp::Shl | AssignOp::Shr) {
                    self.report.checks_run += 1;
                    if let Some(sh) = eval_const_int(value, st) {
                        if !(0..64).contains(&sh) {
                            self.err(
                                "MACC-E007",
                                span.line,
                                span.col,
                                format!("Geçersiz bit kaydırma miktarı: {} (0..63 olmalı)", sh),
                                "Kaydırma sayısını 0 ile 63 arasında tutun",
                            );
                        }
                    }
                }

                match target {
                    AssignTarget::Var(name) => {
                        // MACC-E012: global write in @pure
                        if self.in_pure
                            && self.info.global_vars.contains_key(name)
                            && !self.current_local_params.contains(name)
                            && !st.declared_vars.contains(name)
                        {
                            self.report.checks_run += 1;
                            self.err(
                                "MACC-E012",
                                span.line,
                                span.col,
                                format!("@pure fonksiyon içinde global değişken '{}' değiştirilemez", name),
                                "@pure fonksiyonlar sadece yerel değişkenleri ve parametreleri kullanmalıdır",
                            );
                        }
                        // MACC-E010: parallel data race on outer variable
                        if let Some(ref outer) = self.in_parallel_outer {
                            if outer.contains(name) {
                                self.report.checks_run += 1;
                                if *op == AssignOp::Set {
                                    self.err(
                                        "MACC-E010",
                                        span.line,
                                        span.col,
                                        format!("@parallel döngüsünde dış değişken '{}' üzerine yazmak veri yarışına (data race) yol açar", name),
                                        "Skalar toplama/çarpma için '+=' veya '*=' reduction kullanın",
                                    );
                                } else if !matches!(op, AssignOp::Add | AssignOp::Mul) {
                                    self.err(
                                        "MACC-E010",
                                        span.line,
                                        span.col,
                                        format!("@parallel döngüsünde '{}' üzerinde desteklenmeyen bileşik atama veri yarışına yol açar", name),
                                        "Sadece '+=' ve '*=' reduction operatörleri güvenlidir",
                                    );
                                }
                            }
                        }

                        if *op == AssignOp::Set {
                            st.invalidate_var(name);
                            st.declared_vars.insert(name.clone());
                            if let Some(v) = eval_const_int(value, st) {
                                st.const_ints.insert(name.clone(), v);
                            }
                            if let ExprKind::List(items) = &value.kind {
                                st.list_lens.insert(name.clone(), items.len());
                            }
                            if let ExprKind::Str(s) = &value.kind {
                                st.str_lens.insert(name.clone(), s.len());
                            }
                            if matches!(value.kind, ExprKind::NoneLit) {
                                st.known_none.insert(name.clone());
                            }
                        } else {
                            st.invalidate_var(name);
                        }
                    }
                    AssignTarget::Field { object, field } => {
                        self.check_expr(object, st);
                        // MACC-E002: none field write
                        if self.is_known_none(object, st) {
                            self.report.checks_run += 1;
                            self.err(
                                "MACC-E002",
                                span.line,
                                span.col,
                                format!("'none' değerin '.{}' alanına yazılamaz", field),
                                "Erişimden önce değerin none olmadığını kontrol edin",
                            );
                        }
                        // MACC-E011: immutable self mutation
                        if self.current_struct.is_some()
                            && !self.current_self_mut
                            && is_root_self(object)
                        {
                            self.report.checks_run += 1;
                            self.err(
                                "MACC-E011",
                                span.line,
                                span.col,
                                format!("Değişmez 'self' metodunda 'self.{}' alanı değiştirilemez", field),
                                "Metot imzasını 'mut self' olarak değiştirin",
                            );
                        }
                    }
                    AssignTarget::Index { object, index } => {
                        self.check_expr(object, st);
                        self.check_expr(index, st);
                        self.check_index_safety(object, index, st, *span);

                        if self.current_struct.is_some()
                            && !self.current_self_mut
                            && is_root_self(object)
                        {
                            self.report.checks_run += 1;
                            self.err(
                                "MACC-E011",
                                span.line,
                                span.col,
                                "Değişmez 'self' metodunda 'self' koleksiyon elemanı değiştirilemez".to_string(),
                                "Metot imzasını 'mut self' olarak değiştirin",
                            );
                        }

                        if let Some(ref outer) = self.in_parallel_outer {
                            if let ExprKind::Ident(obj_name) = &object.kind {
                                if outer.contains(obj_name) {
                                    let safe_idx = self.parallel_loop_var.as_deref()
                                        == match &index.kind {
                                            ExprKind::Ident(in_) => Some(in_.as_str()),
                                            _ => None,
                                        };
                                    let is_map = matches!(
                                        self.info.expr_types.get(&object.id),
                                        Some(Type::Map(_, _))
                                    );
                                    if is_map || !safe_idx {
                                        self.report.checks_run += 1;
                                        self.err(
                                            "MACC-E010",
                                            span.line,
                                            span.col,
                                            format!("@parallel döngüsünde '{}' üzerine güvenli olmayan indeksli yazma (data race)", obj_name),
                                            "Sadece 'liste[döngü_değişkeni] = ...' yazımları güvenlidir",
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Stmt::MultiAssign { targets, values, .. } => {
                for v in values {
                    self.check_expr(v, st);
                }
                for t in targets {
                    if let AssignTarget::Var(name) = t {
                        st.invalidate_var(name);
                        st.declared_vars.insert(name.clone());
                    }
                }
            }
            Stmt::UnpackAssign { targets, value, .. } => {
                self.check_expr(value, st);
                for name in targets {
                    st.invalidate_var(name);
                    st.declared_vars.insert(name.clone());
                }
            }
            Stmt::If { cond, then_body, elifs, else_body, span } => {
                self.check_expr(cond, st);
                if matches!(cond.kind, ExprKind::Bool(true) | ExprKind::Bool(false)) {
                    self.report.checks_run += 1;
                    self.warn(
                        "MACC-W003",
                        span.line,
                        span.col,
                        "Sabit 'if' koşulu her zaman aynı dalı çalıştırır".to_string(),
                        "Derleme zamanı dallanma için 'meta when' kullanın veya koşulu düzeltin",
                    );
                }
                let base = st.clone();
                let mut s_then = base.clone();
                self.check_block(then_body, &mut s_then);
                let mut merged = if !always_returns(then_body) {
                    Some(s_then)
                } else {
                    None
                };
                for (ec, eb) in elifs {
                    self.check_expr(ec, &mut base.clone());
                    let mut se = base.clone();
                    self.check_block(eb, &mut se);
                    if !always_returns(eb) {
                        if let Some(ref mut m) = merged {
                            m.merge_with(&se);
                        } else {
                            merged = Some(se);
                        }
                    }
                }
                if !else_body.is_empty() {
                    let mut s_else = base;
                    self.check_block(else_body, &mut s_else);
                    if !always_returns(else_body) {
                        if let Some(ref mut m) = merged {
                            m.merge_with(&s_else);
                        } else {
                            merged = Some(s_else);
                        }
                    }
                } else if let Some(ref mut m) = merged {
                    m.merge_with(&base);
                } else {
                    merged = Some(base);
                }
                if let Some(m) = merged {
                    *st = m;
                }
            }
            Stmt::While { cond, body, span } => {
                if matches!(cond.kind, ExprKind::Bool(true)) && !body_can_exit_loop(body) {
                    self.report.checks_run += 1;
                    self.err(
                        "MACC-E013",
                        span.line,
                        span.col,
                        "Çıkışsız sonsuz 'while true:' döngüsü".to_string(),
                        "Döngü içine 'break', 'return', 'raise' veya 'panic' çıkış koşulu ekleyin",
                    );
                }
                st.clear_facts();
                self.check_expr(cond, st);
                self.loop_depth += 1;
                self.check_block(body, st);
                self.loop_depth -= 1;
                st.clear_facts();
            }
            Stmt::ForRange { var, start, end, body, decorators, .. } => {
                self.check_expr(start, st);
                self.check_expr(end, st);
                st.clear_facts();
                st.declared_vars.insert(var.clone());

                let is_parallel = decorators.iter().any(|d| {
                    d.name == "parallel"
                        || (d.name == "overboost" && d.args.iter().any(|a| a == "parallel"))
                });
                let prev_par = self.in_parallel_outer.take();
                let prev_pvar = self.parallel_loop_var.take();
                let prev_pdepth = self.parallel_loop_depth.take();
                if is_parallel {
                    let mut outer = st.declared_vars.clone();
                    outer.remove(var);
                    self.in_parallel_outer = Some(outer);
                    self.parallel_loop_var = Some(var.clone());
                    self.parallel_loop_depth = Some(self.loop_depth + 1);
                }

                self.loop_depth += 1;
                self.check_block(body, st);
                self.loop_depth -= 1;

                self.in_parallel_outer = prev_par;
                self.parallel_loop_var = prev_pvar;
                self.parallel_loop_depth = prev_pdepth;
                st.clear_facts();
            }
            Stmt::ForIter { var, iter, body, .. } => {
                self.check_expr(iter, st);
                st.clear_facts();
                st.declared_vars.insert(var.clone());
                self.loop_depth += 1;
                self.check_block(body, st);
                self.loop_depth -= 1;
                st.clear_facts();
            }
            Stmt::ForPair { var1, var2, iter, body, .. } => {
                self.check_expr(iter, st);
                st.clear_facts();
                st.declared_vars.insert(var1.clone());
                st.declared_vars.insert(var2.clone());
                self.loop_depth += 1;
                self.check_block(body, st);
                self.loop_depth -= 1;
                st.clear_facts();
            }
            Stmt::Match { expr, arms, .. } => {
                self.check_expr(expr, st);
                let base = st.clone();
                st.clear_facts();
                for arm in arms {
                    let mut sa = base.clone();
                    if !arm.is_wildcard {
                        self.check_expr(&arm.pattern, &mut sa);
                    }
                    self.check_block(&arm.body, &mut sa);
                    for v in sa.declared_vars {
                        st.declared_vars.insert(v);
                    }
                }
            }
            Stmt::Try { try_body, err_var, except_body, finally_body, span } => {
                st.clear_facts();
                self.check_block(try_body, st);
                let empty_except = except_body.is_empty()
                    || except_body.iter().all(|s| matches!(s, Stmt::Pass(_)));
                if empty_except {
                    self.report.checks_run += 1;
                    self.warn(
                        "MACC-W004",
                        span.line,
                        span.col,
                        "Boş 'except:' bloğu hatayı sessizce yutuyor".to_string(),
                        "Hatayı loglayın, işleyin veya 'raise' ile yeniden fırlatın",
                    );
                }
                if let Some(ev) = err_var {
                    st.declared_vars.insert(ev.clone());
                }
                st.clear_facts();
                self.check_block(except_body, st);
                if !finally_body.is_empty() {
                    let prev_fin = self.in_finally;
                    self.in_finally = true;
                    self.check_block(finally_body, st);
                    self.in_finally = prev_fin;
                }
                st.clear_facts();
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr, st: &mut FlowState) {
        match &expr.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::NoneLit
            | ExprKind::Ident(_) => {}
            ExprKind::FString(parts) => {
                for p in parts {
                    if let FExprPart::Expr(e) = p {
                        self.check_expr(e, st);
                    }
                }
            }
            ExprKind::List(es) | ExprKind::Tuple(es) | ExprKind::Set(es) => {
                for e in es {
                    self.check_expr(e, st);
                }
            }
            ExprKind::Map(pairs) => {
                for (k, v) in pairs {
                    self.check_expr(k, st);
                    self.check_expr(v, st);
                }
            }
            ExprKind::Unary { expr: inner, .. } => self.check_expr(inner, st),
            ExprKind::Binary { op, left, right } => {
                self.check_expr(left, st);
                self.check_expr(right, st);

                if matches!(op, BinOp::Div | BinOp::FloorDiv | BinOp::Mod) {
                    self.report.checks_run += 1;
                    if is_const_zero(right, st) {
                        self.err(
                            "MACC-E006",
                            expr.span.line,
                            expr.span.col,
                            "Sıfıra bölme veya sıfıra göre mod alma tespit edildi".to_string(),
                            "Bölenin sıfır olmadığını garanti eden bir kontrol ekleyin",
                        );
                    }
                }
                if matches!(op, BinOp::Shl | BinOp::Shr) {
                    self.report.checks_run += 1;
                    if let Some(sh) = eval_const_int(right, st) {
                        if !(0..64).contains(&sh) {
                            self.err(
                                "MACC-E007",
                                expr.span.line,
                                expr.span.col,
                                format!("Geçersiz bit kaydırma miktarı: {} (0..63 olmalı)", sh),
                                "Kaydırma sayısını 0 ile 63 arasında tutun",
                            );
                        }
                    }
                }
                if matches!(op, BinOp::Eq | BinOp::Neq | BinOp::Lt | BinOp::Gt) {
                    if let (ExprKind::Ident(a), ExprKind::Ident(b)) = (&left.kind, &right.kind) {
                        if a == b {
                            self.report.checks_run += 1;
                            self.warn(
                                "MACC-W002",
                                expr.span.line,
                                expr.span.col,
                                format!("'{}' değişkeni kendisiyle karşılaştırılıyor", a),
                                "Karşılaştırmanın sağ veya sol tarafında yazım hatası olabilir",
                            );
                        }
                    }
                }
            }
            ExprKind::Ternary { cond, then_expr, else_expr } => {
                self.check_expr(cond, st);
                self.check_expr(then_expr, st);
                self.check_expr(else_expr, st);
            }
            ExprKind::Field { object, field } => {
                self.check_expr(object, st);
                if self.is_known_none(object, st) {
                    self.report.checks_run += 1;
                    self.err(
                        "MACC-E002",
                        expr.span.line,
                        expr.span.col,
                        format!("'none' değer üzerinde '.{}' alanına erişilemez", field),
                        "Alan erişiminden önce '!= none' veya '??' kullanın",
                    );
                }
            }
            ExprKind::TupleIndex { object, .. } => {
                self.check_expr(object, st);
            }
            ExprKind::Index { object, index } => {
                self.check_expr(object, st);
                self.check_expr(index, st);
                self.check_index_safety(object, index, st, expr.span);
            }
            ExprKind::Slice { object, start, end } => {
                self.check_expr(object, st);
                if let Some(s) = start {
                    self.check_expr(s, st);
                }
                if let Some(e) = end {
                    self.check_expr(e, st);
                }
            }
            ExprKind::ListComp { expr: be, start, end, iter, cond, .. } => {
                if let Some(s) = start { self.check_expr(s, st); }
                if let Some(e) = end { self.check_expr(e, st); }
                if let Some(it) = iter { self.check_expr(it, st); }
                if let Some(c) = cond { self.check_expr(c, st); }
                self.check_expr(be, st);
            }
            ExprKind::Lambda { body, .. } => {
                self.check_expr(body, st);
            }
            ExprKind::Intrinsic { name, args } => {
                if name == "assume" && args.len() == 1 {
                    self.report.checks_run += 1;
                    if matches!(args[0].kind, ExprKind::Bool(false) | ExprKind::Int(0)) {
                        self.err(
                            "MACC-E014",
                            expr.span.line,
                            expr.span.col,
                            "@assume(false) tanımsız davranış (UB) oluşturur".to_string(),
                            "Geçerli bir değişmez koşul belirtin",
                        );
                    }
                }
                for a in args {
                    self.check_expr(a, st);
                }
            }
            ExprKind::Call { callee, args, named_args } => {
                self.check_expr(callee, st);
                for a in args {
                    self.check_expr(a, st);
                }
                for (_, a) in named_args {
                    self.check_expr(a, st);
                }

                // MACC-E012: side-effects inside @pure
                if self.in_pure {
                    if let ExprKind::Ident(fname) = &callee.kind {
                        if matches!(fname.as_str(), "print" | "eprint" | "input" | "panic") {
                            self.report.checks_run += 1;
                            self.err(
                                "MACC-E012",
                                expr.span.line,
                                expr.span.col,
                                format!("@pure fonksiyon içinde yan etkili '{}' çağrısı yasak", fname),
                                "@pure fonksiyonlardan I/O çağrılarını çıkarın",
                            );
                        }
                    } else if let ExprKind::Field { object, field } = &callee.kind {
                        if let Some(Type::Module(mname)) = self.info.expr_types.get(&object.id) {
                            let impure = matches!(mname.as_str(), "fs" | "os" | "io" | "sys" | "rand")
                                || (mname == "time" && field == "sleep_ms");
                            if impure {
                                self.report.checks_run += 1;
                                self.err(
                                    "MACC-E012",
                                    expr.span.line,
                                    expr.span.col,
                                    format!("@pure fonksiyon içinde yan etkili '{}.{}' çağrısı yasak", mname, field),
                                    "Yan etkili işlemleri @pure fonksiyon dışına taşıyın",
                                );
                            }
                        }
                    }
                }

                // Method checks: E002, E003, E010, E011 + list_lens updates
                if let ExprKind::Field { object, field } = &callee.kind {
                    if self.is_known_none(object, st) {
                        self.report.checks_run += 1;
                        self.err(
                            "MACC-E002",
                            expr.span.line,
                            expr.span.col,
                            format!("'none' değer üzerinde '.{}()' metodu çağrılamaz", field),
                            "Metot çağrısından önce değerin none olmadığını kontrol edin",
                        );
                    }

                    let is_mut_coll = matches!(
                        field.as_str(),
                        "push" | "pop" | "clear" | "reverse" | "sort" | "add" | "remove" | "set"
                    );

                    // MACC-E003: empty list .pop()
                    if field == "pop" {
                        if let Some(0) = self.known_list_len(object, st) {
                            self.report.checks_run += 1;
                            self.err(
                                "MACC-E003",
                                expr.span.line,
                                expr.span.col,
                                "Kesinlikle boş olan liste üzerinde '.pop()' çağrısı".to_string(),
                                "pop() öncesinde 'if len(liste) > 0:' kontrolü yapın",
                            );
                        }
                    }

                    // MACC-E010: parallel mutation on outer container
                    if is_mut_coll {
                        if let Some(ref outer) = self.in_parallel_outer {
                            if let ExprKind::Ident(obj_name) = &object.kind {
                                if outer.contains(obj_name) {
                                    self.report.checks_run += 1;
                                    self.err(
                                        "MACC-E010",
                                        expr.span.line,
                                        expr.span.col,
                                        format!("@parallel döngüsünde dış koleksiyon '{}' üzerinde '.{}()' veri yarışına yol açar", obj_name, field),
                                        "Döngü öncesinde sabit boyutlu liste oluşturun veya seri döngü kullanın",
                                    );
                                }
                            }
                        }
                    }

                    // MACC-E011: immutable self mutation via method
                    if self.current_struct.is_some() && !self.current_self_mut {
                        if is_mut_coll && is_root_self(object) {
                            self.report.checks_run += 1;
                            self.err(
                                "MACC-E011",
                                expr.span.line,
                                expr.span.col,
                                format!("Değişmez 'self' metodunda '.{}()' ile mutasyon yapılamaz", field),
                                "Metot imzasını 'mut self' olarak değiştirin",
                            );
                        }
                        if matches!(&object.kind, ExprKind::Ident(s) if s == "self") {
                            if let Some(ref sn) = self.current_struct {
                                if let Some(sig) = self.info.structs.get(sn).and_then(|si| si.methods.get(field)) {
                                    if sig.self_mut {
                                        self.report.checks_run += 1;
                                        self.err(
                                            "MACC-E011",
                                            expr.span.line,
                                            expr.span.col,
                                            format!("Değişmez 'self' metodundan 'mut self' metodu '.{}()' çağrılamaz", field),
                                            "Bu metodu da 'mut self' olarak işaretleyin",
                                        );
                                    }
                                }
                            }
                        }
                    }

                    // Update tracked list_lens on mutations
                    if let ExprKind::Ident(name) = &object.kind {
                        match field.as_str() {
                            "push" => {
                                if let Some(n) = st.list_lens.get_mut(name) {
                                    *n += 1;
                                }
                            }
                            "pop" => {
                                if let Some(n) = st.list_lens.get_mut(name) {
                                    if *n > 0 { *n -= 1; }
                                }
                            }
                            "clear" => {
                                st.list_lens.insert(name.clone(), 0);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    fn is_known_none(&self, expr: &Expr, st: &FlowState) -> bool {
        match &expr.kind {
            ExprKind::NoneLit => true,
            ExprKind::Ident(n) => st.known_none.contains(n),
            _ => false,
        }
    }

    fn known_list_len(&self, expr: &Expr, st: &FlowState) -> Option<usize> {
        match &expr.kind {
            ExprKind::List(items) => Some(items.len()),
            ExprKind::Ident(n) => st.list_lens.get(n).copied(),
            _ => None,
        }
    }

    fn check_index_safety(&mut self, object: &Expr, index: &Expr, st: &FlowState, span: crate::token::Span) {
        self.report.checks_run += 1;
        if self.is_known_none(object, st) {
            self.err(
                "MACC-E002",
                span.line,
                span.col,
                "'none' değer üzerinde indeksleme yapılamaz".to_string(),
                "İndekslemeden önce değerin none olmadığını kontrol edin",
            );
            return;
        }
        let idx_val = eval_const_int(index, st);
        if self.in_overboost {
            if let Some(iv) = idx_val {
                if iv < 0 {
                    self.err(
                        "MACC-E001",
                        span.line,
                        span.col,
                        format!("overboost bloğunda negatif indeks ({}) sınır kontrolsüz bellek hatası oluşturur", iv),
                        "Negatif indeksleri overboost bloğu dışında veya 'len(xs) - k' biçiminde kullanın",
                    );
                    return;
                }
            }
        }
        if let Some(len) = self.known_list_len(object, st) {
            if len == 0 {
                self.err(
                    "MACC-E003",
                    span.line,
                    span.col,
                    "Kesinlikle boş olan liste üzerinde indeks erişimi".to_string(),
                    "Listeye eleman ekleyin veya erişmeden önce 'len(xs) > 0' kontrol edin",
                );
                return;
            }
            if let Some(iv) = idx_val {
                let ilen = len as i64;
                if iv >= ilen || iv < -ilen {
                    self.err(
                        "MACC-E001",
                        span.line,
                        span.col,
                        format!("Sınır dışı liste erişimi: indeks {} (liste uzunluğu = {})", iv, len),
                        "Geçerli indeks aralığı: 0..len-1 (veya negatif için -len..-1)",
                    );
                }
            }
        }
        let slen = match &object.kind {
            ExprKind::Str(s) => Some(s.len()),
            ExprKind::Ident(n) => st.str_lens.get(n).copied(),
            _ => None,
        };
        if let (Some(len), Some(iv)) = (slen, idx_val) {
            let ilen = len as i64;
            if len == 0 || iv >= ilen || iv < -ilen {
                self.err(
                    "MACC-E001",
                    span.line,
                    span.col,
                    format!("Sınır dışı string erişimi: indeks {} (uzunluk = {})", iv, len),
                    "Erişmeden önce string uzunluğunu kontrol edin",
                );
            }
        }
    }
}

fn is_root_self(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Ident(s) => s == "self",
        ExprKind::Field { object, .. } => is_root_self(object),
        _ => false,
    }
}

fn eval_const_int(expr: &Expr, st: &FlowState) -> Option<i64> {
    match &expr.kind {
        ExprKind::Int(n) => Some(*n),
        ExprKind::Ident(name) => st.const_ints.get(name).copied(),
        ExprKind::Unary { op: UnaryOp::Neg, expr: inner } => eval_const_int(inner, st).map(|n| -n),
        ExprKind::Binary { op, left, right } => {
            let a = eval_const_int(left, st)?;
            let b = eval_const_int(right, st)?;
            match op {
                BinOp::Add => a.checked_add(b),
                BinOp::Sub => a.checked_sub(b),
                BinOp::Mul => a.checked_mul(b),
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_const_zero(expr: &Expr, st: &FlowState) -> bool {
    match &expr.kind {
        ExprKind::Int(0) => true,
        ExprKind::Float(f) => *f == 0.0,
        _ => eval_const_int(expr, st) == Some(0),
    }
}

fn is_pure_unused_expr(kind: &ExprKind) -> bool {
    matches!(
        kind,
        ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::NoneLit
            | ExprKind::Binary { .. }
            | ExprKind::Unary { .. }
    )
}

fn is_abort_call(expr: &Expr) -> bool {
    if let ExprKind::Call { callee, .. } = &expr.kind {
        match &callee.kind {
            ExprKind::Ident(n) => n == "panic",
            ExprKind::Field { object, field } => {
                field == "exit" && matches!(&object.kind, ExprKind::Ident(m) if m == "os" || m == "sys")
            }
            _ => false,
        }
    } else {
        false
    }
}

fn stmt_always_terminates(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Return(_, _) | Stmt::Break(_) | Stmt::Continue(_) | Stmt::Raise(_, _) => true,
        Stmt::Expr(e) => is_abort_call(e),
        _ => false,
    }
}

fn always_returns(stmts: &[Stmt]) -> bool {
    for s in stmts {
        match s {
            Stmt::Return(_, _) | Stmt::Raise(_, _) => return true,
            Stmt::Expr(e) if is_abort_call(e) => return true,
            Stmt::OverboostBlock { body, .. } => {
                if always_returns(body) {
                    return true;
                }
            }
            Stmt::If { then_body, elifs, else_body, .. } => {
                if !else_body.is_empty()
                    && always_returns(then_body)
                    && elifs.iter().all(|(_, b)| always_returns(b))
                    && always_returns(else_body)
                {
                    return true;
                }
            }
            Stmt::Match { arms, .. } => {
                if arms.iter().any(|a| a.is_wildcard)
                    && arms.iter().all(|a| always_returns(&a.body))
                {
                    return true;
                }
            }
            Stmt::Try { try_body, except_body, finally_body, .. } => {
                if always_returns(finally_body)
                    || (always_returns(try_body) && always_returns(except_body))
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn expr_calls_fn(expr: &Expr, target: &str) -> bool {
    match &expr.kind {
        ExprKind::Call { callee, args, named_args } => {
            if matches!(&callee.kind, ExprKind::Ident(n) if n == target) {
                return true;
            }
            expr_calls_fn(callee, target)
                || args.iter().any(|a| expr_calls_fn(a, target))
                || named_args.iter().any(|(_, a)| expr_calls_fn(a, target))
        }
        ExprKind::Binary { left, right, .. } => {
            expr_calls_fn(left, target) || expr_calls_fn(right, target)
        }
        ExprKind::Unary { expr: e, .. } => expr_calls_fn(e, target),
        ExprKind::Ternary { cond, then_expr, else_expr } => {
            expr_calls_fn(cond, target)
                || expr_calls_fn(then_expr, target)
                || expr_calls_fn(else_expr, target)
        }
        _ => false,
    }
}

fn has_base_case_exit(stmts: &[Stmt], fname: &str) -> bool {
    for s in stmts {
        match s {
            Stmt::Return(None, _) | Stmt::Raise(_, _) => return true,
            Stmt::Return(Some(e), _) => {
                if !expr_calls_fn(e, fname) {
                    return true;
                }
            }
            Stmt::Expr(e) if is_abort_call(e) => return true,
            Stmt::If { then_body, elifs, else_body, .. } => {
                if has_base_case_exit(then_body, fname)
                    || elifs.iter().any(|(_, b)| has_base_case_exit(b, fname))
                    || has_base_case_exit(else_body, fname)
                {
                    return true;
                }
            }
            Stmt::Match { arms, .. } => {
                if arms.iter().any(|a| has_base_case_exit(&a.body, fname)) {
                    return true;
                }
            }
            Stmt::OverboostBlock { body, .. } => {
                if has_base_case_exit(body, fname) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn always_self_calls(stmts: &[Stmt], fname: &str) -> bool {
    if has_base_case_exit(stmts, fname) {
        return false;
    }
    for s in stmts {
        match s {
            Stmt::Expr(e) => {
                if is_abort_call(e) {
                    return false;
                }
                if expr_calls_fn(e, fname) {
                    return true;
                }
            }
            Stmt::Assign { value, .. } => {
                if expr_calls_fn(value, fname) {
                    return true;
                }
            }
            Stmt::Return(Some(e), _) => {
                return expr_calls_fn(e, fname);
            }
            Stmt::Return(None, _) | Stmt::Raise(_, _) => return false,
            Stmt::If { cond, then_body, elifs, else_body, .. } => {
                if expr_calls_fn(cond, fname) {
                    return true;
                }
                if !else_body.is_empty()
                    && always_self_calls(then_body, fname)
                    && elifs.iter().all(|(_, b)| always_self_calls(b, fname))
                    && always_self_calls(else_body, fname)
                {
                    return true;
                }
            }
            Stmt::OverboostBlock { body, .. } => {
                if always_self_calls(body, fname) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn body_can_exit_loop(stmts: &[Stmt]) -> bool {
    for s in stmts {
        match s {
            Stmt::Break(_) | Stmt::Return(_, _) | Stmt::Raise(_, _) => return true,
            Stmt::Expr(e) if is_abort_call(e) => return true,
            Stmt::If { then_body, elifs, else_body, .. } => {
                if body_can_exit_loop(then_body)
                    || elifs.iter().any(|(_, b)| body_can_exit_loop(b))
                    || body_can_exit_loop(else_body)
                {
                    return true;
                }
            }
            Stmt::Match { arms, .. } => {
                if arms.iter().any(|a| body_can_exit_loop(&a.body)) {
                    return true;
                }
            }
            Stmt::OverboostBlock { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::ForIter { body, .. }
            | Stmt::ForPair { body, .. } => {
                if body_can_exit_loop(body) {
                    return true;
                }
            }
            Stmt::While { body, .. } => {
                // Inner break only exits inner while, so only return/raise/abort exits outer
                if always_returns(body) {
                    return true;
                }
            }
            Stmt::Try { try_body, except_body, finally_body, .. } => {
                if body_can_exit_loop(try_body)
                    || body_can_exit_loop(except_body)
                    || body_can_exit_loop(finally_body)
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn stmt_span(stmt: &Stmt) -> crate::token::Span {
    match stmt {
        Stmt::Assign { span, .. }
        | Stmt::If { span, .. }
        | Stmt::While { span, .. }
        | Stmt::ForRange { span, .. }
        | Stmt::ForIter { span, .. }
        | Stmt::Match { span, .. }
        | Stmt::Return(_, span)
        | Stmt::Break(span)
        | Stmt::Continue(span)
        | Stmt::Pass(span)
        | Stmt::MetaWhenStmt { span, .. }
        | Stmt::MetaBlockStmt { span, .. }
        | Stmt::OverboostBlock { span, .. }
        | Stmt::MultiAssign { span, .. }
        | Stmt::UnpackAssign { span, .. }
        | Stmt::ForPair { span, .. }
        | Stmt::Try { span, .. }
        | Stmt::Raise(_, span)
        | Stmt::Defer(_, span) => *span,
        Stmt::Expr(e) => e.span,
    }
}
