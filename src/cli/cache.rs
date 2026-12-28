use super::output::{io_diagnostic, print_command_json};
use lust::diagnostic::Diagnostic;
use serde_json::{Map, json};
use std::path::Path;
use std::process::ExitCode;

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
