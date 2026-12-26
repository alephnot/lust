pub mod driver;
pub mod fix;
pub mod output;
pub mod patch;

use self::driver::{
    attach_backend_diagnostics, build_internal, build_internal_with_options, compile_file,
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
use std::path::Path;
use std::process::{Command, ExitCode};

pub fn check_command(file: &Path, json_output: bool, frontend_only: bool) -> ExitCode {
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

pub fn expand_command(file: &Path, json_output: bool) -> ExitCode {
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
        print_command_json("expand", file, &source, &diagnostics, ok, extra);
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
    library: bool,
    json_output: bool,
) -> ExitCode {
    let mut result = compile_file(file);
    if library
        && !result.has_errors()
        && let Some(checked) = &result.checked
    {
        let module_sources: std::collections::HashMap<String, String> = result
            .files
            .iter()
            .map(|(path, source)| (path.clone(), source.text.clone()))
            .collect();
        let mut emitted = lust::codegen::emit_rust_with_options(
            &checked.program,
            &result.source.text,
            &module_sources,
            true,
        );
        if let Some(manifest) = &result.manifest {
            emitted.edition = manifest.build.edition.clone();
        }
        result.rust = Some(emitted);
    }
    let mut extra = Map::new();
    if !result.has_errors()
        && let Some(rust) = &result.rust
    {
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

pub fn build_command(
    file: &Path,
    output: Option<&Path>,
    release: bool,
    library: bool,
    json_output: bool,
) -> ExitCode {
    let (result, binary, generated) = build_internal_with_options(file, output, release, library);
    let mut extra = Map::new();
    extra.insert("binary".to_owned(), json!(binary.display().to_string()));
    extra.insert(
        "generatedRust".to_owned(),
        json!(generated.display().to_string()),
    );
    extra.insert("release".to_owned(), json!(release));
    extra.insert("library".to_owned(), json!(library));
    finish("build", file, &result, json_output, extra)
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

pub fn fmt_command(file: &Path, check: bool, write: bool, json_output: bool) -> ExitCode {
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
        formatted = format_program_with_comments(&parsed.expressions, &parsed.comments, &source);
        changed = formatted != source.text;
        if write {
            if let Err(error) = fs::write(file, &formatted) {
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
