use muss::driver::{self, Backend, BuildOptions};
use muss::optimize::OptLevel;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{self, Child, Command, Stdio};
use std::time::{Duration, Instant};

fn find_updater_exe() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "muss-updater.exe"
    } else {
        "muss-updater"
    };
    if let Ok(cur_exe) = std::env::current_exe() {
        if let Some(dir) = cur_exe.parent() {
            let sibling = dir.join(name);
            if sibling.is_file() {
                return Some(sibling);
            }
            for rel in [
                "../../updater/build/overboost",
                "../updater/build/overboost",
                "updater/build/overboost",
            ] {
                let p = dir.join(rel).join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok();
    if let Some(h) = home {
        let p = PathBuf::from(h).join(".muss").join("bin").join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    let dev_cwd = PathBuf::from("updater").join("build").join("overboost").join(name);
    if dev_cwd.is_file() {
        return Some(dev_cwd);
    }
    if Command::new(name)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Some(PathBuf::from(name));
    }
    None
}

fn spawn_update_check(cmd: &str) -> Option<Child> {
    if matches!(cmd, "emit-ir" | "emit-ll" | "emit-c" | "update" | "rt-path") {
        return None;
    }
    if std::env::var("MUSS_NO_UPDATE_CHECK").as_deref() == Ok("1") {
        return None;
    }
    let updater = find_updater_exe()?;
    Command::new(updater)
        .arg("--auto-check")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .ok()
}

fn wait_update_check_briefly(mut child: Option<Child>) {
    let Some(ref mut c) = child else {
        return;
    };
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(120) {
        match c.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        let upd = spawn_update_check("help");
        print_help();
        wait_update_check_briefly(upd);
        return;
    }

    let cmd = args[1].as_str();
    let upd = spawn_update_check(cmd);

    let res = match cmd {
        "build" => cmd_build(&args[2..]),
        "run" => cmd_run(&args[2..]),
        "check" => cmd_check(&args[2..]),
        "emit-ir" | "emit-ll" => cmd_emit_ir(&args[2..]),
        "emit-c" => cmd_emit_c(&args[2..]),
        "bench" => cmd_bench(&args[2..]),
        "update" => cmd_update(&args[2..]),
        "rt-path" => {
            match muss::llvm_rt::ensure_runtime_archive(OptLevel::Overboost, None) {
                Ok((p, _)) => {
                    println!("{}", p.display());
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        "repl" => cmd_repl(),
        "version" | "--version" | "-V" => {
            println!(
                "muss 0.5.0 (Native LLVM 19 IR Backend + Multi-Core Overboost, {} CPU cores detected)",
                driver::default_jobs()
            );
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => Err(format!(
            "Bilinmeyen komut: '{}'\nYardım için: muss help",
            other
        )),
    };

    wait_update_check_briefly(upd);

    if let Err(err) = res {
        eprintln!("Hata: {}", err);
        process::exit(1);
    }
}

fn cmd_update(args: &[String]) -> Result<(), String> {
    let updater = find_updater_exe().ok_or_else(|| {
        "muss-updater bulunamadı. Kurmak için muss-installer.exe çalıştırın.".to_string()
    })?;
    let status = Command::new(updater)
        .arg("--update")
        .args(args)
        .status()
        .map_err(|e| format!("muss-updater çalıştırılamadı: {}", e))?;
    if !status.success() {
        return Err(format!(
            "muss-updater {} kodu ile çıktı",
            status.code().unwrap_or(1)
        ));
    }
    Ok(())
}

fn print_help() {
    println!(
        r#"Muss 0.5.0 — Pythonic, Meta-First, Native LLVM 19 IR Programming Language

Usage:
  muss build   <file.muss | dir/>... [-o <out>] [--backend=llvm|c] [-j <N>] [--shards=<N>] [--boost=0|1|2|ultra] [--overboost | -O!] [--turbo] [--strict] [--no-macc] [--no-lto] [--cc=gcc|clang] [--report] [--keep-ir] [--keep-c]
  muss run     <file.muss> [--backend=llvm|c] [-j <N>] [--shards=<N>] [--boost=0|1|2|ultra] [--overboost | -O!] [--turbo] [--strict] [--no-macc] [--no-lto] [--cc=gcc|clang] [--report] [-- <args>]
  muss check   <file.muss> [--overboost | --turbo]
  muss emit-ir <file.muss> [--overboost | --turbo]
  muss emit-c  <file.muss> [--overboost | --turbo]
  muss bench   <file.muss> [--iters=3] [--cc=gcc|clang]
  muss update  [--check | -y | --force]
  muss repl
  muss version
"#
    );
}

fn parse_common(args: &[String]) -> Result<(Vec<PathBuf>, BuildOptions, Vec<String>), String> {
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut opt_level = OptLevel::Boost1;
    let mut backend = Backend::Llvm;
    let mut cc = driver::default_cc();
    let mut keep_c = false;
    let mut keep_ir = false;
    let mut report = false;
    let mut jobs = driver::default_jobs();
    let mut shards: Option<usize> = None;
    let mut lto = true;
    let mut macc_strict = false;
    let mut skip_macc = false;
    let mut passthrough = Vec::new();
    let mut after_sep = false;

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if after_sep {
            passthrough.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" {
            after_sep = true;
        } else if a == "-o" {
            i += 1;
            if i >= args.len() {
                return Err("-o sonrası çıktı yolu beklendi".to_string());
            }
            output = Some(PathBuf::from(&args[i]));
        } else if a == "-j" {
            i += 1;
            if i >= args.len() {
                return Err("-j sonrası çekirdek sayısı beklendi".to_string());
            }
            jobs = args[i]
                .parse::<usize>()
                .map_err(|_| format!("Geçersiz -j değeri: '{}'", args[i]))?
                .max(1);
        } else if let Some(v) = a.strip_prefix("--jobs=") {
            jobs = v
                .parse::<usize>()
                .map_err(|_| format!("Geçersiz --jobs değeri: '{}'", v))?
                .max(1);
        } else if let Some(v) = a.strip_prefix("-j") {
            if !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) {
                jobs = v.parse::<usize>().unwrap_or(1).max(1);
            } else {
                return Err(format!("Bilinmeyen bayrak: '{}'", a));
            }
        } else if let Some(v) = a.strip_prefix("--shards=") {
            shards = Some(
                v.parse::<usize>()
                    .map_err(|_| format!("Geçersiz --shards değeri: '{}'", v))?
                    .max(1),
            );
        } else if a == "--overboost" || a == "-O!" {
            opt_level = OptLevel::Overboost;
        } else if a == "--turbo" || a == "-O!!" || a == "--overboost=ultra" {
            opt_level = OptLevel::Ultra;
        } else if a == "--boost" {
            opt_level = OptLevel::Boost2;
        } else if let Some(v) = a.strip_prefix("--boost=") {
            opt_level = match v {
                "0" => OptLevel::Boost0,
                "1" => OptLevel::Boost1,
                "2" => OptLevel::Boost2,
                "3" | "over" | "max" => OptLevel::Overboost,
                "4" | "ultra" | "turbo" => OptLevel::Ultra,
                _ => return Err(format!("Geçersiz boost seviyesi: '{}'", v)),
            };
        } else if let Some(v) = a.strip_prefix("--backend=") {
            backend = match v.to_lowercase().as_str() {
                "llvm" | "ir" | "native" => Backend::Llvm,
                "c" | "c11" => Backend::C,
                _ => return Err(format!("Geçersiz backend: '{}' (llvm veya c bekleniyor)", v)),
            };
        } else if let Some(v) = a.strip_prefix("--cc=") {
            cc = v.to_string();
        } else if a == "--strict" {
            macc_strict = true;
        } else if a == "--no-macc" {
            skip_macc = true;
        } else if a == "--no-lto" {
            lto = false;
        } else if a == "--keep-c" {
            keep_c = true;
        } else if a == "--keep-ir" || a == "--keep-ll" {
            keep_ir = true;
        } else if a == "--report" {
            report = true;
        } else if a.starts_with('-') {
            return Err(format!("Bilinmeyen bayrak: '{}'", a));
        } else {
            inputs.push(PathBuf::from(a));
        }
        i += 1;
    }

    let dummy = inputs.first().cloned().unwrap_or_default();
    Ok((
        inputs,
        BuildOptions {
            input: dummy,
            output,
            opt_level,
            backend,
            cc,
            keep_c,
            keep_ir,
            report,
            print_meta_logs: true,
            jobs,
            shards,
            lto,
            dep_paths: Vec::new(),
            macc_strict,
            skip_macc,
        },
        passthrough,
    ))
}

fn expand_inputs(raw: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for p in raw {
        if p.is_dir() {
            let entries = std::fs::read_dir(&p)
                .map_err(|e| format!("Klasör okunamadı '{}': {}", p.display(), e))?;
            let mut dir_files = Vec::new();
            for entry in entries.flatten() {
                let ep = entry.path();
                if ep.extension().and_then(|s| s.to_str()) == Some("muss") {
                    dir_files.push(ep);
                }
            }
            dir_files.sort();
            files.extend(dir_files);
        } else {
            files.push(p);
        }
    }
    Ok(files)
}

fn cmd_build(args: &[String]) -> Result<(), String> {
    let (raw_inputs, mut opts, _) = parse_common(args)?;
    let files = expand_inputs(raw_inputs)?;
    if files.is_empty() {
        return Err("Derlenecek .muss dosyası belirtilmedi".to_string());
    }

    if files.len() == 1 {
        opts.input = files[0].clone();
        let res = driver::build(&opts)?;
        if opts.report {
            driver::print_report(&res, opts.opt_level);
        } else {
            println!(
                "Derlendi: {} ({:.1} ms, {} shard, {} thread)",
                res.exe_path.display(),
                res.compile_time.as_secs_f64() * 1000.0,
                res.shards_compiled,
                res.jobs_used
            );
        }
        return Ok(());
    }

    // Multi-file parallel batch compilation!
    let batch = driver::build_batch(&files, &opts)?;
    let wall_ms = batch.wall_time.as_secs_f64() * 1000.0;
    let serial_ms = batch.total_serial_time.as_secs_f64() * 1000.0;
    println!(
        "=== Muss Çok Çekirdekli Toplu Derleme [{}] ===",
        opts.opt_level.label()
    );
    for r in &batch.results {
        println!(
            "  OK  {} ({:.1} KB, {:.1} ms, {} shard)",
            r.exe_path.display(),
            r.binary_size as f64 / 1024.0,
            r.compile_time.as_secs_f64() * 1000.0,
            r.shards_compiled
        );
    }
    println!(
        "Toplam: {} dosya | {} çekirdek | duvar: {:.1} ms | seri toplam: {:.1} ms ({:.2}x hızlanma)",
        batch.results.len(),
        batch.jobs_used,
        wall_ms,
        serial_ms,
        serial_ms / wall_ms.max(1e-6)
    );
    Ok(())
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let (inputs, mut opts, passthrough) = parse_common(args)?;
    opts.input = inputs
        .into_iter()
        .next()
        .ok_or("Çalıştırılacak .muss dosyası belirtilmedi")?;
    let stem = opts
        .input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("muss_run");
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let tmp_exe = std::env::temp_dir().join(format!("muss_run_{}_{}{}", stem, process::id(), ext));
    opts.output = Some(tmp_exe.clone());
    let res = driver::build(&opts)?;
    if opts.report {
        driver::print_report(&res, opts.opt_level);
    }
    let status = Command::new(&res.exe_path)
        .args(&passthrough)
        .status()
        .map_err(|e| format!("Çalıştırma hatası: {}", e))?;
    let _ = std::fs::remove_file(&tmp_exe);
    if !status.success() {
        process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

fn cmd_check(args: &[String]) -> Result<(), String> {
    let (inputs, opts, _) = parse_common(args)?;
    let path = inputs
        .into_iter()
        .next()
        .ok_or("Kontrol edilecek .muss dosyası belirtilmedi")?;
    let source = std::fs::read_to_string(&path)
        .map_err(|e| format!("Dosya okunamadı '{}': {}", path.display(), e))?;
    let (_, meta_stats, opt_stats, _) =
        driver::compile_source_to_c(&source, &path, opts.opt_level, true)?;
    println!(
        "OK: {} (MACC: CLEAN | meta calls: {}, consts: {}, derives: {}, asserts: {}, fold: {}, prop: {}, strength: {}, LICM: {})",
        path.display(),
        meta_stats.meta_calls_evaluated,
        meta_stats.meta_consts_baked,
        meta_stats.derives_generated,
        meta_stats.meta_asserts_passed,
        opt_stats.constants_folded,
        opt_stats.constants_propagated,
        opt_stats.strength_reductions,
        opt_stats.invariants_hoisted
    );
    Ok(())
}

fn cmd_emit_ir(args: &[String]) -> Result<(), String> {
    let (inputs, opts, _) = parse_common(args)?;
    let path = inputs
        .into_iter()
        .next()
        .ok_or("Kaynak .muss dosyası belirtilmedi")?;
    let source = std::fs::read_to_string(&path)
        .map_err(|e| format!("Dosya okunamadı '{}': {}", path.display(), e))?;
    let (ir_src, _, _, _) =
        driver::compile_source_to_llvm_ir(&source, &path, opts.opt_level, false, &opts.dep_paths)?;
    print!("{}", ir_src);
    Ok(())
}

fn cmd_emit_c(args: &[String]) -> Result<(), String> {
    let (inputs, opts, _) = parse_common(args)?;
    let path = inputs
        .into_iter()
        .next()
        .ok_or("Kaynak .muss dosyası belirtilmedi")?;
    let source = std::fs::read_to_string(&path)
        .map_err(|e| format!("Dosya okunamadı '{}': {}", path.display(), e))?;
    let (c_src, _, _, _) = driver::compile_source_to_c(&source, &path, opts.opt_level, false)?;
    print!("{}", c_src);
    Ok(())
}

fn cmd_bench(args: &[String]) -> Result<(), String> {
    let mut input: Option<PathBuf> = None;
    let mut iters = 3usize;
    let mut cc = driver::default_cc();
    for a in args {
        if let Some(v) = a.strip_prefix("--iters=") {
            iters = v
                .parse::<usize>()
                .map_err(|_| format!("Geçersiz --iters değeri: '{}'", v))?;
        } else if let Some(v) = a.strip_prefix("--cc=") {
            cc = v.to_string();
        } else if input.is_none() {
            input = Some(PathBuf::from(a));
        }
    }
    let path = input.ok_or("Benchmark için .muss dosyası belirtilmedi")?;
    driver::bench(&path, &cc, iters)
}

fn cmd_repl() -> Result<(), String> {
    println!("Muss REPL 0.2.0 — Çıkmak için 'exit' veya Ctrl+C yazın.");
    let stdin = io::stdin();
    let mut history = String::new();
    let mut line = String::new();
    loop {
        print!("muss> ");
        io::stdout().flush().ok();
        line.clear();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "exit" || trimmed == "quit" {
            break;
        }
        let candidate = if trimmed.starts_with("fn ")
            || trimmed.starts_with("struct ")
            || trimmed.starts_with("meta ")
            || trimmed.starts_with("use ")
            || trimmed.contains('=')
            || trimmed.starts_with("print(")
        {
            format!("{}\n{}\n", history, trimmed)
        } else {
            format!("{}\nprint({})\n", history, trimmed)
        };
        let tmp_src = std::env::temp_dir().join(format!("muss_repl_{}.muss", process::id()));
        let ext = if cfg!(windows) { ".exe" } else { "" };
        let tmp_exe = std::env::temp_dir().join(format!("muss_repl_{}{}", process::id(), ext));
        if std::fs::write(&tmp_src, &candidate).is_err() {
            eprintln!("REPL geçici dosya yazılamadı");
            continue;
        }
        let mut opts = BuildOptions::with_defaults(tmp_src.clone());
        opts.output = Some(tmp_exe.clone());
        match driver::build(&opts) {
            Ok(res) => {
                let _ = Command::new(&res.exe_path).status();
                if !trimmed.starts_with("print(")
                    && (trimmed.starts_with("fn ")
                        || trimmed.starts_with("struct ")
                        || trimmed.starts_with("meta ")
                        || trimmed.starts_with("use ")
                        || trimmed.contains('='))
                {
                    history.push_str(trimmed);
                    history.push('\n');
                }
            }
            Err(e) => eprintln!("Hata: {}", e),
        }
        let _ = std::fs::remove_file(&tmp_src);
        let _ = std::fs::remove_file(&tmp_exe);
    }
    Ok(())
}
