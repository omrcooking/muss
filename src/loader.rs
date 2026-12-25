use crate::ast::{IdGen, Item, Program};
use crate::parser;
use crate::stdlib;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn embedded_stdlib(name: &str) -> Option<&'static str> {
    match name {
        "stats" => Some(include_str!("../stdlib/stats.muss")),
        "algo" => Some(include_str!("../stdlib/algo.muss")),
        "collections" => Some(include_str!("../stdlib/collections.muss")),
        "testing" => Some(include_str!("../stdlib/testing.muss")),
        "cli" => Some(include_str!("../stdlib/cli.muss")),
        "log" => Some(include_str!("../stdlib/log.muss")),
        _ => None,
    }
}

fn find_stdlib_file(name: &str) -> Option<PathBuf> {
    let fname = format!("{}.muss", name);
    if let Ok(env_dir) = std::env::var("MUSS_STDLIB_PATH") {
        let p = Path::new(&env_dir).join(&fname);
        if p.exists() {
            return Some(p);
        }
    }
    let cwd_p = Path::new("stdlib").join(&fname);
    if cwd_p.exists() {
        return Some(cwd_p);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in ["stdlib", "../stdlib", "../../stdlib"] {
                let p = dir.join(rel).join(&fname);
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn parse_env_dep_paths() -> Vec<(Option<String>, PathBuf)> {
    let mut out = Vec::new();
    let sep = if cfg!(windows) { ';' } else { ':' };
    if let Ok(val) = std::env::var("MUSS_DEP_PATHS") {
        for entry in val.split(sep) {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((name, path)) = trimmed.split_once('=') {
                out.push((Some(name.trim().to_string()), PathBuf::from(path.trim())));
            } else {
                out.push((None, PathBuf::from(trimmed)));
            }
        }
    }
    out
}

fn find_dep_module(
    module: &str,
    extra_deps: &[(String, PathBuf)],
) -> Option<PathBuf> {
    let fname = format!("{}.muss", module);
    for (dep_name, dep_dir) in extra_deps {
        if dep_name == module {
            let lib = dep_dir.join("src").join("lib.muss");
            if lib.exists() {
                return Some(lib);
            }
            let direct = dep_dir.join(&fname);
            if direct.exists() {
                return Some(direct);
            }
        }
        let nested = dep_dir.join(&fname);
        if nested.exists() {
            return Some(nested);
        }
    }
    for (name_opt, dep_dir) in parse_env_dep_paths() {
        if let Some(ref dep_name) = name_opt {
            if dep_name == module {
                let lib = dep_dir.join("src").join("lib.muss");
                if lib.exists() {
                    return Some(lib);
                }
                let direct = dep_dir.join(&fname);
                if direct.exists() {
                    return Some(direct);
                }
            }
        }
        let nested = dep_dir.join(&fname);
        if nested.exists() {
            return Some(nested);
        }
        let lib = dep_dir.join("src").join("lib.muss");
        if lib.exists() && dep_dir.file_name().and_then(|s| s.to_str()) == Some(module) {
            return Some(lib);
        }
    }
    None
}

/// Parse `source` and recursively inline any local `.muss` modules, gus dependencies,
/// or pure-Muss `stdlib/*.muss` packages imported via `use`.
pub fn load_program(source: &str, source_path: &Path) -> Result<Program, String> {
    load_program_with_paths(source, source_path, &[])
}

pub fn load_program_with_paths(
    source: &str,
    source_path: &Path,
    extra_deps: &[(String, PathBuf)],
) -> Result<Program, String> {
    let mut visited = HashSet::new();
    let canon = std::fs::canonicalize(source_path).unwrap_or_else(|_| source_path.to_path_buf());
    visited.insert(canon);

    let mut prog = parser::parse(source)?;
    let base_dir = source_path.parent().unwrap_or_else(|| Path::new("."));
    let mut collected = Vec::new();
    let expanded = resolve_items(prog.items, base_dir, extra_deps, &mut visited, &mut collected)?;
    prog.items = expanded;

    // Assign fresh globally unique expression IDs across all merged modules
    let mut id_gen = IdGen::new(1);
    id_gen.reassign_program(&mut prog);
    Ok(prog)
}

/// Collects all transitively imported on-disk `.muss` files for incremental build caching (`gus`).
pub fn collect_imported_files(
    source: &str,
    source_path: &Path,
    extra_deps: &[(String, PathBuf)],
) -> Vec<PathBuf> {
    let mut visited = HashSet::new();
    let canon = std::fs::canonicalize(source_path).unwrap_or_else(|_| source_path.to_path_buf());
    visited.insert(canon);
    let mut collected = Vec::new();
    if let Ok(prog) = parser::parse(source) {
        let base_dir = source_path.parent().unwrap_or_else(|| Path::new("."));
        let _ = resolve_items(prog.items, base_dir, extra_deps, &mut visited, &mut collected);
    }
    collected
}

fn resolve_items(
    items: Vec<Item>,
    base_dir: &Path,
    extra_deps: &[(String, PathBuf)],
    visited: &mut HashSet<PathBuf>,
    collected: &mut Vec<PathBuf>,
) -> Result<Vec<Item>, String> {
    let mut out = Vec::new();
    for item in items {
        if let Item::Use {
            ref module,
            is_path,
            span,
        } = item
        {
            if !is_path && stdlib::is_known_module(module) {
                out.push(item);
                continue;
            }
            let local_candidate = if is_path {
                base_dir.join(module)
            } else {
                base_dir.join(format!("{}.muss", module))
            };
            if is_path || local_candidate.exists() {
                let canon = std::fs::canonicalize(&local_candidate).map_err(|e| {
                    format!(
                        "{}:{}: Modül bulunamadı '{}': {}",
                        span.line,
                        span.col,
                        local_candidate.display(),
                        e
                    )
                })?;
                if visited.contains(&canon) {
                    continue;
                }
                visited.insert(canon.clone());
                collected.push(canon.clone());
                let mod_src = std::fs::read_to_string(&canon).map_err(|e| {
                    format!(
                        "{}:{}: Modül okunamadı '{}': {}",
                        span.line,
                        span.col,
                        canon.display(),
                        e
                    )
                })?;
                let mod_prog = parser::parse(&mod_src)
                    .map_err(|e| format!("Modül '{}' ayrıştırma hatası: {}", module, e))?;
                let mod_dir = canon.parent().unwrap_or(base_dir);
                let mod_items = resolve_items(mod_prog.items, mod_dir, extra_deps, visited, collected)?;
                append_module_items(&mut out, mod_items);
                continue;
            }

            // Try gus project dependency paths (extra_deps + MUSS_DEP_PATHS)
            if let Some(dep_path) = find_dep_module(module, extra_deps) {
                let canon = std::fs::canonicalize(&dep_path).unwrap_or_else(|_| dep_path.clone());
                if visited.contains(&canon) {
                    continue;
                }
                visited.insert(canon.clone());
                collected.push(canon.clone());
                let mod_src = std::fs::read_to_string(&canon).map_err(|e| {
                    format!(
                        "{}:{}: Bağımlılık modülü okunamadı '{}': {}",
                        span.line,
                        span.col,
                        canon.display(),
                        e
                    )
                })?;
                let mod_prog = parser::parse(&mod_src)
                    .map_err(|e| format!("Bağımlılık '{}' ayrıştırma hatası: {}", module, e))?;
                let mod_dir = canon.parent().unwrap_or(base_dir);
                let mod_items = resolve_items(mod_prog.items, mod_dir, extra_deps, visited, collected)?;
                append_module_items(&mut out, mod_items);
                continue;
            }

            // Try on-disk stdlib/<module>.muss
            if let Some(std_path) = find_stdlib_file(module) {
                let vkey = PathBuf::from(format!("std::{}", module));
                if visited.contains(&vkey) {
                    continue;
                }
                visited.insert(vkey);
                if let Ok(canon) = std::fs::canonicalize(&std_path) {
                    visited.insert(canon.clone());
                    collected.push(canon);
                }
                let mod_src = std::fs::read_to_string(&std_path).map_err(|e| {
                    format!(
                        "{}:{}: Stdlib modülü okunamadı '{}': {}",
                        span.line,
                        span.col,
                        std_path.display(),
                        e
                    )
                })?;
                let mod_prog = parser::parse(&mod_src)
                    .map_err(|e| format!("Stdlib '{}' ayrıştırma hatası: {}", module, e))?;
                let mod_dir = std_path.parent().unwrap_or(base_dir);
                let mod_items = resolve_items(mod_prog.items, mod_dir, extra_deps, visited, collected)?;
                append_module_items(&mut out, mod_items);
                continue;
            }

            // Fallback to embedded stdlib/*.muss (works from any working directory!)
            if let Some(embedded_src) = embedded_stdlib(module) {
                let vkey = PathBuf::from(format!("std::{}", module));
                if visited.contains(&vkey) {
                    continue;
                }
                visited.insert(vkey);
                let mod_prog = parser::parse(embedded_src)
                    .map_err(|e| format!("Gömülü stdlib '{}' hatası: {}", module, e))?;
                let mod_items = resolve_items(mod_prog.items, base_dir, extra_deps, visited, collected)?;
                append_module_items(&mut out, mod_items);
                continue;
            }
        }
        out.push(item);
    }
    Ok(out)
}

fn append_module_items(out: &mut Vec<Item>, mod_items: Vec<Item>) {
    for mi in mod_items {
        match mi {
            Item::Fn(ref fd) if fd.name == "main" => {}
            Item::Stmt(_) => {}
            other => out.push(other),
        }
    }
}
