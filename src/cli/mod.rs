pub mod driver;
pub mod fix;
pub mod new;
pub mod output;
pub mod patch;
pub mod repl;
pub mod serve;
pub mod test;

use self::driver::{
    apply_library_emit, attach_backend_diagnostics_for_target, build_internal,
    build_internal_for_target, compile_file, compile_file_with_options,
};
use self::output::{
    exit_for, finish, finish_budgeted, io_diagnostic, print_command_json, print_human_diagnostics,
    read_source,
};
use lust::diagnostic::{Diagnostic, Severity};
use lust::format::{format_program, format_program_with_comments};
use lust::inspect::{inspect_program, inspection_json_in_filtered};
use lust::parser::parse_source;
use lust::source::SourceFile;
use serde_json::{Map, Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

pub fn registry_command(
    action: &str,
    dir: &str,
    output: Option<&Path>,
    json_output: bool,
) -> ExitCode {
    let fail = |diag: Diagnostic| -> ExitCode {
        if json_output {
            let payload = json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "registry",
                "action": action,
                "ok": false,
                "diagnostics": [{
                    "severity": "error",
                    "code": diag.code,
                    "message": diag.message,
                }],
            });
            println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
        } else {
            eprintln!("error[{}]: {}", diag.code, diag.message);
        }
        ExitCode::FAILURE
    };
    let (index, from_cache) = match action {
        "index" => match lust::packages::build_registry_index(Path::new(dir)) {
            Ok(index) => (index, false),
            Err(diag) => return fail(diag),
        },
        "fetch" => {
            let cache_dir = lust::backend::resolve_cache_dir(None);
            match lust::packages::fetch_static_registry_index(dir, &cache_dir) {
                Ok(pair) => pair,
                Err(diag) => return fail(diag),
            }
        }
        _ => {
            return fail(Diagnostic::error(
                "LST6025",
                format!(
                    "unknown registry action '{}'; expected index or fetch",
                    action
                ),
                None,
            ));
        }
    };
    let rendered = serde_json::to_string_pretty(&index).expect("index json");
    if let Some(out_path) = output
        && let Err(error) = lust::fsutil::write_file_atomic(out_path, rendered.as_bytes())
    {
        return fail(io_diagnostic(out_path, "write registry index", &error));
    }
    if json_output {
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "registry",
            "action": action,
            "ok": true,
            "fromCache": from_cache,
            "diagnostics": [],
            "registryDir": dir,
            "output": output.map(|p| p.display().to_string()),
            "index": index,
        });
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
    } else if let Some(out_path) = output {
        println!("wrote {}", out_path.display());
    } else {
        println!("{}", rendered);
    }
    ExitCode::SUCCESS
}

fn load_manifest_or_workspace(
    target: &Path,
) -> Result<(lust::manifest::Manifest, Vec<lust::manifest::Manifest>), Vec<Diagnostic>> {
    let manifest_path = lust::manifest::find_manifest(target).ok_or_else(|| {
        vec![Diagnostic::error(
            "LST6020",
            format!("no lust.toml found at '{}'", target.display()),
            None,
        )]
    })?;
    let (manifest_opt, mut diags) = lust::manifest::load_manifest(&manifest_path);
    let Some(mut root) = manifest_opt else {
        return Err(diags);
    };
    let mut members = Vec::new();
    if !root.workspace_members.is_empty() {
        for rel in &root.workspace_members {
            let mp = root.root_dir.join(rel).join("lust.toml");
            let (mopt, m_diags) = lust::manifest::load_manifest(&mp);
            diags.extend(m_diags);
            if let Some(mut member) = mopt {
                diags.extend(lust::packages::resolve(&mut member));
                members.push(member);
            }
        }
    } else {
        diags.extend(lust::packages::resolve(&mut root));
    }
    if diags.iter().any(|d| d.severity == Severity::Error) {
        return Err(diags);
    }
    Ok((root, members))
}

fn manifest_deps_json(m: &lust::manifest::Manifest) -> Value {
    let deps: Vec<Value> = m
        .dep_specs
        .iter()
        .map(|spec| {
            let (kind, source) = match &spec.source {
                lust::manifest::DepSource::Path(p) => ("path", p.display().to_string()),
                lust::manifest::DepSource::Registry(p) => ("registry", p.display().to_string()),
                lust::manifest::DepSource::Git { location, .. } => ("git", location.clone()),
            };
            let locked_ver = m
                .package_lock
                .as_ref()
                .and_then(|l| l.packages.get(&spec.name))
                .map(|e| e.version.clone());
            json!({
                "name": spec.name,
                "kind": kind,
                "source": source,
                "requirement": spec.req.as_ref().map(|r| r.to_string()),
                "resolvedVersion": locked_ver,
            })
        })
        .collect();
    let crates: Vec<Value> = m
        .crates
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "version": c.version,
                "path": c.path.as_ref().map(|p| p.display().to_string()),
                "git": c.git,
            })
        })
        .collect();
    json!({
        "package": m.package.name.as_deref().unwrap_or("unnamed"),
        "version": m.package.version.as_deref().unwrap_or("0.0.0"),
        "dependencies": deps,
        "crates": crates,
    })
}

pub fn tree_command(target: &Path, json_output: bool) -> ExitCode {
    let (root, members) = match load_manifest_or_workspace(target) {
        Ok(pair) => pair,
        Err(diags) => {
            if json_output {
                let payload = json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "tree",
                    "ok": false,
                    "diagnostics": diags.iter().map(|d| json!({ "severity": "error", "code": d.code, "message": d.message })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
            } else {
                for d in &diags {
                    eprintln!("error[{}]: {}", d.code, d.message);
                }
            }
            return ExitCode::FAILURE;
        }
    };
    let packages: Vec<Value> = if members.is_empty() {
        vec![manifest_deps_json(&root)]
    } else {
        members.iter().map(manifest_deps_json).collect()
    };
    if json_output {
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "tree",
            "ok": true,
            "diagnostics": [],
            "workspace": !members.is_empty(),
            "packages": packages,
        });
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
    } else {
        for pkg in &packages {
            println!(
                "{} v{}",
                pkg["package"].as_str().unwrap_or(""),
                pkg["version"].as_str().unwrap_or("")
            );
            if let Some(deps) = pkg["dependencies"].as_array() {
                for dep in deps {
                    println!(
                        "  ├── {} ({} {})",
                        dep["name"].as_str().unwrap_or(""),
                        dep["kind"].as_str().unwrap_or(""),
                        dep["resolvedVersion"]
                            .as_str()
                            .or_else(|| dep["requirement"].as_str())
                            .unwrap_or("*")
                    );
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn latest_non_yanked_version(registry_root: &Path, name: &str) -> Option<semver::Version> {
    let idx_path = registry_root.join("index.json");
    if let Ok(raw) = fs::read_to_string(&idx_path)
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
        && let Some(versions) = val
            .pointer(&format!("/packages/{}/versions", name))
            .and_then(Value::as_object)
    {
        return versions
            .iter()
            .filter(|(_, info)| info["yanked"].as_bool() != Some(true))
            .filter_map(|(v, _)| semver::Version::parse(v).ok())
            .max();
    }
    let pkg_dir = registry_root.join(name);
    let rd = fs::read_dir(pkg_dir).ok()?;
    rd.flatten()
        .filter(|e| e.path().is_dir() && !e.path().join("yanked").exists())
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|s| semver::Version::parse(s).ok())
        })
        .max()
}

pub fn outdated_command(target: &Path, json_output: bool) -> ExitCode {
    let (root, members) = match load_manifest_or_workspace(target) {
        Ok(pair) => pair,
        Err(diags) => {
            if json_output {
                let payload = json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "outdated",
                    "ok": false,
                    "diagnostics": diags.iter().map(|d| json!({ "severity": "error", "code": d.code, "message": d.message })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
            } else {
                for d in &diags {
                    eprintln!("error[{}]: {}", d.code, d.message);
                }
            }
            return ExitCode::FAILURE;
        }
    };
    let all: Vec<&lust::manifest::Manifest> = if members.is_empty() {
        vec![&root]
    } else {
        members.iter().collect()
    };
    let mut outdated = Vec::new();
    for m in all {
        for spec in &m.dep_specs {
            let lust::manifest::DepSource::Registry(raw_reg) = &spec.source else {
                continue;
            };
            let reg_root = if raw_reg.is_absolute() {
                raw_reg.clone()
            } else {
                m.root_dir.join(raw_reg)
            };
            let current = m
                .package_lock
                .as_ref()
                .and_then(|l| l.packages.get(&spec.name))
                .and_then(|e| semver::Version::parse(&e.version).ok());
            let latest = latest_non_yanked_version(&reg_root, &spec.name);
            if let (Some(cur), Some(lat)) = (current, latest)
                && lat > cur
            {
                outdated.push(json!({
                    "package": m.package.name.as_deref().unwrap_or("unnamed"),
                    "dependency": spec.name,
                    "current": cur.to_string(),
                    "latest": lat.to_string(),
                }));
            }
        }
    }
    if json_output {
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "outdated",
            "ok": true,
            "diagnostics": [],
            "outdated": outdated,
        });
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
    } else if outdated.is_empty() {
        println!("all registry dependencies are up to date");
    } else {
        for item in &outdated {
            println!(
                "{}: {} {} -> {}",
                item["package"].as_str().unwrap_or(""),
                item["dependency"].as_str().unwrap_or(""),
                item["current"].as_str().unwrap_or(""),
                item["latest"].as_str().unwrap_or(""),
            );
        }
    }
    ExitCode::SUCCESS
}

pub fn audit_command(target: &Path, json_output: bool) -> ExitCode {
    let (root, members) = match load_manifest_or_workspace(target) {
        Ok(pair) => pair,
        Err(diags) => {
            if json_output {
                let payload = json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "audit",
                    "ok": false,
                    "diagnostics": diags.iter().map(|d| json!({ "severity": "error", "code": d.code, "message": d.message })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
            } else {
                for d in &diags {
                    eprintln!("error[{}]: {}", d.code, d.message);
                }
            }
            return ExitCode::FAILURE;
        }
    };
    let all: Vec<&lust::manifest::Manifest> = if members.is_empty() {
        vec![&root]
    } else {
        members.iter().collect()
    };
    let mut findings = Vec::new();
    for m in all {
        for spec in &m.dep_specs {
            match &spec.source {
                lust::manifest::DepSource::Git {
                    reference: lust::manifest::GitReference::Head,
                    ..
                } => {
                    let pinned = m
                        .package_lock
                        .as_ref()
                        .and_then(|l| l.packages.get(&spec.name))
                        .and_then(|e| e.commit.as_deref())
                        .is_some();
                    if !pinned {
                        findings.push(json!({
                            "severity": "warning",
                            "kind": "unpinned-git",
                            "dependency": spec.name,
                            "message": "git dependency tracks HEAD without a locked commit in lust.lock",
                        }));
                    }
                }
                lust::manifest::DepSource::Registry(raw_reg) => {
                    let reg_root = if raw_reg.is_absolute() {
                        raw_reg.clone()
                    } else {
                        m.root_dir.join(raw_reg)
                    };
                    if let Some(ver) = m
                        .package_lock
                        .as_ref()
                        .and_then(|l| l.packages.get(&spec.name))
                        .map(|e| e.version.as_str())
                    {
                        let yanked_file =
                            reg_root.join(&spec.name).join(ver).join("yanked").exists();
                        let yanked_idx = fs::read_to_string(reg_root.join("index.json"))
                            .ok()
                            .and_then(|r| serde_json::from_str::<Value>(&r).ok())
                            .and_then(|v| {
                                v.pointer(&format!(
                                    "/packages/{}/versions/{}/yanked",
                                    spec.name, ver
                                ))
                                .and_then(Value::as_bool)
                            })
                            .unwrap_or(false);
                        if yanked_file || yanked_idx {
                            findings.push(json!({
                                "severity": "error",
                                "kind": "yanked-package",
                                "dependency": spec.name,
                                "version": ver,
                                "message": format!("registry dependency '{}@{}' is yanked", spec.name, ver),
                            }));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let has_errors = findings.iter().any(|f| f["severity"] == "error");
    if json_output {
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "audit",
            "ok": !has_errors,
            "diagnostics": [],
            "findings": findings,
        });
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
    } else if findings.is_empty() {
        println!("audit ok: no issues found");
    } else {
        for f in &findings {
            println!(
                "{}[{}]: {}",
                f["severity"].as_str().unwrap_or(""),
                f["kind"].as_str().unwrap_or(""),
                f["message"].as_str().unwrap_or(""),
            );
        }
    }
    if has_errors {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub fn cache_command(
    action: &str,
    bundle: Option<&Path>,
    dir: Option<&Path>,
    max_entries: Option<usize>,
    json_output: bool,
) -> ExitCode {
    let cache_dir = lust::backend::resolve_cache_dir(dir);
    let mut payload = match action {
        "status" | "stats" => {
            let stats = lust::backend::cache_stats(&cache_dir);
            let db = lust::db::IncrementalDb::load(&cache_dir);
            let db_defs: usize = db.modules.values().map(|m| m.defs.len()).sum();
            let ratio = |hits: usize, misses: usize| -> Option<f64> {
                let total = hits + misses;
                (total > 0).then_some(hits as f64 / total as f64)
            };
            json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "cache",
                "action": action,
                "ok": true,
                "diagnostics": [],
                "cacheDir": stats.cache_dir.display().to_string(),
                "entryCount": stats.entry_count,
                "okCount": stats.ok_count,
                "binCount": stats.bin_count,
                "rlibCount": stats.rlib_count,
                "rlibBytes": stats.rlib_bytes,
                "totalBytes": stats.total_bytes,
                "maxEntries": stats.max_entries,
                "incrementalDb": {
                    "modules": db.modules.len(),
                    "definitions": db_defs,
                    "rlibHits": db.rlib_hits,
                    "rlibMisses": db.rlib_misses,
                    "hitRate": ratio(db.rlib_hits, db.rlib_misses),
                    "totalRlibHits": db.total_rlib_hits,
                    "totalRlibMisses": db.total_rlib_misses,
                    "totalHitRate": ratio(db.total_rlib_hits, db.total_rlib_misses),
                    "cyclicModules": db.cyclic_modules,
                },
            })
        }
        "prune" => {
            let limit = max_entries.unwrap_or(lust::backend::MAX_CACHE_ENTRIES);
            let (removed, stats) = lust::backend::prune_cache_dir(&cache_dir, limit);
            json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "cache",
                "action": "prune",
                "ok": true,
                "diagnostics": [],
                "cacheDir": stats.cache_dir.display().to_string(),
                "removed": removed,
                "remaining": stats.entry_count,
                "totalBytes": stats.total_bytes,
                "maxEntries": limit,
            })
        }
        "clear" => match lust::backend::clear_cache_dir(&cache_dir) {
            Ok((removed, stats)) => json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "cache",
                "action": "clear",
                "ok": true,
                "diagnostics": [],
                "cacheDir": stats.cache_dir.display().to_string(),
                "removed": removed,
                "remaining": stats.entry_count,
                "totalBytes": stats.total_bytes,
            }),
            Err(error) => {
                let diag = io_diagnostic(&cache_dir, "clear cache", &error);
                if json_output {
                    let mut extra = Map::new();
                    extra.insert("action".to_owned(), json!("clear"));
                    extra.insert(
                        "cacheDir".to_owned(),
                        json!(cache_dir.display().to_string()),
                    );
                    let empty = lust::source::SourceFile::new(
                        cache_dir.display().to_string(),
                        String::new(),
                    );
                    print_command_json("cache", &cache_dir, &empty, &[diag], false, extra);
                } else {
                    eprintln!("error[LST0001]: {}", diag.message);
                }
                return ExitCode::FAILURE;
            }
        },
        "export" => {
            let Some(bundle_path) = bundle else {
                let msg = "cache export requires a bundle path: lust cache export OUT.bundle";
                if json_output {
                    let diag = Diagnostic::error("LST6020", msg, None);
                    let mut extra = Map::new();
                    extra.insert("action".to_owned(), json!("export"));
                    let empty = lust::source::SourceFile::new(
                        cache_dir.display().to_string(),
                        String::new(),
                    );
                    print_command_json("cache", &cache_dir, &empty, &[diag], false, extra);
                } else {
                    eprintln!("error[LST6020]: {}", msg);
                }
                return ExitCode::FAILURE;
            };
            match lust::backend::export_cache_bundle(&cache_dir, bundle_path) {
                Ok((count, bytes)) => json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "cache",
                    "action": "export",
                    "ok": true,
                    "diagnostics": [],
                    "cacheDir": cache_dir.display().to_string(),
                    "bundle": bundle_path.display().to_string(),
                    "entryCount": count,
                    "totalBytes": bytes,
                }),
                Err(error) => {
                    let diag = io_diagnostic(bundle_path, "export cache bundle", &error);
                    if json_output {
                        let mut extra = Map::new();
                        extra.insert("action".to_owned(), json!("export"));
                        extra.insert(
                            "bundle".to_owned(),
                            json!(bundle_path.display().to_string()),
                        );
                        let empty = lust::source::SourceFile::new(
                            bundle_path.display().to_string(),
                            String::new(),
                        );
                        print_command_json("cache", bundle_path, &empty, &[diag], false, extra);
                    } else {
                        eprintln!("error[LST0001]: {}", diag.message);
                    }
                    return ExitCode::FAILURE;
                }
            }
        }
        "import" => {
            let Some(bundle_path) = bundle else {
                let msg = "cache import requires a bundle path: lust cache import IN.bundle";
                if json_output {
                    let diag = Diagnostic::error("LST6020", msg, None);
                    let mut extra = Map::new();
                    extra.insert("action".to_owned(), json!("import"));
                    let empty = lust::source::SourceFile::new(
                        cache_dir.display().to_string(),
                        String::new(),
                    );
                    print_command_json("cache", &cache_dir, &empty, &[diag], false, extra);
                } else {
                    eprintln!("error[LST6020]: {}", msg);
                }
                return ExitCode::FAILURE;
            };
            match lust::backend::import_cache_bundle(&cache_dir, bundle_path) {
                Ok((imported, stats)) => json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "cache",
                    "action": "import",
                    "ok": true,
                    "diagnostics": [],
                    "cacheDir": stats.cache_dir.display().to_string(),
                    "bundle": bundle_path.display().to_string(),
                    "imported": imported,
                    "entryCount": stats.entry_count,
                    "totalBytes": stats.total_bytes,
                }),
                Err(error) => {
                    let code = if error.kind() == std::io::ErrorKind::InvalidData {
                        "LST6020"
                    } else {
                        "LST0001"
                    };
                    let diag = Diagnostic::error(code, error.to_string(), None);
                    if json_output {
                        let mut extra = Map::new();
                        extra.insert("action".to_owned(), json!("import"));
                        extra.insert(
                            "bundle".to_owned(),
                            json!(bundle_path.display().to_string()),
                        );
                        let empty = lust::source::SourceFile::new(
                            bundle_path.display().to_string(),
                            String::new(),
                        );
                        print_command_json("cache", bundle_path, &empty, &[diag], false, extra);
                    } else {
                        eprintln!("error[{}]: {}", code, diag.message);
                    }
                    return ExitCode::FAILURE;
                }
            }
        }
        other => {
            let msg = format!(
                "unknown cache action '{}'; expected status, stats, prune, clear, export, or import",
                other
            );
            if json_output {
                let diag = Diagnostic::error("LST6020", msg.clone(), None);
                let mut extra = Map::new();
                extra.insert("action".to_owned(), json!(other));
                let empty =
                    lust::source::SourceFile::new(cache_dir.display().to_string(), String::new());
                print_command_json("cache", &cache_dir, &empty, &[diag], false, extra);
            } else {
                eprintln!("error: {}", msg);
            }
            return ExitCode::FAILURE;
        }
    };
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).expect("cache json serializes")
        );
    } else if let Some(obj) = payload.as_object_mut() {
        let dir_str = obj["cacheDir"].as_str().unwrap_or("");
        match action {
            "status" => println!(
                "cache: {} ({} entries: {} ok, {} bin, {} rlib, {} bytes, max {})",
                dir_str,
                obj["entryCount"],
                obj["okCount"],
                obj["binCount"],
                obj["rlibCount"],
                obj["totalBytes"],
                obj["maxEntries"]
            ),
            "stats" => {
                let db = &obj["incrementalDb"];
                let pct = |key: &str| {
                    db[key]
                        .as_f64()
                        .map(|r| format!("{:.1}%", r * 100.0))
                        .unwrap_or_else(|| "n/a".to_owned())
                };
                println!(
                    "cache stats: {} ({} entries, {} bytes, last hit rate {} [{}/{}], total hit rate {} [{}/{}])",
                    dir_str,
                    obj["entryCount"],
                    obj["totalBytes"],
                    pct("hitRate"),
                    db["rlibHits"],
                    db["rlibMisses"],
                    pct("totalHitRate"),
                    db["totalRlibHits"],
                    db["totalRlibMisses"],
                );
            }
            "prune" => println!(
                "pruned {} entries from {} ({} remaining, {} bytes)",
                obj["removed"], dir_str, obj["remaining"], obj["totalBytes"]
            ),
            "clear" => println!(
                "cleared {} entries from {} ({} remaining, {} bytes)",
                obj["removed"], dir_str, obj["remaining"], obj["totalBytes"]
            ),
            "export" => println!(
                "exported {} entries from {} to {} ({} bytes)",
                obj["entryCount"],
                dir_str,
                obj["bundle"].as_str().unwrap_or(""),
                obj["totalBytes"]
            ),
            "import" => println!(
                "imported {} entries into {} from {} ({} total entries, {} bytes)",
                obj["imported"],
                dir_str,
                obj["bundle"].as_str().unwrap_or(""),
                obj["entryCount"],
                obj["totalBytes"]
            ),
            _ => {}
        }
    }
    ExitCode::SUCCESS
}

fn target_error(command: &str, file: &Path, diag: Diagnostic, json_output: bool) -> ExitCode {
    let empty = lust::source::SourceFile::new(file.display().to_string(), String::new());
    if json_output {
        print_command_json(command, file, &empty, &[diag], false, Map::new());
    } else {
        print_human_diagnostics(&empty, &[diag]);
    }
    ExitCode::FAILURE
}

fn write_source_map(
    files: &std::collections::HashMap<String, lust::source::SourceFile>,
    diagnostics: &mut Vec<Diagnostic>,
    map_path: &Path,
    rust: &lust::codegen::RustOutput,
    root_file_name: &str,
    lust_file: &Path,
    extra: &mut Map<String, Value>,
) {
    let mod_sources: std::collections::HashMap<String, String> = files
        .iter()
        .map(|(k, sf)| (k.clone(), sf.text.clone()))
        .collect();
    let map_val = rust.source_map_json(
        root_file_name,
        &lust_file.display().to_string(),
        &mod_sources,
    );
    let encoded = serde_json::to_string_pretty(&map_val).expect("source map serializes");
    if let Err(error) = fs::write(map_path, encoded) {
        diagnostics.push(io_diagnostic(map_path, "write source map", &error));
    } else {
        extra.insert(
            "sourceMap".to_owned(),
            json!(map_path.display().to_string()),
        );
    }
}

pub(crate) fn resolve_workspace_members(
    file: &Path,
    member_filter: Option<&str>,
) -> Option<Vec<(String, PathBuf)>> {
    if !(file.is_dir() || file.file_name().and_then(|n| n.to_str()) == Some("lust.toml")) {
        return None;
    }
    let mp = lust::manifest::find_manifest(file)?;
    let (ws_opt, ws_diags) = lust::manifest::load_manifest(&mp);
    let ws = ws_opt?;
    if ws.workspace_members.is_empty() || ws_diags.iter().any(|d| d.severity == Severity::Error) {
        return None;
    }
    let mut members = Vec::new();
    for rel in &ws.workspace_members {
        let member_dir = ws.root_dir.join(rel);
        let m_name = lust::manifest::load_manifest(&member_dir.join("lust.toml"))
            .0
            .and_then(|m| m.package.name)
            .unwrap_or_else(|| rel.display().to_string());
        if let Some(want) = member_filter
            && m_name != want
            && rel.display().to_string() != want
        {
            continue;
        }
        members.push((m_name, member_dir));
    }
    Some(members)
}

pub fn check_command(
    file: &Path,
    target: Option<&str>,
    member_filter: Option<&str>,
    json_output: bool,
    frontend_only: bool,
    errors_only: bool,
    budget: lust::schema::JsonBudget,
) -> ExitCode {
    let parsed_target = match lust::target::TargetSpec::from_opt(target) {
        Ok(spec) => target.map(|_| spec),
        Err(diag) => return target_error("check", file, diag, json_output),
    };
    if json_output
        && !frontend_only
        && target.is_none()
        && member_filter.is_none()
        && let Some(mut env) = lust::daemon::try_query_env(&json!({
            "op": "check",
            "path": file.display().to_string(),
        }))
        && env.get("schemaVersion").is_some()
    {
        if errors_only && let Some(diags) = env.get_mut("diagnostics").and_then(Value::as_array_mut)
        {
            diags.retain(|d| d["severity"] == "error");
        }
        budget.apply(&mut env);
        let ok = env.get("ok").and_then(Value::as_bool).unwrap_or(false);
        println!(
            "{}",
            serde_json::to_string_pretty(&env).expect("check json serializes")
        );
        return exit_for(ok);
    }
    if let Some(members) = resolve_workspace_members(file, member_filter) {
        let mut all_ok = true;
        let mut results = Vec::new();
        for (m_name, member_dir) in members {
            let mut res = compile_file_with_options(&member_dir, parsed_target.as_ref(), false);
            if !frontend_only {
                attach_backend_diagnostics_for_target(&mut res, parsed_target.as_ref());
            }
            let ok = !res.has_errors();
            if !ok {
                all_ok = false;
            }
            results.push(json!({
                "member": m_name,
                "path": member_dir.display().to_string(),
                "ok": ok,
                "diagnosticCount": res.diagnostics.len(),
            }));
        }
        if member_filter.is_some() && results.is_empty() {
            all_ok = false;
        }
        if json_output {
            let mut payload = json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "check",
                "input": file.display().to_string(),
                "workspace": true,
                "ok": all_ok,
                "members": results,
                "diagnostics": [],
            });
            budget.apply(&mut payload);
            println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
        } else {
            for r in &results {
                println!(
                    "{}: {}",
                    if r["ok"] == true { "ok" } else { "error" },
                    r["member"].as_str().unwrap_or("")
                );
            }
        }
        return exit_for(all_ok);
    }
    let mut result = compile_file_with_options(file, parsed_target.as_ref(), false);
    let mut extra = Map::new();
    extra.insert(
        "mode".to_owned(),
        json!(if frontend_only {
            "frontend"
        } else {
            "frontend+rustc"
        }),
    );
    if let Some(spec) = &parsed_target {
        extra.insert("target".to_owned(), json!(spec.cache_tag()));
    }

    if !frontend_only {
        attach_backend_diagnostics_for_target(&mut result, parsed_target.as_ref());
    }
    if errors_only {
        result.diagnostics.retain(|d| d.severity == Severity::Error);
    }
    finish_budgeted("check", file, &result, json_output, extra, budget)
}

pub fn schema_command(
    command: Option<&str>,
    write_dir: Option<&Path>,
    _json_output: bool,
) -> ExitCode {
    if let Some(dir) = write_dir {
        if let Err(err) = fs::create_dir_all(dir) {
            eprintln!("error: failed to create '{}': {}", dir.display(), err);
            return ExitCode::FAILURE;
        }
        let targets: Vec<(&str, Value)> = match command {
            Some(cmd) => match lust::schema::schema_for(cmd) {
                Ok(schema) => vec![(cmd, schema)],
                Err(msg) => {
                    eprintln!("error: {msg}");
                    return ExitCode::FAILURE;
                }
            },
            None => lust::schema::all_schemas().into_iter().collect(),
        };
        for (cmd, schema) in &targets {
            let dest = dir.join(format!("{cmd}.schema.json"));
            let text = format!(
                "{}\n",
                serde_json::to_string_pretty(schema).expect("schema serializes")
            );
            if let Err(err) = lust::fsutil::write_file_atomic(&dest, text.as_bytes()) {
                eprintln!("error: failed to write '{}': {}", dest.display(), err);
                return ExitCode::FAILURE;
            }
        }
        let written: Vec<String> = targets
            .iter()
            .map(|(cmd, _)| dir.join(format!("{cmd}.schema.json")).display().to_string())
            .collect();
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "draft": lust::schema::JSON_SCHEMA_DRAFT,
            "ok": true,
            "written": written,
        });
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
        return ExitCode::SUCCESS;
    }
    match command {
        Some(cmd) => match lust::schema::schema_for(cmd) {
            Ok(schema) => {
                println!("{}", serde_json::to_string_pretty(&schema).expect("json"));
                ExitCode::SUCCESS
            }
            Err(msg) => {
                let payload = json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "schema",
                    "ok": false,
                    "diagnostics": [{ "severity": "error", "code": "LST0001", "message": msg }],
                });
                println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
                ExitCode::FAILURE
            }
        },
        None => {
            let index = json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "draft": lust::schema::JSON_SCHEMA_DRAFT,
                "commands": lust::schema::SCHEMA_COMMANDS,
                "schemas": lust::schema::all_schemas(),
            });
            println!("{}", serde_json::to_string_pretty(&index).expect("json"));
            ExitCode::SUCCESS
        }
    }
}

pub fn completions_command(shell: &str) -> ExitCode {
    const COMMANDS: &[&str] = &[
        "new",
        "check",
        "expand",
        "emit",
        "build",
        "serve",
        "map-trace",
        "run",
        "fmt",
        "fix",
        "inspect",
        "explain",
        "patch",
        "repl",
        "test",
        "registry",
        "tree",
        "outdated",
        "audit",
        "cache",
        "lsp",
        "mcp",
        "doc",
        "watch",
        "schema",
        "guide",
        "completions",
    ];
    let list = COMMANDS.join(" ");
    match shell {
        "bash" => {
            println!(
                "_lust() {{\n  local cur=\"${{COMP_WORDS[COMP_CWORD]}}\"\n  if [[ $COMP_CWORD -eq 1 ]]; then\n    COMPREPLY=( $(compgen -W \"{list}\" -- \"$cur\") )\n  else\n    COMPREPLY=( $(compgen -f -- \"$cur\") )\n  fi\n}}\ncomplete -F _lust lust"
            );
            ExitCode::SUCCESS
        }
        "zsh" => {
            let entries = COMMANDS
                .iter()
                .map(|c| format!("    '{c}:{c} subcommand'"))
                .collect::<Vec<_>>()
                .join("\n");
            println!(
                "#compdef lust\n_lust() {{\n  local -a cmds\n  cmds=(\n{entries}\n  )\n  if (( CURRENT == 2 )); then\n    _describe 'command' cmds\n  else\n    _files\n  fi\n}}\n_lust \"$@\""
            );
            ExitCode::SUCCESS
        }
        "fish" => {
            for c in COMMANDS {
                println!("complete -c lust -n __fish_use_subcommand -a {c} -d '{c} subcommand'");
            }
            ExitCode::SUCCESS
        }
        other => {
            eprintln!(
                "error: unsupported shell '{}' (expected bash, zsh, or fish)",
                other
            );
            ExitCode::FAILURE
        }
    }
}

pub fn expand_command(file: &Path, json_output: bool) -> ExitCode {
    let (entry, _manifest, manifest_diags) = lust::manifest::resolve_entry(file);
    let (source, mut diagnostics) = match read_source(&entry) {
        Ok(source) => {
            let parsed = parse_source(&source);
            let mut diags = manifest_diags;
            diags.extend(parsed.diagnostics);
            (source, diags)
        }
        Err((source, diagnostic)) => {
            let mut diags = manifest_diags;
            diags.push(diagnostic);
            (source, diags)
        }
    };
    let mut expanded_source = String::new();
    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        // Expansion must match compilation exactly, so it goes through the
        // project loader: cross-module macros expand here precisely as they
        // do in check/run, not as a single-file approximation.
        let project = lust::project::load_project(file);
        let root = &project.modules[project.root];
        diagnostics.extend(root.diagnostics.iter().cloned());
        if !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
        {
            expanded_source = format_program(&root.expressions);
        }
    }
    let ok = !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error);
    if json_output {
        let mut extra = Map::new();
        extra.insert("expanded".to_owned(), json!(expanded_source));
        print_command_json("expand", &entry, &source, &diagnostics, ok, extra);
    } else if ok {
        print!("{}", expanded_source);
    } else {
        print_human_diagnostics(&source, &diagnostics);
    }
    exit_for(ok)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub fn emit_command(
    file: &Path,
    output: Option<&Path>,
    source_map: Option<&Path>,
    target: Option<&str>,
    library: bool,
    json_output: bool,
) -> ExitCode {
    let parsed_target = match lust::target::TargetSpec::from_opt(target) {
        Ok(spec) => target.map(|_| spec),
        Err(diag) => return target_error("emit", file, diag, json_output),
    };
    let mut result = compile_file_with_options(file, parsed_target.as_ref(), false);
    if library {
        apply_library_emit(&mut result);
    }
    let mut extra = Map::new();
    if let Some(spec) = &parsed_target {
        extra.insert("target".to_owned(), json!(spec.cache_tag()));
    }
    if !result.has_errors()
        && let Some(rust) = &result.rust
    {
        if let Some(map_path) = source_map {
            let root_name = output
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("main.rs");
            write_source_map(
                &result.files,
                &mut result.diagnostics,
                map_path,
                rust,
                root_name,
                Path::new(&result.source.path),
                &mut extra,
            );
        }
        if let Some(output) = output {
            match rust.write_to_root(output) {
                Ok(()) => {
                    extra.insert("output".to_owned(), json!(output.display().to_string()));
                    if !rust.modules.is_empty() {
                        let dir = parent_dir(output);
                        extra.insert(
                            "modules".to_owned(),
                            json!(
                                rust.modules
                                    .iter()
                                    .map(|module| json!({
                                        "name": module.name,
                                        "file": dir.join(&module.file_name).display().to_string(),
                                    }))
                                    .collect::<Vec<_>>()
                            ),
                        );
                    }
                }
                Err(error) => {
                    result
                        .diagnostics
                        .push(io_diagnostic(output, "write Rust output", &error))
                }
            }
        } else if json_output {
            extra.insert("rust".to_owned(), json!(rust.code));
            if !rust.modules.is_empty() {
                extra.insert(
                    "modules".to_owned(),
                    json!(
                        rust.modules
                            .iter()
                            .map(|module| json!({
                                "name": module.name,
                                "file": module.file_name,
                                "code": module.code,
                            }))
                            .collect::<Vec<_>>()
                    ),
                );
            }
        }
    }
    let ok = !result.has_errors();
    if !json_output
        && ok
        && let Some(rust) = &result.rust
    {
        match output {
            None => {
                print!("{}", rust.code);
                for module in &rust.modules {
                    print!("\n// --- {} ---\n{}", module.file_name, module.code);
                }
            }
            Some(output) => {
                println!("wrote {}", output.display());
                if !rust.modules.is_empty() {
                    let dir = parent_dir(output);
                    for module in &rust.modules {
                        println!("wrote {}", dir.join(&module.file_name).display());
                    }
                }
            }
        }
    }
    finish("emit", file, &result, json_output, extra)
}

#[allow(clippy::too_many_arguments)]
pub fn build_command(
    file: &Path,
    output: Option<&Path>,
    source_map: Option<&Path>,
    target: Option<&str>,
    member_filter: Option<&str>,
    release: bool,
    library: bool,
    web: bool,
    prod: bool,
    verify_budgets: bool,
    locked: bool,
    separate: bool,
    json_output: bool,
) -> ExitCode {
    let effective_target_str = if web && target.is_none() {
        Some("wasm32-unknown-unknown")
    } else {
        target
    };
    let parsed_target = match lust::target::TargetSpec::from_opt(effective_target_str) {
        Ok(spec) => effective_target_str.map(|_| spec),
        Err(diag) => return target_error("build", file, diag, json_output),
    };
    if let Some(members) = resolve_workspace_members(file, member_filter) {
        if members.len() > 1 && (output.is_some() || source_map.is_some()) {
            return target_error(
                "build",
                file,
                Diagnostic::error(
                    "LST6020",
                    "--output and --source-map require --member when building a workspace with multiple members",
                    None,
                ),
                json_output,
            );
        }
        let mut all_ok = !(member_filter.is_some() && members.is_empty());
        let mut results = Vec::new();
        for (m_name, member_dir) in members {
            let entry = lust::manifest::resolve_entry(&member_dir).0;
            let member_lib =
                library || (!web && entry.file_name().and_then(|n| n.to_str()) == Some("lib.lust"));
            let (res, binary, _generated) = build_internal_for_target(
                &member_dir,
                output,
                release,
                member_lib,
                parsed_target.as_ref(),
                locked,
            );
            let ok = !res.has_errors();
            if !ok {
                all_ok = false;
            }
            results.push(json!({
                "member": m_name,
                "path": member_dir.display().to_string(),
                "lib": member_lib,
                "binary": binary.display().to_string(),
                "ok": ok,
                "diagnosticCount": res.diagnostics.len(),
            }));
        }
        if json_output {
            let payload = json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "build",
                "input": file.display().to_string(),
                "workspace": true,
                "ok": all_ok,
                "members": results,
                "diagnostics": [],
            });
            println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
        } else {
            for r in &results {
                println!(
                    "{}: {}",
                    if r["ok"] == true { "ok" } else { "error" },
                    r["member"].as_str().unwrap_or("")
                );
            }
        }
        return exit_for(all_ok);
    }
    if web {
        let browser_wasm = parsed_target
            .as_ref()
            .is_some_and(|spec| spec.effective_triple() == Some("wasm32-unknown-unknown"));
        if library || !browser_wasm {
            return target_error(
                "build",
                file,
                Diagnostic::error(
                    "LST6022",
                    "--web requires a non-library wasm32-unknown-unknown build",
                    None,
                )
                .help("--web emits a browser bundle; pass --target wasm32-unknown-unknown and omit --lib"),
                json_output,
            );
        }
    }
    let wasm_out = if web { None } else { output };
    let (mut result, binary, generated, used_separate) =
        self::driver::build_internal_for_target_separate(
            file,
            wasm_out,
            release,
            library,
            parsed_target.as_ref(),
            locked,
            separate,
        );
    let mut extra = Map::new();
    if separate {
        extra.insert("separate".to_owned(), json!(used_separate));
    }
    if web
        && !result.has_errors()
        && let Some(rust) = &result.rust
    {
        let bundle_dir = output
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("target/lust/web"));
        let stem = self::driver::package_stem(file, &result);
        let root_name = generated
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("main.rs");
        let mod_sources: std::collections::HashMap<String, String> = result
            .files
            .iter()
            .map(|(k, sf)| (k.clone(), sf.text.clone()))
            .collect();
        let web_scripts = result
            .manifest
            .as_ref()
            .map(|manifest| {
                manifest
                    .web
                    .scripts
                    .iter()
                    .map(|rel| (manifest.root_dir.join(rel), rel.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let web_assets = result
            .manifest
            .as_ref()
            .map(|manifest| {
                manifest
                    .web
                    .assets
                    .iter()
                    .map(|rel| (manifest.root_dir.join(rel), rel.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        match lust::web::emit_web_bundle(
            &bundle_dir,
            &stem,
            &binary,
            rust,
            root_name,
            &result.source.path,
            &mod_sources,
            &web_scripts,
            &web_assets,
            prod,
        ) {
            Ok(report) => {
                if verify_budgets {
                    let (max_wasm, max_wasm_br) = result
                        .manifest
                        .as_ref()
                        .map(|m| (m.web.max_wasm_bytes, m.web.max_wasm_br_bytes))
                        .unwrap_or((None, None));
                    if let Err(diag) = lust::web::verify_web_budgets(&report, max_wasm, max_wasm_br)
                    {
                        result.diagnostics.push(diag);
                    }
                }
                extra.insert(
                    "webBundle".to_owned(),
                    json!({
                        "dir": report.bundle_dir.display().to_string(),
                        "indexHtml": report.index_html.display().to_string(),
                        "loaderJs": report.loader_js.display().to_string(),
                        "sourceMap": report.source_map.as_ref().map(|p| p.display().to_string()),
                        "wasm": report.wasm_file.display().to_string(),
                        "wasmBindgen": report.wasm_bindgen_used,
                        "wasmOpt": report.wasm_opt_used,
                        "wasmEncodings": report.wasm_encodings,
                        "prod": prod,
                        "scripts": report.scripts.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
                        "assets": report.assets.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
                    }),
                );
            }
            Err(diag) => result.diagnostics.push(diag),
        }
    }
    if let Some(map_path) = source_map
        && !result.has_errors()
        && let Some(rust) = &result.rust
    {
        let root_name = generated
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("main.rs");
        write_source_map(
            &result.files,
            &mut result.diagnostics,
            map_path,
            rust,
            root_name,
            Path::new(&result.source.path),
            &mut extra,
        );
    }
    if let Some(spec) = &parsed_target {
        extra.insert("target".to_owned(), json!(spec.cache_tag()));
    }
    extra.insert("binary".to_owned(), json!(binary.display().to_string()));
    extra.insert(
        "generatedRust".to_owned(),
        json!(generated.display().to_string()),
    );
    let effective_release = release
        || result
            .manifest
            .as_ref()
            .is_some_and(|manifest| manifest.build.release);
    extra.insert("release".to_owned(), json!(effective_release));
    extra.insert("library".to_owned(), json!(library));
    extra.insert("web".to_owned(), json!(web));
    finish("build", file, &result, json_output, extra)
}

pub fn map_trace_command(
    map_path: &Path,
    trace_path: Option<&Path>,
    json_output: bool,
) -> ExitCode {
    let map_text = match fs::read_to_string(map_path) {
        Ok(t) => t,
        Err(error) => {
            let msg = format!(
                "failed to read source map {}: {}",
                map_path.display(),
                error
            );
            if json_output {
                let diag = Diagnostic::error("LST0001", msg, None);
                let empty =
                    lust::source::SourceFile::new(map_path.display().to_string(), String::new());
                print_command_json("map-trace", map_path, &empty, &[diag], false, Map::new());
            } else {
                eprintln!("error[LST0001]: {}", msg);
            }
            return ExitCode::FAILURE;
        }
    };
    let source_map: Value = match serde_json::from_str(&map_text) {
        Ok(v) => v,
        Err(error) => {
            let msg = format!("invalid source map JSON {}: {}", map_path.display(), error);
            if json_output {
                let diag = Diagnostic::error("LST0001", msg, None);
                let empty =
                    lust::source::SourceFile::new(map_path.display().to_string(), String::new());
                print_command_json("map-trace", map_path, &empty, &[diag], false, Map::new());
            } else {
                eprintln!("error[LST0001]: {}", msg);
            }
            return ExitCode::FAILURE;
        }
    };
    let trace = match trace_path {
        Some(path) => match fs::read_to_string(path) {
            Ok(t) => t,
            Err(error) => {
                let msg = format!("failed to read trace {}: {}", path.display(), error);
                if json_output {
                    let diag = Diagnostic::error("LST0001", msg, None);
                    let empty =
                        lust::source::SourceFile::new(path.display().to_string(), String::new());
                    print_command_json("map-trace", path, &empty, &[diag], false, Map::new());
                } else {
                    eprintln!("error[LST0001]: {}", msg);
                }
                return ExitCode::FAILURE;
            }
        },
        None => {
            use std::io::Read;
            let mut buf = String::new();
            let _ = std::io::stdin().read_to_string(&mut buf);
            buf
        }
    };
    let (remapped, frames) = lust::codegen::remap_trace_text(&source_map, &trace);
    if json_output {
        let payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "map-trace",
            "ok": true,
            "sourceMap": map_path.display().to_string(),
            "mappedFrames": frames,
            "remappedText": remapped,
            "diagnostics": [],
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).expect("map-trace json serializes")
        );
    } else {
        print!("{}", remapped);
    }
    ExitCode::SUCCESS
}

pub fn run_command(
    file: &Path,
    release: bool,
    map_trace: bool,
    json_output: bool,
    program_args: &[String],
) -> ExitCode {
    let (mut result, binary, generated) = build_internal(file, None, release);
    let mut extra = Map::new();
    extra.insert("binary".to_owned(), json!(binary.display().to_string()));
    extra.insert(
        "generatedRust".to_owned(),
        json!(generated.display().to_string()),
    );
    if result.has_errors() {
        return finish("run", file, &result, json_output, extra);
    }
    let source_map_val = if map_trace && let Some(rust) = &result.rust {
        let mod_sources: std::collections::HashMap<String, String> = result
            .files
            .iter()
            .map(|(k, sf)| (k.clone(), sf.text.clone()))
            .collect();
        let root_name = generated
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("main.rs");
        let map_val = rust.source_map_json(
            root_name,
            &Path::new(&result.source.path).display().to_string(),
            &mod_sources,
        );
        let map_path = generated.with_extension("lustmap.json");
        if let Ok(encoded) = serde_json::to_string_pretty(&map_val)
            && fs::write(&map_path, encoded).is_ok()
        {
            extra.insert(
                "sourceMap".to_owned(),
                json!(map_path.display().to_string()),
            );
        }
        Some(map_val)
    } else {
        None
    };
    if json_output {
        // stdin inherits exactly like the non-json path: a compiled program
        // in a pipeline reads what the pipeline feeds regardless of output
        // format — output() would otherwise null it silently.
        match Command::new(&binary)
            .args(program_args)
            .stdin(std::process::Stdio::inherit())
            .output()
        {
            Ok(output) => {
                let raw_stderr = String::from_utf8_lossy(&output.stderr).to_string();
                let final_stderr = if let Some(ref map_val) = source_map_val {
                    let (remapped, frames) = lust::codegen::remap_trace_text(map_val, &raw_stderr);
                    extra.insert("mappedFrames".to_owned(), json!(frames));
                    remapped
                } else {
                    raw_stderr
                };
                extra.insert("exitCode".to_owned(), json!(output.status.code()));
                extra.insert(
                    "stdout".to_owned(),
                    json!(String::from_utf8_lossy(&output.stdout).to_string()),
                );
                extra.insert("stderr".to_owned(), json!(final_stderr));
                finish("run", file, &result, true, extra)
            }
            Err(error) => {
                result
                    .diagnostics
                    .push(io_diagnostic(&binary, "execute built binary", &error));
                finish("run", file, &result, true, extra)
            }
        }
    } else if let Some(ref map_val) = source_map_val {
        match Command::new(&binary)
            .args(program_args)
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::piped())
            .output()
        {
            Ok(output) => {
                let raw_stderr = String::from_utf8_lossy(&output.stderr);
                let (remapped, _) = lust::codegen::remap_trace_text(map_val, &raw_stderr);
                eprint!("{remapped}");
                ExitCode::from(output.status.code().unwrap_or(1) as u8)
            }
            Err(error) => {
                eprintln!("failed to execute {}: {}", binary.display(), error);
                ExitCode::FAILURE
            }
        }
    } else {
        match Command::new(&binary).args(program_args).status() {
            Ok(status) => ExitCode::from(status.code().unwrap_or(1) as u8),
            Err(error) => {
                eprintln!("failed to execute {}: {}", binary.display(), error);
                ExitCode::FAILURE
            }
        }
    }
}

fn collect_lust_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') || name == "target" {
            continue;
        }
        if path.is_dir() {
            collect_lust_files(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("lust") {
            out.push(path);
        }
    }
    Ok(())
}

pub(crate) fn format_parsed_source(
    source: &SourceFile,
    parsed: &lust::parser::Parsed,
    range: Option<&str>,
) -> Result<String, Diagnostic> {
    if let Some(raw_range) = range {
        let (start, end) = lust::format::parse_byte_range(raw_range)
            .map_err(|msg| Diagnostic::error("LST6001", msg, None))?;
        Ok(lust::format::format_range_with_comments(
            &parsed.expressions,
            &parsed.comments,
            source,
            start,
            end,
        ))
    } else {
        Ok(format_program_with_comments(
            &parsed.expressions,
            &parsed.comments,
            source,
        ))
    }
}

pub fn fmt_stdin_command(range: Option<&str>, json_output: bool) -> ExitCode {
    use std::io::Read;
    let mut text = String::new();
    if let Err(err) = std::io::stdin().read_to_string(&mut text) {
        let diag = io_diagnostic(Path::new("<stdin>"), "read stdin", &err);
        let source = SourceFile::new("<stdin>".to_owned(), String::new());
        if json_output {
            print_command_json(
                "fmt",
                Path::new("<stdin>"),
                &source,
                &[diag],
                false,
                Map::new(),
            );
        } else {
            print_human_diagnostics(&source, &[diag]);
        }
        return ExitCode::FAILURE;
    }
    let source = SourceFile::new("<stdin>".to_owned(), text);
    let parsed = parse_source(&source);
    let mut diagnostics = parsed.diagnostics.clone();
    let mut formatted = String::new();
    let mut changed = false;
    if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
        match format_parsed_source(&source, &parsed, range) {
            Ok(out) => {
                changed = out != source.text;
                formatted = out;
            }
            Err(diag) => diagnostics.push(diag),
        }
    }
    let ok = !diagnostics.iter().any(|d| d.severity == Severity::Error);
    if json_output {
        let mut extra = Map::new();
        extra.insert("changed".to_owned(), json!(changed));
        extra.insert("formatted".to_owned(), json!(formatted));
        print_command_json(
            "fmt",
            Path::new("<stdin>"),
            &source,
            &diagnostics,
            ok,
            extra,
        );
    } else if ok {
        print!("{}", formatted);
    } else {
        print_human_diagnostics(&source, &diagnostics);
    }
    exit_for(ok)
}

pub fn fmt_command(
    file: &Path,
    check: bool,
    write: bool,
    range: Option<&str>,
    json_output: bool,
) -> ExitCode {
    if file.is_dir() {
        let mut files = Vec::new();
        if let Err(err) = collect_lust_files(file, &mut files) {
            let diag = io_diagnostic(file, "discover .lust files", &err);
            let source = SourceFile::new(file.display().to_string(), String::new());
            if json_output {
                print_command_json("fmt", file, &source, &[diag], false, Map::new());
            } else {
                print_human_diagnostics(&source, &[diag]);
            }
            return ExitCode::FAILURE;
        }
        let mut all_ok = true;
        let mut changed_files = Vec::new();
        for f in &files {
            let Ok(text) = fs::read_to_string(f) else {
                all_ok = false;
                continue;
            };
            let source = SourceFile::new(f.display().to_string(), text);
            let parsed = parse_source(&source);
            if parsed
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error)
            {
                all_ok = false;
                continue;
            }
            let formatted =
                format_program_with_comments(&parsed.expressions, &parsed.comments, &source);
            if formatted != source.text {
                changed_files.push(f.display().to_string());
                if write {
                    if lust::fsutil::write_file_atomic(f, formatted.as_bytes()).is_err() {
                        all_ok = false;
                    }
                } else {
                    all_ok = false;
                }
            }
        }
        if json_output {
            let payload = json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "fmt",
                "input": file.display().to_string(),
                "ok": all_ok,
                "checked": files.len(),
                "changedFiles": changed_files,
                "diagnostics": [],
            });
            println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
        } else if !all_ok && !write {
            for cf in &changed_files {
                eprintln!("needs fmt: {}", cf);
            }
        } else if write {
            println!(
                "formatted {} file(s) ({} changed)",
                files.len(),
                changed_files.len()
            );
        }
        return exit_for(all_ok);
    }
    let (source, mut diagnostics, parsed_opt) = match read_source(file) {
        Ok(source) => {
            let parsed = parse_source(&source);
            let diags = parsed.diagnostics.clone();
            (source, diags, Some(parsed))
        }
        Err((source, diagnostic)) => (source, vec![diagnostic], None),
    };
    let mut formatted = String::new();
    let mut changed = false;
    let mut extra = Map::new();
    if let Some(parsed) = parsed_opt
        && !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        match format_parsed_source(&source, &parsed, range) {
            Ok(out) => {
                formatted = out;
                changed = formatted != source.text;
                if write {
                    if let Err(error) = lust::fsutil::write_file_atomic(file, formatted.as_bytes())
                    {
                        diagnostics.push(io_diagnostic(file, "write formatted source", &error));
                    }
                } else {
                    let _ = check;
                    if changed {
                        diagnostics.push(
                            Diagnostic::error("LST6001", "file is not in canonical format", None)
                                .help("run lust fmt --write"),
                        );
                    }
                }
            }
            Err(diag) => diagnostics.push(diag),
        }
    }
    extra.insert("changed".to_owned(), json!(changed));
    if json_output {
        extra.insert("formatted".to_owned(), json!(formatted));
        let ok = !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error);
        print_command_json("fmt", file, &source, &diagnostics, ok, extra);
    } else {
        print_human_diagnostics(&source, &diagnostics);
        if diagnostics.is_empty() && write {
            println!("formatted {}", file.display());
        }
    }
    exit_for(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error),
    )
}

pub fn inspect_command(
    file: &Path,
    filter: lust::inspect::InspectFilter,
    budget: lust::schema::JsonBudget,
    json_output: bool,
) -> ExitCode {
    let daemon_compatible = filter.is_empty()
        || (filter.summary
            && !filter.no_refs
            && filter.kind.is_none()
            && filter.file.is_none()
            && filter.symbol.is_none()
            && filter.callers.is_none()
            && filter.callees.is_none()
            && !filter.effects_only
            && !filter.hints_only
            && filter.max_items.is_none());
    if json_output
        && daemon_compatible
        && let Some(mut env) = lust::daemon::try_query_env(&json!({
            "op": "inspect",
            "path": file.display().to_string(),
            "summary": filter.summary,
        }))
        && env.get("schemaVersion").is_some()
    {
        budget.apply(&mut env);
        let ok = env.get("ok").and_then(Value::as_bool).unwrap_or(false);
        println!(
            "{}",
            serde_json::to_string_pretty(&env).expect("inspect json serializes")
        );
        return exit_for(ok);
    }
    let result = compile_file(file);
    let mut extra = Map::new();
    if !result.has_errors()
        && let Some(checked) = &result.checked
    {
        let inspection = inspect_program(&checked.program);
        if filter.is_empty()
            && result.diagnostics.is_empty()
            && (!inspection.definitions.is_empty() || !inspection.references.is_empty())
            && let Some(max_bytes) = budget.max_bytes
        {
            let mut value = output::command_json_value_in(
                "inspect",
                file,
                &result.files,
                &result.source,
                &result.diagnostics,
                true,
                Map::new(),
            );
            if let Some(obj) = value.as_object_mut() {
                lust::inspect::apply_inspection_budget(
                    obj,
                    &result.files,
                    &result.source,
                    &inspection,
                    max_bytes,
                    budget.cursor,
                );
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&value).expect("result serializes")
            );
            return ExitCode::SUCCESS;
        }
        let filtered =
            inspection_json_in_filtered(&result.files, &result.source, &inspection, &filter);
        if let Value::Object(graph) = filtered {
            extra.extend(graph);
        }
    }
    let _ = json_output;
    finish_budgeted("inspect", file, &result, true, extra, budget)
}

pub fn doc_command(
    target: &Path,
    output: Option<&Path>,
    budget: lust::schema::JsonBudget,
    json_output: bool,
) -> ExitCode {
    let mut files = Vec::new();
    if target.is_file() {
        files.push(target.to_path_buf());
    } else if target.is_dir() {
        if let Err(err) = collect_lust_files(target, &mut files) {
            let diag = io_diagnostic(target, "discover .lust files for doc", &err);
            eprintln!("error[{}]: {}", diag.code, diag.message);
            return ExitCode::FAILURE;
        }
    } else {
        eprintln!("error: path '{}' does not exist", target.display());
        return ExitCode::FAILURE;
    }
    let mut sections = Vec::new();
    let mut doc_entries = Vec::new();
    for f in &files {
        let res = compile_file(f);
        let mut md = format!("# `{}`\n\n", f.display());
        let source_file = &res.source;
        let src_lines: Vec<&str> = source_file.text.lines().collect();
        if let Some(checked) = &res.checked {
            let insp = inspect_program(&checked.program);
            for def in &insp.definitions {
                if def.owner.is_some()
                    || !def.file.is_empty() && Path::new(&def.file) != f.as_path()
                {
                    continue;
                }
                if matches!(
                    def.id.as_str(),
                    "struct/ProcessOutput"
                        | "enum/Result"
                        | "enum/Maybe"
                        | "struct/Pair"
                        | "enum/Ordering"
                        | "struct/Condition"
                        | "enum/Restart"
                ) {
                    continue;
                }
                let start_line = source_file.line_col(def.span.start).0;
                let mut doc_lines = Vec::new();
                let mut idx = start_line.saturating_sub(2);
                while start_line >= 2 && idx < src_lines.len() {
                    let trimmed = src_lines[idx].trim_start();
                    if let Some(comment) = trimmed
                        .strip_prefix(";;")
                        .or_else(|| trimmed.strip_prefix(';'))
                    {
                        doc_lines.push(comment.strip_prefix(' ').unwrap_or(comment));
                        if idx == 0 {
                            break;
                        }
                        idx -= 1;
                    } else {
                        break;
                    }
                }
                doc_lines.reverse();
                let sig = def.signature.as_deref().unwrap_or("");
                let eff = insp
                    .effects
                    .get(&def.id)
                    .map(|e| format!(" [{}]", e.join(", ")))
                    .unwrap_or_default();
                md.push_str(&format!(
                    "## `({} {} {})`{}\n\n",
                    def.kind, def.name, sig, eff
                ));
                if !doc_lines.is_empty() {
                    md.push_str(&doc_lines.join("\n"));
                    md.push_str("\n\n");
                }
                doc_entries.push(json!({
                    "file": f.display().to_string(),
                    "id": def.id,
                    "kind": def.kind,
                    "name": def.name,
                    "signature": def.signature,
                    "effects": insp.effects.get(&def.id),
                    "doc": doc_lines.join("\n"),
                }));
            }
        }
        sections.push(md);
    }
    let rendered = sections.join("---\n\n");
    if let Some(out) = output {
        let dest = if out.is_dir() || out.extension().is_none() {
            let _ = fs::create_dir_all(out);
            out.join("API.md")
        } else {
            if let Some(parent) = out.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = fs::create_dir_all(parent);
            }
            out.to_path_buf()
        };
        if let Err(err) = lust::fsutil::write_file_atomic(&dest, rendered.as_bytes()) {
            eprintln!("error: failed to write '{}': {}", dest.display(), err);
            return ExitCode::FAILURE;
        }
    }
    if json_output {
        let mut payload = json!({
            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "doc",
            "ok": true,
            "diagnostics": [],
            "entries": doc_entries,
            "output": output.map(|p| p.display().to_string()),
        });
        budget.apply(&mut payload);
        println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
    } else if output.is_none() {
        print!("{}", rendered);
    } else {
        println!("documented {} item(s)", doc_entries.len());
    }
    ExitCode::SUCCESS
}

fn watch_fingerprint(root: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64, std::time::SystemTime)>) {
        let Ok(rd) = fs::read_dir(dir) else {
            return;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || name == "target" {
                continue;
            }
            if p.is_dir() {
                walk(&p, out);
            } else if (matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("lust" | "wgsl")
            ) || name == "lust.toml")
                && let Ok(meta) = p.metadata()
            {
                let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                out.push((p, meta.len(), mtime));
            }
        }
    }
    let mut out = Vec::new();
    if root.is_file() {
        if let Ok(meta) = root.metadata() {
            out.push((
                root.to_path_buf(),
                meta.len(),
                meta.modified().unwrap_or(std::time::UNIX_EPOCH),
            ));
        }
    } else {
        walk(root, &mut out);
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn watch_command(
    target: &Path,
    run_tests: bool,
    interval_ms: u64,
    once: bool,
    json_output: bool,
) -> ExitCode {
    let run_once = || -> ExitCode {
        if run_tests {
            test::test_command(
                target,
                test::TestOptions {
                    filter: None,
                    seed: None,
                    no_doc: false,
                    target_triple: None,
                    member: None,
                    jobs: 1,
                    bench: false,
                    bench_iters: 1,
                    snapshot: false,
                    update_snapshots: false,
                    json_output,
                },
            )
        } else {
            check_command(
                target,
                None,
                None,
                json_output,
                false,
                false,
                lust::schema::JsonBudget::default(),
            )
        }
    };
    let mut prev = watch_fingerprint(target);
    let code = run_once();
    if once {
        return code;
    }
    loop {
        std::thread::sleep(std::time::Duration::from_millis(interval_ms));
        let next = watch_fingerprint(target);
        if next != prev {
            prev = next;
            let _ = run_once();
        }
    }
}

pub fn explain_command(code: &str, json_output: bool) -> ExitCode {
    match lust::diagnostic::explain_code(code) {
        Some(info) => {
            if json_output {
                let payload = json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "explain",
                    "ok": true,
                    "diagnostics": [],
                    "explanation": info,
                });
                println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
            } else {
                println!(
                    "{} ({}, {}): {}",
                    info["code"].as_str().unwrap_or(""),
                    info["kind"].as_str().unwrap_or(""),
                    info["category"].as_str().unwrap_or(""),
                    info["summary"].as_str().unwrap_or("")
                );
                println!("advice: {}", info["advice"].as_str().unwrap_or(""));
                println!("example: {}", info["example"].as_str().unwrap_or(""));
            }
            ExitCode::SUCCESS
        }
        None => {
            let msg = format!("unknown diagnostic code '{}'", code);
            if json_output {
                let payload = json!({
                    "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                    "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                    "command": "explain",
                    "ok": false,
                    "diagnostics": [{ "severity": "error", "code": "LST0001", "message": msg }],
                });
                println!("{}", serde_json::to_string_pretty(&payload).expect("json"));
            } else {
                eprintln!("error: {}", msg);
            }
            ExitCode::FAILURE
        }
    }
}
