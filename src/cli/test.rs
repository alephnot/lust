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

#[derive(Clone, Copy)]
pub struct TestOptions<'a> {
    pub filter: Option<&'a str>,
    pub seed: Option<u64>,
    pub no_doc: bool,
    pub target_triple: Option<&'a str>,
    pub member: Option<&'a str>,
    pub jobs: usize,
    pub bench: bool,
    pub bench_iters: usize,
    pub snapshot: bool,
    pub update_snapshots: bool,
    pub json_output: bool,
}

#[derive(Default)]
struct FileTestOutcome {
    tests: Vec<Value>,
    diagnostics: Vec<Diagnostic>,
    diag_values: Vec<Value>,
    passed: usize,
    failed: usize,
    skipped: usize,
}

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

fn check_snapshot(file: &Path, actual: &str, update: bool) -> Result<(), String> {
    let parent = file.parent().unwrap_or_else(|| Path::new("."));
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("test");
    let snap_dir = parent.join("__snapshots__");
    let snap_path = snap_dir.join(format!("{}.snap", stem));
    if update {
        fs::create_dir_all(&snap_dir).map_err(|e| {
            format!(
                "failed to create snapshot dir '{}': {}",
                snap_dir.display(),
                e
            )
        })?;
        lust::fsutil::write_file_atomic(&snap_path, actual.as_bytes())
            .map_err(|e| format!("failed to write snapshot '{}': {}", snap_path.display(), e))?;
        return Ok(());
    }
    let expected = fs::read_to_string(&snap_path).map_err(|_| {
        format!(
            "missing snapshot '{}' (re-run with --update-snapshots)",
            snap_path.display()
        )
    })?;
    if expected != actual {
        return Err(format!(
            "snapshot mismatch at '{}' (expected {} bytes, got {} bytes)",
            snap_path.display(),
            expected.len(),
            actual.len()
        ));
    }
    Ok(())
}

fn run_single_file(
    file: &Path,
    parsed_target: Option<&TargetSpec>,
    opts: TestOptions<'_>,
) -> FileTestOutcome {
    let mut out = FileTestOutcome::default();
    let doc_suffix = if opts.no_doc {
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
    let mut result = compile_project_with_options(file, overlay_map, parsed_target, opts.bench);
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
            out.diag_values.push(diag_to_json(diag, &diag_file, text));
            out.diagnostics.push(diag.clone());
        }
        return out;
    }
    let Some(checked) = &result.checked else {
        return out;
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
        opts.filter,
    );
    for (name, test_file) in skipped_items {
        out.skipped += 1;
        out.tests.push(json!({
            "name": name,
            "file": test_file,
            "ok": true,
            "skipped": true,
            "durationMs": 0.0,
        }));
    }
    if selected_count == 0 {
        return out;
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
    let effective_target = match parsed_target.cloned() {
        Some(spec) => Some(spec),
        None => match super::driver::resolve_target(None, &result) {
            Ok(spec) => spec,
            Err(diag) => {
                out.diag_values.push(diag_to_json(
                    &diag,
                    &file.display().to_string(),
                    &result.source.text,
                ));
                out.diagnostics.push(diag);
                return out;
            }
        },
    };
    let tempdir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => {
            let diag = io_diagnostic(file, "create test temp dir", &error);
            out.diag_values.push(diag_to_json(
                &diag,
                &file.display().to_string(),
                &result.source.text,
            ));
            out.diagnostics.push(diag);
            return out;
        }
    };
    let generated = tempdir
        .path()
        .join(rust.safe_root_file_name("test_main.rs"));
    if let Err(error) = rust.write_to_root(&generated) {
        let diag = io_diagnostic(&generated, "write test harness", &error);
        out.diag_values
            .push(diag_to_json(&diag, &file.display().to_string(), ""));
        out.diagnostics.push(diag);
        return out;
    }
    let binary = tempdir.path().join("lust_test_bin");
    let results_file = tempdir.path().join("results.jsonl");
    let has_crates = result
        .manifest
        .as_ref()
        .is_some_and(|manifest| !manifest.crates.is_empty());
    let build_failed_diags: Option<Vec<Diagnostic>> = if has_crates {
        let outcome = {
            let manifest = result.manifest.as_ref().expect("checked above");
            lust::cargo_graph::run(lust::cargo_graph::CargoRequest {
                manifest,
                rust: &rust,
                target: effective_target.as_ref(),
                release: opts.bench,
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
            opts.bench,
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
                out.diag_values
                    .push(diag_to_json(&diag, &file.display().to_string(), ""));
                out.diagnostics.push(diag);
                return out;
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
            out.diag_values.push(diag_to_json(diag, &diag_file, text));
            out.diagnostics.push(diag.clone());
        }
        return out;
    }
    if effective_target
        .as_ref()
        .is_some_and(TargetSpec::is_wasm_target)
    {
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
        out.diag_values.push(diag_to_json(
            &diag,
            &file.display().to_string(),
            &result.source.text,
        ));
        out.diagnostics.push(diag);
        return out;
    }

    let iters = if opts.bench { opts.bench_iters } else { 1 };
    let mut best_ms: Option<f64> = None;
    let mut captured_stdout = String::new();
    for iter in 0..iters {
        let mut run_cmd = Command::new(&binary);
        run_cmd
            .env("LUST_TEST_RESULTS", &results_file)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(seed_val) = opts.seed {
            run_cmd.env("LUST_PROP_SEED", seed_val.to_string());
        }
        if let Some(parent) = file.parent() {
            run_cmd.env("LUST_SNAPSHOT_DIR", parent.join("__snapshots__"));
        }
        if opts.update_snapshots {
            run_cmd.env("LUST_UPDATE_SNAPSHOTS", "1");
        }
        let t0 = Instant::now();
        let run_out = run_cmd.output();
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        match run_out {
            Ok(output) => {
                best_ms = Some(best_ms.map_or(elapsed_ms, |prev| prev.min(elapsed_ms)));
                if iter == 0 {
                    captured_stdout = String::from_utf8_lossy(&output.stdout).into_owned();
                    let raw = fs::read_to_string(&results_file).unwrap_or_default();
                    for line in raw.lines() {
                        if line.trim().is_empty() {
                            continue;
                        }
                        if let Ok(entry) = serde_json::from_str::<Value>(line) {
                            if entry["ok"].as_bool() == Some(true) {
                                out.passed += 1;
                            } else {
                                out.failed += 1;
                            }
                            out.tests.push(entry);
                        }
                    }
                }
            }
            Err(error) => {
                let diag = io_diagnostic(&binary, "run test harness", &error);
                out.diag_values
                    .push(diag_to_json(&diag, &file.display().to_string(), ""));
                out.diagnostics.push(diag);
                return out;
            }
        }
    }
    if opts.bench
        && let Some(ms) = best_ms
    {
        let rounded = (ms * 1000.0).round() / 1000.0;
        for entry in &mut out.tests {
            if entry["skipped"].as_bool() != Some(true) {
                entry["suiteBestMs"] = json!(rounded);
            }
        }
    }
    if opts.snapshot
        && let Err(msg) = check_snapshot(file, &captured_stdout, opts.update_snapshots)
    {
        let diag = Diagnostic::error("LST6022", msg, None);
        out.diag_values
            .push(diag_to_json(&diag, &file.display().to_string(), ""));
        out.diagnostics.push(diag);
    }
    out
}

pub fn test_command(target: &Path, opts: TestOptions<'_>) -> ExitCode {
    let start = Instant::now();
    let mut files = Vec::new();
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut diag_values: Vec<Value> = Vec::new();
    let mut tests: Vec<Value> = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    let parsed_target = match opts.target_triple {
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

    let mut is_workspace = false;
    if opts.target_triple.is_some() && parsed_target.is_none() {
        // Invalid --target triple already recorded.
    } else if !target.exists() {
        let diag = Diagnostic::error(
            "LST0001",
            format!("test path '{}' does not exist", target.display()),
            None,
        );
        diag_values.push(diag_to_json(&diag, &target.display().to_string(), ""));
        diagnostics.push(diag);
    } else if let Some(members) = crate::cli::resolve_workspace_members(target, opts.member) {
        is_workspace = true;
        if opts.member.is_some() && members.is_empty() {
            let diag = Diagnostic::error(
                "LST6020",
                format!(
                    "no workspace member matching '{}' in '{}'",
                    opts.member.unwrap_or(""),
                    target.display()
                ),
                None,
            );
            diag_values.push(diag_to_json(&diag, &target.display().to_string(), ""));
            diagnostics.push(diag);
        } else {
            for (_, member_dir) in members {
                if let Err(error) = discover_test_files(&member_dir, &mut files) {
                    let diag = io_diagnostic(&member_dir, "discover tests", &error);
                    diag_values.push(diag_to_json(&diag, &member_dir.display().to_string(), ""));
                    diagnostics.push(diag);
                }
            }
        }
    } else if let Err(error) = discover_test_files(target, &mut files) {
        let diag = io_diagnostic(target, "discover tests", &error);
        diag_values.push(diag_to_json(&diag, &target.display().to_string(), ""));
        diagnostics.push(diag);
    }

    let emit_progress = std::env::var_os("LUST_TEST_PROGRESS").is_some_and(|v| v == "1");
    let total_files = files.len();
    let outcomes: Vec<FileTestOutcome> = if opts.jobs > 1 && files.len() > 1 {
        let worker_count = opts.jobs.min(files.len());
        let slots: Vec<std::sync::Mutex<Option<FileTestOutcome>>> = (0..files.len())
            .map(|_| std::sync::Mutex::new(None))
            .collect();
        let next_idx = std::sync::atomic::AtomicUsize::new(0);
        let done_count = std::sync::atomic::AtomicUsize::new(0);
        let target_ref = parsed_target.as_ref();
        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                scope.spawn(|| {
                    loop {
                        let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if idx >= files.len() {
                            break;
                        }
                        let outcome = run_single_file(&files[idx], target_ref, opts);
                        *slots[idx].lock().expect("slot poisoned") = Some(outcome);
                        if emit_progress {
                            let done =
                                done_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                            eprintln!(
                                "__LUST_PROGRESS__:{done}:{total_files}:{}",
                                files[idx].display()
                            );
                        }
                    }
                });
            }
        });
        slots
            .into_iter()
            .filter_map(|slot| slot.into_inner().expect("slot poisoned"))
            .collect()
    } else {
        files
            .iter()
            .enumerate()
            .map(|(idx, file)| {
                let outcome = run_single_file(file, parsed_target.as_ref(), opts);
                if emit_progress {
                    eprintln!(
                        "__LUST_PROGRESS__:{}:{total_files}:{}",
                        idx + 1,
                        file.display()
                    );
                }
                outcome
            })
            .collect()
    };

    for outcome in outcomes {
        passed += outcome.passed;
        failed += outcome.failed;
        skipped += outcome.skipped;
        tests.extend(outcome.tests);
        diagnostics.extend(outcome.diagnostics);
        diag_values.extend(outcome.diag_values);
    }

    let has_errors = diagnostics.iter().any(|d| d.severity == Severity::Error);
    let ok = !has_errors && failed == 0;
    let duration_ms = start.elapsed().as_secs_f64() * 1000.0;

    if opts.json_output {
        let mut payload = json!({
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
        if is_workspace {
            payload["workspace"] = json!(true);
        }
        if opts.bench {
            payload["bench"] = json!({
                "iterations": opts.bench_iters,
                "release": true,
            });
        }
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
                if opts.bench
                    && let Some(ms) = entry["suiteBestMs"].as_f64()
                {
                    println!("test {} ... ok (best suite {:.3}ms)", name, ms);
                } else {
                    println!("test {} ... ok", name);
                }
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
