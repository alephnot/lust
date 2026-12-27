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
    exit_for, finish, io_diagnostic, print_command_json, print_human_diagnostics, read_source,
};
use lust::diagnostic::{Diagnostic, Severity};
use lust::format::{format_program, format_program_with_comments};
use lust::inspect::{inspect_program, inspection_json_in};
use lust::parser::parse_source;
use serde_json::{Map, Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

pub fn registry_command(
    action: &str,
    dir: &Path,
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
    if action != "index" {
        return fail(Diagnostic::error(
            "LST6025",
            format!("unknown registry action '{}'; expected index", action),
            None,
        ));
    }
    let index = match lust::packages::build_registry_index(dir) {
        Ok(index) => index,
        Err(diag) => return fail(diag),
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
            "action": "index",
            "ok": true,
            "diagnostics": [],
            "registryDir": dir.display().to_string(),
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

pub fn cache_command(
    action: &str,
    bundle: Option<&Path>,
    dir: Option<&Path>,
    max_entries: Option<usize>,
    json_output: bool,
) -> ExitCode {
    let cache_dir = lust::backend::resolve_cache_dir(dir);
    let mut payload = match action {
        "status" => {
            let stats = lust::backend::cache_stats(&cache_dir);
            let db = lust::db::IncrementalDb::load(&cache_dir);
            let db_defs: usize = db.modules.values().map(|m| m.defs.len()).sum();
            json!({
                "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "cache",
                "action": "status",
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
                "unknown cache action '{}'; expected status, prune, clear, export, or import",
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

pub fn check_command(
    file: &Path,
    target: Option<&str>,
    json_output: bool,
    frontend_only: bool,
) -> ExitCode {
    // check deliberately skips entrypoint validation: module files are
    // compilable units without a main, and build/run enforce the entrypoint.
    let parsed_target = match lust::target::TargetSpec::from_opt(target) {
        Ok(spec) => target.map(|_| spec),
        Err(diag) => return target_error("check", file, diag, json_output),
    };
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
    finish("check", file, &result, json_output, extra)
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
    release: bool,
    library: bool,
    web: bool,
    locked: bool,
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
    let (mut result, binary, generated) = build_internal_for_target(
        file,
        wasm_out,
        release,
        library,
        parsed_target.as_ref(),
        locked,
    );
    let mut extra = Map::new();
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
        ) {
            Ok(report) => {
                extra.insert(
                    "webBundle".to_owned(),
                    json!({
                        "dir": report.bundle_dir.display().to_string(),
                        "indexHtml": report.index_html.display().to_string(),
                        "loaderJs": report.loader_js.display().to_string(),
                        "sourceMap": report.source_map.display().to_string(),
                        "wasm": report.wasm_file.display().to_string(),
                        "wasmBindgen": report.wasm_bindgen_used,
                        "wasmOpt": report.wasm_opt_used,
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
    json_output: bool,
    program_args: &[String],
) -> ExitCode {
    let (result, binary, generated) = build_internal(file, None, release);
    let mut extra = Map::new();
    extra.insert("binary".to_owned(), json!(binary.display().to_string()));
    extra.insert(
        "generatedRust".to_owned(),
        json!(generated.display().to_string()),
    );
    if result.has_errors() {
        return finish("run", file, &result, json_output, extra);
    }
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
                extra.insert("exitCode".to_owned(), json!(output.status.code()));
                extra.insert(
                    "stdout".to_owned(),
                    json!(String::from_utf8_lossy(&output.stdout).to_string()),
                );
                extra.insert(
                    "stderr".to_owned(),
                    json!(String::from_utf8_lossy(&output.stderr).to_string()),
                );
                finish("run", file, &result, true, extra)
            }
            Err(error) => {
                let mut result = result;
                result
                    .diagnostics
                    .push(io_diagnostic(&binary, "execute built binary", &error));
                finish("run", file, &result, true, extra)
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

fn parse_byte_range(raw: &str) -> Result<(usize, usize), String> {
    let (a, b) = raw
        .split_once(':')
        .or_else(|| raw.split_once(".."))
        .ok_or_else(|| format!("invalid --range '{}'; expected START:END", raw))?;
    let start = a
        .trim()
        .parse::<usize>()
        .map_err(|_| format!("invalid range start '{}' in '{}'", a, raw))?;
    let end = b
        .trim()
        .parse::<usize>()
        .map_err(|_| format!("invalid range end '{}' in '{}'", b, raw))?;
    if end < start {
        return Err(format!("invalid --range '{}'; end < start", raw));
    }
    Ok((start, end))
}

pub fn fmt_command(
    file: &Path,
    check: bool,
    write: bool,
    range: Option<&str>,
    json_output: bool,
) -> ExitCode {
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
        if let Some(raw_range) = range {
            match parse_byte_range(raw_range) {
                Ok((start, end)) => {
                    formatted = lust::format::format_range_with_comments(
                        &parsed.expressions,
                        &parsed.comments,
                        &source,
                        start,
                        end,
                    );
                }
                Err(msg) => {
                    diagnostics.push(Diagnostic::error("LST6001", msg, None));
                }
            }
        } else {
            formatted =
                format_program_with_comments(&parsed.expressions, &parsed.comments, &source);
        }
        if !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
        {
            changed = formatted != source.text;
            if write {
                if let Err(error) = lust::fsutil::write_file_atomic(file, formatted.as_bytes()) {
                    diagnostics.push(io_diagnostic(file, "write formatted source", &error));
                }
            } else {
                // check is the safe default, even when --check was not supplied.
                let _ = check;
                if changed {
                    diagnostics.push(
                        Diagnostic::error("LST6001", "file is not in canonical format", None)
                            .help("run lust fmt --write"),
                    );
                }
            }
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

pub fn inspect_command(file: &Path, json_output: bool) -> ExitCode {
    let result = compile_file(file);
    let mut extra = Map::new();
    if !result.has_errors()
        && let Some(checked) = &result.checked
    {
        let inspection = inspect_program(&checked.program);
        if let Value::Object(graph) = inspection_json_in(&result.files, &result.source, &inspection)
        {
            extra.extend(graph);
        }
    }
    if json_output {
        finish("inspect", file, &result, true, extra)
    } else {
        // Inspection is primarily a compiler-protocol surface, so even the
        // default output is compact JSON. Human-oriented source rendering is
        // deliberately left to editors and future LSP tooling.
        finish("inspect", file, &result, true, extra)
    }
}
