use lust::diagnostic::{Diagnostic, diagnostic_json, render_human};
use lust::pipeline::CompileResult;
use lust::source::SourceFile;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

/// Resolve the source file a diagnostic belongs to: project compilation
/// attributes files explicitly, while buffer-oriented single-file flows fall
/// back to the primary source.
fn resolve_source<'a>(
    files: &'a HashMap<String, SourceFile>,
    default: &'a SourceFile,
    diagnostic: &Diagnostic,
) -> &'a SourceFile {
    diagnostic
        .file
        .as_ref()
        .and_then(|file| files.get(file))
        .unwrap_or(default)
}

pub fn read_source(file: &Path) -> Result<SourceFile, (SourceFile, Diagnostic)> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(SourceFile::new(file.display().to_string(), text)),
        Err(error) => {
            let source = SourceFile::new(file.display().to_string(), String::new());
            let diagnostic = io_diagnostic(file, "read source", &error);
            Err((source, diagnostic))
        }
    }
}

pub fn io_diagnostic(path: &Path, operation: &str, error: &std::io::Error) -> Diagnostic {
    Diagnostic::error(
        "LST0001",
        format!("failed to {} at {}: {}", operation, path.display(), error),
        None,
    )
}

pub fn finish(
    command: &str,
    file: &Path,
    result: &CompileResult,
    json_output: bool,
    extra: Map<String, Value>,
) -> ExitCode {
    finish_budgeted(
        command,
        file,
        result,
        json_output,
        extra,
        lust::schema::JsonBudget::default(),
    )
}

pub fn finish_budgeted(
    command: &str,
    file: &Path,
    result: &CompileResult,
    json_output: bool,
    extra: Map<String, Value>,
    budget: lust::schema::JsonBudget,
) -> ExitCode {
    let ok = !result.has_errors();
    if json_output {
        let mut value = command_json_value_in(
            command,
            file,
            &result.files,
            &result.source,
            &result.diagnostics,
            ok,
            extra,
        );
        budget.apply(&mut value);
        println!(
            "{}",
            serde_json::to_string_pretty(&value).expect("result serializes")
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

pub fn command_json_value(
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
        &HashMap::new(),
        source,
        diagnostics,
        ok,
        extra,
    )
}

pub fn command_json_value_in(
    command: &str,
    file: &Path,
    files: &HashMap<String, SourceFile>,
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
    object.insert(
        "schemaVersion".to_owned(),
        json!(lust::diagnostic::SCHEMA_VERSION),
    );
    object.insert(
        "tool".to_owned(),
        json!({ "name": "lust", "version": env!("CARGO_PKG_VERSION") }),
    );
    object.insert("command".to_owned(), json!(command));
    object.insert("input".to_owned(), json!(file.display().to_string()));
    object.insert("ok".to_owned(), json!(ok));
    object.insert("diagnostics".to_owned(), Value::Array(diagnostic_values));
    if matches!(command, "check" | "inspect" | "fix" | "patch") && !source.text.is_empty() {
        object.insert(
            "etag".to_owned(),
            json!(lust::schema::content_etag(&source.text)),
        );
    }
    object.extend(extra);
    Value::Object(object)
}

pub fn print_command_json(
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

pub fn print_human_diagnostics(source: &SourceFile, diagnostics: &[Diagnostic]) {
    print_human_diagnostics_in(&HashMap::new(), source, diagnostics)
}

fn print_human_diagnostics_in(
    files: &HashMap<String, SourceFile>,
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

pub fn exit_for(ok: bool) -> ExitCode {
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
