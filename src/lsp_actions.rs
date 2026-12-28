use super::*;

pub(super) fn handle_code_action_resolve(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_code_action_inner(
    state: &LspState,
    params: &Value,
    include_edits: bool,
) -> Value {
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

pub(super) fn handle_inlay_hints(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_semantic_tokens(state: &LspState, params: &Value) -> Value {
    semantic_tokens_for(state, params, None)
}

pub(super) fn handle_semantic_tokens_range(state: &LspState, params: &Value) -> Value {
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
