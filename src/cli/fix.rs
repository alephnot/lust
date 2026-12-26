use super::driver::verify_source_text;
use super::output::{exit_for, io_diagnostic, print_human_diagnostics, read_source};
use lust::diagnostic::{Diagnostic, FixSafety, Severity, TextEdit};
use lust::parser::parse_source;
use lust::source::SourceFile;
use serde_json::{Map, Value, json};
use std::fs;
use std::path::Path;
use std::process::ExitCode;

pub fn fix_execute(
    file: &Path,
    dry_run: bool,
    apply_reviewed: bool,
    fix_id: Option<&str>,
) -> (Value, bool, SourceFile, Vec<Diagnostic>, usize) {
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
        edits: Vec<TextEdit>,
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
    let mut merged_edits: Vec<TextEdit> = Vec::new();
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
        output_diagnostics.push(Diagnostic::error("LST7001", message, None).help(
            "inspect check --json and select a manual-review fix with --fix-id when appropriate",
        ));
    } else if !non_overlapping {
        output_diagnostics.push(Diagnostic::error(
            "LST7002",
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
            matches!(diagnostic.code.as_str(), "LST7001" | "LST7002" | "LST0001")
        });
    let envelope =
        super::output::command_json_value("fix", file, &source, &output_diagnostics, ok, extra);
    (envelope, ok, source, output_diagnostics, applied)
}

pub fn fix_command(
    file: &Path,
    dry_run: bool,
    apply_reviewed: bool,
    fix_id: Option<&str>,
    json_output: bool,
) -> ExitCode {
    let (envelope, ok, source, output_diagnostics, applied) =
        fix_execute(file, dry_run, apply_reviewed, fix_id);
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&envelope).expect("json serializes")
        );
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
