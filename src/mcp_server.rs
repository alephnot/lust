//! Model Context Protocol server over stdio.
//!
//! Transport: newline-delimited JSON-RPC 2.0 messages on stdin/stdout, per
//! the MCP stdio binding. Nothing but protocol messages may reach stdout, so
//! diagnostics and logging go to stderr.
//!
//! Every tool matches its CLI counterpart's semantics and returns the frozen
//! `schemaVersion: 1` envelope in both serialized text content and
//! `structuredContent`.

#[path = "mcp_protocol.rs"]
mod mcp_protocol;

use crate::cli::driver::{
    apply_library_emit, attach_backend_diagnostics_for_target, compile_file_with_options,
};
use crate::cli::fix::fix_execute;
use crate::cli::output::{command_json_value, command_json_value_in, read_source};
use crate::cli::patch::patch_execute;
use lust::diagnostic::{MCP_PROTOCOL_VERSION, SCHEMA_VERSION, Severity};
use lust::format::format_program;
use lust::fsutil::write_file_atomic;
#[cfg(test)]
use lust::guide::guide_json;
use lust::inspect::{inspect_program, inspection_json_in_filtered};
use lust::manifest::resolve_entry;
use lust::parser::parse_source;
use lust::pipeline::CompileResult;
use lust::target::TargetSpec;
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};

const PROTOCOL_VERSION: &str = MCP_PROTOCOL_VERSION;

pub fn serve() -> ExitCode {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    let mut state = mcp_protocol::McpState::default();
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
        let messages = handle_line_with_state(&line, &mut state);
        for message in messages {
            let serialized = serde_json::to_string(&message).expect("response serializes");
            if writeln!(output, "{}", serialized).is_err() {
                eprintln!("lust mcp: client closed stdout");
                return ExitCode::FAILURE;
            }
        }
        if output.flush().is_err() {
            return ExitCode::FAILURE;
        }
    }
    // EOF on stdin is the standard MCP shutdown signal.
    ExitCode::SUCCESS
}

#[cfg(test)]
fn handle_line(line: &str) -> Option<Value> {
    let mut state = mcp_protocol::McpState::default();
    handle_line_with_state(line, &mut state).into_iter().last()
}

fn handle_line_with_state(line: &str, state: &mut mcp_protocol::McpState) -> Vec<Value> {
    let message: Value = match serde_json::from_str(line) {
        Ok(message) => message,
        Err(error) => {
            return vec![json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32700,
                    "message": format!("parse error: {}", error),
                },
            })];
        }
    };
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id").cloned();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let Some(method) = method else {
        return Vec::new();
    };
    let Some(id) = id else {
        if method == "notifications/cancelled"
            && let Some(req_id) = params.get("requestId")
        {
            state.cancel(req_id);
        }
        return Vec::new();
    };
    let mut outgoing: Vec<Value> = Vec::new();
    let result = if state.take_cancelled(&id) {
        Err((-32800, "request cancelled".to_owned()))
    } else {
        match method {
            "initialize" => Ok(initialize_result(state)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tool_definitions() })),
            "tools/call" => {
                let token = params.pointer("/_meta/progressToken").cloned();
                call_tool(&params, &id, token.as_ref(), state, &mut outgoing)
            }
            "resources/list" => Ok(mcp_protocol::resources_list()),
            "resources/templates/list" => Ok(mcp_protocol::resource_templates_list()),
            "resources/read" => mcp_protocol::resources_read(&params),
            "prompts/list" => Ok(mcp_protocol::prompts_list()),
            "prompts/get" => mcp_protocol::prompts_get(&params),
            "logging/setLevel" => {
                let raw = params.get("level").and_then(Value::as_str).unwrap_or("");
                match mcp_protocol::LogLevel::parse(raw) {
                    Some(level) => {
                        state.log_level = level;
                        if state.log_level <= mcp_protocol::LogLevel::Info {
                            outgoing.push(mcp_protocol::log_notification(
                                mcp_protocol::LogLevel::Info,
                                "lust-mcp",
                                &format!("log level set to {}", level.as_str()),
                            ));
                        }
                        Ok(json!({}))
                    }
                    None => Err((-32602, format!("invalid logging level '{raw}'"))),
                }
            }
            other => Err((-32601, format!("method not found: {}", other))),
        }
    };
    outgoing.push(match result {
        Ok(value) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": value,
        }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }),
    });
    outgoing
}

fn initialize_result(state: &mcp_protocol::McpState) -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "sessionId": state.session_id,
        "capabilities": {
            "tools": {},
            "resources": { "subscribe": false, "listChanged": false },
            "prompts": { "listChanged": false },
            "logging": {},
        },
        "serverInfo": {
            "name": "lust",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": concat!(
            "Lust compiler tools (contract v1.0.0, frozen schemaVersion=1, 25 tools incl. batch). ",
            "Advertises Draft 2020-12 outputSchema and safety annotations on every tool, ",
            "resources (lust://guide/*, lust://diagnostics/*, lust://project/*, lust://file/*), ",
            "prompts (fix-diagnostic, refactor-safe, review-ownership, write-deftest), ",
            "logging/setLevel, notifications/progress, and notifications/cancelled. ",
            "Spans are UTF-8 byte offsets; use maxBytes/cursor on check, inspect, doc, and guide."
        ),
    })
}

fn tool_definitions() -> Value {
    mcp_protocol::enrich_tools(json!([
        {
            "name": "check",
            "description": "Parse, macro-expand, type-check, and rustc-check a Lust file or project (no main required, matching CLI lust check); returns structured LST diagnostics with per-file spans.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file, lust.toml, or project directory" },
                    "target": { "type": "string", "description": "optional Rust target triple (e.g. wasm32-unknown-unknown)" },
                    "member": { "type": "string", "description": "optional [workspace] member name or relative path" },
                    "frontendOnly": { "type": "boolean", "description": "skip rustc validation for lower latency" },
                    "errorsOnly": { "type": "boolean", "description": "omit warnings and notes from diagnostics" },
                    "maxBytes": { "type": "integer", "minimum": 1, "description": "cap serialized JSON output size in bytes" },
                    "cursor": { "type": "integer", "minimum": 0, "description": "starting offset for paginated JSON slices" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "inspect",
            "description": "Emit the resolved multi-file definition/reference graph (or a compact summary/filtered slice): path-based ids, content-hashed persistentId/contentHash, inferred effects, ownershipHints, signatures, types, and spans.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file, lust.toml, or project directory" },
                    "summary": { "type": "boolean", "description": "top-level defs with compact loc and hintCount (omits raw references)" },
                    "noRefs": { "type": "boolean", "description": "omit raw references" },
                    "kind": { "type": "string", "description": "filter definitions by kind" },
                    "fileFilter": { "type": "string", "description": "filter by file path substring" },
                    "symbol": { "type": "string", "description": "filter to id, persistentId, or name" },
                    "callers": { "type": "string", "description": "return definitions calling id, persistentId, or name" },
                    "callees": { "type": "string", "description": "return definitions called by id, persistentId, or name" },
                    "effectsOnly": { "type": "boolean", "description": "return only inferred effects" },
                    "hintsOnly": { "type": "boolean", "description": "return only ownershipHints" },
                    "maxItems": { "type": "integer", "minimum": 0, "description": "cap returned array entries" },
                    "maxBytes": { "type": "integer", "minimum": 1, "description": "cap serialized JSON output size in bytes" },
                    "cursor": { "type": "integer", "minimum": 0, "description": "starting offset for paginated JSON slices" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "expand",
            "description": "Print macro-expanded Lust source, resolving package directories and cross-module pub macros through the project loader (matching CLI lust expand).",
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
                    "target": { "type": "string", "description": "optional Rust target triple" },
                    "lib": { "type": "boolean", "description": "export pub Lust items as pub Rust items" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "build",
            "description": "Build a native binary, linkable Rust library (.rlib when lib=true), or self-contained browser bundle (web=true) through rustc/Cargo.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file, lust.toml, or project directory" },
                    "output": { "type": "string", "description": "optional output artifact path (bundle directory when web=true)" },
                    "target": { "type": "string", "description": "optional Rust target triple" },
                    "member": { "type": "string", "description": "optional [workspace] member name or relative path" },
                    "release": { "type": "boolean", "description": "build with optimizations" },
                    "dev": { "type": "boolean", "description": "force the dev profile, suppressing a manifest release = true pin (conflicts with release)" },
                    "lib": { "type": "boolean", "description": "build a linkable Rust .rlib exporting pub items" },
                    "web": { "type": "boolean", "description": "build a wasm32 browser bundle (implies wasm32-unknown-unknown)" },
                    "locked": { "type": "boolean", "description": "require lust.lock to match exactly without modifying it" },
                    "separate": { "type": "boolean", "description": "link root artifact against cached lust_prelude, lust_runtime, and sibling .rlib crates" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "fix",
            "description": "Apply mechanical and behavior-preserving repairs (including LST3502 redundant-clone removal, or a selected fixId / manual-review fixes) and re-verify the repaired source.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file" },
                    "dryRun": { "type": "boolean", "description": "validate without writing; response includes repairedSource" },
                    "applyReviewed": { "type": "boolean", "description": "also apply manual-review suggestions such as clone insertion" },
                    "fixId": { "type": "string", "description": "apply only the specified fix id" },
                    "hint": { "type": "string", "description": "apply one ownershipHints fixId transactionally" },
                    "function": { "type": "string", "description": "optional owning function id to disambiguate hint" },
                    "allHints": { "type": "boolean", "description": "apply all non-overlapping safe ownership hints transactionally" }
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
                    "dev": { "type": "boolean", "description": "force the dev profile, suppressing a manifest release = true pin (conflicts with release)" },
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
                "(insert-definition/replace-definition/delete-definition using inspect ids), graph-aware rename ",
                "(by id or persistentId, including macros, deftype aliases, variant fields, assoc projections, defextern, lifetimes, and shorthand pattern expansion), ",
                "and structural refactors (convert-to-ref, convert-to-typed-error, extract-function, extract-constant, apply-hint, change-signature, inline-function). ",
                "Edits are validated for overlap and applied atomically across every file they touch ",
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
                    "etag": { "type": "string", "description": "alias for baseSha256 (accepts etag from check/inspect/fix/LSP diagnostics)" },
                    "dryRun": { "type": "boolean", "description": "validate without writing; response includes patchedSource" },
                    "requireClean": { "type": "boolean", "description": "refuse to write when the patched source has errors" },
                    "frontendOnly": { "type": "boolean", "description": "skip rustc validation of the patched source" }
                },
                "required": ["path", "operations"],
            },
        },
        {
            "name": "fmt",
            "description": "Check or atomically apply canonical Lust formatting (preserving comments in every position, with optional byte range).",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust source file" },
                    "write": { "type": "boolean", "description": "write the formatted source atomically instead of only checking" },
                    "range": { "type": "string", "description": "optional UTF-8 byte range START:END (or START..END) to format" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "test",
            "description": "Discover and execute Lust deftest, property-based, and doctest suites in a file or project directory.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to the .lust file or project directory" },
                    "filter": { "type": "string", "description": "optional substring filter for test names" },
                    "target": { "type": "string", "description": "optional Rust target triple" },
                    "member": { "type": "string", "description": "optional [workspace] member name or relative path" },
                    "parallel": { "type": "boolean", "description": "run test files in parallel" },
                    "jobs": { "type": "integer", "minimum": 1, "description": "maximum parallel worker threads" },
                    "snapshot": { "type": "boolean", "description": "verify test stdout against __snapshots__/" },
                    "updateSnapshots": { "type": "boolean", "description": "create or update snapshot files" },
                    "bench": { "type": "boolean", "description": "compile in release mode and measure best-of-N duration" },
                    "benchIters": { "type": "integer", "minimum": 1, "description": "iterations per test file in bench mode" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "new",
            "description": "Scaffold a new Lust project directory (binary, library, or WebGPU browser game template).",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "destination directory for the new project" },
                    "lib": { "type": "boolean", "description": "scaffold a library package instead of a binary" },
                    "webgpu": { "type": "boolean", "description": "scaffold a WebGPU browser game template" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "cache",
            "description": "Inspect (including incrementalDb counts), prune, clear, export, or import Lust's content-addressed build cache.",
            "annotations": { "readOnlyHint": false, "destructiveHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "prune", "clear", "export", "import"], "description": "cache operation" },
                    "bundle": { "type": "string", "description": "bundle path for export or import" },
                    "dir": { "type": "string", "description": "optional override for the cache directory" },
                    "maxEntries": { "type": "integer", "minimum": 0, "description": "maximum entries to retain when action is prune" }
                },
                "required": ["action"],
            },
        },
        {
            "name": "registry",
            "description": "Generate a deterministic local package registry index.json catalog or fetch a static-HTTP/file catalog with offline cache fallback.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["index", "fetch"], "description": "registry operation" },
                    "dir": { "type": "string", "description": "local registry root directory (index) or URL/path (fetch)" },
                    "output": { "type": "string", "description": "optional path to write index.json atomically" }
                },
                "required": ["action", "dir"],
            },
        },
        {
            "name": "map-trace",
            "description": "Remap a runtime panic/stack trace through a generated .lustmap.json source map.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "map": { "type": "string", "description": "path to the .lustmap.json source map" },
                    "trace": { "type": "string", "description": "trace text to remap" }
                },
                "required": ["map", "trace"],
            },
        },
        {
            "name": "guide",
            "description": "Return the versioned machine-readable Lust language guide (or a compact section/lookup slice).",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "section": { "type": "string", "description": "optional top-level section name" },
                    "lookup": { "type": "string", "description": "case-insensitive term lookup" },
                    "maxBytes": { "type": "integer", "minimum": 1, "description": "cap serialized JSON output size in bytes" },
                    "cursor": { "type": "integer", "minimum": 0, "description": "starting offset for paginated JSON slices" }
                },
            },
        },
        {
            "name": "symbol",
            "description": "Look up one symbol by id, persistentId, or name without dumping the full inspect graph.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to file, lust.toml, or project directory" },
                    "query": { "type": "string", "description": "symbol id, persistentId, or name" }
                },
                "required": ["path", "query"],
            },
        },
        {
            "name": "references",
            "description": "Return references targeting a symbol id, persistentId, or name.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to file, lust.toml, or project directory" },
                    "query": { "type": "string", "description": "symbol id, persistentId, or name" }
                },
                "required": ["path", "query"],
            },
        },
        {
            "name": "callers",
            "description": "Return definitions that call the given symbol id, persistentId, or name.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to file, lust.toml, or project directory" },
                    "query": { "type": "string", "description": "symbol id, persistentId, or name" }
                },
                "required": ["path", "query"],
            },
        },
        {
            "name": "callees",
            "description": "Return definitions called by the given symbol id, persistentId, or name.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to file, lust.toml, or project directory" },
                    "query": { "type": "string", "description": "symbol id, persistentId, or name" }
                },
                "required": ["path", "query"],
            },
        },
        {
            "name": "explain",
            "description": "Explain a Lust LSTxxxx diagnostic code or common remapped rustc E-code.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": { "type": "string", "description": "LSTxxxx or rustc E-code (e.g. LST3044, E0382)" }
                },
                "required": ["code"],
            },
        },
        {
            "name": "tree",
            "description": "Inspect the resolved dependency tree for a package or [workspace].",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to package or workspace directory" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "outdated",
            "description": "Report registry dependencies with newer non-yanked versions available.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to package or workspace directory" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "audit",
            "description": "Audit lust.lock integrity, yanked registry packages, and unpinned git HEAD dependencies.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to package or workspace directory" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "doc",
            "description": "Generate deterministic Markdown API documentation from signatures, inferred effects, and doc-comments.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "path to .lust source file or package directory" },
                    "maxBytes": { "type": "integer", "minimum": 1, "description": "cap serialized JSON output size in bytes" },
                    "cursor": { "type": "integer", "minimum": 0, "description": "starting offset for paginated JSON slices" }
                },
                "required": ["path"],
            },
        },
        {
            "name": "batch",
            "description": "Execute multiple MCP tool calls sequentially in one round trip with optional progress notifications and stopOnError semantics.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "calls": {
                        "type": "array",
                        "description": "ordered list of { name, arguments? } tool calls (nested batch is rejected)",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "arguments": { "type": "object" }
                            },
                            "required": ["name"]
                        }
                    },
                    "stopOnError": { "type": "boolean", "description": "stop executing remaining calls after the first tool error (default true)" }
                },
                "required": ["calls"],
            },
        },
    ]))
}

type ToolResult = Result<(Value, bool), (i64, String)>;

fn call_tool(
    params: &Value,
    request_id: &Value,
    progress_token: Option<&Value>,
    state: &mcp_protocol::McpState,
    outgoing: &mut Vec<Value>,
) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "tools/call requires a tool name".to_owned()))?;
    let empty = Map::new();
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => {
            return Err((
                -32602,
                "tools/call \"arguments\" must be an object".to_owned(),
            ));
        }
    };
    if name == "batch" {
        return batch_tool(arguments, request_id, progress_token, state, outgoing);
    }
    if let Some(tok) = progress_token
        && matches!(name, "check" | "build" | "test")
    {
        outgoing.push(mcp_protocol::progress_notification(
            tok,
            0,
            1,
            &format!("starting {name}"),
        ));
    }
    let (mut envelope, ok) = if name == "test"
        && let Some(tok) = progress_token
    {
        test_tool_with_progress(arguments, tok, outgoing)?
    } else {
        dispatch_single_tool(name, arguments)?
    };
    if let Some(obj) = envelope.as_object_mut() {
        obj.entry("sessionId".to_owned())
            .or_insert_with(|| json!(state.session_id));
    }
    if let Some(tok) = progress_token
        && matches!(name, "check" | "build" | "test")
    {
        outgoing.push(mcp_protocol::progress_notification(
            tok,
            1,
            1,
            &format!("finished {name}"),
        ));
    }
    let text = serde_json::to_string(&envelope).expect("envelope serializes");
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": envelope,
        "isError": !ok,
    }))
}

fn batch_tool(
    arguments: &Map<String, Value>,
    request_id: &Value,
    progress_token: Option<&Value>,
    state: &mcp_protocol::McpState,
    outgoing: &mut Vec<Value>,
) -> Result<Value, (i64, String)> {
    let calls = arguments
        .get("calls")
        .and_then(Value::as_array)
        .ok_or((-32602, "batch requires a \"calls\" array".to_owned()))?;
    let stop_on_error = match arguments.get("stopOnError") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err((-32602, "batch \"stopOnError\" must be a boolean".to_owned())),
    };
    let total = calls.len() as u64;
    let mut results = Vec::with_capacity(calls.len());
    let mut all_ok = true;
    for (index, item) in calls.iter().enumerate() {
        if state.is_cancelled(request_id) {
            return Err((-32800, "batch cancelled".to_owned()));
        }
        let Some(call_obj) = item.as_object() else {
            return Err((
                -32602,
                format!("batch calls[{index}] must be an object with \"name\""),
            ));
        };
        let sub_name = call_obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or((
                -32602,
                format!("batch calls[{index}] requires a non-empty \"name\""),
            ))?;
        if sub_name == "batch" {
            return Err((-32602, "nested batch calls are not permitted".to_owned()));
        }
        let empty = Map::new();
        let sub_args = match call_obj.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(m)) => m,
            Some(_) => {
                return Err((
                    -32602,
                    format!("batch calls[{index}].arguments must be an object"),
                ));
            }
        };
        let (env, ok) = dispatch_single_tool(sub_name, sub_args)?;
        results.push(json!({
            "index": index,
            "name": sub_name,
            "ok": ok,
            "isError": !ok,
            "result": env,
        }));
        if let Some(tok) = progress_token {
            outgoing.push(mcp_protocol::progress_notification(
                tok,
                (index + 1) as u64,
                total,
                &format!("completed {sub_name} ({}/{total})", index + 1),
            ));
        }
        if !ok {
            all_ok = false;
            if stop_on_error {
                break;
            }
        }
    }
    let envelope = json!({
        "schemaVersion": SCHEMA_VERSION,
        "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
        "command": "batch",
        "sessionId": state.session_id,
        "ok": all_ok,
        "completed": results.len(),
        "total": calls.len(),
        "results": results,
        "diagnostics": [],
    });
    let text = serde_json::to_string(&envelope).expect("batch envelope serializes");
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": envelope,
        "isError": !all_ok,
    }))
}

fn dispatch_single_tool(name: &str, arguments: &Map<String, Value>) -> ToolResult {
    let pair = match name {
        "check" => check_tool(arguments)?,
        "inspect" => inspect_tool(arguments)?,
        "expand" => expand_tool(arguments)?,
        "emit" => emit_tool(arguments)?,
        "build" => build_tool(arguments)?,
        "fix" => fix_tool(arguments)?,
        "run" => run_tool(arguments)?,
        "patch" => patch_tool(arguments)?,
        "fmt" => fmt_tool(arguments)?,
        "test" => test_tool(arguments)?,
        "new" => new_tool(arguments)?,
        "cache" => cache_tool(arguments)?,
        "registry" => registry_tool(arguments)?,
        "map-trace" => map_trace_tool(arguments)?,
        "guide" => guide_tool(arguments)?,
        "symbol" => inspect_query_tool(arguments, "symbol", true, false, false)?,
        "references" => inspect_query_tool(arguments, "references", false, false, false)?,
        "callers" => inspect_query_tool(arguments, "callers", false, true, false)?,
        "callees" => inspect_query_tool(arguments, "callees", false, false, true)?,
        "explain" => explain_tool(arguments)?,
        "tree" => {
            let path = required_path(arguments)?;
            run_self_json(
                &[
                    "tree".to_owned(),
                    path.display().to_string(),
                    "--json".to_owned(),
                ],
                None,
            )?
        }
        "outdated" => {
            let path = required_path(arguments)?;
            run_self_json(
                &[
                    "outdated".to_owned(),
                    path.display().to_string(),
                    "--json".to_owned(),
                ],
                None,
            )?
        }
        "audit" => {
            let path = required_path(arguments)?;
            run_self_json(
                &[
                    "audit".to_owned(),
                    path.display().to_string(),
                    "--json".to_owned(),
                ],
                None,
            )?
        }
        "doc" => {
            let path = required_path(arguments)?;
            if path.is_file()
                && let Some(mut env) = lust::daemon::try_query_env(&json!({
                    "op": "doc",
                    "path": path.display().to_string(),
                }))
                && env.get("schemaVersion").is_some()
            {
                // CLI parity: lust doc always emits an output field (null
                // unless -o was passed, which MCP never passes).
                if let Some(obj) = env.as_object_mut() {
                    obj.entry("output".to_owned()).or_insert(Value::Null);
                }
                let ok = env.get("ok").and_then(Value::as_bool).unwrap_or(false);
                apply_budget_args(&mut env, arguments, "doc")?;
                return Ok((env, ok));
            }
            let mut args = vec![
                "doc".to_owned(),
                path.display().to_string(),
                "--json".to_owned(),
            ];
            if let Some(limit) = optional_usize(arguments, "maxBytes", "doc")? {
                args.push("--max-bytes".to_owned());
                args.push(limit.to_string());
            }
            if let Some(offset) = optional_usize(arguments, "cursor", "doc")? {
                args.push("--cursor".to_owned());
                args.push(offset.to_string());
            }
            run_self_json(&args, None)?
        }
        other => return Err((-32602, format!("unknown tool: {}", other))),
    };
    Ok(pair)
}

fn required_str<'a>(
    arguments: &'a Map<String, Value>,
    name: &str,
    tool: &str,
) -> Result<&'a str, (i64, String)> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or((
            -32602,
            format!("{} requires a non-empty string \"{}\" argument", tool, name),
        ))
}

fn optional_str<'a>(
    arguments: &'a Map<String, Value>,
    name: &str,
    tool: &str,
) -> Result<Option<&'a str>, (i64, String)> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.is_empty() => Ok(Some(value.as_str())),
        Some(Value::String(_)) => Err((
            -32602,
            format!("{} \"{}\" must be a non-empty string", tool, name),
        )),
        Some(_) => Err((-32602, format!("{} \"{}\" must be a string", tool, name))),
    }
}

fn optional_str_allow_empty<'a>(
    arguments: &'a Map<String, Value>,
    name: &str,
    tool: &str,
) -> Result<Option<&'a str>, (i64, String)> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err((-32602, format!("{} \"{}\" must be a string", tool, name))),
    }
}

fn required_path(arguments: &Map<String, Value>) -> Result<PathBuf, (i64, String)> {
    required_str(arguments, "path", "tool").map(PathBuf::from)
}

fn optional_bool(
    arguments: &Map<String, Value>,
    name: &str,
    tool: &str,
) -> Result<bool, (i64, String)> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err((-32602, format!("{} \"{}\" must be a boolean", tool, name))),
    }
}

fn optional_usize(
    arguments: &Map<String, Value>,
    name: &str,
    tool: &str,
) -> Result<Option<usize>, (i64, String)> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(|n| Some(n as usize)).ok_or((
            -32602,
            format!("{} \"{}\" must be a non-negative integer", tool, name),
        )),
    }
}

fn apply_budget_args(
    envelope: &mut Value,
    arguments: &Map<String, Value>,
    tool: &str,
) -> Result<(), (i64, String)> {
    lust::schema::JsonBudget {
        max_bytes: optional_usize(arguments, "maxBytes", tool)?,
        cursor: optional_usize(arguments, "cursor", tool)?,
    }
    .apply(envelope);
    Ok(())
}

fn optional_target(
    arguments: &Map<String, Value>,
    tool: &str,
) -> Result<Option<TargetSpec>, (i64, String)> {
    let Some(triple) = optional_str(arguments, "target", tool)? else {
        return Ok(None);
    };
    TargetSpec::from_triple(triple)
        .map(Some)
        .map_err(|diag| (-32602, format!("{}: {}", diag.code, diag.message)))
}

fn run_command_with_stdin(
    command: &mut Command,
    stdin_text: Option<&str>,
    label: &str,
) -> Result<Output, (i64, String)> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(input) = stdin_text {
        command.stdin(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|error| (-32603, format!("failed to execute {}: {}", label, error)))?;
        let writer = if input.is_empty() {
            drop(child.stdin.take());
            None
        } else {
            let owned = input.as_bytes().to_vec();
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
                        format!("failed writing stdin to {}: {}", label, error),
                    ));
                }
                Err(_) => {
                    return Err((
                        -32603,
                        format!("stdin writer thread panicked for {}", label),
                    ));
                }
                _ => {}
            }
        }
        waited.map_err(|error| (-32603, format!("failed to wait for {}: {}", label, error)))
    } else {
        // Never inherit the MCP stdio transport's own stdin into subprocesses.
        command.stdin(Stdio::null());
        command
            .output()
            .map_err(|error| (-32603, format!("failed to execute {}: {}", label, error)))
    }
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
    let frontend_only = optional_bool(arguments, "frontendOnly", "check")?;
    let errors_only = optional_bool(arguments, "errorsOnly", "check")?;
    let member = optional_str(arguments, "member", "check")?;
    let target_str = optional_str(arguments, "target", "check")?;
    if member.is_some() || crate::cli::resolve_workspace_members(&file, None).is_some() {
        let mut args = vec!["check".to_owned(), file.display().to_string()];
        if let Some(m) = member {
            args.push("--member".to_owned());
            args.push(m.to_owned());
        }
        if let Some(t) = target_str {
            args.push("--target".to_owned());
            args.push(t.to_owned());
        }
        if frontend_only {
            args.push("--frontend-only".to_owned());
        }
        if errors_only {
            args.push("--errors-only".to_owned());
        }
        if let Some(limit) = optional_usize(arguments, "maxBytes", "check")? {
            args.push("--max-bytes".to_owned());
            args.push(limit.to_string());
        }
        if let Some(offset) = optional_usize(arguments, "cursor", "check")? {
            args.push("--cursor".to_owned());
            args.push(offset.to_string());
        }
        args.push("--json".to_owned());
        return run_self_json(&args, None);
    }
    let target = optional_target(arguments, "check")?;
    if !frontend_only
        && target.is_none()
        && let Some(mut env) = lust::daemon::try_query_env(&json!({
            "op": "check",
            "path": file.display().to_string(),
        }))
        && env.get("schemaVersion").is_some()
    {
        if errors_only && let Some(diags) = env.get_mut("diagnostics").and_then(Value::as_array_mut)
        {
            diags.retain(|d| d["severity"] == "error");
        }
        let ok = env.get("ok").and_then(Value::as_bool).unwrap_or(false);
        apply_budget_args(&mut env, arguments, "check")?;
        return Ok((env, ok));
    }
    // Match CLI `lust check`: skip entrypoint validation so module and library
    // files typecheck cleanly without a main function.
    let mut result = compile_file_with_options(&file, target.as_ref(), false);
    let mut extra = Map::new();
    extra.insert(
        "mode".to_owned(),
        json!(if frontend_only {
            "frontend"
        } else {
            "frontend+rustc"
        }),
    );
    if let Some(spec) = &target
        && let Some(triple) = spec.effective_triple()
    {
        extra.insert("target".to_owned(), json!(triple));
    }
    if !frontend_only {
        attach_backend_diagnostics_for_target(&mut result, target.as_ref());
    }
    if errors_only {
        result
            .diagnostics
            .retain(|d| d.severity == lust::diagnostic::Severity::Error);
    }
    let (mut env, ok) = result_envelope("check", &file, &result, extra);
    apply_budget_args(&mut env, arguments, "check")?;
    Ok((env, ok))
}

fn inspect_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let only_summary_or_full = arguments
        .keys()
        .all(|k| matches!(k.as_str(), "path" | "summary" | "maxBytes" | "cursor"));
    if only_summary_or_full
        && let Some(mut env) = lust::daemon::try_query_env(&json!({
            "op": "inspect",
            "path": file.display().to_string(),
            "summary": optional_bool(arguments, "summary", "inspect")?,
        }))
        && env.get("schemaVersion").is_some()
    {
        let ok = env.get("ok").and_then(Value::as_bool).unwrap_or(false);
        apply_budget_args(&mut env, arguments, "inspect")?;
        return Ok((env, ok));
    }
    let result = compile_file_with_options(&file, None, false);
    let mut extra = Map::new();
    if !result.has_errors()
        && let Some(checked) = &result.checked
    {
        let inspection = inspect_program(&checked.program);
        let max_items = match arguments.get("maxItems") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_u64().ok_or((
                -32602,
                "inspect \"maxItems\" must be a non-negative integer".to_owned(),
            ))? as usize),
        };
        let filter = lust::inspect::InspectFilter {
            summary: optional_bool(arguments, "summary", "inspect")?,
            no_refs: optional_bool(arguments, "noRefs", "inspect")?,
            kind: optional_str(arguments, "kind", "inspect")?.map(str::to_owned),
            file: optional_str(arguments, "fileFilter", "inspect")?.map(str::to_owned),
            symbol: optional_str(arguments, "symbol", "inspect")?.map(str::to_owned),
            callers: optional_str(arguments, "callers", "inspect")?.map(str::to_owned),
            callees: optional_str(arguments, "callees", "inspect")?.map(str::to_owned),
            effects_only: optional_bool(arguments, "effectsOnly", "inspect")?,
            hints_only: optional_bool(arguments, "hintsOnly", "inspect")?,
            max_items,
        };
        let max_bytes = optional_usize(arguments, "maxBytes", "inspect")?;
        let cursor = optional_usize(arguments, "cursor", "inspect")?;
        if filter.is_empty()
            && result.diagnostics.is_empty()
            && (!inspection.definitions.is_empty() || !inspection.references.is_empty())
            && let Some(limit) = max_bytes
        {
            let (mut env, ok) = result_envelope("inspect", &file, &result, Map::new());
            if let Some(obj) = env.as_object_mut() {
                lust::inspect::apply_inspection_budget(
                    obj,
                    &result.files,
                    &result.source,
                    &inspection,
                    limit,
                    cursor,
                );
            }
            return Ok((env, ok));
        }
        let filtered =
            inspection_json_in_filtered(&result.files, &result.source, &inspection, &filter);
        if let Value::Object(graph) = filtered {
            extra.extend(graph);
        }
    }
    let (mut env, ok) = result_envelope("inspect", &file, &result, extra);
    apply_budget_args(&mut env, arguments, "inspect")?;
    Ok((env, ok))
}

fn guide_tool(arguments: &Map<String, Value>) -> ToolResult {
    let section = optional_str(arguments, "section", "guide")?;
    let lookup = optional_str(arguments, "lookup", "guide")?;
    match lust::guide::guide_filtered(section, lookup) {
        Ok(mut value) => {
            apply_budget_args(&mut value, arguments, "guide")?;
            Ok((json!({ "ok": true, "guide": value }), true))
        }
        Err(msg) => Ok((
            json!({
                "schemaVersion": SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "guide",
                "ok": false,
                "diagnostics": [{ "severity": "error", "code": "LST0001", "message": msg }],
            }),
            false,
        )),
    }
}

fn inspect_query_tool(
    arguments: &Map<String, Value>,
    tool: &str,
    no_refs: bool,
    callers: bool,
    callees: bool,
) -> ToolResult {
    let file = required_path(arguments)?;
    let query = required_str(arguments, "query", tool)?;
    if !callers
        && !callees
        && let Some(mut env) = lust::daemon::try_query_env(&json!({
            "op": tool,
            "path": file.display().to_string(),
            "query": query,
        }))
        && env.get("schemaVersion").is_some()
    {
        // Adapt the daemon envelope to exact in-process parity: all four query
        // tools report command "inspect" and strip ownershipHints; references
        // also strips definitions.
        env["command"] = json!("inspect");
        if let Some(obj) = env.as_object_mut() {
            obj.remove("ownershipHints");
            if tool == "references" {
                obj.remove("definitions");
            }
        }
        let ok = env.get("ok").and_then(Value::as_bool).unwrap_or(false);
        apply_budget_args(&mut env, arguments, tool)?;
        return Ok((env, ok));
    }
    let result = compile_file_with_options(&file, None, false);
    let mut extra = Map::new();
    if !result.has_errors()
        && let Some(checked) = &result.checked
    {
        let inspection = inspect_program(&checked.program);
        let filter = lust::inspect::InspectFilter {
            no_refs: no_refs || callers || callees,
            symbol: (!callers && !callees).then(|| query.to_owned()),
            callers: callers.then(|| query.to_owned()),
            callees: callees.then(|| query.to_owned()),
            ..Default::default()
        };
        let mut filtered =
            inspection_json_in_filtered(&result.files, &result.source, &inspection, &filter);
        if let Some(obj) = filtered.as_object_mut() {
            obj.remove("ownershipHints");
            if tool == "references" {
                obj.remove("definitions");
            } else if (callers || callees)
                && let Some(defs) = obj.get("definitions").and_then(Value::as_array)
            {
                let compact: Vec<Value> = defs
                    .iter()
                    .map(|d| {
                        let mut item = serde_json::Map::new();
                        item.insert("id".to_owned(), d["id"].clone());
                        item.insert("kind".to_owned(), d["kind"].clone());
                        if let Some(eff) = d.get("effects") {
                            item.insert("effects".to_owned(), eff.clone());
                        }
                        if let (Some(p), Some(l)) =
                            (d["span"]["path"].as_str(), d["span"]["line"].as_u64())
                        {
                            item.insert("loc".to_owned(), json!(format!("{}:{}", p, l)));
                        }
                        Value::Object(item)
                    })
                    .collect();
                obj.insert("definitions".to_owned(), Value::Array(compact));
            }
            extra.extend(std::mem::take(obj));
        }
    }
    let (mut env, ok) = result_envelope("inspect", &file, &result, extra);
    apply_budget_args(&mut env, arguments, tool)?;
    Ok((env, ok))
}

fn explain_tool(arguments: &Map<String, Value>) -> ToolResult {
    let code = required_str(arguments, "code", "explain")?;
    if let Some(env) = lust::daemon::try_query_env(&json!({ "op": "explain", "code": code }))
        && env.get("schemaVersion").is_some()
    {
        let ok = env.get("ok").and_then(Value::as_bool).unwrap_or(false);
        return Ok((env, ok));
    }
    match lust::diagnostic::explain_code(code) {
        Some(info) => Ok((
            json!({
                "schemaVersion": SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "explain",
                "ok": true,
                "diagnostics": [],
                "explanation": info,
            }),
            true,
        )),
        None => Ok((
            json!({
                "schemaVersion": SCHEMA_VERSION,
                "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                "command": "explain",
                "ok": false,
                "diagnostics": [{ "severity": "error", "code": "LST0001", "message": format!("unknown diagnostic code '{}'", code) }],
            }),
            false,
        )),
    }
}

fn expand_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let (entry, _manifest, mut diagnostics) = resolve_entry(&file);
    let source = if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        lust::source::SourceFile::new(file.display().to_string(), String::new())
    } else {
        match read_source(&entry) {
            Ok(source) => source,
            Err((source, diagnostic)) => {
                diagnostics.push(diagnostic);
                source
            }
        }
    };
    let mut expanded_source = String::new();
    if diagnostics.is_empty() {
        // Use the project loader so cross-module pub macros expand identically
        // to CLI `lust expand` and compilation (parsing once).
        let project = lust::project::load_project(&entry);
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
        command_json_value("expand", &entry, &source, &diagnostics, ok, extra),
        ok,
    ))
}

fn emit_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let library = optional_bool(arguments, "lib", "emit")?;
    let target = optional_target(arguments, "emit")?;
    let mut result = compile_file_with_options(&file, target.as_ref(), false);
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
    let output = optional_str(arguments, "output", "build")?.map(PathBuf::from);
    let release = optional_bool(arguments, "release", "build")?;
    let dev = optional_bool(arguments, "dev", "build")?;
    if release && dev {
        return Err((
            -32602,
            "build: release and dev conflict; pick one profile".to_owned(),
        ));
    }
    let library = optional_bool(arguments, "lib", "build")?;
    let web = optional_bool(arguments, "web", "build")?;
    let locked = optional_bool(arguments, "locked", "build")?;
    let separate = optional_bool(arguments, "separate", "build")?;
    let target_str = optional_str(arguments, "target", "build")?;
    let member = optional_str(arguments, "member", "build")?;
    if web || member.is_some() || crate::cli::resolve_workspace_members(&file, None).is_some() {
        let mut args = vec!["build".to_owned(), file.display().to_string()];
        if web {
            args.push("--web".to_owned());
        }
        if let Some(m) = member {
            args.push("--member".to_owned());
            args.push(m.to_owned());
        }
        if let Some(out) = &output {
            args.push("-o".to_owned());
            args.push(out.display().to_string());
        }
        if let Some(triple) = target_str {
            args.push("--target".to_owned());
            args.push(triple.to_owned());
        }
        if release {
            args.push("--release".to_owned());
        }
        if dev {
            args.push("--dev".to_owned());
        }
        if library {
            args.push("--lib".to_owned());
        }
        if locked {
            args.push("--locked".to_owned());
        }
        if separate {
            args.push("--separate".to_owned());
        }
        args.push("--json".to_owned());
        return run_self_json(&args, None);
    }
    let target = optional_target(arguments, "build")?;
    let (result, binary, generated, used_separate) =
        crate::cli::driver::build_internal_for_target_separate(
            &file,
            output.as_deref(),
            release,
            library,
            target.as_ref(),
            locked,
            separate,
            dev,
        );
    let mut extra = Map::new();
    extra.insert("binary".to_owned(), json!(binary.display().to_string()));
    extra.insert(
        "generatedRust".to_owned(),
        json!(generated.display().to_string()),
    );
    extra.insert("release".to_owned(), json!(release));
    extra.insert("library".to_owned(), json!(library));
    extra.insert("locked".to_owned(), json!(locked));
    if separate {
        extra.insert("separate".to_owned(), json!(used_separate));
    }
    Ok(result_envelope("build", &file, &result, extra))
}

fn fix_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let dry_run = optional_bool(arguments, "dryRun", "fix")?;
    let apply_reviewed = optional_bool(arguments, "applyReviewed", "fix")?;
    let fix_id = optional_str(arguments, "fixId", "fix")?;
    let hint = optional_str(arguments, "hint", "fix")?;
    let function = optional_str(arguments, "function", "fix")?;
    let all_hints = optional_bool(arguments, "allHints", "fix")?;
    if all_hints || hint.is_some() {
        let mut args = vec!["fix".to_owned(), file.display().to_string()];
        if all_hints {
            args.push("--all-hints".to_owned());
        } else if let Some(h) = hint {
            args.push("--hint".to_owned());
            args.push(h.to_owned());
            if let Some(f) = function {
                args.push("--function".to_owned());
                args.push(f.to_owned());
            }
        }
        if dry_run {
            args.push("--dry-run".to_owned());
        }
        args.push("--json".to_owned());
        return run_self_json(&args, None);
    }
    let (envelope, ok, _, _, _) = fix_execute(&file, dry_run, apply_reviewed, fix_id);
    Ok((envelope, ok))
}

fn run_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let release = optional_bool(arguments, "release", "run")?;
    let dev = optional_bool(arguments, "dev", "run")?;
    if release && dev {
        return Err((
            -32602,
            "run: release and dev conflict; pick one profile".to_owned(),
        ));
    }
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
    let stdin_text = optional_str_allow_empty(arguments, "stdin", "run")?;
    let (result, binary, generated, _) = crate::cli::driver::build_internal_for_target_separate(
        &file, None, release, false, None, false, false, dev,
    );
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
    command.args(&program_args);
    let output = run_command_with_stdin(&mut command, stdin_text, &binary.display().to_string())?;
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

fn patch_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file = required_path(arguments)?;
    let Some(operations) = arguments.get("operations") else {
        return Err((-32602, "patch requires an operations array".to_owned()));
    };
    if !operations.is_array() {
        return Err((-32602, "patch \"operations\" must be an array".to_owned()));
    }
    let mut document = Map::new();
    document.insert("schemaVersion".to_owned(), json!(SCHEMA_VERSION));
    document.insert("operations".to_owned(), operations.clone());
    if let Some(hash) = optional_str(arguments, "baseSha256", "patch")?
        .or(optional_str(arguments, "etag", "patch")?)
    {
        document.insert("baseSha256".to_owned(), json!(hash));
    }
    let (envelope, execution) = patch_execute(
        &file,
        &Value::Object(document),
        optional_bool(arguments, "dryRun", "patch")?,
        optional_bool(arguments, "requireClean", "patch")?,
        optional_bool(arguments, "frontendOnly", "patch")?,
    );
    Ok((envelope, execution.envelope_ok))
}

fn fmt_tool(arguments: &Map<String, Value>) -> ToolResult {
    let file: &Path = &required_path(arguments)?;
    let write = optional_bool(arguments, "write", "fmt")?;
    let range = optional_str(arguments, "range", "fmt")?;
    let (source, parsed, mut diagnostics) = match read_source(file) {
        Ok(source) => {
            let parsed = parse_source(&source);
            let diags = parsed.diagnostics.clone();
            (source, Some(parsed), diags)
        }
        Err((source, diagnostic)) => (source, None, vec![diagnostic]),
    };
    let mut formatted = String::new();
    let mut changed = false;
    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
        && let Some(parsed) = parsed
    {
        match crate::cli::format_parsed_source(&source, &parsed, range) {
            Ok(out) => {
                formatted = out;
                changed = formatted != source.text;
                if write {
                    if let Err(error) = write_file_atomic(file, formatted.as_bytes()) {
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
            Err(diag) => diagnostics.push(diag),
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

fn run_self_json(args: &[String], stdin_text: Option<&str>) -> ToolResult {
    let exe = std::env::current_exe().map_err(|error| {
        (
            -32603,
            format!("failed to locate lust executable: {}", error),
        )
    })?;
    let mut cmd = Command::new(exe);
    cmd.args(args);
    let output = run_command_with_stdin(&mut cmd, stdin_text, "lust subprocess")?;
    let parsed: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        (
            -32603,
            format!(
                "invalid JSON from lust subprocess: {} (stderr: {})",
                error,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        )
    })?;
    let ok = parsed
        .get("ok")
        .and_then(Value::as_bool)
        .unwrap_or(output.status.success());
    Ok((parsed, ok))
}

fn parse_progress_line(line: &str, token: &Value) -> Option<Value> {
    let rest = line.strip_prefix("__LUST_PROGRESS__:")?;
    let mut parts = rest.splitn(3, ':');
    let (done_s, total_s, file) = (parts.next()?, parts.next()?, parts.next()?);
    let done = done_s.parse::<u64>().ok()?;
    let total = total_s.parse::<u64>().ok()?;
    Some(mcp_protocol::progress_notification(
        token,
        done,
        total.max(1),
        &format!("tested {file}"),
    ))
}

fn run_self_json_streaming_progress(
    args: &[String],
    token: &Value,
    outgoing: &mut Vec<Value>,
) -> ToolResult {
    use std::io::Read;
    let exe = std::env::current_exe().map_err(|error| {
        (
            -32603,
            format!("failed to locate lust executable: {}", error),
        )
    })?;
    let mut child = Command::new(exe)
        .args(args)
        .env("LUST_TEST_PROGRESS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            (
                -32603,
                format!("failed to execute lust subprocess: {error}"),
            )
        })?;
    let mut stdout_pipe = child.stdout.take();
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let mut other_stderr = String::new();
    if let Some(stderr_pipe) = child.stderr.take() {
        for line in std::io::BufReader::new(stderr_pipe)
            .lines()
            .map_while(Result::ok)
        {
            if let Some(note) = parse_progress_line(&line, token) {
                outgoing.push(note);
                continue;
            }
            if !other_stderr.is_empty() {
                other_stderr.push('\n');
            }
            other_stderr.push_str(&line);
        }
    }
    let status = child.wait().map_err(|error| {
        (
            -32603,
            format!("failed to wait for lust subprocess: {error}"),
        )
    })?;
    let stdout_bytes = stdout_thread
        .join()
        .map_err(|_| (-32603, "stdout reader thread panicked".to_owned()))?;
    let parsed: Value = serde_json::from_slice(&stdout_bytes).map_err(|error| {
        (
            -32603,
            format!(
                "invalid JSON from lust subprocess: {} (stderr: {})",
                error,
                other_stderr.trim()
            ),
        )
    })?;
    let ok = parsed
        .get("ok")
        .and_then(Value::as_bool)
        .unwrap_or(status.success());
    Ok((parsed, ok))
}

fn test_tool(arguments: &Map<String, Value>) -> ToolResult {
    let args = build_test_args(arguments)?;
    run_self_json(&args, None)
}

fn test_tool_with_progress(
    arguments: &Map<String, Value>,
    token: &Value,
    outgoing: &mut Vec<Value>,
) -> ToolResult {
    let args = build_test_args(arguments)?;
    run_self_json_streaming_progress(&args, token, outgoing)
}

fn build_test_args(arguments: &Map<String, Value>) -> Result<Vec<String>, (i64, String)> {
    let path = required_path(arguments)?;
    let mut args = vec!["test".to_owned(), path.display().to_string()];
    if let Some(filter) = optional_str(arguments, "filter", "test")? {
        args.push("--filter".to_owned());
        args.push(filter.to_owned());
    }
    if let Some(target) = optional_str(arguments, "target", "test")? {
        args.push("--target".to_owned());
        args.push(target.to_owned());
    }
    if let Some(member) = optional_str(arguments, "member", "test")? {
        args.push("--member".to_owned());
        args.push(member.to_owned());
    }
    if optional_bool(arguments, "parallel", "test")? {
        args.push("--parallel".to_owned());
    }
    if let Some(raw_jobs) = arguments.get("jobs")
        && !raw_jobs.is_null()
    {
        let jobs = raw_jobs.as_u64().filter(|n| *n >= 1).ok_or((
            -32602,
            "test \"jobs\" must be a positive integer".to_owned(),
        ))?;
        args.push("--jobs".to_owned());
        args.push(jobs.to_string());
    }
    if optional_bool(arguments, "snapshot", "test")? {
        args.push("--snapshot".to_owned());
    }
    if optional_bool(arguments, "updateSnapshots", "test")? {
        args.push("--update-snapshots".to_owned());
    }
    if optional_bool(arguments, "bench", "test")? {
        args.push("--bench".to_owned());
    }
    if let Some(raw_iters) = arguments.get("benchIters")
        && !raw_iters.is_null()
    {
        let iters = raw_iters.as_u64().filter(|n| *n >= 1).ok_or((
            -32602,
            "test \"benchIters\" must be a positive integer".to_owned(),
        ))?;
        args.push("--bench-iters".to_owned());
        args.push(iters.to_string());
    }
    args.push("--json".to_owned());
    Ok(args)
}

fn new_tool(arguments: &Map<String, Value>) -> ToolResult {
    let path = required_path(arguments)?;
    let mut args = vec!["new".to_owned(), path.display().to_string()];
    if optional_bool(arguments, "lib", "new")? {
        args.push("--lib".to_owned());
    }
    if optional_bool(arguments, "webgpu", "new")? {
        args.push("--webgpu".to_owned());
    }
    args.push("--json".to_owned());
    run_self_json(&args, None)
}

fn cache_tool(arguments: &Map<String, Value>) -> ToolResult {
    let action = required_str(arguments, "action", "cache")?;
    let mut args = vec!["cache".to_owned(), action.to_owned()];
    match action {
        "status" | "prune" | "clear" => {}
        "export" | "import" => {
            let bundle = required_str(arguments, "bundle", "cache")?;
            args.push(bundle.to_owned());
        }
        other => return Err((-32602, format!("unknown cache action: {}", other))),
    }
    if let Some(dir) = optional_str(arguments, "dir", "cache")? {
        args.push("--dir".to_owned());
        args.push(dir.to_owned());
    }
    if let Some(raw_max) = arguments.get("maxEntries")
        && !raw_max.is_null()
    {
        let max_entries = raw_max.as_u64().ok_or((
            -32602,
            "cache \"maxEntries\" must be a non-negative integer".to_owned(),
        ))?;
        args.push("--max-entries".to_owned());
        args.push(max_entries.to_string());
    }
    args.push("--json".to_owned());
    run_self_json(&args, None)
}

fn registry_tool(arguments: &Map<String, Value>) -> ToolResult {
    let action = required_str(arguments, "action", "registry")?;
    if !matches!(action, "index" | "fetch") {
        return Err((-32602, format!("unknown registry action: {}", action)));
    }
    let dir = required_str(arguments, "dir", "registry")?;
    let mut args = vec!["registry".to_owned(), action.to_owned(), dir.to_owned()];
    if let Some(output) = optional_str(arguments, "output", "registry")? {
        args.push("-o".to_owned());
        args.push(output.to_owned());
    }
    args.push("--json".to_owned());
    run_self_json(&args, None)
}

fn map_trace_tool(arguments: &Map<String, Value>) -> ToolResult {
    let map = required_str(arguments, "map", "map-trace")?;
    let trace = arguments
        .get("trace")
        .and_then(Value::as_str)
        .ok_or((-32602, "map-trace requires a \"trace\" string".to_owned()))?;
    let args = vec![
        "map-trace".to_owned(),
        "--map".to_owned(),
        map.to_owned(),
        "--json".to_owned(),
    ];
    run_self_json(&args, Some(trace))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_protocol_error_codes_and_arg_validation() {
        assert!(handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());

        let parse_err = handle_line("{bad").unwrap();
        assert_eq!(parse_err["error"]["code"], -32700);

        let method_err =
            handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"unknown/op","params":{}}"#).unwrap();
        assert_eq!(method_err["error"]["code"], -32601);

        let bad_args = handle_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"check","arguments":"nope"}}"#,
        )
        .unwrap();
        assert_eq!(bad_args["error"]["code"], -32602);

        let bad_bool = handle_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"fmt","arguments":{"path":"a.lust","write":"yes"}}}"#,
        )
        .unwrap();
        assert_eq!(bad_bool["error"]["code"], -32602);

        let bad_ops = handle_line(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"patch","arguments":{"path":"a.lust","operations":{}}}}"#,
        )
        .unwrap();
        assert_eq!(bad_ops["error"]["code"], -32602);

        let bad_max = handle_line(
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"cache","arguments":{"action":"prune","maxEntries":-1}}}"#,
        )
        .unwrap();
        assert_eq!(bad_max["error"]["code"], -32602);

        let bad_reg = handle_line(
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"registry","arguments":{"action":"publish","dir":"."}}}"#,
        )
        .unwrap();
        assert_eq!(bad_reg["error"]["code"], -32602);

        let tools = tool_definitions();
        assert_eq!(tools.as_array().unwrap().len(), 25);
        for tool in tools.as_array().unwrap() {
            assert!(
                tool["outputSchema"].is_object(),
                "missing outputSchema on {tool}"
            );
            for flag in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(
                    tool["annotations"][flag].is_boolean(),
                    "missing {flag} on {tool}"
                );
            }
        }
        let mcp_names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        let guide = guide_json();
        let guide_names: Vec<&str> = guide["mcp"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            guide_names, mcp_names,
            "guide.mcp.tools must stay in lockstep with MCP tools/list"
        );
    }

    #[test]
    fn mcp_fmt_writes_atomically_and_expand_accepts_package_dir() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("lust.toml"),
            "[package]\nname = \"mcp_pkg\"\nentry = \"src/main.lust\"\n",
        )
        .unwrap();
        let entry = dir.path().join("src/main.lust");
        std::fs::write(&entry, "(defn   main () unit   (println  \"hi\"))\n").unwrap();

        let exp = expand_tool(
            json!({ "path": dir.path().display().to_string() })
                .as_object()
                .unwrap(),
        )
        .unwrap();
        assert!(exp.1, "{exp:?}");
        assert!(exp.0["expanded"].as_str().unwrap().contains("println"));

        let fmt_res = fmt_tool(
            json!({ "path": entry.display().to_string(), "write": true })
                .as_object()
                .unwrap(),
        )
        .unwrap();
        assert!(fmt_res.1, "{fmt_res:?}");
        assert_eq!(fmt_res.0["written"], true);
        let written = std::fs::read_to_string(&entry).unwrap();
        assert_eq!(written, fmt_res.0["formatted"].as_str().unwrap());
    }

    #[test]
    fn parse_progress_line_builds_mcp_notification() {
        let tok = json!("tok-1");
        let note = parse_progress_line("__LUST_PROGRESS__:2:3:tests/b.lust", &tok).unwrap();
        assert_eq!(note["method"], "notifications/progress");
        assert_eq!(note["params"]["progressToken"], "tok-1");
        assert_eq!(note["params"]["progress"], 2);
        assert_eq!(note["params"]["total"], 3);
        assert_eq!(note["params"]["message"], "tested tests/b.lust");
        assert!(parse_progress_line("plain stderr line", &tok).is_none());
    }
}
