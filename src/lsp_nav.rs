use super::*;

pub(super) fn handle_workspace_symbols(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_document_highlight(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_folding_range(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_selection_range(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_prepare_call_hierarchy(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_incoming_calls(state: &LspState, params: &Value) -> Value {
    call_hierarchy_edges(state, params, true)
}

pub(super) fn handle_outgoing_calls(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_type_definition(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_implementation(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_linked_editing_range(state: &LspState, params: &Value) -> Value {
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

pub(super) fn handle_code_lens(state: &LspState, params: &Value) -> Value {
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
