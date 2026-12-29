use super::*;
use lust::diagnostic::{DiagnosticTag, FixCost, explain_code};
use lust::format::format_range_with_comments;

pub(super) fn request_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

pub(super) fn compute_result_id(revision: u64, items: &[Value]) -> String {
    let encoded = serde_json::to_string(items).unwrap_or_default();
    let hash = lust::patch::sha256_hex(&encoded);
    format!("r{revision}-{}", &hash[..12.min(hash.len())])
}

pub(super) fn emit_refresh_notifications(writer: &mut impl Write, state: &LspState) {
    if state.codelens_refresh {
        let _ = write_notification(writer, "workspace/codeLens/refresh", Value::Null);
    }
    if state.inlay_hint_refresh {
        let _ = write_notification(writer, "workspace/inlayHint/refresh", Value::Null);
    }
}

/// Ask the daemon for frontend diagnostics on a document whose in-memory
/// content matches disk exactly. Returns (root-file items, related-file
/// items, daemonCache hit/miss) or None when the document is dirty, unreadable,
/// or the daemon is unreachable — callers then compile in-process as before.
/// Diagnostics are byte-spanned into the disk content, which equals the
/// editor content precisely because the document is clean.
pub(super) struct DaemonDiags {
    pub items: Vec<Value>,
    pub related: Vec<(String, Value)>,
    pub cache: Option<String>,
}

pub(super) fn daemon_check_diags(
    state: &LspState,
    path: &Path,
    root_key: &str,
) -> Option<DaemonDiags> {
    let disk_text = std::fs::read_to_string(path).ok();
    let matches_disk = match (&disk_text, state.docs.get(path)) {
        (Some(_), None) => true,
        (Some(on_disk), Some(in_mem)) => on_disk == in_mem,
        _ => false,
    };
    if !matches_disk {
        return None;
    }
    let env = lust::daemon::try_query_env(&json!({ "op": "check", "path": root_key }))?;
    let diags = env.get("diagnostics").and_then(Value::as_array)?;
    let cache = env
        .get("daemonCache")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let fallback_text = disk_text.as_deref().unwrap_or("");
    let mut items = Vec::new();
    let mut related = Vec::new();
    for d in diags {
        let diag_file = d
            .get("file")
            .and_then(Value::as_str)
            .unwrap_or(root_key)
            .to_owned();
        let owned_text;
        let text = if diag_file == root_key {
            fallback_text
        } else {
            owned_text = std::fs::read_to_string(&diag_file).unwrap_or_default();
            &owned_text
        };
        let severity = match d.get("severity").and_then(Value::as_str) {
            Some("warning") => 2,
            Some("note") => 3,
            _ => 1,
        };
        let code = d.get("code").and_then(Value::as_str).unwrap_or("LST0001");
        let message = d.get("message").and_then(Value::as_str).unwrap_or("");
        let range = match (
            d.get("startByte").and_then(Value::as_u64),
            d.get("endByte").and_then(Value::as_u64),
        ) {
            (Some(s), Some(e)) => span_to_range(text, Span::new(s as usize, e as usize)),
            _ => json!({
                "start": { "line": 0, "character": 0 },
                "end": { "line": 0, "character": 0 },
            }),
        };
        let lsp_diag = json!({
            "range": range,
            "severity": severity,
            "code": code,
            "codeDescription": { "href": format!("lust://diagnostics/{code}") },
            "source": "lust",
            "message": message,
        });
        if diag_file == root_key {
            items.push(lsp_diag);
        } else {
            related.push((diag_file, lsp_diag));
        }
    }
    Some(DaemonDiags {
        items,
        related,
        cache,
    })
}

pub(super) fn handle_pull_diagnostic(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!({ "kind": "full", "items": [] });
    };
    let Some(path) = uri_to_path(uri) else {
        return json!({ "kind": "full", "items": [] });
    };
    let prev = params.get("previousResultId").and_then(Value::as_str);
    let root_key = path.display().to_string();
    let mut items = Vec::new();
    let mut related = Vec::new();
    let mut daemon_cache: Option<String> = None;
    if let Some(dd) = daemon_check_diags(state, &path, &root_key) {
        daemon_cache = dd.cache;
        items = dd.items;
        related = dd.related;
    } else {
        let result = compile_with_state(state, &path, true);
        for diag in &result.diagnostics {
            let diag_file = diag.file.clone().unwrap_or_else(|| root_key.clone());
            let text = text_for(state, &result, &diag_file);
            if diag_file == root_key {
                items.push(diagnostic_to_lsp(diag, text));
            } else {
                related.push((diag_file, diagnostic_to_lsp(diag, text)));
            }
        }
    }
    let result_id = compute_result_id(state.revision, &items);
    if prev == Some(result_id.as_str()) && related.is_empty() {
        return json!({
            "kind": "unchanged",
            "resultId": result_id,
            "sessionId": state.session_id,
        });
    }
    let etag = doc_text(state, &path).map(|t| lust::schema::content_etag(&t));
    let mut report = json!({
        "kind": "full",
        "resultId": result_id,
        "sessionId": state.session_id,
        "items": items,
    });
    if let Some(dc) = daemon_cache {
        report["daemonCache"] = json!(dc);
    }
    if let Some(etag) = etag {
        report["etag"] = json!(etag);
    }
    if !related.is_empty() {
        let mut by_uri: Map<String, Value> = Map::new();
        for (file, d) in related {
            let entry_uri = path_to_uri(Path::new(&file));
            by_uri
                .entry(entry_uri)
                .or_insert_with(|| json!({ "kind": "full", "items": [] }))["items"]
                .as_array_mut()
                .expect("items array")
                .push(d);
        }
        report["relatedDocuments"] = Value::Object(by_uri);
    }
    report
}

pub(super) fn handle_workspace_diagnostic(state: &LspState, params: &Value) -> Value {
    let mut prev_by_uri: HashMap<String, String> = HashMap::new();
    if let Some(list) = params.get("previousResultIds").and_then(Value::as_array) {
        for entry in list {
            if let (Some(u), Some(v)) = (
                entry.get("uri").and_then(Value::as_str),
                entry.get("value").and_then(Value::as_str),
            ) {
                prev_by_uri.insert(u.to_owned(), v.to_owned());
            }
        }
    }
    let mut paths: Vec<PathBuf> = state.docs.keys().cloned().collect();
    paths.sort();
    let mut reports = Vec::with_capacity(paths.len());
    for path in paths {
        let uri = path_to_uri(&path);
        let result = compile_with_state(state, &path, true);
        let root_key = path.display().to_string();
        let items: Vec<Value> = result
            .diagnostics
            .iter()
            .filter(|d| d.file.as_deref().is_none_or(|f| f == root_key))
            .map(|d| {
                let text = text_for(state, &result, &root_key);
                diagnostic_to_lsp(d, text)
            })
            .collect();
        let result_id = compute_result_id(state.revision, &items);
        if prev_by_uri.get(&uri).map(String::as_str) == Some(result_id.as_str()) {
            reports.push(json!({
                "kind": "unchanged",
                "uri": uri,
                "resultId": result_id,
            }));
        } else {
            reports.push(json!({
                "kind": "full",
                "uri": uri,
                "resultId": result_id,
                "items": items,
            }));
        }
    }
    json!({ "items": reports })
}

pub(super) fn handle_range_formatting(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return Value::Null;
    };
    let Some(path) = uri_to_path(uri) else {
        return Value::Null;
    };
    let Some((source, parsed)) = parsed_for(state, &path) else {
        return Value::Null;
    };
    if parsed
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error)
    {
        return Value::Null;
    }
    let text = &source.text;
    let start_byte = params
        .pointer("/range/start/line")
        .and_then(Value::as_u64)
        .map(|l| {
            let c = params
                .pointer("/range/start/character")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lsp_pos_to_byte(text, l, c)
        })
        .unwrap_or(0);
    let end_byte = params
        .pointer("/range/end/line")
        .and_then(Value::as_u64)
        .map(|l| {
            let c = params
                .pointer("/range/end/character")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lsp_pos_to_byte(text, l, c)
        })
        .unwrap_or(text.len());
    let (lo, hi) = (start_byte.min(end_byte), start_byte.max(end_byte));
    let formatted =
        format_range_with_comments(&parsed.expressions, &parsed.comments, &source, lo, hi);
    if &formatted == text {
        return json!([]);
    }
    json!([{
        "range": span_to_range(text, Span::new(0, text.len())),
        "newText": formatted,
    }])
}

pub(super) fn lsp_diagnostic_extras(diag: &Diagnostic, text: &str, out: &mut Value) {
    let tags: Vec<u8> = lust::diagnostic::effective_tags(diag)
        .into_iter()
        .map(|t| match t {
            DiagnosticTag::Unnecessary => 1,
            DiagnosticTag::Deprecated => 2,
        })
        .collect();
    if !tags.is_empty() {
        out["tags"] = json!(tags);
    }
    if let Some(why) = lust::diagnostic::effective_why(diag) {
        out["codeDescription"] = json!({ "href": why });
    }
    let mut related = Vec::new();
    for info in &diag.related_information {
        let target_uri = path_to_uri(Path::new(
            info.file
                .as_deref()
                .unwrap_or(diag.file.as_deref().unwrap_or("")),
        ));
        related.push(json!({
            "location": {
                "uri": target_uri,
                "range": span_to_range(text, info.span),
            },
            "message": info.message,
        }));
    }
    if related.is_empty() && !diag.expansion_stack.is_empty() {
        let doc_uri = path_to_uri(Path::new(diag.file.as_deref().unwrap_or("")));
        for ctx in &diag.expansion_stack {
            related.push(json!({
                "location": {
                    "uri": doc_uri,
                    "range": span_to_range(text, ctx.invocation_span),
                },
                "message": format!("expanded from macro '{}'", ctx.macro_name),
            }));
        }
    }
    if !related.is_empty() {
        out["relatedInformation"] = Value::Array(related);
    }
}

pub(super) fn fix_cost_str(fix: &lust::diagnostic::Fix) -> &'static str {
    match fix
        .cost
        .unwrap_or_else(|| lust::diagnostic::infer_fix_cost(fix.safety, &fix.summary))
    {
        FixCost::Zero => "zero",
        FixCost::Allocation => "allocation",
        FixCost::BehaviorChange => "behavior-change",
    }
}

pub(super) fn handle_document_link(state: &LspState, params: &Value) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) else {
        return json!([]);
    };
    let Some(path) = uri_to_path(uri) else {
        return json!([]);
    };
    let Some((sf, parsed, starts)) = parsed_with_lines_for(state, &path) else {
        return json!([]);
    };
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let index = LineIndex::from_cached(&sf.text, &starts);
    let mut links = Vec::new();
    fn visit(
        expr: &lust::ast::Expr,
        base_dir: &Path,
        index: &LineIndex<'_>,
        links: &mut Vec<Value>,
    ) {
        let Some(items) = expr.as_list() else {
            return;
        };
        match items.first().and_then(lust::ast::Expr::as_symbol) {
            Some("mod") if items.len() >= 2 => {
                if let Some(name) = items[1].as_symbol() {
                    let cand1 = base_dir.join(format!("{name}.lust"));
                    let cand2 = base_dir.join(name).join("mod.lust");
                    let target = if cand1.is_file() {
                        Some(cand1)
                    } else if cand2.is_file() {
                        Some(cand2)
                    } else {
                        None
                    };
                    if let Some(target) = target {
                        links.push(json!({
                            "range": index.range_json(items[1].span),
                            "target": path_to_uri(&target),
                        }));
                    }
                }
            }
            Some("include-str") | Some("include-bytes") if items.len() == 2 => {
                if let lust::ast::ExprKind::String(rel) = &items[1].kind {
                    let target = base_dir.join(rel);
                    if target.is_file() {
                        links.push(json!({
                            "range": index.range_json(items[1].span),
                            "target": path_to_uri(&target),
                        }));
                    }
                }
            }
            _ => {}
        }
        for item in items {
            visit(item, base_dir, index, links);
        }
    }
    for expr in &parsed.expressions {
        visit(expr, base_dir, &index, &mut links);
    }
    Value::Array(links)
}

pub(super) fn handle_execute_command(state: &mut LspState, params: &Value) -> (Value, bool) {
    let command = params.get("command").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    if command == "lust.explainDiagnostic" {
        let Some(code) = args.first().and_then(Value::as_str) else {
            return (
                json!({ "ok": false, "error": "missing diagnostic code" }),
                false,
            );
        };
        if let Some(env) = lust::daemon::try_query_env(&json!({ "op": "explain", "code": code }))
            && env["ok"] == true
            && let Some(info) = env.get("explanation")
        {
            return (json!({ "ok": true, "explanation": info }), false);
        }
        return match explain_code(code) {
            Some(info) => (json!({ "ok": true, "explanation": info }), false),
            None => (
                json!({ "ok": false, "error": format!("unknown diagnostic code '{code}'") }),
                false,
            ),
        };
    }

    let Some(uri) = args.first().and_then(Value::as_str) else {
        return (
            json!({ "ok": false, "error": "missing document URI" }),
            false,
        );
    };
    let Some(path) = uri_to_path(uri) else {
        return (
            json!({ "ok": false, "error": "invalid document URI" }),
            false,
        );
    };
    let Some(text) = doc_text(state, &path) else {
        return (json!({ "ok": false, "error": "document not found" }), false);
    };

    if command == "lust.previewPatch" {
        let Some(ops_val) = args.get(1) else {
            return (
                json!({ "ok": false, "error": "missing patch operations" }),
                false,
            );
        };
        let doc_val = if ops_val.is_array() {
            json!({ "schemaVersion": 1, "operations": ops_val })
        } else {
            ops_val.clone()
        };
        let (doc_opt, parse_diags) = parse_patch_document(&doc_val);
        let Some(mut doc) = doc_opt else {
            return (
                json!({ "ok": false, "error": parse_diags.first().map(|d| d.message.as_str()).unwrap_or("invalid patch document") }),
                false,
            );
        };
        if doc.base_sha256.is_none()
            && let Some(etag) = doc_val.get("etag").and_then(Value::as_str)
        {
            doc.base_sha256 = Some(etag.to_owned());
        }
        let outcome = patch_source(&path.display().to_string(), &text, &doc);
        let verification_ok = outcome.compile.as_ref().is_none_or(|c| !c.has_errors())
            && !outcome
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error);
        let patched_hash = outcome.patched_text.as_deref().map(lust::patch::sha256_hex);
        let base_hash = lust::patch::sha256_hex(&text);
        return (
            json!({
                "ok": verification_ok && outcome.patched_text.is_some(),
                "sessionId": state.session_id,
                "etag": patched_hash.as_deref().unwrap_or(&base_hash),
                "verificationOk": verification_ok,
                "baseSha256": base_hash,
                "patchedSha256": patched_hash,
                "patchedSource": outcome.patched_text,
                "editCount": outcome.resolved_edits.len(),
            }),
            false,
        );
    }

    let ops: Vec<Value> = match command {
        "lust.applyHint" => {
            let Some(fix_id) = args.get(1).and_then(Value::as_str) else {
                return (json!({ "ok": false, "error": "missing fixId" }), false);
            };
            let mut op = json!({ "op": "apply-hint", "fixId": fix_id });
            if let Some(func) = args.get(2).and_then(Value::as_str) {
                op["function"] = json!(func);
            }
            vec![op]
        }
        "lust.applyAllHints" => {
            let (_, Some(inspection)) = compile_and_inspect(state, &path, false) else {
                return (json!({ "ok": false, "error": "compile failed" }), false);
            };
            let mut out = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for h in &inspection.ownership_hints {
                if lust::ownership::is_safe_auto_hint_kind(h.kind)
                    && let Some(fid) = &h.fix_id
                    && seen.insert((h.function_id.clone(), fid.clone()))
                {
                    out.push(json!({
                        "op": "apply-hint",
                        "fixId": fid,
                        "function": h.function_id,
                    }));
                }
            }
            out
        }
        other => {
            return (
                json!({ "ok": false, "error": format!("unknown command '{other}'") }),
                false,
            );
        }
    };
    if ops.is_empty() {
        return (json!({ "ok": true, "appliedEdits": 0 }), false);
    }
    let doc_val = json!({ "schemaVersion": 1, "operations": ops });
    let Some(doc) = parse_patch_document(&doc_val).0 else {
        return (
            json!({ "ok": false, "error": "invalid patch document" }),
            false,
        );
    };
    let outcome = patch_source(&path.display().to_string(), &text, &doc);
    let clean = outcome.compile.as_ref().is_none_or(|c| !c.has_errors())
        && !outcome
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error);
    if clean
        && let Some(patched) = outcome.patched_text
        && lust::fsutil::write_file_atomic(&path, patched.as_bytes()).is_ok()
    {
        state.docs.insert(path, patched);
        state.invalidate();
        return (
            json!({ "ok": true, "appliedEdits": outcome.resolved_edits.len() }),
            true,
        );
    }
    (json!({ "ok": false, "appliedEdits": 0 }), false)
}
