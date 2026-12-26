use super::driver::compile_file;
use super::output::{exit_for, io_diagnostic};
use lust::backend::rustc_check_or_build_with_externs;
use lust::codegen::emit_test_runner_rust;
use lust::diagnostic::{Diagnostic, SCHEMA_VERSION, Severity};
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
            && text.contains("(deftest")
        {
            out.push(path);
        }
    }
    Ok(())
}

pub fn test_command(target: &Path, filter: Option<&str>, json_output: bool) -> ExitCode {
    let start = Instant::now();
    let mut files = Vec::new();
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut diag_values: Vec<Value> = Vec::new();
    let mut tests: Vec<Value> = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;

    if !target.exists() {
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
        let mut result = compile_file(file);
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
        let build_res = match rustc_check_or_build_with_externs(
            &generated,
            &rust,
            Some(&binary),
            tempdir.path(),
            false,
            false,
            &externs,
        ) {
            Ok(r) => r,
            Err(error) => {
                let diag = io_diagnostic(&generated, "invoke rustc for tests", &error);
                diag_values.push(diag_to_json(&diag, &file.display().to_string(), ""));
                diagnostics.push(diag);
                continue;
            }
        };
        if !build_res.success {
            result.diagnostics.extend(build_res.diagnostics);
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
        let run_out = Command::new(&binary)
            .env("LUST_TEST_RESULTS", &results_file)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output();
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
