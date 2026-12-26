//! Model Context Protocol server over stdio.
//!
//! Transport: newline-delimited JSON-RPC 2.0 messages on stdin/stdout, per
//! the MCP stdio binding. Nothing but protocol messages may reach stdout, so
//! diagnostics and logging go to stderr.
//!
//! Every tool matches its CLI counterpart's semantics and returns the frozen
//! `schemaVersion: 1` envelope in both serialized text content and
//! `structuredContent`.

use crate::cli::driver::{
    apply_library_emit, attach_backend_diagnostics, build_internal, build_internal_with_options,
    compile_file,
};
use crate::cli::fix::fix_execute;
use crate::cli::output::{command_json_value, command_json_value_in, read_source};
use crate::cli::patch::patch_execute;
use lust::diagnostic::{MCP_PROTOCOL_VERSION, SCHEMA_VERSION, Severity};
use lust::format::{format_program, format_program_with_comments};
use lust::guide::guide_json;
use lust::inspect::{inspect_program, inspection_json_in};
use lust::parser::parse_source;
use lust::pipeline::CompileResult;
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const PROTOCOL_VERSION: &str = MCP_PROTOCOL_VERSION;

pub fn serve() -> ExitCode {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                eprintln!("lust mcp: failed to read stdin: {}", error);
                return ExitCode::FAILURE;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&line) {
            let serialized = serde_json::to_string(&response).expect("response serializes");
            if writeln!(output, "{}", serialized).is_err() {
                eprintln!("lust mcp: client closed stdout");
                return ExitCode::FAILURE;
            }
            if output.flush().is_err() {
                return ExitCode::FAILURE;
            }
        }
    }
    // EOF on stdin is the standard MCP shutdown signal.
    ExitCode::SUCCESS
}

fn handle_line(line: &str) -> Option<Value> {
    let message: Value = match serde_json::from_str(line) {
        Ok(message) => message,
        Err(error) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32700,
                    "message": format!("parse error: {}", error),
                },
            }));
        }
    };
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id").cloned();
    let (Some(method), Some(id)) = (method, id) else {
        // Notifications (no id) and non-request messages need no response.
        return None;
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => Ok(initialize_result()),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => call_tool(&params),
        other => Err((-32601, format!("method not found: {}", other))),
    };
    match result {
        Ok(value) => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": value,
        })),
        Err((code, message)) => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        })),
    }
}

fn initialize_result() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": {
            "tools": {},
        },
        "serverInfo": {
            "name": "lust",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": concat!(
            "Lust compiler tools (v1.0.0, frozen schemaVersion=1). Spans are UTF-8 byte offsets. ",
            "Typical loop: inspect or check a file/project, apply mechanical/behavior-preserving ",
            "fixes with fix or exact edits with patch (include baseSha256 for optimistic concurrency), ",
            "then read diagnostics and verificationOk. Use guide before writing unfamiliar Lust syntax."
        ),
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "check",
            "description": "Parse, macro-expand, type-check, and rustc-check a Lust file or project (no main required, matching CLI lust check); returns structured LST diagnostics with per-file spans.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file, lust.toml, or project directory" },
                    "frontendOnly": { "type": "boolean", "description": "skip rustc validation for lower latency" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "inspect",
            "description": "Emit the resolved multi-file definition/reference graph: stable ids, signatures, types, and byte-precise spans. Definition ids target patch rename and definition operations.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file, lust.toml, or project directory" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "expand",
            "description": "Print macro-expanded Lust source, resolving cross-module pub macros through the project loader (matching CLI lust expand).",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file, lust.toml, or project directory" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "emit",
            "description": "Emit generated Rust source for a Lust file or project (lib=true exports pub items as pub Rust).",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file, lust.toml, or project directory" },
                    "lib": { "type": "boolean", "description": "export pub Lust items as pub Rust items" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "build",
            "description": "Build a native binary or linkable Rust library (.rlib when lib=true) through rustc.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file, lust.toml, or project directory" },
                    "output": { "type": "string", "description": "optional output artifact path" },
                    "release": { "type": "boolean", "description": "build with optimizations" },
                    "lib": { "type": "boolean", "description": "build a linkable Rust .rlib exporting pub items" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "fix",
            "description": "Apply mechanical and behavior-preserving repairs (or a selected fixId / manual-review fixes) and re-verify the repaired source.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file" },
                    "dryRun": { "type": "boolean", "description": "validate without writing; response includes repairedSource" },
                    "applyReviewed": { "type": "boolean", "description": "also apply manual-review suggestions such as clone insertion" },
                    "fixId": { "type": "string", "description": "apply only the specified fix id" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "run",
            "description": "Build and execute a Lust program, capturing exit code and stdout/stderr. Optional args and stdin are forwarded safely without attaching the MCP transport's own stdin.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file, lust.toml, or project directory" },
                    "release": { "type": "boolean", "description": "build with optimizations" },
                    "args": {
                        "type": "array",
                        "description": "command-line arguments forwarded to the program",
                        "items": { "type": "string" }
                    },
                    "stdin": { "type": "string", "description": "optional UTF-8 text piped to the program's stdin" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "patch",
            "description": concat!(
                "Apply a transactional patch to a source file. Operations address the original document: ",
                "span edits (replace/insert/delete with byte positions), definition edits ",
                "(insert-definition/replace-definition/delete-definition using inspect ids), and graph-aware rename. ",
                "Edits are validated for overlap and applied atomically across every file they touch: ",
                "rename follows references into imported modules and rewrites all of them in one transaction ",
                "(rolled back exactly if any write fails). The patched project is recompiled and diagnostics ",
                "are returned. Include baseSha256 from a prior response for optimistic concurrency."
            ),
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file" },
                    "operations": {
                        "type": "array",
                        "description": "patch operations; see the patch tool description and guide",
                        "items": { "type": "object" },
                    },
                    "baseSha256": { "type": "string", "description": "expected sha256 of the current file content" },
                    "dryRun": { "type": "boolean", "description": "validate without writing; response includes patchedSource" },
                    "requireClean": { "type": "boolean", "description": "refuse to write when the patched source has errors" },
                    "frontendOnly": { "type": "boolean", "description": "skip rustc validation of the patched source" }
                },
                "required": ["path", "operations"],
            },
        },
        {
            "name": "fmt",
            "description": "Check or apply canonical Lust formatting (preserving comments in every position).",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file" },
                    "write": { "type": "boolean", "description": "write the formatted source instead of only checking" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "guide",
            "description": "Return the versioned machine-readable Lust language guide, grammar, frozen contract, and diagnostic code registry.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {},
            },
        },
    ])
}

type ToolResult = Result<(Value, bool), (i64, String)>;

fn call_tool(params: &Value) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "tools/call requires a tool name".to_owned()))?;
    let empty = Map::new();
    let arguments = params
        .get("arguments")
        .and_then(Value::as_object)
        .unwrap_or(&empty);

    let (envelope, ok) = match name {
        "check" => check_tool(arguments)?,
        "inspect" => inspect_tool(arguments)?,
        "expand" => expand_tool(arguments)?,
        "emit" => emit_tool(arguments)?,
        "build" => build_tool(arguments)?,
        "fix" => fix_tool(arguments)?,
        "run" => run_tool(arguments)?,
        "patch" => patch_tool(arguments)?,
        "fmt" => fmt_tool(arguments)?,
        "guide" => (json!({ "ok": true, "guide": guide_json() }), true),
        other => return Err((-32602, format!("unknown tool: {}", other))),
    };

    let text = serde_json::to_string(&envelope).expect("envelope serializes");
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": envelope,
        "isError": !ok,
    }))
}

fn required_path(arguments: &Map<String, Value>) -> Result<PathBuf, (i64, String)> {
    arguments
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .ok_or((
            -32602,
            "tool requires a non-empty string \"path\" argument".to_owned(),
        ))
}

fn bool_arg(arguments: &Map<String, Value>, name: &str) -> bool {
    arguments
        .get(name)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn result_envelope(
    command: &str,
    file: &Path,
    result: &CompileResult,
    extra: Map<String, Value>,
) -> (Value, bool) {
    let ok = !result.has_errors();
    (
        command_json_value_in(
            command,
            file,
            &result.files,
            &result.source,
            &result.diagnostics,
            ok,
            extra,
        ),
        ok,
    )
}

fn check_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let frontend_only = bool_arg(arguments, "frontendOnly");
    // Match CLI `lust check`: skip entrypoint validation so module and library
    // files typecheck cleanly without a main function.
    let mut result = compile_file(&file);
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
    Ok(result_envelope("check", &file, &result, extra))
}

fn inspect_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let result = compile_file(&file);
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
    Ok(result_envelope("inspect", &file, &result, extra))
}

fn expand_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let (source, mut diagnostics) = match read_source(&file) {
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
        // Use the project loader so cross-module pub macros expand identically
        // to CLI `lust expand` and compilation.
        let project = lust::project::load_project(&file);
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
    let mut extra = Map::new();
    extra.insert("expanded".to_owned(), json!(expanded_source));
    Ok((
        command_json_value("expand", &file, &source, &diagnostics, ok, extra),
        ok,
    ))
}

fn emit_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let library = bool_arg(arguments, "lib");
    let mut result = compile_file(&file);
    if library {
        apply_library_emit(&mut result);
    }
    let mut extra = Map::new();
    extra.insert("library".to_owned(), json!(library));
    if !result.has_errors()
        && let Some(rust) = &result.rust
    {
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
    Ok(result_envelope("emit", &file, &result, extra))
}

fn build_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let output = arguments
        .get("output")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let release = bool_arg(arguments, "release");
    let library = bool_arg(arguments, "lib");
    let (result, binary, generated) =
        build_internal_with_options(&file, output.as_deref(), release, library);
    let mut extra = Map::new();
    extra.insert("binary".to_owned(), json!(binary.display().to_string()));
    extra.insert(
        "generatedRust".to_owned(),
        json!(generated.display().to_string()),
    );
    extra.insert("release".to_owned(), json!(release));
    extra.insert("library".to_owned(), json!(library));
    Ok(result_envelope("build", &file, &result, extra))
}

fn fix_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let dry_run = bool_arg(arguments, "dryRun");
    let apply_reviewed = bool_arg(arguments, "applyReviewed");
    let fix_id = arguments.get("fixId").and_then(Value::as_str);
    let (envelope, ok, _, _, _) = fix_execute(&file, dry_run, apply_reviewed, fix_id);
    Ok((envelope, ok))
}

fn run_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let release = bool_arg(arguments, "release");
    let program_args: Vec<String> = match arguments.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or((-32602, "run \"args\" entries must be strings".to_owned()))
            })
            .collect::<Result<_, _>>()?,
        Some(_) => {
            return Err((
                -32602,
                "run \"args\" must be an array of strings".to_owned(),
            ));
        }
    };
    let stdin_text = match arguments.get("stdin") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => return Err((-32602, "run \"stdin\" must be a string".to_owned())),
    };
    let (result, binary, generated) = build_internal(&file, None, release);
    let mut extra = Map::new();
    extra.insert("binary".to_owned(), json!(binary.display().to_string()));
    extra.insert(
        "generatedRust".to_owned(),
        json!(generated.display().to_string()),
    );
    if result.has_errors() {
        return Ok(result_envelope("run", &file, &result, extra));
    }
    let mut command = Command::new(&binary);
    command
        .args(&program_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output_result = if let Some(input) = stdin_text {
        command.stdin(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            (
                -32603,
                format!("failed to execute {}: {}", binary.display(), error),
            )
        })?;
        let writer = if input.is_empty() {
            drop(child.stdin.take());
            None
        } else {
            let owned = input.into_bytes();
            child
                .stdin
                .take()
                .map(|mut pipe| std::thread::spawn(move || pipe.write_all(&owned)))
        };
        let waited = child.wait_with_output();
        if let Some(handle) = writer {
            match handle.join() {
                Ok(Err(error)) if error.kind() != std::io::ErrorKind::BrokenPipe => {
                    return Err((
                        -32603,
                        format!("failed writing stdin to {}: {}", binary.display(), error),
                    ));
                }
                Err(_) => {
                    return Err((
                        -32603,
                        format!("stdin writer thread panicked for {}", binary.display()),
                    ));
                }
                _ => {}
            }
        }
        waited
    } else {
        // Never inherit the MCP stdio transport's own stdin into user code.
        command.stdin(Stdio::null());
        command.output()
    };
    match output_result {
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
            let ok = output.status.success();
            Ok((
                command_json_value_in(
                    "run",
                    &file,
                    &result.files,
                    &result.source,
                    &result.diagnostics,
                    ok,
                    extra,
                ),
                ok,
            ))
        }
        Err(error) => Err((
            -32603,
            format!("failed to execute {}: {}", binary.display(), error),
        )),
    }
}

fn patch_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let Some(operations) = arguments.get("operations").cloned() else {
        return Err((-32602, "patch requires an operations array".to_owned()));
    };
    let mut document = Map::new();
    document.insert("schemaVersion".to_owned(), json!(SCHEMA_VERSION));
    document.insert("operations".to_owned(), operations);
    if let Some(hash) = arguments.get("baseSha256").and_then(Value::as_str) {
        document.insert("baseSha256".to_owned(), json!(hash));
    }
    let (envelope, execution) = patch_execute(
        &file,
        &Value::Object(document),
        bool_arg(arguments, "dryRun"),
        bool_arg(arguments, "requireClean"),
        bool_arg(arguments, "frontendOnly"),
    );
    Ok((envelope, execution.envelope_ok))
}

fn fmt_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file: &Path = &required_path(arguments)?;
    let write = bool_arg(arguments, "write");
    let (source, mut diagnostics) = match read_source(file) {
        Ok(source) => {
            let parsed = parse_source(&source);
            (source, parsed.diagnostics)
        }
        Err((source, diagnostic)) => (source, vec![diagnostic]),
    };
    let mut formatted = String::new();
    let mut changed = false;
    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        let parsed = parse_source(&source);
        formatted = format_program_with_comments(&parsed.expressions, &parsed.comments, &source);
        changed = formatted != source.text;
        if write {
            if let Err(error) = std::fs::write(file, &formatted) {
                diagnostics.push(lust::diagnostic::Diagnostic::error(
                    "LST0001",
                    format!("failed to write formatted source: {}", error),
                    None,
                ));
            }
        } else if changed {
            diagnostics.push(
                lust::diagnostic::Diagnostic::error(
                    "LST6001",
                    "file is not in canonical format",
                    None,
                )
                .help("run lust fmt --write"),
            );
        }
    }
    let ok = !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error);
    let mut extra = Map::new();
    extra.insert("changed".to_owned(), json!(changed));
    extra.insert("written".to_owned(), json!(write && changed && ok));
    extra.insert("formatted".to_owned(), json!(formatted));
    Ok((
        command_json_value("fmt", file, &source, &diagnostics, ok, extra),
        ok,
    ))
}
