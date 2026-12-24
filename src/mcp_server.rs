//! Model Context Protocol server over stdio.
//!
//! Transport: newline-delimited JSON-RPC 2.0 messages on stdin/stdout, per
//! the MCP stdio binding. Nothing but protocol messages may reach stdout, so
//! diagnostics and logging go to stderr.
//!
//! The server exposes the compiler's agent surface as MCP tools. Every tool
//! returns the same versioned envelope the CLI produces, both as serialized
//! text content and as structuredContent, so MCP clients and shell-driving
//! agents share one contract.

use crate::{
    attach_backend_diagnostics, build_internal, command_json_value, compile_file, patch_execute,
    validate_entrypoint,
};
use parenthium::diagnostic::Severity;
use parenthium::expand::expand_program;
use parenthium::format::{format_program, format_program_with_comments};
use parenthium::guide::guide_json;
use parenthium::inspect::{inspect_program, inspection_json};
use parenthium::parser::parse_source;
use parenthium::source::SourceFile;
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const PROTOCOL_VERSION: &str = "2025-06-18";

pub fn serve() -> ExitCode {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                eprintln!("pth mcp: failed to read stdin: {}", error);
                return ExitCode::FAILURE;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&line) {
            let serialized = serde_json::to_string(&response).expect("response serializes");
            if writeln!(output, "{}", serialized).is_err() {
                eprintln!("pth mcp: client closed stdout");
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
            "name": "parenthium",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": concat!(
            "Parenthium compiler tools. Spans are UTF-8 byte offsets. ",
            "Typical loop: inspect or check a file, apply exact edits with patch ",
            "(include baseSha256 for optimistic concurrency), then read the patch ",
            "response's diagnostics and verificationOk. guide returns the machine-",
            "readable language reference; use it before writing Parenthium syntax."
        ),
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "check",
            "description": "Parse, macro-expand, type-check, and rustc-check a Parenthium file; returns structured PTH diagnostics with byte-precise spans.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .pth source file" },
                    "frontendOnly": { "type": "boolean", "description": "skip rustc validation for lower latency" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "inspect",
            "description": "Emit the resolved definition/reference graph: stable ids, signatures, types, and byte-precise spans. Definition ids are the targets of patch rename/definition operations.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .pth source file" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "expand",
            "description": "Print the macro-expanded Parenthium source.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .pth source file" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "run",
            "description": "Build and execute a Parenthium program in a temporary directory; returns exit code and captured stdout/stderr.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .pth source file" },
                    "release": { "type": "boolean", "description": "build with optimizations" }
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
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .pth source file" },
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
            "description": "Check or apply canonical Parenthium formatting.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .pth source file" },
                    "write": { "type": "boolean", "description": "write the formatted source instead of only checking" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "guide",
            "description": "Return the versioned machine-readable Parenthium language guide: grammar, forms, types, generics, diagnostics contract, and patching rules.",
            "inputSchema": {
                "type": "object",
                "properties": {},
            },
        },
    ])
}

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

    let result = match name {
        "check" => envelope_result(check_tool(arguments)),
        "inspect" => envelope_result(inspect_tool(arguments)),
        "expand" => envelope_result(expand_tool(arguments)),
        "run" => envelope_result(run_tool(arguments)),
        "patch" => envelope_result(patch_tool(arguments)),
        "fmt" => envelope_result(fmt_tool(arguments)),
        "guide" => {
            let guide = guide_json();
            Ok((json!({ "ok": true, "guide": guide }), true))
        }
        other => Err((-32602, format!("unknown tool: {}", other))),
    }?;

    let (envelope, ok) = result;
    let text = serde_json::to_string(&envelope).expect("envelope serializes");
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": envelope,
        "isError": !ok,
    }))
}

type ToolResult = Result<(Value, bool), (i64, String)>;

fn envelope_result(result: Result<(Value, bool), String>) -> ToolResult {
    result.map_err(|message| (-32603, message))
}

fn required_path(arguments: &Map<String, Value>) -> Result<PathBuf, (i64, String)> {
    arguments
        .get("path")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or((
            -32602,
            "tool requires a string \"path\" argument".to_owned(),
        ))
}

fn bool_arg(arguments: &Map<String, Value>, name: &str) -> bool {
    arguments
        .get(name)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn check_tool(arguments: &Map<String, Value>) -> Result<(Value, bool), String> {
    let file = required_path(arguments).map_err(|(_, message)| message)?;
    let frontend_only = bool_arg(arguments, "frontendOnly");
    let mut result = compile_file(&file);
    result.diagnostics.extend(validate_entrypoint(&result));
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
    let ok = !result.has_errors();
    Ok((
        command_json_value(
            "check",
            &file,
            &result.source,
            &result.diagnostics,
            ok,
            extra,
        ),
        ok,
    ))
}

fn inspect_tool(arguments: &Map<String, Value>) -> Result<(Value, bool), String> {
    let file = required_path(arguments).map_err(|(_, message)| message)?;
    let result = compile_file(&file);
    let mut extra = Map::new();
    if !result.has_errors()
        && let Some(checked) = &result.checked
    {
        let inspection = inspect_program(&checked.program);
        if let Value::Object(graph) = inspection_json(&result.source, &inspection) {
            extra.extend(graph);
        }
    }
    let ok = !result.has_errors();
    Ok((
        command_json_value(
            "inspect",
            &file,
            &result.source,
            &result.diagnostics,
            ok,
            extra,
        ),
        ok,
    ))
}

fn expand_tool(arguments: &Map<String, Value>) -> Result<(Value, bool), String> {
    let file = required_path(arguments).map_err(|(_, message)| message)?;
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let source = SourceFile::new(file.display().to_string(), text);
    let parsed = parse_source(&source);
    let mut diagnostics = parsed.diagnostics;
    let mut expanded_source = String::new();
    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        let expansion = expand_program(&parsed.expressions);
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
    let mut extra = Map::new();
    extra.insert("expanded".to_owned(), json!(expanded_source));
    Ok((
        command_json_value("expand", &file, &source, &diagnostics, ok, extra),
        ok,
    ))
}

fn run_tool(arguments: &Map<String, Value>) -> Result<(Value, bool), String> {
    let file = required_path(arguments).map_err(|(_, message)| message)?;
    let release = bool_arg(arguments, "release");
    let (result, binary, generated) = build_internal(&file, None, release);
    let mut extra = Map::new();
    extra.insert("binary".to_owned(), json!(binary.display().to_string()));
    extra.insert(
        "generatedRust".to_owned(),
        json!(generated.display().to_string()),
    );
    if result.has_errors() {
        return Ok((
            command_json_value(
                "run",
                &file,
                &result.source,
                &result.diagnostics,
                false,
                extra,
            ),
            false,
        ));
    }
    match std::process::Command::new(&binary).output() {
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
                command_json_value("run", &file, &result.source, &result.diagnostics, ok, extra),
                ok,
            ))
        }
        Err(error) => Err(format!("failed to execute {}: {}", binary.display(), error)),
    }
}

fn patch_tool(arguments: &Map<String, Value>) -> Result<(Value, bool), String> {
    let file = required_path(arguments).map_err(|(_, message)| message)?;
    let Some(operations) = arguments.get("operations").cloned() else {
        return Err("patch requires an operations array".to_owned());
    };
    let mut document = Map::new();
    document.insert("schemaVersion".to_owned(), json!(1));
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

fn fmt_tool(arguments: &Map<String, Value>) -> Result<(Value, bool), String> {
    let file: &Path = &required_path(arguments).map_err(|(_, message)| message)?;
    let write = bool_arg(arguments, "write");
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let source = SourceFile::new(file.display().to_string(), text);
    let parsed = parse_source(&source);
    let mut diagnostics = parsed.diagnostics;
    let mut formatted = String::new();
    let mut changed = false;
    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        match format_program_with_comments(&parsed.expressions, &parsed.comments, &source) {
            Ok(text) => formatted = text,
            Err(span) => diagnostics.push(
                parenthium::diagnostic::Diagnostic::error(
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
            if let Err(error) = std::fs::write(file, &formatted) {
                diagnostics.push(parenthium::diagnostic::Diagnostic::error(
                    "PTH0001",
                    format!("failed to write formatted source: {}", error),
                    None,
                ));
            }
        } else if format_supported && changed {
            diagnostics.push(
                parenthium::diagnostic::Diagnostic::error(
                    "PTH6001",
                    "file is not in canonical format",
                    None,
                )
                .help("run pth fmt --write"),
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
