use muss::loader;
use muss::macc;
use muss::meta::{self, MetaOptions};
use muss::types;
use std::path::{Path, PathBuf};
use std::process;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        print_help();
        return;
    }

    match args[1].as_str() {
        "rules" => {
            println!("=== MACC — Muss Advanced Code Checker Kuralları ===");
            for (code, sev, desc) in macc::all_rules() {
                println!("  {:<10} [{:<7}] {}", code, sev, desc);
            }
        }
        "version" | "--version" | "-V" => {
            println!("macc 0.5.0 — Muss Advanced Code Checker (Zero-Memory-Error Static Verifier)");
        }
        "help" | "--help" | "-h" => print_help(),
        "check" => run_check(&args[2..]),
        _ => run_check(&args[1..]),
    }
}

fn print_help() {
    println!(
        r#"macc 0.5.0 — Muss Advanced Code Checker

Kullanım:
  macc <dosya.muss | klasör/>... [seçenekler]
  macc check <dosya.muss | klasör/>... [seçenekler]
  macc rules
  macc version

Seçenekler:
  --strict           Uyarıları da derleme hatası sayar (100/100 zorunlu)
  --json             Çıktıyı JSON biçiminde üretir
  --quiet            Temiz dosyaları gizler, yalnızca sorunları gösterir
  --no-warnings      Uyarıları raporlama dışı bırakır
  --overboost        Overboost kurallarıyla kontrol eder
  --dep=ad=dizin     Ek modül/bağımlılık yolu ekler
"#
    );
}

fn collect_muss_files(raw: &[String], out: &mut Vec<PathBuf>) -> Result<(), String> {
    for r in raw {
        let p = Path::new(r);
        if p.is_dir() {
            let mut dir_files = Vec::new();
            for entry in std::fs::read_dir(p)
                .map_err(|e| format!("Klasör okunamadı '{}': {}", p.display(), e))?
            {
                let ep = entry.map_err(|e| e.to_string())?.path();
                if ep.extension().and_then(|s| s.to_str()) == Some("muss") {
                    dir_files.push(ep);
                }
            }
            dir_files.sort();
            out.extend(dir_files);
        } else {
            out.push(p.to_path_buf());
        }
    }
    Ok(())
}

fn run_check(args: &[String]) {
    let mut strict = false;
    let mut json_mode = false;
    let mut quiet = false;
    let mut no_warnings = false;
    let mut overboost = false;
    let mut deps: Vec<(String, PathBuf)> = Vec::new();
    let mut raw_paths: Vec<String> = Vec::new();

    for a in args {
        if a == "--strict" {
            strict = true;
        } else if a == "--json" {
            json_mode = true;
        } else if a == "--quiet" {
            quiet = true;
        } else if a == "--no-warnings" {
            no_warnings = true;
        } else if a == "--overboost" || a == "-O!" {
            overboost = true;
        } else if let Some(spec) = a.strip_prefix("--dep=") {
            if let Some((k, v)) = spec.split_once('=') {
                deps.push((k.trim().to_string(), PathBuf::from(v.trim())));
            }
        } else if a.starts_with('-') {
            eprintln!("macc hata: bilinmeyen bayrak '{}'", a);
            process::exit(1);
        } else {
            raw_paths.push(a.clone());
        }
    }

    let mut files = Vec::new();
    if let Err(e) = collect_muss_files(&raw_paths, &mut files) {
        eprintln!("macc hata: {}", e);
        process::exit(1);
    }
    if files.is_empty() {
        eprintln!("macc hata: kontrol edilecek .muss dosyası belirtilmedi");
        process::exit(1);
    }

    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;
    let mut json_reports = Vec::new();

    for path in &files {
        let src = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("macc hata: '{}' okunamadı: {}", path.display(), e);
                total_errors += 1;
                continue;
            }
        };
        let mut prog = match loader::load_program_with_paths(&src, path, &deps) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("macc [PARSE/LOAD] {}: {}", path.display(), e);
                total_errors += 1;
                continue;
            }
        };
        let meta_opts = MetaOptions {
            source_path: path.clone(),
            overboost,
            boost_level: if overboost { 3 } else { 1 },
            print_logs: false,
        };
        if let Err(e) = meta::expand(&mut prog, &meta_opts) {
            eprintln!("macc [META] {}: {}", path.display(), e);
            total_errors += 1;
            continue;
        }
        let info = match types::check(&prog) {
            Ok(i) => i,
            Err(e) => {
                eprintln!("macc [TYPE] {}: {}", path.display(), e);
                total_errors += 1;
                continue;
            }
        };

        let mut report = macc::analyze(&prog, &info, path);
        if no_warnings {
            report
                .diagnostics
                .retain(|d| d.severity == macc::Severity::Error);
        }

        total_errors += report.error_count();
        total_warnings += report.warning_count();

        if json_mode {
            json_reports.push(report.format_json());
        } else if !quiet || report.has_errors() || report.warning_count() > 0 {
            print!("{}", report.format_human(true));
        }
    }

    if json_mode {
        if json_reports.len() == 1 {
            println!("{}", json_reports[0]);
        } else {
            println!("[{}]", json_reports.join(","));
        }
    }

    if total_errors > 0 || (strict && total_warnings > 0) {
        process::exit(1);
    }
}
