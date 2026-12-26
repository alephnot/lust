use super::driver::attach_backend_diagnostics;
use super::output::{
    command_json_value, exit_for, io_diagnostic, print_command_json, print_human_diagnostics,
    read_source,
};
use lust::diagnostic::Diagnostic;
use lust::patch::{parse_patch_document, patch_source};
use lust::source::SourceFile;
use serde_json::{Map, Value, json};
use std::fs;
use std::path::Path;
use std::process::ExitCode;

pub struct PatchExecution {
    pub envelope_ok: bool,
    pub diagnostics: Vec<Diagnostic>,
    pub patched_source: SourceFile,
    pub written: bool,
}

impl PatchExecution {
    fn failed(source: &SourceFile, diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            envelope_ok: false,
            diagnostics,
            patched_source: SourceFile::new(source.path.clone(), source.text.clone()),
            written: false,
        }
    }
}

/// Shared patch execution for the CLI and the MCP server. Returns the full
/// JSON envelope plus its ok flag; IO of the patch document itself belongs to
/// the caller.
pub fn patch_execute(
    file: &Path,
    document_json: &Value,
    dry_run: bool,
    require_clean: bool,
    frontend_only: bool,
) -> (Value, PatchExecution) {
    let (source, io_failure) = match read_source(file) {
        Ok(source) => (source, None),
        Err((source, diagnostic)) => (source, Some(diagnostic)),
    };
    let mut extra = Map::new();
    extra.insert("dryRun".to_owned(), json!(dry_run));
    extra.insert("requireClean".to_owned(), json!(require_clean));

    if let Some(diagnostic) = io_failure {
        let diagnostics = vec![diagnostic];
        return (
            command_json_value("patch", file, &source, &diagnostics, false, extra),
            PatchExecution::failed(&source, diagnostics),
        );
    }

    let (document, parse_diagnostics) = parse_patch_document(document_json);
    let Some(document) = document else {
        return (
            command_json_value("patch", file, &source, &parse_diagnostics, false, extra),
            PatchExecution::failed(&source, parse_diagnostics.clone()),
        );
    };

    let outcome = patch_source(&file.display().to_string(), &source.text, &document);
    extra.insert("baseSha256".to_owned(), json!(outcome.base_sha256));
    if let Some(hash) = &outcome.patched_sha256 {
        extra.insert("patchedSha256".to_owned(), json!(hash));
    }
    extra.insert(
        "resolvedEdits".to_owned(),
        json!(
            outcome
                .resolved_edits
                .iter()
                .map(|resolved| json!({
                    "operation": resolved.operation,
                    "file": resolved.file,
                    "startByte": resolved.edit.start,
                    "endByte": resolved.edit.end,
                    "replacement": resolved.edit.replacement,
                }))
                .collect::<Vec<_>>()
        ),
    );
    extra.insert(
        "appliedOperations".to_owned(),
        json!(if outcome.patched_text.is_some() {
            document.operations.len()
        } else {
            0
        }),
    );

    if !outcome.diagnostics.is_empty() {
        return (
            command_json_value("patch", file, &source, &outcome.diagnostics, false, extra),
            PatchExecution::failed(&source, outcome.diagnostics.clone()),
        );
    }
    let Some(patched_text) = outcome.patched_text else {
        return (
            command_json_value(
                "patch",
                file,
                &source,
                &[Diagnostic::error(
                    "LST8001",
                    "patch produced no result",
                    None,
                )],
                false,
                extra,
            ),
            PatchExecution::failed(
                &source,
                vec![Diagnostic::error(
                    "LST8001",
                    "patch produced no result",
                    None,
                )],
            ),
        );
    };

    // Validate the patched source with the same pipeline check uses, so the
    // response tells the agent exactly what the compiler thinks of the edit.
    let patched_source = SourceFile::new(file.display().to_string(), patched_text.clone());
    let mut compile = outcome.compile.expect("compile present when patch applied");
    if !frontend_only {
        attach_backend_diagnostics(&mut compile);
    }
    let verification_ok = !compile.has_errors();
    extra.insert("verificationOk".to_owned(), json!(verification_ok));

    let blocked = require_clean && !verification_ok;
    let mut written = false;
    let mut write_diagnostic = None;
    let mut files_written: Vec<String> = Vec::new();
    if !dry_run && !blocked {
        // Multi-file transaction: every file is re-read immediately before
        // writing and compared against the content resolution used. A file
        // that changed underneath the patch refuses the whole transaction —
        // partial application would leave the project inconsistent.
        let mut stale = Vec::new();
        for patched_file in &outcome.patched_files {
            let on_disk = fs::read_to_string(&patched_file.path).ok();
            if on_disk.as_deref() != Some(patched_file.original_text.as_str()) {
                stale.push(patched_file.path.clone());
            }
        }
        if !stale.is_empty() {
            write_diagnostic = Some(
                Diagnostic::error(
                    "LST8013",
                    format!(
                        "write refused: {} changed since the patch was resolved",
                        stale.join(", ")
                    ),
                    None,
                )
                .help("re-read the project, recompute the patch, and retry the transaction"),
            );
        } else {
            let mut io_failure = None;
            let mut failed_path = String::new();
            for patched_file in &outcome.patched_files {
                if let Err(error) = fs::write(&patched_file.path, &patched_file.patched_text) {
                    io_failure = Some(io_diagnostic(
                        Path::new(&patched_file.path),
                        "write patched source",
                        &error,
                    ));
                    failed_path = patched_file.path.clone();
                    break;
                }
                files_written.push(patched_file.path.clone());
            }
            if let Some(failure) = io_failure {
                // Roll back: resolution captured every file's original
                // content, so already-written files can be restored exactly.
                // A transaction either lands whole or not at all.
                let mut rollback_failures = Vec::new();
                for written_path in &files_written {
                    if let Some(original) = outcome
                        .patched_files
                        .iter()
                        .find(|patched_file| &patched_file.path == written_path)
                        && let Err(error) = fs::write(written_path, &original.original_text)
                    {
                        rollback_failures.push(format!("{}: {}", written_path, error));
                    }
                }
                files_written.clear();
                write_diagnostic = Some(if rollback_failures.is_empty() {
                    failure.help(format!(
                        "write at {} failed; the transaction was rolled back and no files were modified",
                        failed_path
                    ))
                } else {
                    failure.help(format!(
                        "write at {} failed and rollback itself failed for {}; manual repair required",
                        failed_path,
                        rollback_failures.join(", ")
                    ))
                });
            } else {
                written = true;
            }
        }
    }
    extra.insert("written".to_owned(), json!(written));
    extra.insert("filesWritten".to_owned(), json!(files_written));
    if blocked {
        extra.insert(
            "writeBlocked".to_owned(),
            json!("require-clean refused: patched source has error diagnostics"),
        );
    }
    if dry_run {
        extra.insert("patchedSource".to_owned(), json!(patched_text));
        if outcome.patched_files.len() > 1 {
            extra.insert(
                "patchedFiles".to_owned(),
                json!(
                    outcome
                        .patched_files
                        .iter()
                        .map(|patched_file| json!({
                            "path": patched_file.path,
                            "patchedSource": patched_file.patched_text,
                            "patchedSha256": patched_file.patched_sha256,
                        }))
                        .collect::<Vec<_>>()
                ),
            );
        }
    }
    if outcome.patched_files.len() > 1 {
        extra.insert(
            "patchedHashes".to_owned(),
            json!(
                outcome
                    .patched_files
                    .iter()
                    .map(|patched_file| json!({
                        "path": patched_file.path,
                        "patchedSha256": patched_file.patched_sha256,
                    }))
                    .collect::<Vec<_>>()
            ),
        );
    }
    let mut diagnostics = compile.diagnostics.clone();
    if let Some(diagnostic) = write_diagnostic.clone() {
        diagnostics.insert(0, diagnostic);
    }
    // ok reflects the transaction the caller asked for: operations applied,
    // the file written when writing was requested, and the require-clean
    // gate satisfied when set. verificationOk separately carries the
    // compiler's opinion of the patched source.
    let ok = write_diagnostic.is_none() && !blocked && (dry_run || written);
    (
        command_json_value("patch", file, &patched_source, &diagnostics, ok, extra),
        PatchExecution {
            envelope_ok: ok,
            diagnostics,
            patched_source,
            written,
        },
    )
}

pub fn patch_command(
    file: &Path,
    ops: Option<&Path>,
    dry_run: bool,
    require_clean: bool,
    frontend_only: bool,
    json_output: bool,
) -> ExitCode {
    let document_text = match ops {
        Some(path) if path != Path::new("-") => match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                let source = read_source(file).unwrap_or_else(|(source, _)| source);
                let diagnostic = io_diagnostic(path, "read patch document", &error);
                if json_output {
                    print_command_json("patch", file, &source, &[diagnostic], false, Map::new());
                } else {
                    print_human_diagnostics(&source, &[diagnostic]);
                }
                return ExitCode::FAILURE;
            }
        },
        _ => {
            use std::io::Read;
            let mut buffer = String::new();
            match std::io::stdin().read_to_string(&mut buffer) {
                Ok(_) => buffer,
                Err(error) => {
                    eprintln!("failed to read patch document from stdin: {}", error);
                    return ExitCode::FAILURE;
                }
            }
        }
    };
    let document_json: Value = match serde_json::from_str(&document_text) {
        Ok(value) => value,
        Err(error) => {
            let source = read_source(file).unwrap_or_else(|(source, _)| source);
            let diagnostic = Diagnostic::error(
                "LST8001",
                format!("patch document is not valid JSON: {}", error),
                None,
            );
            if json_output {
                print_command_json("patch", file, &source, &[diagnostic], false, Map::new());
            } else {
                print_human_diagnostics(&source, &[diagnostic]);
            }
            return ExitCode::FAILURE;
        }
    };
    let (envelope, execution) =
        patch_execute(file, &document_json, dry_run, require_clean, frontend_only);
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&envelope).expect("envelope serializes")
        );
    } else {
        print_human_diagnostics(&execution.patched_source, &execution.diagnostics);
        println!(
            "patch: {} operation(s) applied{}{}",
            envelope
                .get("appliedOperations")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            if execution.written {
                ", file written"
            } else {
                ""
            },
            if envelope
                .get("verificationOk")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                ", verification ok"
            } else {
                ""
            }
        );
    }
    exit_for(execution.envelope_ok)
}
