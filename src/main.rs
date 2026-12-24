#![allow(clippy::result_large_err)]

use clap::{Parser, Subcommand};
use parenthium::backend::rustc_check_or_build;
use parenthium::diagnostic::{Diagnostic, FixSafety, Severity, diagnostic_json, render_human};
use parenthium::format::{format_program, format_program_with_comments};
use parenthium::guide::{guide_human, guide_json};
use parenthium::inspect::{inspect_program, inspection_json_in};
use parenthium::parser::parse_source;
use parenthium::patch::{parse_patch_document, patch_source};
use parenthium::pipeline::{CompileResult, compile_source, validate_entrypoint};
use parenthium::source::SourceFile;
use serde_json::{Map, Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

mod mcp_server;

#[derive(Parser)]
#[command(name = "pth", version, about = "Parenthium: a Rust-native agentic Lisp", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Parse, macro-expand, type-check, and rustc-check a program
    Check {
        file: PathBuf,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        frontend_only: bool,
    },
    /// Print macro-expanded Parenthium source
    Expand {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Emit generated Rust source
    Emit {
        file: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Build a native binary through rustc
    Build {
        file: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        release: bool,
        #[arg(long)]
        json: bool,
    },
    /// Build and run a program
    Run {
        file: PathBuf,
        #[arg(long)]
        release: bool,
        #[arg(long)]
        json: bool,
    },
    /// Check or apply canonical formatting
    Fmt {
        file: PathBuf,
        #[arg(long)]
        check: bool,
        #[arg(long)]
        write: bool,
        #[arg(long)]
        json: bool,
    },
    /// Apply mechanical parser repairs, then report remaining diagnostics
    Fix {
        file: PathBuf,
        #[arg(long)]
        dry_run: bool,
        /// Also apply manual-review backend suggestions (for example clone insertion)
        #[arg(long)]
        apply_reviewed: bool,
        /// Apply only the named fix id, including a manual-review fix
        #[arg(long)]
        fix_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Emit the resolved symbol and reference graph as structured JSON
    Inspect {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Apply a transactional JSON patch document to a source file
    Patch {
        file: PathBuf,
        /// Patch document path; omit or pass - to read from stdin
        #[arg(long)]
        ops: Option<PathBuf>,
        /// Validate and report without writing the file
        #[arg(long)]
        dry_run: bool,
        /// Refuse to write when the patched source has error diagnostics
        #[arg(long)]
        require_clean: bool,
        /// Skip rustc validation of the patched source
        #[arg(long)]
        frontend_only: bool,
        #[arg(long)]
        json: bool,
    },
    /// Run a Model Context Protocol server over stdio
    Mcp,
    /// Emit the versioned language guide for humans or agents
    Guide {
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Check {
            file,
            json,
            frontend_only,
        } => check_command(&file, json, frontend_only),
        Commands::Expand { file, json } => expand_command(&file, json),
        Commands::Emit { file, output, json } => emit_command(&file, output.as_deref(), json),
        Commands::Build {
            file,
            output,
            release,
            json,
        } => build_command(&file, output.as_deref(), release, json),
        Commands::Run {
            file,
            release,
            json,
        } => run_command(&file, release, json),
        Commands::Fmt {
            file,
            check,
            write,
            json,
        } => fmt_command(&file, check, write, json),
        Commands::Fix {
            file,
            dry_run,
            apply_reviewed,
            fix_id,
            json,
        } => fix_command(&file, dry_run, apply_reviewed, fix_id.as_deref(), json),
        Commands::Inspect { file, json } => inspect_command(&file, json),
        Commands::Patch {
            file,
            ops,
            dry_run,
            require_clean,
            frontend_only,
            json,
        } => patch_command(
            &file,
            ops.as_deref(),
            dry_run,
            require_clean,
            frontend_only,
            json,
        ),
        Commands::Mcp => mcp_server::serve(),
        Commands::Guide { json } => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&guide_json()).expect("guide serializes")
                );
            } else {
                print!("{}", guide_human());
            }
            ExitCode::SUCCESS
        }
    }
}

fn attach_backend_diagnostics(result: &mut CompileResult) {
    if result.has_errors() {
        return;
    }
    let Some(rust) = &result.rust else {
        return;
    };
    match tempfile::tempdir() {
        Ok(tempdir) => {
            let generated = tempdir.path().join("program.rs");
            if let Err(error) = fs::write(&generated, &rust.code) {
                result
                    .diagnostics
                    .push(io_diagnostic(&generated, "write generated Rust", &error));
                return;
            }
            match rustc_check_or_build(
                &generated,
                rust,
                None,
                tempdir.path(),
                false,
                !parenthium::pipeline::has_entrypoint(result),
            ) {
                Ok(rustc) => {
                    let mut backend_diagnostics = rustc.diagnostics;
                    parenthium::pipeline::apply_expansion_context(
                        &result.expanded,
                        &mut backend_diagnostics,
                    );
                    result.diagnostics.extend(backend_diagnostics);
                }
                Err(error) => result.diagnostics.push(io_diagnostic(
                    Path::new(&result.source.path),
                    "invoke rustc",
                    &error,
                )),
            }
        }
        Err(error) => result.diagnostics.push(io_diagnostic(
            Path::new(&result.source.path),
            "create a temporary build directory",
            &error,
        )),
    }
}

fn verify_source_text(path: &Path, text: &str) -> Vec<Diagnostic> {
    let mut result = compile_source(path.display().to_string(), text.to_owned());
    attach_backend_diagnostics(&mut result);
    result.diagnostics
}

fn check_command(file: &Path, json_output: bool, frontend_only: bool) -> ExitCode {
    // check deliberately skips entrypoint validation: module files are
    // compilable units without a main, and build/run enforce the entrypoint.
    let mut result = compile_file(file);
    let mut extra = Map::new();
    extra.insert(
        "mode".to_owned(),
        json!(if frontend_only {
            "frontend"
        } else {
            "frontend+rustc"
        }),
    );

    if !frontend_only {
        attach_backend_diagnostics(&mut result);
    }
    finish("check", file, &result, json_output, extra)
}

fn expand_command(file: &Path, json_output: bool) -> ExitCode {
    let (source, mut diagnostics) = match read_source(file) {
        Ok(source) => {
            let parsed = parse_source(&source);
            (source, parsed.diagnostics)
        }
        Err((source, diagnostic)) => (source, vec![diagnostic]),
    };
    let mut expanded_source = String::new();
    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        let parsed = parse_source(&source);
        let expansion = parenthium::expand::expand_program(&parsed.expressions);
        diagnostics.extend(expansion.diagnostics);
        if !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
        {
            expanded_source = format_program(&expansion.expressions);
        }
    }
    let ok = !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error);
    if json_output {
        let mut extra = Map::new();
        extra.insert("expanded".to_owned(), json!(expanded_source));
        print_command_json("expand", file, &source, &diagnostics, ok, extra);
    } else if ok {
        print!("{}", expanded_source);
    } else {
        print_human_diagnostics(&source, &diagnostics);
    }
    exit_for(ok)
}

fn emit_command(file: &Path, output: Option<&Path>, json_output: bool) -> ExitCode {
    let mut result = compile_file(file);
    let mut extra = Map::new();
    if !result.has_errors()
        && let Some(rust) = &result.rust
    {
        if let Some(output) = output {
            match fs::write(output, &rust.code) {
                Ok(()) => {
                    extra.insert("output".to_owned(), json!(output.display().to_string()));
                }
                Err(error) => {
                    result
                        .diagnostics
                        .push(io_diagnostic(output, "write Rust output", &error))
                }
            }
        } else if json_output {
            extra.insert("rust".to_owned(), json!(rust.code));
        }
    }
    let ok = !result.has_errors();
    if !json_output
        && ok
        && let Some(rust) = &result.rust
    {
        match output {
            None => print!("{}", rust.code),
            Some(output) => println!("wrote {}", output.display()),
        }
    }
    finish("emit", file, &result, json_output, extra)
}

fn build_command(file: &Path, output: Option<&Path>, release: bool, json_output: bool) -> ExitCode {
    let (result, binary, generated) = build_internal(file, output, release);
    let mut extra = Map::new();
    extra.insert("binary".to_owned(), json!(binary.display().to_string()));
    extra.insert(
        "generatedRust".to_owned(),
        json!(generated.display().to_string()),
    );
    extra.insert("release".to_owned(), json!(release));
    finish("build", file, &result, json_output, extra)
}

fn run_command(file: &Path, release: bool, json_output: bool) -> ExitCode {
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
        match Command::new(&binary).output() {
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
        match Command::new(&binary).status() {
            Ok(status) => ExitCode::from(status.code().unwrap_or(1) as u8),
            Err(error) => {
                eprintln!("failed to execute {}: {}", binary.display(), error);
                ExitCode::FAILURE
            }
        }
    }
}

fn fmt_command(file: &Path, check: bool, write: bool, json_output: bool) -> ExitCode {
    let (source, mut diagnostics) = match read_source(file) {
        Ok(source) => {
            let parsed = parse_source(&source);
            (source, parsed.diagnostics)
        }
        Err((source, diagnostic)) => (source, vec![diagnostic]),
    };
    let mut formatted = String::new();
    let mut changed = false;
    let mut extra = Map::new();
    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        let parsed = parse_source(&source);
        match format_program_with_comments(&parsed.expressions, &parsed.comments, &source) {
            Ok(text) => formatted = text,
            Err(span) => diagnostics.push(
                Diagnostic::error(
                    "PTH6002",
                    "comments inside forms cannot yet be preserved by canonical formatting",
                    Some(span),
                )
                .help("move the comment outside the form or format the file manually"),
            ),
        }
        changed = formatted != source.text;
        let format_supported = !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "PTH6002");
        if format_supported && write {
            if let Err(error) = fs::write(file, &formatted) {
                diagnostics.push(io_diagnostic(file, "write formatted source", &error));
            }
        } else if format_supported {
            // check is the safe default, even when --check was not supplied.
            let _ = check;
            if changed {
                diagnostics.push(
                    Diagnostic::error("PTH6001", "file is not in canonical format", None)
                        .help("run pth fmt --write"),
                );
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

fn fix_command(
    file: &Path,
    dry_run: bool,
    apply_reviewed: bool,
    fix_id: Option<&str>,
    json_output: bool,
) -> ExitCode {
    let (source, diagnostics) = match read_source(file) {
        Ok(source) => {
            let parsed = parse_source(&source);
            let parse_diagnostics = parsed.diagnostics;
            if parse_diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == Severity::Error)
            {
                (source, parse_diagnostics)
            } else {
                let verification = verify_source_text(file, &source.text);
                (source, verification)
            }
        }
        Err((source, diagnostic)) => (source, vec![diagnostic]),
    };

    #[derive(Clone)]
    struct Candidate {
        id: String,
        safety: FixSafety,
        edits: Vec<parenthium::diagnostic::TextEdit>,
    }

    let mut candidates = Vec::new();
    for diagnostic in &diagnostics {
        let fixes: Box<dyn Iterator<Item = _> + '_> = if fix_id.is_some() {
            Box::new(diagnostic.fixes.iter())
        } else {
            Box::new(diagnostic.fixes.iter().take(1))
        };
        for fix in fixes {
            candidates.push(Candidate {
                id: fix.id.clone(),
                safety: fix.safety,
                edits: fix.edits.clone(),
            });
        }
    }

    let selected = candidates
        .iter()
        .filter(|candidate| {
            if let Some(fix_id) = fix_id {
                candidate.id == fix_id
            } else {
                matches!(
                    candidate.safety,
                    FixSafety::Mechanical | FixSafety::BehaviorPreserving
                ) || (apply_reviewed && candidate.safety == FixSafety::ManualReview)
            }
        })
        .cloned()
        .collect::<Vec<_>>();

    let mut edits = selected
        .iter()
        .flat_map(|candidate| candidate.edits.iter().cloned())
        .collect::<Vec<_>>();
    edits.sort_by_key(|edit| edit.start);
    let mut merged_edits: Vec<parenthium::diagnostic::TextEdit> = Vec::new();
    for edit in edits {
        if let Some(last) = merged_edits.last_mut()
            && last.start == edit.start
            && last.end == edit.end
            && last.start == last.end
        {
            last.replacement.push_str(&edit.replacement);
            continue;
        }
        merged_edits.push(edit);
    }
    let edits = merged_edits;
    let non_overlapping = edits.windows(2).all(|pair| pair[0].end <= pair[1].start);
    let mut fixed_text = source.text.clone();
    let mut applied = 0usize;
    let mut output_diagnostics = diagnostics.clone();
    if selected.is_empty() {
        let message = if let Some(fix_id) = fix_id {
            format!("no fix with id '{}' is available", fix_id)
        } else {
            "no automatically applicable fixes are available".to_owned()
        };
        output_diagnostics.push(Diagnostic::error("PTH7001", message, None).help(
            "inspect check --json and select a manual-review fix with --fix-id when appropriate",
        ));
    } else if !non_overlapping {
        output_diagnostics.push(Diagnostic::error(
            "PTH7002",
            "selected fixes overlap and were not applied",
            None,
        ));
    } else {
        applied = edits.len();
        for edit in edits.iter().rev() {
            fixed_text.replace_range(edit.start..edit.end, &edit.replacement);
        }
        if !dry_run && let Err(error) = fs::write(file, &fixed_text) {
            output_diagnostics.push(io_diagnostic(file, "write repaired source", &error));
        }
    }
    let mut verification_had_errors = false;
    if applied > 0 {
        let verification = verify_source_text(file, &fixed_text);
        verification_had_errors = verification
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error);
        output_diagnostics = verification;
    }
    let mut extra = Map::new();
    extra.insert("dryRun".to_owned(), json!(dry_run));
    extra.insert("appliedEdits".to_owned(), json!(applied));
    extra.insert(
        "selectedFixes".to_owned(),
        json!(
            selected
                .iter()
                .map(|candidate| candidate.id.clone())
                .collect::<Vec<_>>()
        ),
    );
    extra.insert("verificationOk".to_owned(), json!(!verification_had_errors));
    extra.insert(
        "nextVerification".to_owned(),
        json!({ "command": "check", "input": file.display().to_string(), "json": true }),
    );
    if dry_run {
        extra.insert("repairedSource".to_owned(), json!(fixed_text));
    }
    let ok = applied > 0
        && !verification_had_errors
        && !output_diagnostics.iter().any(|diagnostic| {
            matches!(diagnostic.code.as_str(), "PTH7001" | "PTH7002" | "PTH0001")
        });
    if json_output {
        print_command_json("fix", file, &source, &output_diagnostics, ok, extra);
    } else {
        print_human_diagnostics(&source, &output_diagnostics);
        if applied > 0 {
            println!(
                "{} {} merged edit(s)",
                if dry_run { "would apply" } else { "applied" },
                applied
            );
        }
    }
    exit_for(ok)
}

/// Shared patch execution for the CLI and the MCP server. Returns the full
/// JSON envelope plus its ok flag; IO of the patch document itself belongs to
/// the caller.
fn patch_execute(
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
                    "PTH8001",
                    "patch produced no result",
                    None,
                )],
                false,
                extra,
            ),
            PatchExecution::failed(
                &source,
                vec![Diagnostic::error(
                    "PTH8001",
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
                    "PTH8013",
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

fn patch_command(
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
                "PTH8001",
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

fn inspect_command(file: &Path, json_output: bool) -> ExitCode {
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

fn build_internal(
    file: &Path,
    output: Option<&Path>,
    release: bool,
) -> (CompileResult, PathBuf, PathBuf) {
    let mut result = compile_file(file);
    result.diagnostics.extend(validate_entrypoint(&result));
    let build_dir = PathBuf::from("target/pth");
    let stem = file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("program");
    let binary = output
        .map(Path::to_path_buf)
        .unwrap_or_else(|| build_dir.join(stem));
    let generated = build_dir.join(format!("{}.rs", stem));
    if result.has_errors() {
        return (result, binary, generated);
    }
    if let Err(error) = fs::create_dir_all(&build_dir) {
        result
            .diagnostics
            .push(io_diagnostic(&build_dir, "create build directory", &error));
        return (result, binary, generated);
    }
    if let Some(parent) = binary.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        result
            .diagnostics
            .push(io_diagnostic(parent, "create output directory", &error));
        return (result, binary, generated);
    }
    let Some(rust) = &result.rust else {
        return (result, binary, generated);
    };
    if let Err(error) = fs::write(&generated, &rust.code) {
        result
            .diagnostics
            .push(io_diagnostic(&generated, "write generated Rust", &error));
        return (result, binary, generated);
    }
    match rustc_check_or_build(&generated, rust, Some(&binary), &build_dir, release, false) {
        Ok(rustc) => {
            let mut backend_diagnostics = rustc.diagnostics;
            parenthium::pipeline::apply_expansion_context(
                &result.expanded,
                &mut backend_diagnostics,
            );
            result.diagnostics.extend(backend_diagnostics);
        }
        Err(error) => result
            .diagnostics
            .push(io_diagnostic(file, "invoke rustc", &error)),
    }
    (result, binary, generated)
}

fn compile_file(file: &Path) -> CompileResult {
    if file.exists() {
        parenthium::pipeline::compile_project_path(file)
    } else {
        compile_source(file.display().to_string(), String::new()).with_io_error(io_diagnostic(
            file,
            "read source",
            &std::io::Error::new(std::io::ErrorKind::NotFound, "file not found"),
        ))
    }
}

/// Resolve the source file a diagnostic belongs to: project compilation
/// attributes files explicitly, while buffer-oriented single-file flows fall
/// back to the primary source.
fn resolve_source<'a>(
    files: &'a std::collections::HashMap<String, SourceFile>,
    default: &'a SourceFile,
    diagnostic: &Diagnostic,
) -> &'a SourceFile {
    diagnostic
        .file
        .as_ref()
        .and_then(|file| files.get(file))
        .unwrap_or(default)
}

trait WithIoError {
    fn with_io_error(self, diagnostic: Diagnostic) -> Self;
}

impl WithIoError for CompileResult {
    fn with_io_error(mut self, diagnostic: Diagnostic) -> Self {
        self.diagnostics.insert(0, diagnostic);
        self
    }
}

fn read_source(file: &Path) -> Result<SourceFile, (SourceFile, Diagnostic)> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(SourceFile::new(file.display().to_string(), text)),
        Err(error) => {
            let source = SourceFile::new(file.display().to_string(), String::new());
            let diagnostic = io_diagnostic(file, "read source", &error);
            Err((source, diagnostic))
        }
    }
}

fn io_diagnostic(path: &Path, operation: &str, error: &std::io::Error) -> Diagnostic {
    Diagnostic::error(
        "PTH0001",
        format!("failed to {} at {}: {}", operation, path.display(), error),
        None,
    )
}

fn finish(
    command: &str,
    file: &Path,
    result: &CompileResult,
    json_output: bool,
    extra: Map<String, Value>,
) -> ExitCode {
    let ok = !result.has_errors();
    if json_output {
        print_command_json_in(
            command,
            file,
            &result.files,
            &result.source,
            &result.diagnostics,
            ok,
            extra,
        );
    } else if ok {
        match command {
            "check" => println!("ok: {}", file.display()),
            "build" => {
                if let Some(Value::String(binary)) = extra.get("binary") {
                    println!("built {}", binary);
                }
            }
            _ => {}
        }
    } else {
        print_human_diagnostics_in(&result.files, &result.source, &result.diagnostics);
    }
    exit_for(ok)
}

fn command_json_value(
    command: &str,
    file: &Path,
    source: &SourceFile,
    diagnostics: &[Diagnostic],
    ok: bool,
    extra: Map<String, Value>,
) -> Value {
    command_json_value_in(
        command,
        file,
        &std::collections::HashMap::new(),
        source,
        diagnostics,
        ok,
        extra,
    )
}

fn command_json_value_in(
    command: &str,
    file: &Path,
    files: &std::collections::HashMap<String, SourceFile>,
    source: &SourceFile,
    diagnostics: &[Diagnostic],
    ok: bool,
    extra: Map<String, Value>,
) -> Value {
    let diagnostic_values = diagnostics
        .iter()
        .map(|diagnostic| {
            serde_json::to_value(diagnostic_json(
                resolve_source(files, source, diagnostic),
                diagnostic,
            ))
            .expect("diagnostic serializes")
        })
        .collect::<Vec<_>>();
    let mut object = Map::new();
    object.insert("schemaVersion".to_owned(), json!(1));
    object.insert(
        "tool".to_owned(),
        json!({ "name": "parenthium", "version": env!("CARGO_PKG_VERSION") }),
    );
    object.insert("command".to_owned(), json!(command));
    object.insert("input".to_owned(), json!(file.display().to_string()));
    object.insert("ok".to_owned(), json!(ok));
    object.insert("diagnostics".to_owned(), Value::Array(diagnostic_values));
    object.extend(extra);
    Value::Object(object)
}

fn print_command_json(
    command: &str,
    file: &Path,
    source: &SourceFile,
    diagnostics: &[Diagnostic],
    ok: bool,
    extra: Map<String, Value>,
) {
    println!(
        "{}",
        serde_json::to_string_pretty(&command_json_value(
            command,
            file,
            source,
            diagnostics,
            ok,
            extra
        ))
        .expect("result serializes")
    );
}

fn print_command_json_in(
    command: &str,
    file: &Path,
    files: &std::collections::HashMap<String, SourceFile>,
    source: &SourceFile,
    diagnostics: &[Diagnostic],
    ok: bool,
    extra: Map<String, Value>,
) {
    println!(
        "{}",
        serde_json::to_string_pretty(&command_json_value_in(
            command,
            file,
            files,
            source,
            diagnostics,
            ok,
            extra
        ))
        .expect("result serializes")
    );
}

fn print_human_diagnostics(source: &SourceFile, diagnostics: &[Diagnostic]) {
    print_human_diagnostics_in(&std::collections::HashMap::new(), source, diagnostics)
}

fn print_human_diagnostics_in(
    files: &std::collections::HashMap<String, SourceFile>,
    source: &SourceFile,
    diagnostics: &[Diagnostic],
) {
    for diagnostic in diagnostics {
        eprintln!(
            "{}",
            render_human(resolve_source(files, source, diagnostic), diagnostic)
        );
    }
}

fn exit_for(ok: bool) -> ExitCode {
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
