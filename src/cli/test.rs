use super::output::{exit_for, io_diagnostic};
use lust::backend::rustc_check_or_build_with_target;
use lust::codegen::emit_test_runner_rust;
use lust::diagnostic::{Diagnostic, SCHEMA_VERSION, Severity};
use lust::pipeline::compile_project_with_options;
use lust::target::TargetSpec;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

fn discover_test_files(target: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if target.is_file() {
        out.push(target.to_path_buf());
        return Ok(());
    }
    if !target.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(target)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') || name == "target" {
            continue;
        }
        if path.is_dir() {
            discover_test_files(&path, out)?;
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("lust")
            && let Ok(text) = fs::read_to_string(&path)
            && (text.contains("(deftest") || text.contains("```lust"))
        {
            out.push(path);
        }
    }
    Ok(())
}

fn sanitize_test_slug(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "doctest".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn extract_doc_tests(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut generated = String::new();
    let mut i = 0usize;
    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        let comment = trimmed
            .strip_prefix(";;")
            .or_else(|| trimmed.strip_prefix(';'));
        let Some(body_head) = comment else {
            i += 1;
            continue;
        };
        if body_head.trim() != "```lust" {
            i += 1;
            continue;
        }
        let start_line = i + 1;
        i += 1;
        let mut snippet = Vec::new();
        let mut closed = false;
        while i < lines.len() {
            let t = lines[i].trim_start();
            let Some(c) = t.strip_prefix(";;").or_else(|| t.strip_prefix(';')) else {
                break;
            };
            if c.trim() == "```" {
                closed = true;
                i += 1;
                break;
            }
            snippet.push(c.strip_prefix(' ').unwrap_or(c));
            i += 1;
        }
        if !closed || snippet.iter().all(|s| s.trim().is_empty()) {
            continue;
        }
        let mut label = "doctest".to_owned();
        let mut peek = i;
        while peek < lines.len() {
            let pt = lines[peek].trim();
            if pt.is_empty() || pt.starts_with(';') {
                peek += 1;
                continue;
            }
            if let Some(after) = pt.strip_prefix('(') {
                let tokens: Vec<&str> = after.split_whitespace().collect();
                if tokens.len() >= 2 {
                    let raw = if tokens[1] == "pub" && tokens.len() >= 3 {
                        tokens[2]
                    } else {
                        tokens[1]
                    };
                    label = sanitize_test_slug(raw.trim_matches(|c| c == '(' || c == ')'));
                }
            }
            break;
        }
        generated.push_str(&format!("\n(deftest doc-{}-line-{}\n", label, start_line));
        for s in snippet {
            generated.push_str("  ");
            generated.push_str(s);
            generated.push('\n');
        }
        generated.push_str(")\n");
    }
    generated
}

pub fn test_command(
    target: &Path,
    filter: Option<&str>,
    seed: Option<u64>,
    no_doc: bool,
    target_triple: Option<&str>,
    json_output: bool,
) -> ExitCode {
    let start = Instant::now();
    let mut files = Vec::new();
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut diag_values: Vec<Value> = Vec::new();
    let mut tests: Vec<Value> = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    let parsed_target = match target_triple {
        Some(raw) => match TargetSpec::from_triple(raw) {
            Ok(spec) => Some(spec),
            Err(diag) => {
                diag_values.push(diag_to_json(&diag, &target.display().to_string(), ""));
                diagnostics.push(diag);
                None
            }
        },
        None => None,
    };

    if target_triple.is_some() && parsed_target.is_none() {
        // Invalid --target triple already recorded.
    } else if !target.exists() {
        let diag = Diagnostic::error(
            "LST0001",
            format!("test path '{}' does not exist", target.display()),
            None,
        );
        diag_values.push(diag_to_json(&diag, &target.display().to_string(), ""));
        diagnostics.push(diag);
    } else if let Err(error) = discover_test_files(target, &mut files) {
        let diag = io_diagnostic(target, "discover tests", &error);
        diag_values.push(diag_to_json(&diag, &target.display().to_string(), ""));
        diagnostics.push(diag);
    }

    for file in &files {
        let doc_suffix = if no_doc {
            String::new()
        } else {
            fs::read_to_string(file)
                .map(|t| extract_doc_tests(&t))
                .unwrap_or_default()
        };
        let overlay_map: HashMap<String, String> = if doc_suffix.is_empty() {
            HashMap::new()
        } else {
            let base = fs::read_to_string(file).unwrap_or_default();
            let augmented = format!("{}\n{}", base, doc_suffix);
            HashMap::from([(file.display().to_string(), augmented)])
        };
        let mut result =
            compile_project_with_options(file, overlay_map, parsed_target.as_ref(), false);
        if result.has_errors() {
            for diag in &result.diagnostics {
                let diag_file = diag
                    .file
                    .clone()
                    .unwrap_or_else(|| file.display().to_string());
                let text = result
                    .files
                    .get(&diag_file)
                    .map(|sf| sf.text.as_str())
                    .unwrap_or(result.source.text.as_str());
                diag_values.push(diag_to_json(diag, &diag_file, text));
                diagnostics.push(diag.clone());
            }
            continue;
        }
        let Some(checked) = &result.checked else {
            continue;
        };
        let module_sources: HashMap<String, String> = result
            .files
            .iter()
            .map(|(k, sf)| (k.clone(), sf.text.clone()))
            .collect();
        let (rust, skipped_items, selected_count) = emit_test_runner_rust(
            &checked.program,
            &result.source.text,
            &module_sources,
            filter,
        );
        for (name, test_file) in skipped_items {
            skipped += 1;
            tests.push(json!({
                "name": name,
                "file": test_file,
                "ok": true,
                "skipped": true,
                "durationMs": 0.0,
            }));
        }
        if selected_count == 0 {
            continue;
        }
        let externs: Vec<(String, PathBuf)> = result
            .manifest
            .as_ref()
            .map(|m| {
                m.extern_crates
                    .iter()
                    .map(|c| (c.name.clone(), c.path.clone()))
                    .collect()
            })
            .unwrap_or_default();
        // The build target is the explicit --target when given, else the
        // manifest's build.target — same resolution as `lust build`.
        let effective_target = match parsed_target.clone() {
            Some(spec) => Some(spec),
            None => match super::driver::resolve_target(None, &result) {
                Ok(spec) => spec,
                Err(diag) => {
                    diag_values.push(diag_to_json(
                        &diag,
                        &file.display().to_string(),
                        &result.source.text,
                    ));
                    diagnostics.push(diag);
                    continue;
                }
            },
        };
        let tempdir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => {
                let diag = io_diagnostic(file, "create test temp dir", &error);
                diag_values.push(diag_to_json(
                    &diag,
                    &file.display().to_string(),
                    &result.source.text,
                ));
                diagnostics.push(diag);
                continue;
            }
        };
        let generated = tempdir
            .path()
            .join(rust.safe_root_file_name("test_main.rs"));
        if let Err(error) = rust.write_to_root(&generated) {
            let diag = io_diagnostic(&generated, "write test harness", &error);
            diag_values.push(diag_to_json(&diag, &file.display().to_string(), ""));
            diagnostics.push(diag);
            continue;
        }
        let binary = tempdir.path().join("lust_test_bin");
        let results_file = tempdir.path().join("results.jsonl");
        let has_crates = result
            .manifest
            .as_ref()
            .is_some_and(|manifest| !manifest.crates.is_empty());
        let build_failed_diags: Option<Vec<Diagnostic>> = if has_crates {
            // `[crates]` deps build through Cargo; the test-runner Rust output
            // is the crate root, same as `lust build`.
            let outcome = {
                let manifest = result.manifest.as_ref().expect("checked above");
                lust::cargo_graph::run(lust::cargo_graph::CargoRequest {
                    manifest,
                    rust: &rust,
                    target: effective_target.as_ref(),
                    release: false,
                    library: false,
                    output: Some(&binary),
                    locked: false,
                })
            };
            match outcome {
                Ok(cargo_outcome) => {
                    if cargo_outcome
                        .diagnostics
                        .iter()
                        .any(|diag| diag.severity == Severity::Error)
                    {
                        Some(cargo_outcome.diagnostics)
                    } else {
                        None
                    }
                }
                Err(diag) => Some(vec![diag]),
            }
        } else {
            match rustc_check_or_build_with_target(
                &generated,
                &rust,
                Some(&binary),
                tempdir.path(),
                false,
                false,
                &externs,
                effective_target.as_ref(),
            ) {
                Ok(r) => {
                    if r.success {
                        None
                    } else {
                        Some(r.diagnostics)
                    }
                }
                Err(error) => {
                    let diag = io_diagnostic(&generated, "invoke rustc for tests", &error);
                    diag_values.push(diag_to_json(&diag, &file.display().to_string(), ""));
                    diagnostics.push(diag);
                    continue;
                }
            }
        };
        if let Some(failed_diags) = build_failed_diags {
            result.diagnostics.extend(failed_diags);
            for diag in &result.diagnostics {
                let diag_file = diag
                    .file
                    .clone()
                    .unwrap_or_else(|| file.display().to_string());
                let text = result
                    .files
                    .get(&diag_file)
                    .map(|sf| sf.text.as_str())
                    .unwrap_or(result.source.text.as_str());
                diag_values.push(diag_to_json(diag, &diag_file, text));
                diagnostics.push(diag.clone());
            }
            continue;
        }
        if effective_target
            .as_ref()
            .is_some_and(TargetSpec::is_wasm_target)
        {
            // Wasm artifacts cannot execute natively; compiling them is still
            // verified above, execution needs an external runner we do not
            // configure.
            let triple = effective_target
                .as_ref()
                .and_then(|spec| spec.effective_triple())
                .unwrap_or("wasm");
            let diag = Diagnostic::error(
                "LST6022",
                format!("cannot execute {} test binaries natively", triple),
                None,
            )
            .help("run `lust test` without --target, or configure a wasm runner externally");
            diag_values.push(diag_to_json(
                &diag,
                &file.display().to_string(),
                &result.source.text,
            ));
            diagnostics.push(diag);
            continue;
        }
        let mut run_cmd = Command::new(&binary);
        run_cmd
            .env("LUST_TEST_RESULTS", &results_file)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(seed_val) = seed {
            run_cmd.env("LUST_PROP_SEED", seed_val.to_string());
        }
        let run_out = run_cmd.output();
        match run_out {
            Ok(_) => {
                let raw = fs::read_to_string(&results_file).unwrap_or_default();
                for line in raw.lines() {
                    if line.trim().is_empty() {
                        continue;
                    }
                    if let Ok(entry) = serde_json::from_str::<Value>(line) {
                        if entry["ok"].as_bool() == Some(true) {
                            passed += 1;
                        } else {
                            failed += 1;
                        }
                        tests.push(entry);
                    }
                }
            }
            Err(error) => {
                let diag = io_diagnostic(&binary, "run test harness", &error);
                diag_values.push(diag_to_json(&diag, &file.display().to_string(), ""));
                diagnostics.push(diag);
            }
        }
    }

    let has_errors = diagnostics.iter().any(|d| d.severity == Severity::Error);
    let ok = !has_errors && failed == 0;
    let duration_ms = start.elapsed().as_secs_f64() * 1000.0;

    if json_output {
        let payload = json!({
            "schemaVersion": SCHEMA_VERSION,
            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
            "command": "test",
            "input": target.display().to_string(),
            "ok": ok,
            "passed": passed,
            "failed": failed,
            "skipped": skipped,
            "durationMs": (duration_ms * 1000.0).round() / 1000.0,
            "tests": tests,
            "diagnostics": diag_values,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).expect("test json serializes")
        );
    } else {
        println!("running {} test(s)", passed + failed);
        for entry in &tests {
            if entry["skipped"].as_bool() == Some(true) {
                continue;
            }
            let name = entry["name"].as_str().unwrap_or("");
            if entry["ok"].as_bool() == Some(true) {
                println!("test {} ... ok", name);
            } else {
                let err = entry["error"].as_str().unwrap_or("panic");
                println!("test {} ... FAILED ({})", name, err);
            }
        }
        for diag in &diagnostics {
            eprintln!("{:?}[{}]: {}", diag.severity, diag.code, diag.message);
        }
        println!(
            "\ntest result: {}. {} passed; {} failed; {} skipped",
            if ok { "ok" } else { "FAILED" },
            passed,
            failed,
            skipped
        );
    }
    exit_for(ok)
}

fn diag_to_json(diag: &Diagnostic, file: &str, text: &str) -> Value {
    let source = lust::source::SourceFile::new(file.to_owned(), text.to_owned());
    let span = diag.span.map(|s| {
        let (line, col) = source.line_col(s.start);
        let (end_line, end_col) = source.line_col(s.end);
        json!({
            "path": file,
            "startByte": s.start,
            "endByte": s.end,
            "line": line,
            "column": col,
            "endLine": end_line,
            "endColumn": end_col,
        })
    });
    json!({
        "code": diag.code,
        "severity": match diag.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        },
        "file": file,
        "message": diag.message,
        "span": span,
    })
}
