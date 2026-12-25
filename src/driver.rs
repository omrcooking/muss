use crate::ast::Program;
use crate::codegen;
use crate::llvm_codegen;
use crate::llvm_rt;
use crate::loader;
use crate::macc;
use crate::meta::{self, MetaOptions, MetaStats};
use crate::optimize::{self, OptLevel, OptStats};
use crate::types::{self, TypeInfo};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Llvm,
    C,
}

impl Backend {
    pub fn label(&self) -> &'static str {
        match self {
            Backend::Llvm => "LLVM 19 IR (opt -> llc -> lld)",
            Backend::C => "C11 (legacy)",
        }
    }
}

pub fn default_jobs() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}

pub fn default_cc() -> String {
    if cfg!(target_os = "macos") {
        "cc".to_string()
    } else {
        "gcc".to_string()
    }
}

fn is_clang_cc(cc: &str) -> bool {
    cc.to_lowercase().contains("clang") || (cfg!(target_os = "macos") && cc == "cc")
}

fn supports_openmp(cc: &str) -> bool {
    // Apple Clang on macOS does not ship OpenMP by default unless libomp/brew gcc is used
    !(cfg!(target_os = "macos") && is_clang_cc(cc))
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub opt_level: OptLevel,
    pub backend: Backend,
    pub cc: String,
    pub keep_c: bool,
    pub keep_ir: bool,
    pub report: bool,
    pub print_meta_logs: bool,
    pub jobs: usize,
    pub shards: Option<usize>,
    pub lto: bool,
    pub dep_paths: Vec<(String, PathBuf)>,
    pub macc_strict: bool,
    pub skip_macc: bool,
}

impl BuildOptions {
    pub fn with_defaults(input: PathBuf) -> Self {
        Self {
            input,
            output: None,
            opt_level: OptLevel::Boost1,
            backend: Backend::Llvm,
            cc: default_cc(),
            keep_c: false,
            keep_ir: false,
            report: false,
            print_meta_logs: true,
            jobs: default_jobs(),
            shards: None,
            lto: true,
            dep_paths: Vec::new(),
            macc_strict: false,
            skip_macc: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BuildResult {
    pub exe_path: PathBuf,
    pub backend: Backend,
    pub c_path: Option<PathBuf>,
    pub c_source: String,
    pub ir_path: Option<PathBuf>,
    pub ir_source: String,
    pub meta_stats: MetaStats,
    pub opt_stats: OptStats,
    pub type_info: TypeInfo,
    pub compile_time: Duration,
    pub binary_size: u64,
    pub jobs_used: usize,
    pub shards_compiled: usize,
    pub parallel_lto: bool,
    pub macc_warnings: usize,
}

#[derive(Debug, Clone)]
pub struct BatchBuildResult {
    pub results: Vec<BuildResult>,
    pub wall_time: Duration,
    pub total_serial_time: Duration,
    pub jobs_used: usize,
}

fn prepare_program(
    source: &str,
    source_path: &Path,
    opt_level: OptLevel,
    print_meta_logs: bool,
    jobs: usize,
    dep_paths: &[(String, PathBuf)],
    macc_strict: bool,
    skip_macc: bool,
) -> Result<(Program, MetaStats, OptStats, TypeInfo, usize), String> {
    let mut prog = loader::load_program_with_paths(source, source_path, dep_paths)?;
    let meta_opts = MetaOptions {
        source_path: source_path.to_path_buf(),
        overboost: opt_level.is_overboost(),
        boost_level: opt_level.as_u8(),
        print_logs: print_meta_logs,
    };
    let meta_stats = meta::expand(&mut prog, &meta_opts)?;
    let mut type_info = types::check(&prog)?;
    let macc_warnings = if skip_macc {
        0
    } else {
        let rep = macc::analyze(&prog, &type_info, source_path);
        if rep.has_errors() || (macc_strict && rep.warning_count() > 0) {
            return Err(format!(
                "MACC verification failed — build blocked:\n{}",
                rep.format_human(false)
            ));
        }
        rep.warning_count()
    };
    let opt_stats = optimize::optimize_with_types(&mut prog, opt_level, jobs, &type_info);
    if opt_stats.any_change() {
        type_info = types::check(&prog)?;
    }
    Ok((prog, meta_stats, opt_stats, type_info, macc_warnings))
}

pub fn compile_source_to_c(
    source: &str,
    source_path: &Path,
    opt_level: OptLevel,
    print_meta_logs: bool,
) -> Result<(String, MetaStats, OptStats, TypeInfo), String> {
    let (prog, meta_stats, opt_stats, type_info, _) =
        prepare_program(source, source_path, opt_level, print_meta_logs, default_jobs(), &[], false, false)?;
    let c_source = codegen::generate_c(&prog, &type_info, opt_level);
    Ok((c_source, meta_stats, opt_stats, type_info))
}

pub fn compile_source_to_llvm_ir(
    source: &str,
    source_path: &Path,
    opt_level: OptLevel,
    print_meta_logs: bool,
    dep_paths: &[(String, PathBuf)],
) -> Result<(String, MetaStats, OptStats, TypeInfo), String> {
    let (prog, meta_stats, opt_stats, type_info, _) =
        prepare_program(source, source_path, opt_level, print_meta_logs, default_jobs(), dep_paths, false, false)?;
    let ir_source = llvm_codegen::generate_llvm_ir(&prog, &type_info, opt_level);
    Ok((ir_source, meta_stats, opt_stats, type_info))
}

fn push_opt_flags(cmd: &mut Command, opt_level: OptLevel, cc: &str) {
    let clang = is_clang_cc(cc);
    match opt_level {
        OptLevel::Boost0 => {
            cmd.args(["-O0", "-g"]);
        }
        OptLevel::Boost1 => {
            cmd.args(["-O2"]);
        }
        OptLevel::Boost2 => {
            cmd.args(["-O3", "-finline-functions"]);
        }
        OptLevel::Overboost => {
            if clang {
                cmd.args([
                    "-O3",
                    "-funroll-loops",
                    "-fomit-frame-pointer",
                    "-fvectorize",
                    "-fno-math-errno",
                    "-fno-trapping-math",
                ]);
                if !cfg!(target_os = "macos") {
                    cmd.arg("-march=native");
                }
            } else {
                cmd.args([
                    "-O3",
                    "-march=native",
                    "-mtune=native",
                    "-funroll-loops",
                    "-fomit-frame-pointer",
                    "-ftree-vectorize",
                    "-fno-math-errno",
                    "-fno-trapping-math",
                ]);
            }
        }
        OptLevel::Ultra => {
            if clang {
                cmd.args([
                    "-O3",
                    "-funroll-loops",
                    "-fomit-frame-pointer",
                    "-fvectorize",
                    "-ffast-math",
                    "-fno-math-errno",
                    "-fno-trapping-math",
                ]);
                if !cfg!(target_os = "macos") {
                    cmd.arg("-march=native");
                }
            } else {
                cmd.args([
                    "-O3",
                    "-march=native",
                    "-mtune=native",
                    "-funroll-loops",
                    "-fomit-frame-pointer",
                    "-ftree-vectorize",
                    "-ffast-math",
                    "-fno-math-errno",
                    "-fno-trapping-math",
                ]);
            }
        }
    }
}

pub fn build(opts: &BuildOptions) -> Result<BuildResult, String> {
    let t0 = Instant::now();
    let jobs = opts.jobs.max(1);
    let source = std::fs::read_to_string(&opts.input)
        .map_err(|e| format!("Dosya okunamadı '{}': {}", opts.input.display(), e))?;

    let (prog, meta_stats, opt_stats, type_info, macc_warnings) = prepare_program(
        &source,
        &opts.input,
        opts.opt_level,
        opts.print_meta_logs,
        jobs,
        &opts.dep_paths,
        opts.macc_strict,
        opts.skip_macc,
    )?;

    let stem = opts
        .input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("muss_out");

    let exe_path = match &opts.output {
        Some(p) => p.clone(),
        None => {
            let ext = if cfg!(windows) { ".exe" } else { "" };
            opts.input.with_file_name(format!("{}{}", stem, ext))
        }
    };

    if opts.backend == Backend::Llvm {
        return build_llvm(
            &prog,
            meta_stats,
            opt_stats,
            type_info,
            macc_warnings,
            stem,
            exe_path,
            opts,
            jobs,
            t0,
        );
    }

    let shardable = codegen::count_shardable_units(&prog);
    let effective_shards = match opts.shards {
        Some(s) => s.max(1).min(shardable.max(1)),
        None => {
            if jobs > 1 && shardable >= 4 {
                jobs.min(shardable).min(8)
            } else {
                1
            }
        }
    };

    let use_omp = type_info.uses_parallel && supports_openmp(&opts.cc);
    let use_sharded = effective_shards > 1;
    let use_lto = opts.lto
        && opts.opt_level.is_overboost()
        && !is_clang_cc(&opts.cc)
        && opts.cc.contains("gcc")
        && !use_omp;

    let (c_source, shards_compiled, parallel_lto, c_path_out) = if use_sharded {
        let sharded = codegen::generate_sharded_c(&prog, &type_info, opts.opt_level, effective_shards);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let shard_dir = std::env::temp_dir().join(format!(
            "muss_shards_{}_{}_{}",
            stem,
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&shard_dir)
            .map_err(|e| format!("Shard dizini oluşturulamadı: {}", e))?;

        let hdr_path = shard_dir.join("muss_common.h");
        std::fs::write(&hdr_path, &sharded.header)
            .map_err(|e| format!("Header yazılamadı: {}", e))?;

        let mut unit_paths: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(sharded.units.len());
        for (uname, ucode) in &sharded.units {
            let cp = shard_dir.join(uname);
            let op = shard_dir.join(uname.replace(".c", ".o"));
            std::fs::write(&cp, ucode)
                .map_err(|e| format!("Shard '{}' yazılamadı: {}", uname, e))?;
            unit_paths.push((cp, op));
        }

        // Compile all shards IN PARALLEL across `jobs` CPU cores!
        let next_idx = AtomicUsize::new(0);
        let n_units = unit_paths.len();
        let workers = jobs.min(n_units);
        let cc_ref = &opts.cc;
        let opt_level = opts.opt_level;
        let uses_par = type_info.uses_parallel;
        let dir_ref = &shard_dir;

        let errs: Vec<String> = std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers);
            for _ in 0..workers {
                handles.push(scope.spawn(|| {
                    let mut local_errs = Vec::new();
                    loop {
                        let idx = next_idx.fetch_add(1, Ordering::SeqCst);
                        if idx >= n_units {
                            break;
                        }
                        let (cp, op) = &unit_paths[idx];
                        let mut cmd = Command::new(cc_ref);
                        cmd.arg("-std=c11");
                        cmd.arg("-I").arg(dir_ref);
                        push_opt_flags(&mut cmd, opt_level, cc_ref);
                        if use_lto {
                            cmd.arg("-flto");
                        }
                        if uses_par && supports_openmp(cc_ref) {
                            cmd.arg("-fopenmp");
                        }
                        cmd.args(["-w", "-c"]);
                        cmd.arg(cp);
                        cmd.arg("-o");
                        cmd.arg(op);
                        match cmd.output() {
                            Ok(out) if out.status.success() => {}
                            Ok(out) => {
                                local_errs.push(format!(
                                    "Shard {} derleme hatası:\n{}",
                                    cp.display(),
                                    String::from_utf8_lossy(&out.stderr)
                                ));
                            }
                            Err(e) => {
                                local_errs.push(format!(
                                    "C derleyicisi '{}' çalıştırılamadı: {}",
                                    cc_ref, e
                                ));
                            }
                        }
                    }
                    local_errs
                }));
            }
            let mut all = Vec::new();
            for h in handles {
                all.extend(h.join().unwrap());
            }
            all
        });

        if !errs.is_empty() {
            let _ = std::fs::remove_dir_all(&shard_dir);
            return Err(errs.join("\n"));
        }

        // Link all compiled object files (with parallel LTO when enabled)
        let run_link = |with_lto: bool| -> Result<(), String> {
            let mut link_cmd = Command::new(&opts.cc);
            push_opt_flags(&mut link_cmd, opts.opt_level, &opts.cc);
            if with_lto {
                link_cmd.arg(format!("-flto={}", jobs));
            }
            if use_omp {
                link_cmd.arg("-fopenmp");
            }
            for (_, op) in &unit_paths {
                link_cmd.arg(op);
            }
            link_cmd.arg("-o").arg(&exe_path);
            link_cmd.args(["-w", "-lm"]);
            let out = link_cmd
                .output()
                .map_err(|e| format!("Link hatası: {}", e))?;
            if !out.status.success() {
                return Err(format!(
                    "C link hatası:\n{}",
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            Ok(())
        };

        let mut actual_lto = use_lto;
        if let Err(e) = run_link(use_lto) {
            if use_lto {
                // Retry without LTO if linker plugin has an issue
                actual_lto = false;
                run_link(false)?;
            } else {
                let _ = std::fs::remove_dir_all(&shard_dir);
                return Err(e);
            }
        }

        let kept_path = if opts.keep_c {
            Some(shard_dir)
        } else {
            let _ = std::fs::remove_dir_all(&shard_dir);
            None
        };

        (String::new(), n_units, actual_lto, kept_path)
    } else {
        let c_source = codegen::generate_c(&prog, &type_info, opts.opt_level);
        let c_path = if opts.keep_c {
            exe_path.with_extension("c")
        } else {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            std::env::temp_dir().join(format!(
                "muss_{}_{}_{}_{}.c",
                stem,
                std::process::id(),
                opts.opt_level.as_u8(),
                nanos
            ))
        };

        std::fs::write(&c_path, &c_source)
            .map_err(|e| format!("Geçici C dosyası yazılamadı '{}': {}", c_path.display(), e))?;

        let mut cmd = Command::new(&opts.cc);
        cmd.arg("-std=c11");
        cmd.arg(&c_path);
        cmd.arg("-o");
        cmd.arg(&exe_path);
        push_opt_flags(&mut cmd, opts.opt_level, &opts.cc);
        if use_omp {
            cmd.arg("-fopenmp");
        }
        cmd.args(["-w", "-lm"]);

        let output = cmd
            .output()
            .map_err(|e| format!("C derleyicisi '{}' çalıştırılamadı: {}", opts.cc, e))?;

        if !opts.keep_c {
            let _ = std::fs::remove_file(&c_path);
        }

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("C derleme hatası:\n{}", stderr));
        }

        (
            c_source,
            1,
            false,
            if opts.keep_c { Some(c_path) } else { None },
        )
    };

    let binary_size = std::fs::metadata(&exe_path).map(|m| m.len()).unwrap_or(0);
    let compile_time = t0.elapsed();

    Ok(BuildResult {
        exe_path,
        backend: Backend::C,
        c_path: c_path_out,
        c_source,
        ir_path: None,
        ir_source: String::new(),
        meta_stats,
        opt_stats,
        type_info,
        compile_time,
        binary_size,
        jobs_used: jobs,
        shards_compiled,
        parallel_lto,
        macc_warnings,
    })
}

fn compile_llvm_unit(ll_path: &Path, o_path: &Path, opt_level: OptLevel) -> Result<(), String> {
    let bc_path = ll_path.with_extension("bc");
    let use_opt = opt_level != OptLevel::Boost0;
    let input_for_llc = if use_opt {
        let pass = match opt_level {
            OptLevel::Boost1 => "default<O2>",
            OptLevel::Boost2 | OptLevel::Overboost | OptLevel::Ultra => "default<O3>",
            OptLevel::Boost0 => "default<O0>",
        };
        let mut opt_cmd = Command::new("opt");
        opt_cmd.arg(format!("-passes={}", pass));
        opt_cmd.arg(ll_path).arg("-o").arg(&bc_path);
        let out = opt_cmd
            .output()
            .map_err(|e| format!("LLVM 'opt' çalıştırılamadı: {}", e))?;
        if !out.status.success() {
            return Err(format!(
                "LLVM opt hatası ({}):\n{}",
                ll_path.display(),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        bc_path.as_path()
    } else {
        ll_path
    };

    let mut llc_cmd = Command::new("llc");
    match opt_level {
        OptLevel::Boost0 => {
            llc_cmd.arg("-O0");
        }
        OptLevel::Boost1 => {
            llc_cmd.arg("-O2");
        }
        OptLevel::Boost2 => {
            llc_cmd.arg("-O3");
        }
        OptLevel::Overboost => {
            llc_cmd.args(["-O3", "-mcpu=native"]);
        }
        OptLevel::Ultra => {
            llc_cmd.args(["-O3", "-mcpu=native", "--enable-unsafe-fp-math", "--fp-contract=fast"]);
        }
    }
    llc_cmd.arg("-filetype=obj").arg(input_for_llc).arg("-o").arg(o_path);
    let lout = llc_cmd
        .output()
        .map_err(|e| format!("LLVM 'llc' çalıştırılamadı: {}", e))?;
    if use_opt {
        let _ = std::fs::remove_file(&bc_path);
    }
    if !lout.status.success() {
        return Err(format!(
            "LLVM llc hatası ({}):\n{}",
            ll_path.display(),
            String::from_utf8_lossy(&lout.stderr)
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_llvm(
    prog: &Program,
    meta_stats: MetaStats,
    opt_stats: OptStats,
    type_info: TypeInfo,
    macc_warnings: usize,
    stem: &str,
    exe_path: PathBuf,
    opts: &BuildOptions,
    jobs: usize,
    t0: Instant,
) -> Result<BuildResult, String> {
    let (archive_path, rt_uses_omp) = llvm_rt::ensure_runtime_archive(opts.opt_level, None)?;

    let shardable = codegen::count_shardable_units(prog);
    let effective_shards = match opts.shards {
        Some(s) => s.max(1).min(shardable.max(1)),
        None => {
            if jobs > 1 && shardable >= 4 {
                jobs.min(shardable).min(8)
            } else {
                1
            }
        }
    };

    let keep_ir = opts.keep_ir || opts.keep_c;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    let (ir_source, ir_path_out, shards_compiled) = if effective_shards > 1 {
        let sharded = llvm_codegen::generate_sharded_llvm_ir(prog, &type_info, opts.opt_level, effective_shards);
        let shard_dir = std::env::temp_dir().join(format!(
            "muss_llvm_shards_{}_{}_{}",
            stem,
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&shard_dir)
            .map_err(|e| format!("LLVM shard dizini oluşturulamadı: {}", e))?;

        let mut unit_paths: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(sharded.units.len());
        for (uname, ir) in &sharded.units {
            let lp = shard_dir.join(uname);
            let op = shard_dir.join(uname.replace(".ll", ".o"));
            std::fs::write(&lp, ir)
                .map_err(|e| format!("LLVM shard '{}' yazılamadı: {}", uname, e))?;
            unit_paths.push((lp, op));
        }

        let next_idx = AtomicUsize::new(0);
        let n_units = unit_paths.len();
        let workers = jobs.min(n_units);
        let opt_level = opts.opt_level;
        let errs: Vec<String> = std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers);
            for _ in 0..workers {
                handles.push(scope.spawn(|| {
                    let mut local_errs = Vec::new();
                    loop {
                        let idx = next_idx.fetch_add(1, Ordering::SeqCst);
                        if idx >= n_units {
                            break;
                        }
                        let (lp, op) = &unit_paths[idx];
                        if let Err(e) = compile_llvm_unit(lp, op, opt_level) {
                            local_errs.push(e);
                        }
                    }
                    local_errs
                }));
            }
            let mut all = Vec::new();
            for h in handles {
                all.extend(h.join().unwrap());
            }
            all
        });

        if !errs.is_empty() {
            if !keep_ir {
                let _ = std::fs::remove_dir_all(&shard_dir);
            }
            return Err(errs.join("\n"));
        }

        let objs: Vec<PathBuf> = unit_paths.iter().map(|(_, o)| o.clone()).collect();
        llvm_rt::link_llvm_objects(&objs, &archive_path, &exe_path, rt_uses_omp, opts.opt_level)?;

        let kept = if keep_ir {
            Some(shard_dir)
        } else {
            let _ = std::fs::remove_dir_all(&shard_dir);
            None
        };
        (String::new(), kept, n_units)
    } else {
        let ir = llvm_codegen::generate_llvm_ir(prog, &type_info, opts.opt_level);
        let ll_path = if keep_ir {
            exe_path.with_extension("ll")
        } else {
            std::env::temp_dir().join(format!(
                "muss_{}_{}_{}_{}.ll",
                stem,
                std::process::id(),
                opts.opt_level.as_u8(),
                nanos
            ))
        };
        let o_path = std::env::temp_dir().join(format!(
            "muss_{}_{}_{}_{}.o",
            stem,
            std::process::id(),
            opts.opt_level.as_u8(),
            nanos
        ));

        std::fs::write(&ll_path, &ir)
            .map_err(|e| format!("LLVM IR dosyası yazılamadı '{}': {}", ll_path.display(), e))?;

        let cres = compile_llvm_unit(&ll_path, &o_path, opts.opt_level);
        if !keep_ir {
            let _ = std::fs::remove_file(&ll_path);
        }
        cres?;

        let lres = llvm_rt::link_llvm_objects(
            std::slice::from_ref(&o_path),
            &archive_path,
            &exe_path,
            rt_uses_omp,
            opts.opt_level,
        );
        let _ = std::fs::remove_file(&o_path);
        lres?;

        (ir, if keep_ir { Some(ll_path) } else { None }, 1)
    };

    let binary_size = std::fs::metadata(&exe_path).map(|m| m.len()).unwrap_or(0);
    let compile_time = t0.elapsed();

    Ok(BuildResult {
        exe_path,
        backend: Backend::Llvm,
        c_path: None,
        c_source: String::new(),
        ir_path: ir_path_out,
        ir_source,
        meta_stats,
        opt_stats,
        type_info,
        compile_time,
        binary_size,
        jobs_used: jobs,
        shards_compiled,
        parallel_lto: false,
        macc_warnings,
    })
}

pub fn build_batch(inputs: &[PathBuf], base_opts: &BuildOptions) -> Result<BatchBuildResult, String> {
    if inputs.is_empty() {
        return Err("Derlenecek dosya bulunamadı".to_string());
    }
    let wall_start = Instant::now();
    let jobs = base_opts.jobs.max(1).min(inputs.len());
    let next_idx = AtomicUsize::new(0);
    let n = inputs.len();

    let (results, errs) = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(jobs);
        for _ in 0..jobs {
            handles.push(scope.spawn(|| {
                let mut ok_list = Vec::new();
                let mut err_list = Vec::new();
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::SeqCst);
                    if idx >= n {
                        break;
                    }
                    let mut opts = base_opts.clone();
                    opts.input = inputs[idx].clone();
                    opts.output = None;
                    opts.print_meta_logs = false;
                    // Divide inner shards fairly across remaining cores
                    opts.jobs = (base_opts.jobs / jobs).max(1);
                    match build(&opts) {
                        Ok(r) => ok_list.push(r),
                        Err(e) => err_list.push(format!("[{}] {}", inputs[idx].display(), e)),
                    }
                }
                (ok_list, err_list)
            }));
        }
        let mut all_ok = Vec::new();
        let mut all_err = Vec::new();
        for h in handles {
            let (ok, err) = h.join().unwrap();
            all_ok.extend(ok);
            all_err.extend(err);
        }
        (all_ok, all_err)
    });

    if !errs.is_empty() {
        return Err(errs.join("\n"));
    }

    let wall_time = wall_start.elapsed();
    let total_serial_time = results
        .iter()
        .fold(Duration::ZERO, |acc, r| acc + r.compile_time);

    Ok(BatchBuildResult {
        results,
        wall_time,
        total_serial_time,
        jobs_used: jobs,
    })
}

pub fn print_report(res: &BuildResult, opt_level: OptLevel) {
    eprintln!("=== Muss Build Report [{}] ===", opt_level.label());
    eprintln!("  Backend      : {}", res.backend.label());
    eprintln!("  MACC         : CLEAN (0 errors, {} warnings)", res.macc_warnings);
    eprintln!(
        "  Output       : {} ({:.1} KB)",
        res.exe_path.display(),
        res.binary_size as f64 / 1024.0
    );
    eprintln!(
        "  Compile time : {:.1} ms",
        res.compile_time.as_secs_f64() * 1000.0
    );
    eprintln!(
        "  Parallelism  : {} threads | {} shards | AST-opt: {} threads | LTO: {}",
        res.jobs_used,
        res.shards_compiled,
        res.opt_stats.parallel_opt_threads,
        if res.parallel_lto { "on" } else { "off" }
    );
    eprintln!(
        "  Meta         : {} calls | {} consts | {} derives | {} asserts | {} whens",
        res.meta_stats.meta_calls_evaluated,
        res.meta_stats.meta_consts_baked,
        res.meta_stats.derives_generated,
        res.meta_stats.meta_asserts_passed,
        res.meta_stats.meta_when_folded
    );
    eprintln!(
        "  Optimizer    : {} fold | {} prop | {} algebraic | {} strength | {} LICM | {} dead | {} inline | {} unroll | {} TCO",
        res.opt_stats.constants_folded,
        res.opt_stats.constants_propagated,
        res.opt_stats.algebraic_simplifications,
        res.opt_stats.strength_reductions,
        res.opt_stats.invariants_hoisted,
        res.opt_stats.dead_stmts_removed,
        res.opt_stats.functions_inlined,
        res.opt_stats.loops_unrolled,
        res.opt_stats.tail_calls_optimized
    );
    if res.type_info.uses_parallel {
        eprintln!("  Parallel     : OpenMP enabled");
    }
    eprintln!("================================================");
}

pub fn bench(input: &Path, cc: &str, iters: usize) -> Result<(), String> {
    let iters = iters.max(1);
    let jobs = default_jobs();
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("muss_bench");
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let b0_exe = std::env::temp_dir().join(format!("muss_bench_{}_b0{}", stem, ext));
    let b2_exe = std::env::temp_dir().join(format!("muss_bench_{}_b2{}", stem, ext));
    let ob_exe = std::env::temp_dir().join(format!("muss_bench_{}_ob{}", stem, ext));

    println!(
        "=== Muss Bench: {} ({} tekrar, {} çekirdek paralel derleme) ===",
        input.display(),
        iters,
        jobs
    );

    let build_start = Instant::now();
    let per_job = (jobs / 3).max(1);

    // Compile all 3 optimization tiers IN PARALLEL across CPU cores!
    let (r0, r2, rob) = std::thread::scope(|scope| {
        let h0 = scope.spawn(|| {
            build(&BuildOptions {
                input: input.to_path_buf(),
                output: Some(b0_exe.clone()),
                opt_level: OptLevel::Boost0,
                backend: Backend::Llvm,
                cc: cc.to_string(),
                keep_c: false,
                keep_ir: false,
                report: false,
                print_meta_logs: false,
                jobs: per_job,
                shards: None,
                lto: false,
                dep_paths: Vec::new(),
                macc_strict: false,
                skip_macc: false,
            })
        });
        let h2 = scope.spawn(|| {
            build(&BuildOptions {
                input: input.to_path_buf(),
                output: Some(b2_exe.clone()),
                opt_level: OptLevel::Boost2,
                backend: Backend::Llvm,
                cc: cc.to_string(),
                keep_c: false,
                keep_ir: false,
                report: false,
                print_meta_logs: false,
                jobs: per_job,
                shards: None,
                lto: false,
                dep_paths: Vec::new(),
                macc_strict: false,
                skip_macc: false,
            })
        });
        let hob = scope.spawn(|| {
            build(&BuildOptions {
                input: input.to_path_buf(),
                output: Some(ob_exe.clone()),
                opt_level: OptLevel::Overboost,
                backend: Backend::Llvm,
                cc: cc.to_string(),
                keep_c: false,
                keep_ir: false,
                report: false,
                print_meta_logs: false,
                jobs: per_job,
                shards: None,
                lto: true,
                dep_paths: Vec::new(),
                macc_strict: false,
                skip_macc: false,
            })
        });
        (h0.join().unwrap(), h2.join().unwrap(), hob.join().unwrap())
    });

    let r0 = r0?;
    let r2 = r2?;
    let rob = rob?;
    let parallel_build_ms = build_start.elapsed().as_secs_f64() * 1000.0;
    let serial_build_ms =
        (r0.compile_time + r2.compile_time + rob.compile_time).as_secs_f64() * 1000.0;

    let (t0_best, out0) = run_timed(&b0_exe, iters)?;
    let (t2_best, out2) = run_timed(&b2_exe, iters)?;
    let (tob_best, out_ob) = run_timed(&ob_exe, iters)?;

    let _ = std::fs::remove_file(&b0_exe);
    let _ = std::fs::remove_file(&b2_exe);
    let _ = std::fs::remove_file(&ob_exe);

    println!(
        "  Paralel derleme : {:.1} ms duvar (seri toplam {:.1} ms -> {:.2}x derleme hızlanması)",
        parallel_build_ms,
        serial_build_ms,
        serial_build_ms / parallel_build_ms.max(1e-6)
    );

    println!("\n[boost=0 (debug)]");
    println!(
        "  Derleme : {:.1} ms | Boyut: {:.1} KB | En iyi: {:.2} ms",
        r0.compile_time.as_secs_f64() * 1000.0,
        r0.binary_size as f64 / 1024.0,
        t0_best.as_secs_f64() * 1000.0
    );

    println!("\n[boost=2 (fast)]");
    println!(
        "  Derleme : {:.1} ms | Boyut: {:.1} KB | En iyi: {:.2} ms",
        r2.compile_time.as_secs_f64() * 1000.0,
        r2.binary_size as f64 / 1024.0,
        t2_best.as_secs_f64() * 1000.0
    );

    println!("\n[OVERBOOST (-O!)]");
    println!(
        "  Derleme : {:.1} ms | Boyut: {:.1} KB | Shard: {} | LTO: {}",
        rob.compile_time.as_secs_f64() * 1000.0,
        rob.binary_size as f64 / 1024.0,
        rob.shards_compiled,
        if rob.parallel_lto { "aktif" } else { "kapalı" }
    );
    println!("  En iyi  : {:.2} ms", tob_best.as_secs_f64() * 1000.0);
    println!(
        "  Meta    : {} çağrı | {} sabit | {} derive",
        rob.meta_stats.meta_calls_evaluated,
        rob.meta_stats.meta_consts_baked,
        rob.meta_stats.derives_generated
    );
    println!(
        "  Opt     : {} fold | {} prop | {} cebirsel | {} güç-ind | {} LICM | {} ölü kod | {} inline | {} unroll | {} TCO",
        rob.opt_stats.constants_folded,
        rob.opt_stats.constants_propagated,
        rob.opt_stats.algebraic_simplifications,
        rob.opt_stats.strength_reductions,
        rob.opt_stats.invariants_hoisted,
        rob.opt_stats.dead_stmts_removed,
        rob.opt_stats.functions_inlined,
        rob.opt_stats.loops_unrolled,
        rob.opt_stats.tail_calls_optimized
    );

    let sp_vs_0 = t0_best.as_secs_f64() / tob_best.as_secs_f64().max(1e-9);
    let sp_vs_2 = t2_best.as_secs_f64() / tob_best.as_secs_f64().max(1e-9);
    println!(
        "\n>>> Hızlanma: {:.2}x vs boost=0 | {:.2}x vs boost=2 <<<",
        sp_vs_0, sp_vs_2
    );

    if out0 != out_ob || out2 != out_ob {
        return Err(format!(
            "UYARI: Çıktılar eşleşmiyor!\n--- boost=0 ---\n{}\n--- boost=2 ---\n{}\n--- overboost ---\n{}",
            out0, out2, out_ob
        ));
    }
    println!(">>> Çıktı doğrulaması: EŞLEŞTİ <<<");
    print!("{}", out_ob);
    Ok(())
}

fn run_timed(exe: &Path, iters: usize) -> Result<(Duration, String), String> {
    let mut best = Duration::MAX;
    let mut last_out = String::new();
    for _ in 0..iters {
        let start = Instant::now();
        let output = Command::new(exe)
            .output()
            .map_err(|e| format!("Çalıştırma hatası '{}': {}", exe.display(), e))?;
        let elapsed = start.elapsed();
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("Program hata ile çıktı:\n{}", stderr));
        }
        if elapsed < best {
            best = elapsed;
        }
        last_out = String::from_utf8_lossy(&output.stdout).to_string();
    }
    Ok((best, last_out))
}
