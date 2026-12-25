use crate::driver::{self, Backend, BuildOptions};
use crate::llvm_rt;
use crate::loader;
use crate::optimize::OptLevel;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct BinTarget {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct ProfileConfig {
    pub boost: OptLevel,
    pub shards: Option<usize>,
    pub backend: Option<Backend>,
}

#[derive(Debug, Clone)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub edition: String,
    pub authors: Vec<String>,
    pub entry: String,
    pub backend: Backend,
    pub default_profile: String,
    pub out_dir: String,
    pub jobs: Option<usize>,
    pub shards: Option<usize>,
    pub profiles: BTreeMap<String, ProfileConfig>,
    pub bins: Vec<BinTarget>,
    pub dependencies: BTreeMap<String, PathBuf>,
    pub scripts: BTreeMap<String, String>,
}

impl Default for Manifest {
    fn default() -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "dev".to_string(),
            ProfileConfig {
                boost: OptLevel::Boost0,
                shards: None,
                backend: None,
            },
        );
        profiles.insert(
            "release".to_string(),
            ProfileConfig {
                boost: OptLevel::Boost2,
                shards: None,
                backend: None,
            },
        );
        profiles.insert(
            "overboost".to_string(),
            ProfileConfig {
                boost: OptLevel::Overboost,
                shards: None,
                backend: None,
            },
        );
        profiles.insert(
            "turbo".to_string(),
            ProfileConfig {
                boost: OptLevel::Ultra,
                shards: None,
                backend: None,
            },
        );
        Self {
            name: "app".to_string(),
            version: "0.1.0".to_string(),
            edition: "2026".to_string(),
            authors: Vec::new(),
            entry: "src/main.muss".to_string(),
            backend: Backend::Llvm,
            default_profile: "dev".to_string(),
            out_dir: "build".to_string(),
            jobs: None,
            shards: None,
            profiles,
            bins: Vec::new(),
            dependencies: BTreeMap::new(),
            scripts: BTreeMap::new(),
        }
    }
}

fn strip_quotes(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_dq = false;
    let mut in_sq = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' if !in_sq => in_dq = !in_dq,
            '\'' if !in_dq => in_sq = !in_sq,
            '#' if !in_dq && !in_sq => return &line[..i],
            _ => {}
        }
    }
    line
}

fn parse_opt_level(v: &str) -> Result<OptLevel, String> {
    match strip_quotes(v).to_lowercase().as_str() {
        "0" | "dev" | "debug" => Ok(OptLevel::Boost0),
        "1" | "boost1" => Ok(OptLevel::Boost1),
        "2" | "release" | "fast" => Ok(OptLevel::Boost2),
        "3" | "overboost" | "over" | "max" => Ok(OptLevel::Overboost),
        "4" | "ultra" | "turbo" => Ok(OptLevel::Ultra),
        other => Err(format!("Gus.toml: geçersiz boost seviyesi '{}'", other)),
    }
}

fn parse_backend(v: &str) -> Result<Backend, String> {
    match strip_quotes(v).to_lowercase().as_str() {
        "llvm" | "ir" | "native" => Ok(Backend::Llvm),
        "c" | "c11" => Ok(Backend::C),
        other => Err(format!("Gus.toml: geçersiz backend '{}'", other)),
    }
}

pub fn parse_manifest(toml: &str, project_root: &Path) -> Result<Manifest, String> {
    let mut m = Manifest::default();
    let mut section = String::new();
    let mut cur_bin: Option<BinTarget> = None;

    for (lno, raw) in toml.lines().enumerate() {
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[[") && line.ends_with("]]") {
            if let Some(b) = cur_bin.take() {
                m.bins.push(b);
            }
            section = line[2..line.len() - 2].trim().to_string();
            if section == "bin" {
                cur_bin = Some(BinTarget {
                    name: String::new(),
                    path: String::new(),
                });
            }
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if let Some(b) = cur_bin.take() {
                m.bins.push(b);
            }
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((k_raw, v_raw)) = line.split_once('=') else {
            return Err(format!("Gus.toml:{}: geçersiz satır: {}", lno + 1, line));
        };
        let key = k_raw.trim();
        let val = v_raw.trim();

        if section == "package" {
            match key {
                "name" => m.name = strip_quotes(val),
                "version" => m.version = strip_quotes(val),
                "edition" => m.edition = strip_quotes(val),
                "entry" => m.entry = strip_quotes(val),
                "authors" => {
                    let inner = val.trim_start_matches('[').trim_end_matches(']');
                    m.authors = inner
                        .split(',')
                        .map(strip_quotes)
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                _ => {}
            }
        } else if section == "build" {
            match key {
                "backend" => m.backend = parse_backend(val)?,
                "profile" => m.default_profile = strip_quotes(val),
                "out_dir" => m.out_dir = strip_quotes(val),
                "jobs" => {
                    m.jobs = Some(
                        val.parse::<usize>()
                            .map_err(|_| format!("Gus.toml:{}: geçersiz jobs '{}'", lno + 1, val))?
                            .max(1),
                    );
                }
                "shards" => {
                    m.shards = Some(
                        val.parse::<usize>()
                            .map_err(|_| format!("Gus.toml:{}: geçersiz shards '{}'", lno + 1, val))?
                            .max(1),
                    );
                }
                _ => {}
            }
        } else if let Some(pname) = section.strip_prefix("profiles.") {
            let entry = m.profiles.entry(pname.trim().to_string()).or_insert(ProfileConfig {
                boost: OptLevel::Boost1,
                shards: None,
                backend: None,
            });
            match key {
                "boost" => entry.boost = parse_opt_level(val)?,
                "shards" => {
                    entry.shards = Some(
                        val.parse::<usize>()
                            .map_err(|_| format!("Gus.toml:{}: geçersiz shards '{}'", lno + 1, val))?
                            .max(1),
                    );
                }
                "backend" => entry.backend = Some(parse_backend(val)?),
                _ => {}
            }
        } else if section == "bin" {
            if let Some(ref mut b) = cur_bin {
                match key {
                    "name" => b.name = strip_quotes(val),
                    "path" => b.path = strip_quotes(val),
                    _ => {}
                }
            }
        } else if section == "dependencies" {
            let dep_path = if val.starts_with('{') && val.ends_with('}') {
                let inner = &val[1..val.len() - 1];
                let mut found = None;
                for kv in inner.split(',') {
                    if let Some((ik, iv)) = kv.split_once('=') {
                        if ik.trim() == "path" {
                            found = Some(strip_quotes(iv));
                        }
                    }
                }
                found.ok_or_else(|| {
                    format!("Gus.toml:{}: bağımlılık '{}' için 'path' gerekli", lno + 1, key)
                })?
            } else {
                strip_quotes(val)
            };
            let full = project_root.join(dep_path);
            m.dependencies.insert(key.to_string(), full);
        } else if section == "scripts" {
            m.scripts.insert(key.to_string(), strip_quotes(val));
        }
    }

    if let Some(b) = cur_bin.take() {
        m.bins.push(b);
    }
    Ok(m)
}

fn find_manifest(start: &Path) -> Result<(PathBuf, Manifest), String> {
    let mut cur = start.to_path_buf();
    loop {
        let candidate = cur.join("Gus.toml");
        if candidate.exists() {
            let text = std::fs::read_to_string(&candidate)
                .map_err(|e| format!("Gus.toml okunamadı: {}", e))?;
            let manifest = parse_manifest(&text, &cur)?;
            return Ok((cur, manifest));
        }
        if !cur.pop() {
            break;
        }
    }
    Err("Gus.toml bulunamadı. Yeni proje için 'gus new <ad>' veya mevcut dizinde 'gus init' çalıştırın.".to_string())
}

fn resolve_targets(root: &Path, m: &Manifest, bin_filter: Option<&str>) -> Result<Vec<(String, PathBuf)>, String> {
    let all: Vec<(String, PathBuf)> = if m.bins.is_empty() {
        vec![(m.name.clone(), root.join(&m.entry))]
    } else {
        m.bins
            .iter()
            .map(|b| (b.name.clone(), root.join(&b.path)))
            .collect()
    };
    if let Some(filter) = bin_filter {
        let filtered: Vec<_> = all.into_iter().filter(|(n, _)| n == filter).collect();
        if filtered.is_empty() {
            return Err(format!("Hedef binary bulunamadı: '{}'", filter));
        }
        Ok(filtered)
    } else {
        Ok(all)
    }
}

fn dep_pairs(m: &Manifest) -> Vec<(String, PathBuf)> {
    m.dependencies
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn cache_file(root: &Path) -> PathBuf {
    root.join(".gus").join("cache.tsv")
}

fn load_cache(root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(text) = std::fs::read_to_string(cache_file(root)) {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('\t') {
                map.insert(k.to_string(), v.to_string());
            }
        }
    }
    map
}

fn save_cache(root: &Path, map: &HashMap<String, String>) {
    let dir = root.join(".gus");
    let _ = std::fs::create_dir_all(&dir);
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    let mut out = String::new();
    for k in keys {
        out.push_str(k);
        out.push('\t');
        out.push_str(&map[k]);
        out.push('\n');
    }
    let _ = std::fs::write(cache_file(root), out);
}

fn compute_fingerprint(
    root: &Path,
    entry: &Path,
    profile: &str,
    opt_level: OptLevel,
    backend: Backend,
    deps: &[(String, PathBuf)],
) -> String {
    let mut data = Vec::with_capacity(16 * 1024);
    data.extend_from_slice(profile.as_bytes());
    data.push(opt_level.as_u8());
    data.push(match backend { Backend::Llvm => 1, Backend::C => 2 });
    if let Ok(toml_bytes) = std::fs::read(root.join("Gus.toml")) {
        data.extend_from_slice(&toml_bytes);
    }
    let src_bytes = std::fs::read(entry).unwrap_or_default();
    data.extend_from_slice(entry.to_string_lossy().as_bytes());
    data.extend_from_slice(&src_bytes);
    if let Ok(src_str) = std::str::from_utf8(&src_bytes) {
        let mut imported = loader::collect_imported_files(src_str, entry, deps);
        imported.sort();
        for p in imported {
            data.extend_from_slice(p.to_string_lossy().as_bytes());
            if let Ok(b) = std::fs::read(&p) {
                data.extend_from_slice(&b);
            }
        }
    }
    format!("{:016x}", llvm_rt::fnv1a_64(&data))
}

#[derive(Debug, Clone)]
pub struct GusBuildFlags {
    pub profile: Option<String>,
    pub backend: Option<Backend>,
    pub jobs: Option<usize>,
    pub shards: Option<usize>,
    pub force: bool,
    pub report: bool,
    pub keep_ir: bool,
    pub bin: Option<String>,
}

impl Default for GusBuildFlags {
    fn default() -> Self {
        Self {
            profile: None,
            backend: None,
            jobs: None,
            shards: None,
            force: false,
            report: false,
            keep_ir: false,
            bin: None,
        }
    }
}

fn parse_build_flags(args: &[String]) -> Result<(GusBuildFlags, Vec<String>), String> {
    let mut f = GusBuildFlags::default();
    let mut rest = Vec::new();
    let mut after_sep = false;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if after_sep {
            rest.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" {
            after_sep = true;
        } else if a == "--release" {
            f.profile = Some("release".to_string());
        } else if a == "--overboost" || a == "-O!" {
            f.profile = Some("overboost".to_string());
        } else if a == "--turbo" || a == "-O!!" {
            f.profile = Some("turbo".to_string());
        } else if let Some(v) = a.strip_prefix("--profile=") {
            f.profile = Some(v.to_string());
        } else if let Some(v) = a.strip_prefix("--backend=") {
            f.backend = Some(parse_backend(v)?);
        } else if let Some(v) = a.strip_prefix("--bin=") {
            f.bin = Some(v.to_string());
        } else if a == "-j" {
            i += 1;
            if i >= args.len() {
                return Err("-j sonrası sayı beklendi".to_string());
            }
            f.jobs = Some(
                args[i]
                    .parse::<usize>()
                    .map_err(|_| format!("Geçersiz -j: '{}'", args[i]))?
                    .max(1),
            );
        } else if let Some(v) = a.strip_prefix("--shards=") {
            f.shards = Some(
                v.parse::<usize>()
                    .map_err(|_| format!("Geçersiz --shards: '{}'", v))?
                    .max(1),
            );
        } else if a == "--force" {
            f.force = true;
        } else if a == "--report" {
            f.report = true;
        } else if a == "--keep-ir" || a == "--keep-ll" {
            f.keep_ir = true;
        } else if a.starts_with('-') {
            return Err(format!("Bilinmeyen gus bayrağı: '{}'", a));
        } else {
            rest.push(a.clone());
        }
        i += 1;
    }
    Ok((f, rest))
}

fn default_gus_toml(name: &str) -> String {
    format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2026"
entry = "src/main.muss"

[build]
backend = "llvm"
profile = "dev"
out_dir = "build"

[profiles.dev]
boost = "0"

[profiles.release]
boost = "2"

[profiles.overboost]
boost = "overboost"

[profiles.turbo]
boost = "ultra"

[dependencies]

[scripts]
hello = "echo Hello from gus!"
"#
    )
}

pub fn create_project(target_dir: &Path, name: &str) -> Result<(), String> {
    std::fs::create_dir_all(target_dir.join("src"))
        .map_err(|e| format!("src dizini oluşturulamadı: {}", e))?;
    std::fs::create_dir_all(target_dir.join("tests"))
        .map_err(|e| format!("tests dizini oluşturulamadı: {}", e))?;
    std::fs::write(target_dir.join("Gus.toml"), default_gus_toml(name))
        .map_err(|e| format!("Gus.toml yazılamadı: {}", e))?;
    std::fs::write(
        target_dir.join("src").join("lib.muss"),
        format!(
            "fn greet(target: str) -> str:\n    return f\"Hello, {{target}} from {name}!\"\n"
        ),
    )
    .map_err(|e| format!("src/lib.muss yazılamadı: {}", e))?;
    std::fs::write(
        target_dir.join("src").join("main.muss"),
        "use \"./lib.muss\"\n\nprint(greet(\"Muss + LLVM\"))\n",
    )
    .map_err(|e| format!("src/main.muss yazılamadı: {}", e))?;
    std::fs::write(
        target_dir.join("tests").join("basic_test.muss"),
        "use \"../src/lib.muss\"\nuse testing\n\nassert_eq_str(greet(\"gus\").starts_with(\"Hello\").__ignore__, \"\") if false else assert_true(greet(\"gus\").starts_with(\"Hello\"), \"greet\")\nprint(\"basic_test passed\")\n"
            .replace("assert_eq_str(greet(\"gus\").starts_with(\"Hello\").__ignore__, \"\") if false else ", ""),
    )
    .map_err(|e| format!("tests/basic_test.muss yazılamadı: {}", e))?;
    std::fs::write(target_dir.join(".gitignore"), "build/\n.gus/\n*.exe\n*.ll\n*.o\n")
        .map_err(|e| format!(".gitignore yazılamadı: {}", e))?;
    Ok(())
}

pub fn build_project(
    root: &Path,
    flags: &GusBuildFlags,
) -> Result<(Vec<(String, PathBuf, bool)>, Manifest, OptLevel, Backend), String> {
    let (proj_root, manifest) = find_manifest(root)?;
    let profile_name = flags
        .profile
        .clone()
        .unwrap_or_else(|| manifest.default_profile.clone());
    let prof = manifest
        .profiles
        .get(&profile_name)
        .ok_or_else(|| format!("Gus.toml içinde '{}' profili tanımlı değil", profile_name))?;
    let opt_level = prof.boost;
    let backend = flags.backend.or(prof.backend).unwrap_or(manifest.backend);
    let jobs = flags.jobs.or(manifest.jobs).unwrap_or_else(driver::default_jobs);
    let shards = flags.shards.or(prof.shards).or(manifest.shards);
    let deps = dep_pairs(&manifest);

    let out_dir = proj_root.join(&manifest.out_dir).join(&profile_name);
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Çıktı dizini oluşturulamadı: {}", e))?;

    let targets = resolve_targets(&proj_root, &manifest, flags.bin.as_deref())?;
    let mut cache = load_cache(&proj_root);
    let mut built = Vec::new();
    let ext = if cfg!(windows) { ".exe" } else { "" };

    for (tname, entry_path) in targets {
        if !entry_path.exists() {
            return Err(format!("Giriş dosyası bulunamadı: {}", entry_path.display()));
        }
        let exe_path = out_dir.join(format!("{}{}", tname, ext));
        let fp = compute_fingerprint(&proj_root, &entry_path, &profile_name, opt_level, backend, &deps);
        let cache_key = format!("{}::{}", profile_name, tname);

        if !flags.force && exe_path.exists() && cache.get(&cache_key) == Some(&fp) {
            println!("Up-to-date (cached): {}", exe_path.display());
            built.push((tname, exe_path, true));
            continue;
        }

        let opts = BuildOptions {
            input: entry_path,
            output: Some(exe_path.clone()),
            opt_level,
            backend,
            cc: driver::default_cc(),
            keep_c: false,
            keep_ir: flags.keep_ir,
            report: flags.report,
            print_meta_logs: true,
            jobs,
            shards,
            lto: true,
            dep_paths: deps.clone(),
            macc_strict: false,
            skip_macc: false,
        };
        let res = driver::build(&opts)?;
        if flags.report {
            driver::print_report(&res, opt_level);
        } else {
            println!(
                "Built [{} | {}] {} ({:.1} KB, {:.1} ms, {} shard)",
                profile_name,
                match backend { Backend::Llvm => "llvm", Backend::C => "c" },
                res.exe_path.display(),
                res.binary_size as f64 / 1024.0,
                res.compile_time.as_secs_f64() * 1000.0,
                res.shards_compiled
            );
        }
        cache.insert(cache_key, fp);
        built.push((tname, exe_path, false));
    }

    save_cache(&proj_root, &cache);
    Ok((built, manifest, opt_level, backend))
}

pub fn run_tests(root: &Path, overboost: bool, filter: Option<&str>) -> Result<(usize, usize), String> {
    let (proj_root, manifest) = find_manifest(root)?;
    let tests_dir = proj_root.join("tests");
    if !tests_dir.exists() {
        println!("Test dizini bulunamadı ({}).", tests_dir.display());
        return Ok((0, 0));
    }
    let mut test_files = Vec::new();
    for entry in std::fs::read_dir(&tests_dir).map_err(|e| format!("tests okunamadı: {}", e))? {
        let p = entry.map_err(|e| e.to_string())?.path();
        if p.extension().and_then(|s| s.to_str()) == Some("muss") {
            let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            if let Some(flt) = filter {
                if !name.contains(flt) {
                    continue;
                }
            }
            test_files.push((name, p));
        }
    }
    test_files.sort_by(|a, b| a.0.cmp(&b.0));
    if test_files.is_empty() {
        println!("Çalıştırılacak test bulunamadı.");
        return Ok((0, 0));
    }

    let opt_level = if overboost { OptLevel::Overboost } else { OptLevel::Boost1 };
    let deps = dep_pairs(&manifest);
    let out_dir = proj_root.join(&manifest.out_dir).join("tests");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let ext = if cfg!(windows) { ".exe" } else { "" };

    // Ensure runtime archive once before parallel test compilation
    let _ = llvm_rt::ensure_runtime_archive(opt_level, None)?;

    let jobs = driver::default_jobs().min(test_files.len());
    let per_job = (driver::default_jobs() / jobs.max(1)).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let n = test_files.len();

    let outcomes: Vec<(String, bool, f64, String)> = std::thread::scope(|scope| {
        let mut hs = Vec::new();
        for _ in 0..jobs {
            hs.push(scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if i >= n {
                        break;
                    }
                    let (tname, tpath) = &test_files[i];
                    let t0 = Instant::now();
                    let exe = out_dir.join(format!("{}{}", tname, ext));
                    let opts = BuildOptions {
                        input: tpath.clone(),
                        output: Some(exe.clone()),
                        opt_level,
                        backend: manifest.backend,
                        cc: driver::default_cc(),
                        keep_c: false,
                        keep_ir: false,
                        report: false,
                        print_meta_logs: false,
                        jobs: per_job,
                        shards: None,
                        lto: true,
                        dep_paths: deps.clone(),
            macc_strict: false,
            skip_macc: false,
                    };
                    match driver::build(&opts) {
                        Err(e) => local.push((tname.clone(), false, t0.elapsed().as_secs_f64() * 1000.0, e)),
                        Ok(res) => match Command::new(&res.exe_path).output() {
                            Ok(out) if out.status.success() => {
                                local.push((tname.clone(), true, t0.elapsed().as_secs_f64() * 1000.0, String::new()));
                            }
                            Ok(out) => {
                                let msg = format!(
                                    "{}{}",
                                    String::from_utf8_lossy(&out.stdout),
                                    String::from_utf8_lossy(&out.stderr)
                                );
                                local.push((tname.clone(), false, t0.elapsed().as_secs_f64() * 1000.0, msg));
                            }
                            Err(e) => local.push((tname.clone(), false, t0.elapsed().as_secs_f64() * 1000.0, e.to_string())),
                        },
                    }
                }
                local
            }));
        }
        let mut all = Vec::new();
        for h in hs {
            all.extend(h.join().unwrap());
        }
        all
    });

    let mut passed = 0usize;
    let mut failed = 0usize;
    for (name, ok, ms, msg) in &outcomes {
        if *ok {
            passed += 1;
            println!("  PASS  {} ({:.1} ms)", name, ms);
        } else {
            failed += 1;
            println!("  FAIL  {} ({:.1} ms)\n{}", name, ms, msg.trim());
        }
    }
    println!("Test results: {} passed, {} failed.", passed, failed);
    Ok((passed, failed))
}

pub fn clean_project(root: &Path) -> Result<(), String> {
    let (proj_root, manifest) = find_manifest(root)?;
    let bdir = proj_root.join(&manifest.out_dir);
    let cdir = proj_root.join(".gus");
    if bdir.exists() {
        std::fs::remove_dir_all(&bdir).map_err(|e| format!("Failed to clean build dir: {}", e))?;
    }
    if cdir.exists() {
        std::fs::remove_dir_all(&cdir).map_err(|e| format!("Failed to clean .gus: {}", e))?;
    }
    println!("Cleaned: {} and .gus/", manifest.out_dir);
    Ok(())
}

pub fn run_cli() {
    let args: Vec<String> = std::env::args().collect();
    if let Err(e) = run_args(&args[1..], &std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))) {
        eprintln!("gus error: {}", e);
        process::exit(1);
    }
}

pub fn run_args(args: &[String], cwd: &Path) -> Result<(), String> {
    if args.is_empty() {
        print_help();
        return Ok(());
    }
    match args[0].as_str() {
        "new" => {
            let name = args.get(1).ok_or("Missing project name: gus new <name>")?;
            let dir = cwd.join(name);
            create_project(&dir, name)?;
            println!("Created: {} (LLVM backend, Gus.toml)", dir.display());
            Ok(())
        }
        "init" => {
            let name = cwd
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("app")
                .to_string();
            let toml_path = cwd.join("Gus.toml");
            if toml_path.exists() {
                return Err("Gus.toml already exists in this directory".to_string());
            }
            std::fs::write(&toml_path, default_gus_toml(&name))
                .map_err(|e| format!("Failed to write Gus.toml: {}", e))?;
            println!("Initialized: {}", toml_path.display());
            Ok(())
        }
        "build" => {
            let (flags, _) = parse_build_flags(&args[1..])?;
            let _ = build_project(cwd, &flags)?;
            Ok(())
        }
        "run" => {
            let (flags, passthrough) = parse_build_flags(&args[1..])?;
            let (built, _, _, _) = build_project(cwd, &flags)?;
            let (_, exe, _) = built
                .first()
                .ok_or("Çalıştırılacak binary bulunamadı")?;
            let status = Command::new(exe)
                .args(&passthrough)
                .status()
                .map_err(|e| format!("Çalıştırma hatası: {}", e))?;
            if !status.success() {
                return Err(format!("Program {} kodu ile çıktı", status.code().unwrap_or(1)));
            }
            Ok(())
        }
        "test" => {
            let mut overboost = false;
            let mut filter: Option<String> = None;
            for a in &args[1..] {
                if a == "--overboost" || a == "-O!" {
                    overboost = true;
                } else if !a.starts_with('-') {
                    filter = Some(a.clone());
                }
            }
            let (_, failed) = run_tests(cwd, overboost, filter.as_deref())?;
            if failed > 0 {
                return Err(format!("{} test başarısız oldu", failed));
            }
            Ok(())
        }
        "check" => {
            let (proj_root, manifest) = find_manifest(cwd)?;
            let deps = dep_pairs(&manifest);
            for (tname, entry) in resolve_targets(&proj_root, &manifest, None)? {
                let src = std::fs::read_to_string(&entry)
                    .map_err(|e| format!("'{}' okunamadı: {}", entry.display(), e))?;
                let (_, ms, os, _) =
                    driver::compile_source_to_llvm_ir(&src, &entry, OptLevel::Boost1, true, &deps)?;
                println!(
                    "OK {} (meta: {}, fold: {}, LICM: {})",
                    tname, ms.meta_calls_evaluated, os.constants_folded, os.invariants_hoisted
                );
            }
            Ok(())
        }
        "emit-ir" | "emit-ll" => {
            let (flags, _) = parse_build_flags(&args[1..])?;
            let (proj_root, manifest) = find_manifest(cwd)?;
            let profile_name = flags.profile.unwrap_or_else(|| manifest.default_profile.clone());
            let opt_level = manifest.profiles.get(&profile_name).map(|p| p.boost).unwrap_or(OptLevel::Boost1);
            let deps = dep_pairs(&manifest);
            let targets = resolve_targets(&proj_root, &manifest, flags.bin.as_deref())?;
            let (_, entry) = targets.first().ok_or("Hedef bulunamadı")?;
            let src = std::fs::read_to_string(entry)
                .map_err(|e| format!("'{}' okunamadı: {}", entry.display(), e))?;
            let (ir, _, _, _) =
                driver::compile_source_to_llvm_ir(&src, entry, opt_level, false, &deps)?;
            print!("{}", ir);
            Ok(())
        }
        "bench" => {
            let (proj_root, manifest) = find_manifest(cwd)?;
            let mut iters = 3usize;
            for a in &args[1..] {
                if let Some(v) = a.strip_prefix("--iters=") {
                    iters = v.parse::<usize>().unwrap_or(3).max(1);
                }
            }
            let targets = resolve_targets(&proj_root, &manifest, None)?;
            let (_, entry) = targets.first().ok_or("Hedef bulunamadı")?;
            driver::bench(entry, &driver::default_cc(), iters)
        }
        "clean" => clean_project(cwd),
        "info" => {
            let (proj_root, manifest) = find_manifest(cwd)?;
            println!("=== gus Project Info ===");
            println!("  Package  : {} v{} (edition {})", manifest.name, manifest.version, manifest.edition);
            println!("  Root     : {}", proj_root.display());
            println!("  Backend  : {}", manifest.backend.label());
            println!("  Profile  : {}", manifest.default_profile);
            println!("  Out dir  : {}", manifest.out_dir);
            println!("  CPU      : {} cores", driver::default_jobs());
            println!("  LLVM opt : {}", llvm_rt::find_tool(&["opt"]).unwrap_or_else(|| "MISSING".into()));
            println!("  LLVM llc : {}", llvm_rt::find_tool(&["llc"]).unwrap_or_else(|| "MISSING".into()));
            println!("  LLD link : {}", llvm_rt::find_tool(&["ld.lld"]).unwrap_or_else(|| "MISSING".into()));
            println!("  Targets  :");
            for (n, p) in resolve_targets(&proj_root, &manifest, None)? {
                println!("    - {} ({})", n, p.display());
            }
            if !manifest.dependencies.is_empty() {
                println!("  Deps     :");
                for (k, v) in &manifest.dependencies {
                    println!("    - {} = {}", k, v.display());
                }
            }
            if !manifest.scripts.is_empty() {
                println!("  Scripts  :");
                for (k, v) in &manifest.scripts {
                    println!("    - {} = \"{}\"", k, v);
                }
            }
            Ok(())
        }
        "task" => {
            let (proj_root, manifest) = find_manifest(cwd)?;
            let tname = args.get(1).ok_or("Görev adı belirtilmedi: gus task <ad>")?;
            let cmd_str = manifest
                .scripts
                .get(tname)
                .ok_or_else(|| format!("Gus.toml [scripts] içinde '{}' görevi yok", tname))?;
            let status = if cfg!(windows) {
                Command::new("cmd")
                    .args(["/C", cmd_str])
                    .current_dir(&proj_root)
                    .status()
            } else {
                Command::new("sh")
                    .args(["-c", cmd_str])
                    .current_dir(&proj_root)
                    .status()
            }
            .map_err(|e| format!("Görev çalıştırılamadı: {}", e))?;
            if !status.success() {
                return Err(format!("Görev '{}' {} kodu ile çıktı", tname, status.code().unwrap_or(1)));
            }
            Ok(())
        }
        "version" | "--version" | "-V" => {
            println!("gus 0.5.0 — Muss Native LLVM Build System ({} CPU cores)", driver::default_jobs());
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => Err(format!("Unknown gus command: '{}'\nHelp: gus help", other)),
    }
}

fn print_help() {
    println!(
        r#"gus 0.5.0 — Muss Native Project & Build System (LLVM 19 Backend)

Usage:
  gus new <name>                 Create a new Muss project (Gus.toml + src/ + tests/)
  gus init                       Initialize Gus.toml in the current directory
  gus build [options]            Incremental (cached) build
  gus run [options] [-- <args>]  Build and run the target binary
  gus test [--overboost] [filter] Compile and run tests/*.muss in parallel
  gus check                      Run meta, type, and MACC checks
  gus emit-ir [--overboost]      Print pure LLVM 19 IR for the target
  gus bench [--iters=3]          Run Boost/Overboost benchmarks
  gus clean                      Remove build/ and .gus/ cache
  gus info                       Show package, targets, dependencies, and LLVM tools
  gus task <name>                Run a command from Gus.toml [scripts]
  gus version

Build options:
  --release | --overboost (-O!) | --turbo (-O!!) | --profile=<name>
  --backend=llvm|c   -j <N>   --shards=<N>   --bin=<name>
  --force   --report   --keep-ir
"#
    );
}
