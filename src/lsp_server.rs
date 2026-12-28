//! Language Server Protocol (LSP) server over stdio.
//!
//! Built directly on Lust's frozen `compile_project_path_with_overlay`,
//! `inspect_program`, `format_program_with_comments`, and `patch_source`
//! engines with zero external LSP crate dependencies.
//!
//! Transport: Content-Length framed JSON-RPC 2.0 on stdin/stdout.

#[path = "lsp_extras.rs"]
mod lsp_extras;

use crate::cli::driver::attach_backend_diagnostics;
use lust::diagnostic::{Diagnostic, Severity};
use lust::format::format_program_with_comments;
use lust::inspect::{DefinitionInfo, Inspection, inspect_program};
use lust::parser::parse_source;
use lust::patch::{parse_patch_document, patch_source};
use lust::pipeline::{CompileResult, compile_project_path_with_overlay};
use lust::source::{SourceFile, Span};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::SystemTime;

struct CachedCompile {
    revision: u64,
    disk_mtimes: Vec<(PathBuf, Option<SystemTime>)>,
    result: Arc<CompileResult>,
    inspection: Option<Arc<Inspection>>,
}

struct CachedParsed {
    revision: u64,
    source: Arc<SourceFile>,
    parsed: Arc<lust::parser::Parsed>,
    line_starts: Arc<Vec<usize>>,
}

struct LspState {
    session_id: String,
    docs: HashMap<PathBuf, String>,
    revision: u64,
    cache: RefCell<HashMap<(PathBuf, bool), CachedCompile>>,
    parsed_cache: RefCell<HashMap<PathBuf, CachedParsed>>,
    cancelled: std::collections::HashSet<String>,
    codelens_refresh: bool,
    inlay_hint_refresh: bool,
    shutdown_requested: bool,
}

impl Default for LspState {
    fn default() -> Self {
        Self {
            session_id: lust::schema::new_session_id("lsp"),
            docs: HashMap::new(),
            revision: 0,
            cache: RefCell::new(HashMap::new()),
            parsed_cache: RefCell::new(HashMap::new()),
            cancelled: std::collections::HashSet::new(),
            codelens_refresh: false,
            inlay_hint_refresh: false,
            shutdown_requested: false,
        }
    }
}

impl LspState {
    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.cache.borrow_mut().clear();
        self.parsed_cache.borrow_mut().clear();
    }
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

type ParsedEntry = (Arc<SourceFile>, Arc<lust::parser::Parsed>, Arc<Vec<usize>>);

fn parsed_with_lines_for(state: &LspState, path: &Path) -> Option<ParsedEntry> {
    if let Some(entry) = state.parsed_cache.borrow().get(path)
        && entry.revision == state.revision
    {
        return Some((
            Arc::clone(&entry.source),
            Arc::clone(&entry.parsed),
            Arc::clone(&entry.line_starts),
        ));
    }
    let text = doc_text(state, path)?;
    let line_starts = Arc::new(compute_line_starts(&text));
    let source = Arc::new(SourceFile::new(path.display().to_string(), text));
    let parsed = Arc::new(parse_source(&source));
    state.parsed_cache.borrow_mut().insert(
        path.to_path_buf(),
        CachedParsed {
            revision: state.revision,
            source: Arc::clone(&source),
            parsed: Arc::clone(&parsed),
            line_starts: Arc::clone(&line_starts),
        },
    );
    Some((source, parsed, line_starts))
}

fn parsed_for(
    state: &LspState,
    path: &Path,
) -> Option<(Arc<SourceFile>, Arc<lust::parser::Parsed>)> {
    parsed_with_lines_for(state, path).map(|(s, p, _)| (s, p))
}

pub fn serve() -> ExitCode {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut state = LspState::default();

    loop {
        let msg = match read_message(&mut reader) {
            Ok(Some(msg)) => msg,
            Ok(None) => break,
            Err(err) => {
                eprintln!("lust lsp: read error: {}", err);
                return ExitCode::FAILURE;
            }
        };
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        if method == "$/cancelRequest" {
            if let Some(cancel_id) = params.get("id") {
                state.cancelled.insert(lsp_extras::request_key(cancel_id));
            }
            continue;
        }
        if let Some(ref req_id) = id
            && state.cancelled.remove(&lsp_extras::request_key(req_id))
        {
            let _ = write_error(&mut writer, req_id.clone(), -32800, "request cancelled");
            continue;
        }

        match method {
            "initialize" => {
                state.codelens_refresh = params
                    .pointer("/capabilities/workspace/codeLens/refreshSupport")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                state.inlay_hint_refresh = params
                    .pointer("/capabilities/workspace/inlayHint/refreshSupport")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let result = json!({
                    "capabilities": {
                        "textDocumentSync": 2,
                        "hoverProvider": true,
                        "definitionProvider": true,
                        "referencesProvider": true,
                        "documentSymbolProvider": true,
                        "workspaceSymbolProvider": true,
                        "documentFormattingProvider": true,
                        "documentRangeFormattingProvider": true,
                        "diagnosticProvider": {
                            "interFileDependencies": true,
                            "workspaceDiagnostics": true
                        },
                        "completionProvider": { "triggerCharacters": ["(", "/", " "] },
                        "signatureHelpProvider": { "triggerCharacters": ["(", " "] },
                        "codeActionProvider": { "resolveProvider": true },
                        "inlayHintProvider": true,
                        "semanticTokensProvider": {
                            "legend": {
                                "tokenTypes": SEMANTIC_TOKEN_TYPES,
                                "tokenModifiers": SEMANTIC_TOKEN_MODIFIERS
                            },
                            "full": true,
                            "range": true
                        },
                        "documentLinkProvider": { "resolveProvider": false },
                        "executeCommandProvider": {
                            "commands": [
                                "lust.applyAllHints",
                                "lust.applyHint",
                                "lust.explainDiagnostic",
                                "lust.previewPatch"
                            ]
                        },
                        "documentHighlightProvider": true,
                        "foldingRangeProvider": true,
                        "selectionRangeProvider": true,
                        "callHierarchyProvider": true,
                        "typeDefinitionProvider": true,
                        "implementationProvider": true,
                        "linkedEditingRangeProvider": true,
                        "codeLensProvider": { "resolveProvider": false },
                        "renameProvider": { "prepareProvider": true }
                    },
                    "sessionId": state.session_id,
                    "serverInfo": {
                        "name": "lust",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                });
                if let Some(id) = id {
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "initialized" => {}
            "shutdown" => {
                state.shutdown_requested = true;
                if let Some(id) = id {
                    let _ = write_response(&mut writer, id, Value::Null);
                }
            }
            "exit" => {
                return if state.shutdown_requested {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
            "textDocument/didOpen" => {
                if let Some((path, text)) = extract_doc_text(&params) {
                    state.docs.insert(path.clone(), text);
                    state.invalidate();
                    publish_diagnostics(&mut writer, &state, &path, true);
                }
            }
            "textDocument/didChange" => {
                if let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str)
                    && let Some(path) = uri_to_path(uri)
                    && let Some(changes) = params.get("contentChanges").and_then(Value::as_array)
                {
                    let current = state.docs.get(&path).cloned().unwrap_or_default();
                    let updated = apply_content_changes(&current, changes);
                    state.docs.insert(path.clone(), updated);
                    state.invalidate();
                    publish_diagnostics(&mut writer, &state, &path, false);
                }
            }
            "textDocument/didSave" => {
                if let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str)
                    && let Some(path) = uri_to_path(uri)
                {
                    if let Some(text) = params.get("text").and_then(Value::as_str) {
                        state.docs.insert(path.clone(), text.to_owned());
                    } else if let Ok(text) = std::fs::read_to_string(&path) {
                        state.docs.insert(path.clone(), text);
                    }
                    state.invalidate();
                    publish_diagnostics(&mut writer, &state, &path, true);
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str)
                    && let Some(path) = uri_to_path(uri)
                {
                    state.docs.remove(&path);
                    state.invalidate();
                    let _ = write_notification(
                        &mut writer,
                        "textDocument/publishDiagnostics",
                        json!({ "uri": uri, "diagnostics": [] }),
                    );
                }
            }
            "textDocument/formatting" => {
                if let Some(id) = id {
                    let result = handle_formatting(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/rangeFormatting" => {
                if let Some(id) = id {
                    let result = lsp_extras::handle_range_formatting(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/diagnostic" => {
                if let Some(id) = id {
                    let result = lsp_extras::handle_pull_diagnostic(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "workspace/diagnostic" => {
                if let Some(id) = id {
                    let result = lsp_extras::handle_workspace_diagnostic(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/hover" => {
                if let Some(id) = id {
                    let result = handle_hover(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/definition" => {
                if let Some(id) = id {
                    let result = handle_definition(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/references" => {
                if let Some(id) = id {
                    let result = handle_references(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/documentSymbol" => {
                if let Some(id) = id {
                    let result = handle_document_symbols(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "workspace/symbol" => {
                if let Some(id) = id {
                    let result = handle_workspace_symbols(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/completion" => {
                if let Some(id) = id {
                    let result = handle_completion(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/signatureHelp" => {
                if let Some(id) = id {
                    let result = handle_signature_help(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/codeAction" => {
                if let Some(id) = id {
                    let result = handle_code_action_inner(&state, &params, false);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "codeAction/resolve" => {
                if let Some(id) = id {
                    let result = handle_code_action_resolve(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/inlayHint" => {
                if let Some(id) = id {
                    let result = handle_inlay_hints(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/semanticTokens/full" => {
                if let Some(id) = id {
                    let result = handle_semantic_tokens(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/semanticTokens/range" => {
                if let Some(id) = id {
                    let result = handle_semantic_tokens_range(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/documentLink" => {
                if let Some(id) = id {
                    let result = lsp_extras::handle_document_link(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "workspace/executeCommand" => {
                if let Some(id) = id {
                    let (result, mutated) = lsp_extras::handle_execute_command(&mut state, &params);
                    let _ = write_response(&mut writer, id, result);
                    if mutated {
                        lsp_extras::emit_refresh_notifications(&mut writer, &state);
                    }
                }
            }
            "textDocument/prepareRename" => {
                if let Some(id) = id {
                    let result = handle_prepare_rename(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "workspace/didChangeWatchedFiles" => {
                state.invalidate();
                lsp_extras::emit_refresh_notifications(&mut writer, &state);
            }
            "textDocument/documentHighlight" => {
                if let Some(id) = id {
                    let result = handle_document_highlight(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/foldingRange" => {
                if let Some(id) = id {
                    let result = handle_folding_range(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/selectionRange" => {
                if let Some(id) = id {
                    let result = handle_selection_range(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/prepareCallHierarchy" => {
                if let Some(id) = id {
                    let result = handle_prepare_call_hierarchy(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "callHierarchy/incomingCalls" => {
                if let Some(id) = id {
                    let result = handle_incoming_calls(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "callHierarchy/outgoingCalls" => {
                if let Some(id) = id {
                    let result = handle_outgoing_calls(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/typeDefinition" => {
                if let Some(id) = id {
                    let result = handle_type_definition(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/implementation" => {
                if let Some(id) = id {
                    let result = handle_implementation(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/linkedEditingRange" => {
                if let Some(id) = id {
                    let result = handle_linked_editing_range(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/codeLens" => {
                if let Some(id) = id {
                    let result = handle_code_lens(&state, &params);
                    let _ = write_response(&mut writer, id, result);
                }
            }
            "textDocument/rename" => {
                if let Some(id) = id {
                    match handle_rename(&state, &params) {
                        Ok(result) => {
                            let _ = write_response(&mut writer, id, result);
                        }
                        Err((code, message)) => {
                            let _ = write_error(&mut writer, id, code, &message);
                        }
                    }
                }
            }
            _ => {
                if let Some(id) = id {
                    let _ = write_error(
                        &mut writer,
                        id,
                        -32601,
                        &format!("method not found: {}", method),
                    );
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse::<usize>().ok();
        }
    }
    let Some(len) = content_length else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing Content-Length header",
        ));
    };
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok(Some(value))
}

fn write_raw(writer: &mut impl Write, payload: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(payload)?;
    write!(writer, "Content-Length: {}\r\n\r\n", bytes.len())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn write_response(writer: &mut impl Write, id: Value, result: Value) -> io::Result<()> {
    write_raw(
        writer,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

fn write_error(writer: &mut impl Write, id: Value, code: i64, message: &str) -> io::Result<()> {
    write_raw(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    )
}

fn write_notification(writer: &mut impl Write, method: &str, params: Value) -> io::Result<()> {
    write_raw(
        writer,
        &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
    )
}

fn extract_doc_text(params: &Value) -> Option<(PathBuf, String)> {
    let uri = params.pointer("/textDocument/uri")?.as_str()?;
    let text = params.pointer("/textDocument/text")?.as_str()?;
    Some((uri_to_path(uri)?, text.to_owned()))
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let mut out = Vec::with_capacity(rest.len());
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok().map(PathBuf::from)
}

fn path_to_uri(path: &Path) -> String {
    let s = path.display().to_string();
    let mut encoded = String::with_capacity(s.len() + 8);
    encoded.push_str("file://");
    for byte in s.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{:02X}", byte)),
        }
    }
    encoded
}

struct LineIndex<'a> {
    text: &'a str,
    starts: std::borrow::Cow<'a, [usize]>,
}

impl<'a> LineIndex<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            starts: std::borrow::Cow::Owned(compute_line_starts(text)),
        }
    }

    fn from_cached(text: &'a str, starts: &'a [usize]) -> Self {
        Self {
            text,
            starts: std::borrow::Cow::Borrowed(starts),
        }
    }

    fn pos_pair(&self, offset: usize) -> (u64, u64) {
        let clamped = offset.min(self.text.len());
        let line_idx = self
            .starts
            .partition_point(|&s| s <= clamped)
            .saturating_sub(1);
        let col_utf16 = self.text[self.starts[line_idx]..clamped]
            .encode_utf16()
            .count() as u64;
        (line_idx as u64, col_utf16)
    }

    fn pos_json(&self, offset: usize) -> Value {
        let (line, character) = self.pos_pair(offset);
        json!({ "line": line, "character": character })
    }

    fn range_json(&self, span: Span) -> Value {
        json!({
            "start": self.pos_json(span.start),
            "end": self.pos_json(span.end),
        })
    }
}

fn byte_to_lsp_pos(text: &str, byte_offset: usize) -> Value {
    LineIndex::new(text).pos_json(byte_offset)
}

fn lsp_pos_to_byte(text: &str, target_line: u64, target_col_utf16: u64) -> usize {
    let mut line = 0u64;
    let mut col = 0u64;
    for (idx, ch) in text.char_indices() {
        if line == target_line && col >= target_col_utf16 {
            return idx;
        }
        if ch == '\n' {
            if line == target_line {
                return idx;
            }
            line += 1;
            col = 0;
        } else {
            col += ch.len_utf16() as u64;
        }
    }
    text.len()
}

fn span_to_range(text: &str, span: Span) -> Value {
    json!({
        "start": byte_to_lsp_pos(text, span.start),
        "end": byte_to_lsp_pos(text, span.end),
    })
}

fn compile_and_inspect(
    state: &LspState,
    path: &Path,
    with_backend: bool,
) -> (Arc<CompileResult>, Option<Arc<Inspection>>) {
    let key = (path.to_path_buf(), with_backend);
    let mtimes_ok = |cached: &CachedCompile| {
        cached.revision == state.revision
            && cached
                .disk_mtimes
                .iter()
                .all(|(p, prev)| std::fs::metadata(p).and_then(|m| m.modified()).ok() == *prev)
    };
    {
        let cache = state.cache.borrow();
        if let Some(cached) = cache.get(&key).filter(|c| mtimes_ok(c)) {
            return (Arc::clone(&cached.result), cached.inspection.clone());
        }
        if !with_backend
            && let Some(cached) = cache
                .get(&(path.to_path_buf(), true))
                .filter(|c| mtimes_ok(c))
        {
            return (Arc::clone(&cached.result), cached.inspection.clone());
        }
    }
    let overlay = state.docs.get(path).map(|t| (path, t.as_str()));
    let mut result = compile_project_path_with_overlay(path, overlay);
    if with_backend {
        attach_backend_diagnostics(&mut result);
    }
    let disk_mtimes = result
        .files
        .keys()
        .map(PathBuf::from)
        .filter(|p| !state.docs.contains_key(p))
        .map(|p| {
            let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
            (p, mtime)
        })
        .collect();
    let inspection = result
        .checked
        .as_ref()
        .map(|checked| Arc::new(inspect_program(&checked.program)));
    let result = Arc::new(result);
    state.cache.borrow_mut().insert(
        key,
        CachedCompile {
            revision: state.revision,
            disk_mtimes,
            result: Arc::clone(&result),
            inspection: inspection.clone(),
        },
    );
    (result, inspection)
}

fn compile_with_state(state: &LspState, path: &Path, with_backend: bool) -> Arc<CompileResult> {
    compile_and_inspect(state, path, with_backend).0
}

fn text_for<'a>(state: &'a LspState, result: &'a CompileResult, file: &str) -> &'a str {
    if let Some(t) = state.docs.get(Path::new(file)) {
        return t.as_str();
    }
    if let Some(sf) = result.files.get(file) {
        return sf.text.as_str();
    }
    result.source.text.as_str()
}

fn publish_diagnostics(writer: &mut impl Write, state: &LspState, path: &Path, with_backend: bool) {
    let result = compile_with_state(state, path, with_backend);
    let root_key = path.display().to_string();
    let mut by_file: HashMap<String, Vec<Value>> = HashMap::new();
    by_file.entry(root_key.clone()).or_default();
    for diag in &result.diagnostics {
        let diag_file = diag.file.clone().unwrap_or_else(|| root_key.clone());
        let text = text_for(state, &result, &diag_file);
        by_file
            .entry(diag_file)
            .or_default()
            .push(diagnostic_to_lsp(diag, text));
    }
    for (file, diagnostics) in by_file {
        let _ = write_notification(
            writer,
            "textDocument/publishDiagnostics",
            json!({
                "uri": path_to_uri(Path::new(&file)),
                "diagnostics": diagnostics,
            }),
        );
    }
}

fn diagnostic_to_lsp(diag: &Diagnostic, text: &str) -> Value {
    let range = diag
        .span
        .map(|s| span_to_range(text, s))
        .unwrap_or_else(|| {
            json!({
                "start": { "line": 0, "character": 0 },
                "end": { "line": 0, "character": 0 }
            })
        });
    let severity = match diag.severity {
        Severity::Error => 1,
        Severity::Warning => 2,
        Severity::Note => 3,
    };
    let mut out = json!({
        "range": range,
        "severity": severity,
        "code": diag.code,
        "source": "lust",
        "message": diag.message,
    });
    lsp_extras::lsp_diagnostic_extras(diag, text, &mut out);
    out
}

fn doc_text(state: &LspState, path: &Path) -> Option<String> {
    state
        .docs
        .get(path)
        .cloned()
        .or_else(|| std::fs::read_to_string(path).ok())
}

fn handle_formatting(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return Value::Null;
    };
    let Some(path) = uri_to_path(uri) else {
        return Value::Null;
    };
    let Some((source, parsed)) = parsed_for(state, &path) else {
        return Value::Null;
    };
    let text = &source.text;
    if parsed
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error)
    {
        return Value::Null;
    }
    let formatted = format_program_with_comments(&parsed.expressions, &parsed.comments, &source);
    if &formatted == text {
        return json!([]);
    }
    json!([{
        "range": span_to_range(text, Span::new(0, text.len())),
        "newText": formatted,
    }])
}

enum CursorTarget<'a> {
    Ref {
        target_id: Option<&'a str>,
        name: &'a str,
        ty: &'a str,
        kind: &'a str,
        span: Span,
    },
    Def(&'a DefinitionInfo),
}

fn file_matches(entry_file: &str, path: &Path) -> bool {
    entry_file.is_empty() || Path::new(entry_file) == path
}

fn find_target_at<'a>(
    inspection: &'a Inspection,
    path: &Path,
    byte: usize,
) -> Option<CursorTarget<'a>> {
    let best_ref = inspection
        .references
        .iter()
        .filter(|r| file_matches(&r.file, path) && r.span.start <= byte && byte <= r.span.end)
        .min_by_key(|r| r.span.end.saturating_sub(r.span.start));
    if let Some(r) = best_ref {
        return Some(CursorTarget::Ref {
            target_id: r.target.as_deref(),
            name: &r.name,
            ty: &r.ty,
            kind: r.kind,
            span: r.span,
        });
    }
    let best_def = inspection
        .definitions
        .iter()
        .filter_map(|d| {
            if !file_matches(&d.file, path) {
                return None;
            }
            let span = d.name_span.unwrap_or(d.span);
            if span.start <= byte && byte <= span.end {
                Some((span.end.saturating_sub(span.start), d))
            } else {
                None
            }
        })
        .min_by_key(|(len, _)| *len)
        .map(|(_, d)| d);
    best_def.map(CursorTarget::Def)
}

fn inspect_at(
    state: &LspState,
    params: &Value,
) -> Option<(PathBuf, Arc<CompileResult>, Arc<Inspection>, usize)> {
    let uri = params.pointer("/textDocument/uri")?.as_str()?;
    let path = uri_to_path(uri)?;
    let line = params.pointer("/position/line")?.as_u64()?;
    let character = params.pointer("/position/character")?.as_u64()?;
    let text = doc_text(state, &path)?;
    let byte = lsp_pos_to_byte(&text, line, character);
    let (result, inspection) = compile_and_inspect(state, &path, false);
    Some((path, result, inspection?, byte))
}

fn handle_hover(state: &LspState, params: &Value) -> Value {
    let Some((path, result, inspection, byte)) = inspect_at(state, params) else {
        return Value::Null;
    };
    let text = text_for(state, &result, &path.display().to_string());
    let Some(hit) = find_target_at(&inspection, &path, byte) else {
        return Value::Null;
    };
    let (contents, span) = match hit {
        CursorTarget::Def(def) => {
            let sig = def
                .signature
                .as_deref()
                .map(|s| format!(" {}", s))
                .unwrap_or_default();
            (
                format!("```lust\n({} {}{})\n```", def.kind, def.name, sig),
                def.name_span.unwrap_or(def.span),
            )
        }
        CursorTarget::Ref {
            target_id,
            name,
            ty,
            kind,
            span,
        } => {
            let sig = target_id
                .and_then(|id| inspection.definitions.iter().find(|d| d.id == id))
                .and_then(|d| d.signature.as_deref());
            let body = if let Some(sig) = sig {
                format!("```lust\n({} {} {})\n```", kind, name, sig)
            } else if !ty.is_empty() {
                format!("```lust\n{}: {}\n```", name, ty)
            } else {
                format!("```lust\n({} {})\n```", kind, name)
            };
            (body, span)
        }
    };
    json!({
        "contents": { "kind": "markdown", "value": contents },
        "range": span_to_range(text, span),
    })
}

fn handle_definition(state: &LspState, params: &Value) -> Value {
    let Some((path, result, inspection, byte)) = inspect_at(state, params) else {
        return Value::Null;
    };
    let Some(hit) = find_target_at(&inspection, &path, byte) else {
        return Value::Null;
    };
    let def = match hit {
        CursorTarget::Def(d) => d,
        CursorTarget::Ref { target_id, .. } => {
            let Some(id) = target_id else {
                return Value::Null;
            };
            let Some(d) = inspection.definitions.iter().find(|d| d.id == id) else {
                return Value::Null;
            };
            d
        }
    };
    let def_file = if def.file.is_empty() {
        path.display().to_string()
    } else {
        def.file.clone()
    };
    let text = text_for(state, &result, &def_file);
    let span = def.name_span.unwrap_or(def.span);
    json!({
        "uri": path_to_uri(Path::new(&def_file)),
        "range": span_to_range(text, span),
    })
}

fn handle_references(state: &LspState, params: &Value) -> Value {
    let Some((path, result, inspection, byte)) = inspect_at(state, params) else {
        return json!([]);
    };
    let include_decl = params
        .pointer("/context/includeDeclaration")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let Some(hit) = find_target_at(&inspection, &path, byte) else {
        return json!([]);
    };
    let Some(target_id) = (match hit {
        CursorTarget::Def(d) => Some(d.id.as_str()),
        CursorTarget::Ref { target_id, .. } => target_id,
    }) else {
        return json!([]);
    };
    let mut locations = Vec::new();
    let mut indices: HashMap<String, LineIndex<'_>> = HashMap::new();
    let mut push_loc = |file: String, span: Span| {
        let index = indices
            .entry(file.clone())
            .or_insert_with(|| LineIndex::new(text_for(state, &result, &file)));
        locations.push(json!({
            "uri": path_to_uri(Path::new(&file)),
            "range": index.range_json(span),
        }));
    };
    if include_decl && let Some(def) = inspection.definitions.iter().find(|d| d.id == target_id) {
        let file = if def.file.is_empty() {
            path.display().to_string()
        } else {
            def.file.clone()
        };
        push_loc(file, def.name_span.unwrap_or(def.span));
    }
    for r in &inspection.references {
        if r.target.as_deref() == Some(target_id) {
            let file = if r.file.is_empty() {
                path.display().to_string()
            } else {
                r.file.clone()
            };
            push_loc(file, r.span);
        }
    }
    Value::Array(locations)
}

fn handle_document_symbols(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(path) = uri_to_path(uri) else {
        return json!([]);
    };
    let Some(text) = doc_text(state, &path) else {
        return json!([]);
    };
    let (_result, Some(inspection)) = compile_and_inspect(state, &path, false) else {
        return json!([]);
    };
    let line_index = LineIndex::new(&text);
    let mut symbols = Vec::new();
    for def in &inspection.definitions {
        if def.owner.is_some() || !file_matches(&def.file, &path) {
            continue;
        }
        let kind = match def.kind {
            "function" | "test" => 12,
            "struct" => 23,
            "enum" => 10,
            "trait" => 11,
            _ => 13,
        };
        let sel = def.name_span.unwrap_or(def.span);
        symbols.push(json!({
            "name": def.name,
            "detail": def.signature,
            "kind": kind,
            "range": line_index.range_json(def.span),
            "selectionRange": line_index.range_json(sel),
        }));
    }
    Value::Array(symbols)
}

fn is_renameable_kind(kind: &str) -> bool {
    matches!(
        kind,
        "function"
            | "letrec-function"
            | "parameter"
            | "local"
            | "mutable-local"
            | "match-binding"
            | "for-binding"
            | "mutable-for-binding"
            | "struct"
            | "enum"
            | "field"
            | "enum-variant"
            | "trait-method"
            | "trait-assoc-type"
            | "lifetime"
    )
}

fn handle_prepare_rename(state: &LspState, params: &Value) -> Value {
    let Some((path, result, inspection, byte)) = inspect_at(state, params) else {
        return Value::Null;
    };
    let Some(hit) = find_target_at(&inspection, &path, byte) else {
        return Value::Null;
    };
    let (def_kind, placeholder, span) = match hit {
        CursorTarget::Def(d) => (d.kind, d.name.as_str(), d.name_span.unwrap_or(d.span)),
        CursorTarget::Ref {
            target_id,
            name,
            span,
            ..
        } => {
            let Some(id) = target_id else {
                return Value::Null;
            };
            let Some(d) = inspection.definitions.iter().find(|d| d.id == id) else {
                return Value::Null;
            };
            (d.kind, name, span)
        }
    };
    if !is_renameable_kind(def_kind) {
        return Value::Null;
    }
    let text = text_for(state, &result, &path.display().to_string());
    json!({
        "range": span_to_range(text, span),
        "placeholder": placeholder,
    })
}

fn handle_rename(state: &LspState, params: &Value) -> Result<Value, (i64, String)> {
    let new_name = params
        .get("newName")
        .and_then(Value::as_str)
        .ok_or((-32602, "missing newName".to_owned()))?;
    let (path, result, inspection, byte) =
        inspect_at(state, params).ok_or((-32602, "invalid document or position".to_owned()))?;
    let hit = find_target_at(&inspection, &path, byte)
        .ok_or((-32602, "no renameable symbol at position".to_owned()))?;
    let target_id = match hit {
        CursorTarget::Def(d) => d.id.clone(),
        CursorTarget::Ref { target_id, .. } => target_id
            .ok_or((-32602, "symbol at position is not renameable".to_owned()))?
            .to_owned(),
    };
    let doc_json = json!({
        "schemaVersion": 1,
        "operations": [{ "op": "rename", "id": target_id, "newName": new_name }]
    });
    let (doc, parse_diags) = parse_patch_document(&doc_json);
    let Some(doc) = doc else {
        let msg = parse_diags
            .first()
            .map(|d| d.message.clone())
            .unwrap_or_else(|| "invalid rename operation".to_owned());
        return Err((-32602, msg));
    };
    let path_str = path.display().to_string();
    let text = text_for(state, &result, &path_str);
    let outcome = patch_source(&path_str, text, &doc);
    if outcome
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error)
    {
        let msg = outcome
            .diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
            .map(|d| format!("{}: {}", d.code, d.message))
            .unwrap_or_else(|| "rename failed".to_owned());
        return Err((-32000, msg));
    }
    let mut changes: Map<String, Value> = Map::new();
    let mut indices: HashMap<String, LineIndex<'_>> = HashMap::new();
    for edit in &outcome.resolved_edits {
        let edit_file = if edit.file.is_empty() {
            path_str.clone()
        } else {
            edit.file.clone()
        };
        let index = indices
            .entry(edit_file.clone())
            .or_insert_with(|| LineIndex::new(text_for(state, &result, &edit_file)));
        let uri = path_to_uri(Path::new(&edit_file));
        let entry = changes.entry(uri).or_insert_with(|| json!([]));
        if let Some(list) = entry.as_array_mut() {
            list.push(json!({
                "range": index.range_json(Span::new(edit.edit.start, edit.edit.end)),
                "newText": edit.edit.replacement,
            }));
        }
    }
    Ok(json!({ "changes": changes }))
}

const SEMANTIC_TOKEN_TYPES: &[&str] = &[
    "keyword",
    "function",
    "type",
    "variable",
    "parameter",
    "string",
    "number",
    "comment",
    "macro",
];
const SEMANTIC_TOKEN_MODIFIERS: &[&str] = &["declaration", "mutable"];

const LUST_KEYWORDS: &[&str] = &[
    "mod",
    "pub",
    "use",
    "defn",
    "defgen",
    "defasync",
    "defextern",
    "defopaque",
    "defexport",
    "defstruct",
    "defenum",
    "deftype",
    "defconst",
    "deftrait",
    "impl",
    "defmacro",
    "defsyntax",
    "defproc",
    "deftest",
    "effects",
    "let",
    "let*",
    "letrec",
    "define",
    "mut",
    "set!",
    "if",
    "cond",
    "when",
    "unless",
    "case",
    "match",
    "while",
    "for",
    "range",
    "break",
    "continue",
    "return",
    "try",
    "do",
    "fn",
    "move",
    "make",
    "field",
    "ref",
    "mutref",
    "deref",
    "clone",
    "as",
    "vector",
    "at",
    "at-ref",
    "at-mut",
    "push!",
    "pop!",
    "len",
    "fmt",
    "print",
    "println",
    "eprint",
    "eprintln",
    "assert",
    "panic",
    "read-file",
    "read-bytes",
    "write-file",
    "read-dir",
    "run-program",
    "run-program-inherit",
    "mono-time-ms",
    "mono-time-ns",
    "unix-time-ms",
    "sleep-ms",
    "args",
    "exit",
    "env-var",
    "await",
    "block-on",
    "spawn-local",
    "yield",
    "gen-next!",
    "with-context",
    "cfg",
    "cfg-if",
    "repr",
    "derive",
    "dyn",
    "super",
    "assoc",
];

fn apply_content_changes(initial: &str, changes: &[Value]) -> String {
    let mut text = initial.to_owned();
    for change in changes {
        let Some(replacement) = change.get("text").and_then(Value::as_str) else {
            continue;
        };
        if let Some(range) = change.get("range")
            && let (Some(sl), Some(sc), Some(el), Some(ec)) = (
                range.pointer("/start/line").and_then(Value::as_u64),
                range.pointer("/start/character").and_then(Value::as_u64),
                range.pointer("/end/line").and_then(Value::as_u64),
                range.pointer("/end/character").and_then(Value::as_u64),
            )
        {
            let start = lsp_pos_to_byte(&text, sl, sc);
            let end = lsp_pos_to_byte(&text, el, ec).max(start);
            text.replace_range(start..end, replacement);
        } else {
            text = replacement.to_owned();
        }
    }
    text
}

fn completion_prefix(text: &str, byte: usize) -> &str {
    let clamped = byte.min(text.len());
    let start = text[..clamped]
        .rfind(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '"' | ';'))
        .map(|i| {
            let ch = text[i..].chars().next().unwrap();
            i + ch.len_utf8()
        })
        .unwrap_or(0);
    &text[start..clamped]
}

fn handle_completion(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(path) = uri_to_path(uri) else {
        return json!([]);
    };
    let Some(text) = doc_text(state, &path) else {
        return json!([]);
    };
    let line = params
        .pointer("/position/line")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let ch = params
        .pointer("/position/character")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let byte = lsp_pos_to_byte(&text, line, ch);
    let prefix = completion_prefix(&text, byte);

    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();
    for kw in LUST_KEYWORDS {
        if (prefix.is_empty() || kw.starts_with(prefix)) && seen.insert((*kw).to_owned()) {
            items.push(json!({
                "label": kw,
                "kind": 14,
            }));
        }
    }
    if let (_, Some(inspection)) = compile_and_inspect(state, &path, false) {
        for def in &inspection.definitions {
            if !prefix.is_empty() && !def.name.starts_with(prefix) {
                continue;
            }
            if !seen.insert(def.name.clone()) {
                continue;
            }
            let kind = match def.kind {
                "function" | "test" | "letrec-function" => 3,
                "struct" => 22,
                "enum" => 13,
                "trait" => 8,
                "macro" => 15,
                "parameter" | "local" | "mutable-local" => 6,
                "const" => 21,
                _ => 6,
            };
            let mut item = json!({
                "label": def.name,
                "kind": kind,
            });
            if let Some(sig) = &def.signature {
                item["detail"] = json!(sig);
            }
            items.push(item);
        }
    }
    json!({ "isIncomplete": false, "items": items })
}

fn find_enclosing_call(text: &str, byte: usize) -> Option<(String, u64)> {
    let slice = &text[..byte.min(text.len())];
    let bytes = slice.as_bytes();
    let mut depth = 0i32;
    let mut open_pos = None;
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b')' | b']' => depth += 1,
            b'(' | b'[' => {
                if depth == 0 {
                    open_pos = Some(i + 1);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let start = open_pos?;
    let inside = slice[start..].trim_start();
    let mut parts = Vec::new();
    let mut p = 0usize;
    let mut nested = 0i32;
    let mut in_token = false;
    let mut tok_start = 0usize;
    let ibytes = inside.as_bytes();
    while p < ibytes.len() {
        let b = ibytes[p];
        if b == b'(' || b == b'[' {
            if nested == 0 && !in_token {
                tok_start = p;
                in_token = true;
            }
            nested += 1;
        } else if b == b')' || b == b']' {
            nested -= 1;
            if nested == 0 && in_token {
                parts.push(&inside[tok_start..=p]);
                in_token = false;
            }
        } else if b.is_ascii_whitespace() {
            if nested == 0 && in_token {
                parts.push(&inside[tok_start..p]);
                in_token = false;
            }
        } else if nested == 0 && !in_token {
            tok_start = p;
            in_token = true;
        }
        p += 1;
    }
    if in_token && nested == 0 {
        parts.push(&inside[tok_start..]);
    }
    let callee = (*parts.first()?).to_owned();
    let trailing_ws = inside.ends_with(|c: char| c.is_whitespace());
    let arg_count = parts.len().saturating_sub(1);
    let active_param = if arg_count == 0 {
        0
    } else if trailing_ws {
        arg_count as u64
    } else {
        (arg_count - 1) as u64
    };
    Some((callee, active_param))
}

fn handle_signature_help(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return Value::Null;
    };
    let Some(path) = uri_to_path(uri) else {
        return Value::Null;
    };
    let Some(text) = doc_text(state, &path) else {
        return Value::Null;
    };
    let line = params
        .pointer("/position/line")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let ch = params
        .pointer("/position/character")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let byte = lsp_pos_to_byte(&text, line, ch);
    let Some((callee, active_param)) = find_enclosing_call(&text, byte) else {
        return Value::Null;
    };
    let (_result, Some(inspection)) = compile_and_inspect(state, &path, false) else {
        return Value::Null;
    };
    let exact_id = format!("function/{}", callee);
    let def = inspection
        .definitions
        .iter()
        .find(|d| {
            matches!(d.kind, "function" | "trait-method" | "letrec-function") && d.id == exact_id
        })
        .or_else(|| {
            inspection.definitions.iter().find(|d| {
                matches!(d.kind, "function" | "trait-method" | "letrec-function")
                    && d.name == callee
                    && file_matches(&d.file, &path)
            })
        })
        .or_else(|| {
            inspection.definitions.iter().find(|d| {
                matches!(d.kind, "function" | "trait-method" | "letrec-function")
                    && d.name == callee
            })
        });
    let Some(def) = def else {
        return Value::Null;
    };
    let sig_text = def
        .signature
        .as_deref()
        .map(|s| format!("({} {})", def.name, s))
        .unwrap_or_else(|| format!("({})", def.name));
    let param_labels: Vec<Value> = inspection
        .definitions
        .iter()
        .filter(|d| d.kind == "parameter" && d.owner.as_deref() == Some(def.id.as_str()))
        .map(|p| {
            let label = p
                .signature
                .as_deref()
                .map(|t| format!("({} {})", p.name, t))
                .unwrap_or_else(|| p.name.clone());
            json!({ "label": label })
        })
        .collect();
    let clamped_param = if param_labels.is_empty() {
        0
    } else {
        active_param.min((param_labels.len() - 1) as u64)
    };
    json!({
        "signatures": [{
            "label": sig_text,
            "parameters": param_labels,
        }],
        "activeSignature": 0,
        "activeParameter": clamped_param,
    })
}

fn handle_code_action_resolve(state: &LspState, params: &Value) -> Value {
    let mut action = params.clone();
    if action.get("edit").is_some() {
        return action;
    }
    let Some(data) = action.get("data").cloned() else {
        return action;
    };
    let Some(uri) = data.get("uri").and_then(Value::as_str) else {
        return action;
    };
    let key = data
        .get("fixId")
        .or_else(|| data.get("hintId"))
        .and_then(Value::as_str);
    let Some(want_id) = key else {
        return action;
    };
    let lookup_params = json!({
        "textDocument": { "uri": uri },
        "range": data.get("range").cloned().unwrap_or_else(|| json!({})),
    });
    if let Some(actions) = handle_code_action_inner(state, &lookup_params, true).as_array()
        && let Some(matched) = actions.iter().find(|a| {
            a.pointer("/data/fixId").and_then(Value::as_str) == Some(want_id)
                || a.pointer("/data/hintId").and_then(Value::as_str) == Some(want_id)
        })
    {
        if let Some(edit) = matched.get("edit") {
            action["edit"] = edit.clone();
        }
        if let Some(patch_ops) = matched.pointer("/data/patchOps") {
            action["data"]["patchOps"] = patch_ops.clone();
        }
    }
    action
}

fn handle_code_action_inner(state: &LspState, params: &Value, include_edits: bool) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(path) = uri_to_path(uri) else {
        return json!([]);
    };
    let Some(text) = doc_text(state, &path) else {
        return json!([]);
    };
    let req_range = params.get("range").cloned().unwrap_or_else(|| json!({}));
    let req_start = params
        .pointer("/range/start/line")
        .and_then(Value::as_u64)
        .map(|l| {
            let c = params
                .pointer("/range/start/character")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lsp_pos_to_byte(&text, l, c)
        })
        .unwrap_or(0);
    let req_end = params
        .pointer("/range/end/line")
        .and_then(Value::as_u64)
        .map(|l| {
            let c = params
                .pointer("/range/end/character")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lsp_pos_to_byte(&text, l, c)
        })
        .unwrap_or(text.len());
    let path_str = path.display().to_string();
    let (result, inspection) = compile_and_inspect(state, &path, false);
    let line_index = LineIndex::new(&text);
    let mut actions = Vec::new();
    for diag in &result.diagnostics {
        if let Some(span) = diag.span
            && (span.end < req_start || span.start > req_end)
        {
            continue;
        }
        if !diag.file.as_deref().is_none_or(|f| f == path_str) {
            continue;
        }
        for fix in &diag.fixes {
            let diag_range = diag
                .span
                .map(|s| line_index.range_json(s))
                .unwrap_or_else(|| json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } }));
            let severity = match diag.severity {
                Severity::Error => 1,
                Severity::Warning => 2,
                Severity::Note => 3,
            };
            let safety = match fix.safety {
                lust::diagnostic::FixSafety::Mechanical => "mechanical",
                lust::diagnostic::FixSafety::BehaviorPreserving => "behavior-preserving",
                lust::diagnostic::FixSafety::ManualReview => "manual-review",
            };
            let mut action = json!({
                "title": format!("{} ({})", fix.summary, diag.code),
                "kind": "quickfix",
                "diagnostics": [{
                    "range": diag_range,
                    "severity": severity,
                    "code": diag.code,
                    "source": "lust",
                    "message": diag.message,
                }],
                "data": {
                    "uri": uri,
                    "range": req_range,
                    "code": diag.code,
                    "fixId": fix.id,
                    "safety": safety,
                    "cost": lsp_extras::fix_cost_str(fix),
                    "explainUri": format!("lust://diagnostics/{}", diag.code),
                },
            });
            if include_edits {
                let edits: Vec<Value> = fix
                    .edits
                    .iter()
                    .map(|e| {
                        json!({
                            "range": line_index.range_json(Span::new(e.start, e.end)),
                            "newText": e.replacement,
                        })
                    })
                    .collect();
                let patch_ops: Vec<Value> = fix
                    .edits
                    .iter()
                    .map(|e| {
                        json!({
                            "op": "replace",
                            "span": { "startByte": e.start, "endByte": e.end },
                            "text": e.replacement,
                        })
                    })
                    .collect();
                action["edit"] = json!({ "changes": { uri: edits } });
                action["data"]["patchOps"] = Value::Array(patch_ops);
            }
            actions.push(action);
        }
    }
    if let Some(inspection) = inspection.as_ref() {
        for hint in &inspection.ownership_hints {
            if !file_matches(&hint.file, &path) {
                continue;
            }
            if hint.span.end < req_start || hint.span.start > req_end {
                continue;
            }
            let has_edits = hint.kind == "redundant-lifetime" || !hint.edits.is_empty();
            let mut action = json!({
                "title": format!("hint ({}): {}", hint.kind, hint.suggestion),
                "kind": if has_edits { "refactor.rewrite" } else { "refactor" },
                "data": {
                    "uri": uri,
                    "range": req_range,
                    "hintId": hint.fix_id,
                    "hintKind": hint.kind,
                    "functionId": hint.function_id,
                    "safety": if lust::ownership::is_safe_auto_hint_kind(hint.kind) { "behavior-preserving" } else { "manual-review" },
                    "patchOp": hint.fix_id.as_deref().map(|fid| json!({
                        "op": "apply-hint",
                        "fixId": fid,
                        "function": hint.function_id,
                    })),
                },
            });
            if include_edits && has_edits {
                let raw_edits = if hint.kind == "redundant-lifetime" {
                    inspection
                        .definitions
                        .iter()
                        .find(|d| d.id == hint.function_id)
                        .map(|def| {
                            lust::ownership::redundant_lifetime_edits(&text, def.span, &hint.target)
                        })
                        .unwrap_or_default()
                } else {
                    hint.edits.clone()
                };
                if !raw_edits.is_empty() {
                    let edits: Vec<Value> = raw_edits
                        .iter()
                        .map(|e| {
                            json!({
                                "range": line_index.range_json(Span::new(e.start, e.end)),
                                "newText": e.replacement,
                            })
                        })
                        .collect();
                    action["edit"] = json!({ "changes": { uri: edits } });
                }
            }
            actions.push(action);
        }
    }
    Value::Array(actions)
}

fn handle_inlay_hints(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(path) = uri_to_path(uri) else {
        return json!([]);
    };
    let Some(text) = doc_text(state, &path) else {
        return json!([]);
    };
    let req_start = params
        .pointer("/range/start/line")
        .and_then(Value::as_u64)
        .map(|l| lsp_pos_to_byte(&text, l, 0))
        .unwrap_or(0);
    let req_end = params
        .pointer("/range/end/line")
        .and_then(Value::as_u64)
        .map(|l| lsp_pos_to_byte(&text, l + 1, 0))
        .unwrap_or(text.len());
    let (_result, Some(inspection)) = compile_and_inspect(state, &path, false) else {
        return json!([]);
    };
    let line_index = LineIndex::new(&text);
    let mut hints = Vec::new();
    for def in &inspection.definitions {
        if def.kind != "function" || !file_matches(&def.file, &path) {
            continue;
        }
        let name_span = def.name_span.unwrap_or(def.span);
        if name_span.end < req_start || name_span.start > req_end {
            continue;
        }
        if let Some(labels) = inspection.effects.get(&def.id) {
            hints.push(json!({
                "position": line_index.pos_json(name_span.end),
                "label": format!(" [{}]", labels.join(", ")),
                "kind": 1,
            }));
        }
    }
    for hint in &inspection.ownership_hints {
        if !file_matches(&hint.file, &path)
            || hint.span.end < req_start
            || hint.span.start > req_end
        {
            continue;
        }
        hints.push(json!({
            "position": line_index.pos_json(hint.span.end),
            "label": format!(" /* {} */", hint.kind),
            "kind": 2,
        }));
    }
    Value::Array(hints)
}

fn handle_semantic_tokens(state: &LspState, params: &Value) -> Value {
    semantic_tokens_for(state, params, None)
}

fn handle_semantic_tokens_range(state: &LspState, params: &Value) -> Value {
    let range = params
        .pointer("/range/start/line")
        .and_then(Value::as_u64)
        .zip(params.pointer("/range/end/line").and_then(Value::as_u64));
    semantic_tokens_for(state, params, range)
}

fn semantic_tokens_for(state: &LspState, params: &Value, line_range: Option<(u64, u64)>) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!({ "data": [] });
    };
    let Some(path) = uri_to_path(uri) else {
        return json!({ "data": [] });
    };
    let Some((sf, _parsed, starts)) = parsed_with_lines_for(state, &path) else {
        return json!({ "data": [] });
    };
    let text = &sf.text;
    let (tokens, _, comments) = lust::lexer::lex(text);
    let (_result, inspection) = compile_and_inspect(state, &path, false);
    let mut def_kinds: HashMap<(usize, usize), (u32, u32)> = HashMap::new();
    let mut ref_kinds: HashMap<(usize, usize), (u32, u32)> = HashMap::new();
    if let Some(inspection) = inspection.as_ref() {
        for def in &inspection.definitions {
            if !file_matches(&def.file, &path) {
                continue;
            }
            let span = def.name_span.unwrap_or(def.span);
            let (ty, mut mods) = match def.kind {
                "function" | "test" | "letrec-function" | "trait-method" => (1, 1),
                "struct" | "enum" | "trait" | "type-alias" | "trait-assoc-type" => (2, 1),
                "macro" => (8, 1),
                "parameter" => (4, 1),
                "mutable-local" | "mutable-for-binding" => (3, 3),
                _ => (3, 1),
            };
            if def.kind == "const" {
                mods |= 1;
            }
            def_kinds.insert((span.start, span.end), (ty, mods));
        }
        for r in &inspection.references {
            if !file_matches(&r.file, &path) {
                continue;
            }
            let ty = match r.kind {
                "function" | "call" | "trait-method" | "letrec-function" | "fn-value" => 1,
                "type" | "struct" | "enum" | "trait" | "enum-variant" | "trait-assoc-type" => 2,
                "macro" => 8,
                "parameter" => 4,
                _ => 3,
            };
            ref_kinds.insert((r.span.start, r.span.end), (ty, 0));
        }
    }
    let line_index = LineIndex::from_cached(text, &starts);
    let mut raw: Vec<(u64, u64, u64, u32, u32)> = Vec::new();
    for tok in &tokens {
        let (tok_type, tok_mods) = match &tok.kind {
            lust::lexer::TokenKind::String(_) | lust::lexer::TokenKind::Char(_) => (5, 0),
            lust::lexer::TokenKind::Atom(atom) => {
                if atom.bytes().next().is_some_and(|b| b.is_ascii_digit())
                    || (atom.starts_with('-')
                        && atom.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
                {
                    (6, 0)
                } else if let Some(&pair) = def_kinds.get(&(tok.span.start, tok.span.end)) {
                    pair
                } else if let Some(&pair) = ref_kinds.get(&(tok.span.start, tok.span.end)) {
                    pair
                } else if LUST_KEYWORDS.contains(&atom.as_str()) {
                    (0, 0)
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        let slice = &text[tok.span.start..tok.span.end.min(text.len())];
        if slice.contains('\n') {
            continue;
        }
        let (line, col) = line_index.pos_pair(tok.span.start);
        let len_utf16 = slice.encode_utf16().count() as u64;
        if len_utf16 > 0 {
            raw.push((line, col, len_utf16, tok_type, tok_mods));
        }
    }
    for comment in &comments {
        let slice = &text[comment.span.start..comment.span.end.min(text.len())];
        let (line, col) = line_index.pos_pair(comment.span.start);
        let len_utf16 = slice.trim_end_matches(['\r', '\n']).encode_utf16().count() as u64;
        if len_utf16 > 0 {
            raw.push((line, col, len_utf16, 7, 0));
        }
    }
    raw.sort_by_key(|(line, col, _, _, _)| (*line, *col));
    if let Some((start_line, end_line)) = line_range {
        raw.retain(|(line, _, _, _, _)| *line >= start_line && *line <= end_line);
    }
    let mut data: Vec<u64> = Vec::with_capacity(raw.len() * 5);
    let mut prev_line = 0u64;
    let mut prev_col = 0u64;
    for (line, col, len, tok_type, tok_mods) in raw {
        let delta_line = line - prev_line;
        let delta_start = if delta_line == 0 { col - prev_col } else { col };
        data.push(delta_line);
        data.push(delta_start);
        data.push(len);
        data.push(tok_type as u64);
        data.push(tok_mods as u64);
        prev_line = line;
        prev_col = col;
    }
    json!({ "data": data })
}

fn handle_workspace_symbols(state: &LspState, params: &Value) -> Value {
    let query = params
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for path in state.docs.keys() {
        let (result, Some(inspection)) = compile_and_inspect(state, path, false) else {
            continue;
        };
        let mut indices: HashMap<String, LineIndex<'_>> = HashMap::new();
        for def in &inspection.definitions {
            if def.owner.is_some() {
                continue;
            }
            if !query.is_empty() && !def.name.to_ascii_lowercase().contains(&query) {
                continue;
            }
            let file = if def.file.is_empty() {
                path.display().to_string()
            } else {
                def.file.clone()
            };
            if !seen.insert((file.clone(), def.id.clone())) {
                continue;
            }
            let index = indices
                .entry(file.clone())
                .or_insert_with(|| LineIndex::new(text_for(state, &result, &file)));
            let kind = match def.kind {
                "function" | "test" => 12,
                "struct" => 23,
                "enum" => 10,
                "trait" => 11,
                _ => 13,
            };
            out.push(json!({
                "name": def.name,
                "kind": kind,
                "location": {
                    "uri": path_to_uri(Path::new(&file)),
                    "range": index.range_json(def.name_span.unwrap_or(def.span)),
                },
            }));
        }
    }
    Value::Array(out)
}

fn same_file_symbol_spans(
    inspection: &Inspection,
    path: &Path,
    target_id: &str,
) -> Vec<(Span, u8)> {
    let mut spans: Vec<(Span, u8)> = Vec::new();
    if let Some(def) = inspection
        .definitions
        .iter()
        .find(|d| d.id == target_id && file_matches(&d.file, path))
    {
        spans.push((def.name_span.unwrap_or(def.span), 3));
    }
    for r in &inspection.references {
        if r.target.as_deref() == Some(target_id) && file_matches(&r.file, path) {
            spans.push((r.span, if r.kind == "write" { 3 } else { 2 }));
        }
    }
    spans
}

fn handle_document_highlight(state: &LspState, params: &Value) -> Value {
    let Some((path, result, inspection, byte)) = inspect_at(state, params) else {
        return json!([]);
    };
    let Some(hit) = find_target_at(&inspection, &path, byte) else {
        return json!([]);
    };
    let target_id = match hit {
        CursorTarget::Def(def) => def.id.as_str(),
        CursorTarget::Ref {
            target_id: Some(t), ..
        } => t,
        _ => return json!([]),
    };
    let spans = same_file_symbol_spans(&inspection, &path, target_id);
    if spans.is_empty() {
        return json!([]);
    }
    let text = text_for(state, &result, &path.display().to_string());
    let index = LineIndex::new(text);
    Value::Array(
        spans
            .into_iter()
            .map(|(span, kind)| json!({ "range": index.range_json(span), "kind": kind }))
            .collect(),
    )
}

fn handle_folding_range(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(path) = uri_to_path(uri) else {
        return json!([]);
    };
    let Some((sf, parsed, starts)) = parsed_with_lines_for(state, &path) else {
        return json!([]);
    };
    let index = LineIndex::from_cached(&sf.text, &starts);
    let mut ranges = Vec::new();
    fn collect(expr: &lust::ast::Expr, index: &LineIndex<'_>, out: &mut Vec<Value>) {
        if let Some(items) = expr.as_list() {
            let (sl, _) = index.pos_pair(expr.span.start);
            let (el, _) = index.pos_pair(expr.span.end);
            if el > sl {
                out.push(json!({
                    "startLine": sl,
                    "endLine": el,
                    "kind": "region",
                }));
            }
            for item in items {
                collect(item, index, out);
            }
        }
    }
    for expr in &parsed.expressions {
        collect(expr, &index, &mut ranges);
    }
    Value::Array(ranges)
}

fn handle_selection_range(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(path) = uri_to_path(uri) else {
        return json!([]);
    };
    let Some((sf, parsed, starts)) = parsed_with_lines_for(state, &path) else {
        return json!([]);
    };
    let text = &sf.text;
    let positions = params
        .get("positions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let index = LineIndex::from_cached(text, &starts);
    fn collect_chain(expr: &lust::ast::Expr, byte: usize, out: &mut Vec<Span>) {
        if expr.span.start <= byte && byte <= expr.span.end {
            out.push(expr.span);
            if let Some(items) = expr.as_list() {
                for item in items {
                    collect_chain(item, byte, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    for pos in positions {
        let line = pos.get("line").and_then(Value::as_u64).unwrap_or(0);
        let ch = pos.get("character").and_then(Value::as_u64).unwrap_or(0);
        let byte = lsp_pos_to_byte(text, line, ch);
        let mut chain = Vec::new();
        for expr in &parsed.expressions {
            collect_chain(expr, byte, &mut chain);
        }
        chain.dedup();
        let mut node = Value::Null;
        for span in chain {
            let mut cur = json!({ "range": index.range_json(span) });
            if !node.is_null() {
                cur["parent"] = node;
            }
            node = cur;
        }
        if !node.is_null() {
            out.push(node);
        }
    }
    Value::Array(out)
}

fn call_hierarchy_item(def: &DefinitionInfo, file: &str, index: &LineIndex<'_>) -> Value {
    json!({
        "name": def.name,
        "kind": 12,
        "uri": path_to_uri(Path::new(file)),
        "range": index.range_json(def.span),
        "selectionRange": index.range_json(def.name_span.unwrap_or(def.span)),
        "data": { "id": def.id, "path": file },
    })
}

fn handle_prepare_call_hierarchy(state: &LspState, params: &Value) -> Value {
    let Some((path, result, inspection, byte)) = inspect_at(state, params) else {
        return Value::Null;
    };
    let Some(hit) = find_target_at(&inspection, &path, byte) else {
        return Value::Null;
    };
    let target_id = match hit {
        CursorTarget::Def(def) => def.id.as_str(),
        CursorTarget::Ref {
            target_id: Some(t), ..
        } => t,
        _ => return Value::Null,
    };
    let Some(def) = inspection
        .definitions
        .iter()
        .find(|d| d.id == target_id && matches!(d.kind, "function" | "trait-method" | "test"))
    else {
        return Value::Null;
    };
    let file = if def.file.is_empty() {
        path.display().to_string()
    } else {
        def.file.clone()
    };
    let index = LineIndex::new(text_for(state, &result, &file));
    json!([call_hierarchy_item(def, &file, &index)])
}

fn call_hierarchy_edges(state: &LspState, params: &Value, incoming: bool) -> Value {
    let Some(uri) = params.pointer("/item/uri").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(id) = params.pointer("/item/data/id").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(path) = uri_to_path(uri) else {
        return json!([]);
    };
    let (result, Some(inspection)) = compile_and_inspect(state, &path, false) else {
        return json!([]);
    };
    let path_str = path.display().to_string();
    let def_index = inspection.def_index();
    let mut indices: HashMap<String, LineIndex<'_>> = HashMap::new();
    let mut edges: std::collections::BTreeMap<&str, Vec<Value>> = std::collections::BTreeMap::new();
    for r in &inspection.references {
        if r.kind != "call" {
            continue;
        }
        let peer = if incoming {
            if r.target.as_deref() == Some(id) {
                Some(r.owner.as_str())
            } else {
                None
            }
        } else if r.owner == id {
            r.target.as_deref()
        } else {
            None
        };
        let Some(peer_id) = peer else {
            continue;
        };
        let rfile = if r.file.is_empty() {
            path_str.as_str()
        } else {
            r.file.as_str()
        };
        let idx = indices
            .entry(rfile.to_owned())
            .or_insert_with(|| LineIndex::new(text_for(state, &result, rfile)));
        edges
            .entry(peer_id)
            .or_default()
            .push(idx.range_json(r.span));
    }
    let key = if incoming { "from" } else { "to" };
    let mut out = Vec::new();
    for (peer_id, from_ranges) in edges {
        if let Some(&def_idx) = def_index.get(peer_id) {
            let def = &inspection.definitions[def_idx];
            let file = if def.file.is_empty() {
                path_str.as_str()
            } else {
                def.file.as_str()
            };
            let idx = indices
                .entry(file.to_owned())
                .or_insert_with(|| LineIndex::new(text_for(state, &result, file)));
            out.push(json!({
                key: call_hierarchy_item(def, file, idx),
                "fromRanges": from_ranges,
            }));
        }
    }
    Value::Array(out)
}

fn handle_incoming_calls(state: &LspState, params: &Value) -> Value {
    call_hierarchy_edges(state, params, true)
}

fn handle_outgoing_calls(state: &LspState, params: &Value) -> Value {
    call_hierarchy_edges(state, params, false)
}

fn type_head_name(raw: &str) -> &str {
    let mut s = raw.trim();
    loop {
        if let Some(inner) = s
            .strip_prefix("(ref ")
            .or_else(|| s.strip_prefix("(mutref "))
            .or_else(|| s.strip_prefix("(vec "))
            .or_else(|| s.strip_prefix("(rc "))
            .or_else(|| s.strip_prefix("(rc-mut "))
            .or_else(|| s.strip_prefix("(arc "))
            .or_else(|| s.strip_prefix("(arc-mut "))
        {
            s = inner.trim_end_matches(')').trim();
            continue;
        }
        if let Some(inner) = s.strip_prefix('(') {
            return inner
                .split(|c: char| c.is_whitespace() || c == ')')
                .find(|part| !part.is_empty())
                .unwrap_or(s);
        }
        return s;
    }
}

fn handle_type_definition(state: &LspState, params: &Value) -> Value {
    let Some((path, result, inspection, byte)) = inspect_at(state, params) else {
        return Value::Null;
    };
    let Some(hit) = find_target_at(&inspection, &path, byte) else {
        return Value::Null;
    };
    let raw_type = match hit {
        CursorTarget::Def(d) => d.signature.as_deref().unwrap_or(d.name.as_str()),
        CursorTarget::Ref { target_id, ty, .. } => {
            if !ty.is_empty() {
                ty
            } else if let Some(id) = target_id
                && let Some(def) = inspection.definitions.iter().find(|d| d.id == id)
            {
                def.signature.as_deref().unwrap_or("")
            } else {
                ""
            }
        }
    };
    let head = type_head_name(raw_type);
    if head.is_empty() {
        return Value::Null;
    }
    let Some(def) = inspection.definitions.iter().find(|d| {
        matches!(d.kind, "struct" | "enum" | "trait" | "type-alias")
            && (d.name == head || d.id == format!("{}/{head}", d.kind))
    }) else {
        return Value::Null;
    };
    let file = if def.file.is_empty() {
        path.display().to_string()
    } else {
        def.file.clone()
    };
    let text = text_for(state, &result, &file);
    json!({
        "uri": path_to_uri(Path::new(&file)),
        "range": span_to_range(text, def.name_span.unwrap_or(def.span)),
    })
}

fn handle_implementation(state: &LspState, params: &Value) -> Value {
    let Some((path, result, inspection, byte)) = inspect_at(state, params) else {
        return json!([]);
    };
    let Some(hit) = find_target_at(&inspection, &path, byte) else {
        return json!([]);
    };
    let target = match hit {
        CursorTarget::Def(d) => d,
        CursorTarget::Ref {
            target_id: Some(id),
            ..
        } => match inspection.definitions.iter().find(|d| d.id == id) {
            Some(def) => def,
            None => return json!([]),
        },
        _ => return json!([]),
    };
    let mut indices: HashMap<String, LineIndex<'_>> = HashMap::new();
    let mut out = Vec::new();
    for def in &inspection.definitions {
        let matched = match target.kind {
            "trait" => def.kind == "impl-method" && def.id.contains(&format!("/{}/", target.name)),
            "trait-method" => def.kind == "impl-method" && def.name == target.name,
            _ => false,
        };
        if matched {
            let file = if def.file.is_empty() {
                path.display().to_string()
            } else {
                def.file.clone()
            };
            let idx = indices
                .entry(file.clone())
                .or_insert_with(|| LineIndex::new(text_for(state, &result, &file)));
            out.push(json!({
                "uri": path_to_uri(Path::new(&file)),
                "range": idx.range_json(def.name_span.unwrap_or(def.span)),
            }));
        }
    }
    Value::Array(out)
}

fn handle_linked_editing_range(state: &LspState, params: &Value) -> Value {
    let Some((path, result, inspection, byte)) = inspect_at(state, params) else {
        return Value::Null;
    };
    let Some(hit) = find_target_at(&inspection, &path, byte) else {
        return Value::Null;
    };
    let target_id = match hit {
        CursorTarget::Def(def) => def.id.as_str(),
        CursorTarget::Ref {
            target_id: Some(t), ..
        } => t,
        _ => return Value::Null,
    };
    let mut spans: Vec<Span> = same_file_symbol_spans(&inspection, &path, target_id)
        .into_iter()
        .map(|(s, _)| s)
        .collect();
    if spans.is_empty() {
        return Value::Null;
    }
    spans.sort_by_key(|s| (s.start, s.end));
    spans.dedup();
    let index = LineIndex::new(text_for(state, &result, &path.display().to_string()));
    json!({
        "ranges": spans.into_iter().map(|s| index.range_json(s)).collect::<Vec<_>>()
    })
}

fn handle_code_lens(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(path) = uri_to_path(uri) else {
        return json!([]);
    };
    let (result, Some(inspection)) = compile_and_inspect(state, &path, false) else {
        return json!([]);
    };
    let mut callers: HashMap<&str, usize> = HashMap::new();
    for r in &inspection.references {
        if r.kind == "call"
            && let Some(target) = r.target.as_deref()
        {
            *callers.entry(target).or_insert(0) += 1;
        }
    }
    let index = LineIndex::new(text_for(state, &result, &path.display().to_string()));
    let mut lenses = Vec::new();
    for def in &inspection.definitions {
        if def.kind != "function" || def.owner.is_some() || !file_matches(&def.file, &path) {
            continue;
        }
        let eff_text = inspection
            .effects
            .get(&def.id)
            .filter(|e| !e.is_empty())
            .map(|e| e.join(", "))
            .unwrap_or_else(|| "pure".to_owned());
        let n_calls = callers.get(def.id.as_str()).copied().unwrap_or(0);
        lenses.push(json!({
            "range": index.range_json(def.name_span.unwrap_or(def.span)),
            "command": {
                "title": format!("effects: {eff_text} | {n_calls} call(s)"),
                "command": "",
            },
        }));
    }
    Value::Array(lenses)
}
