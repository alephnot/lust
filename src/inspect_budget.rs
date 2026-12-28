use super::*;

fn span_json_len(source: &SourceFile, span: Span) -> usize {
    use crate::schema::{string_json_len, uint_json_len};
    let (line, column) = source.line_col(span.start);
    let (end_line, end_column) = source.line_col(span.end);
    75 + string_json_len(&source.path)
        + uint_json_len(span.start as u64)
        + uint_json_len(span.end as u64)
        + uint_json_len(line as u64)
        + uint_json_len(column as u64)
        + uint_json_len(end_line as u64)
        + uint_json_len(end_column as u64)
}

fn option_string_json_len(value: Option<&str>) -> usize {
    value.map_or(4, crate::schema::string_json_len)
}

fn resolve_file<'a>(
    files: &'a HashMap<String, SourceFile>,
    default: &'a SourceFile,
    file: &str,
) -> &'a SourceFile {
    files.get(file).unwrap_or(default)
}

fn def_json_len(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    effects_map: &HashMap<String, Vec<&'static str>>,
    definition: &DefinitionInfo,
) -> usize {
    use crate::schema::string_json_len;
    let item_source = resolve_file(files, default_source, &definition.file);
    let name_span_len = definition
        .name_span
        .map_or(4, |span| span_json_len(item_source, span));
    // `contentHash` is always 64 lowercase hex digits (`"..."` = 66 bytes),
    // and `persistentId` is `<kind>:<16 hex>` (`string_json_len(kind) + 17`),
    // so sizing skips SHA-256 entirely for definitions that get trimmed away.
    let effects_len = effects_map.get(&definition.id).map_or(0, |effs| {
        let inner: usize = effs.iter().map(|e| string_json_len(e)).sum();
        13 + inner + effs.len().saturating_sub(1)
    });
    96 + 66
        + string_json_len(&definition.id)
        + string_json_len(definition.kind)
        + string_json_len(&definition.name)
        + name_span_len
        + option_string_json_len(definition.owner.as_deref())
        + (string_json_len(definition.kind) + 17)
        + option_string_json_len(definition.signature.as_deref())
        + span_json_len(item_source, definition.span)
        + effects_len
}

fn ref_json_len(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    reference: &ReferenceInfo,
) -> usize {
    use crate::schema::string_json_len;
    52 + string_json_len(reference.kind)
        + string_json_len(&reference.name)
        + string_json_len(&reference.owner)
        + span_json_len(
            resolve_file(files, default_source, &reference.file),
            reference.span,
        )
        + option_string_json_len(reference.target.as_deref())
        + string_json_len(&reference.ty)
}

pub(super) fn serialize_def_item(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    effects_map: &HashMap<String, Vec<&'static str>>,
    definition: &DefinitionInfo,
) -> Value {
    let item_source = resolve_file(files, default_source, &definition.file);
    let slice = item_source
        .text
        .get(definition.span.start..definition.span.end)
        .unwrap_or(definition.name.as_str());
    let content_hash = crate::patch::sha256_hex(slice);
    let persistent_id = format!("{}:{}", definition.kind, &content_hash[..16]);
    let mut obj = json!({
        "id": definition.id,
        "persistentId": persistent_id,
        "contentHash": content_hash,
        "kind": definition.kind,
        "name": definition.name,
        "owner": definition.owner,
        "signature": definition.signature,
        "span": span_json(item_source, definition.span),
        "nameSpan": definition.name_span.map(|span| span_json(item_source, span)),
    });
    if let Some(effects) = effects_map.get(&definition.id) {
        obj["effects"] = json!(effects);
    }
    obj
}

pub(super) fn serialize_ref_item(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    reference: &ReferenceInfo,
) -> Value {
    json!({
        "kind": reference.kind,
        "name": reference.name,
        "target": reference.target,
        "owner": reference.owner,
        "type": reference.ty,
        "span": span_json(
            resolve_file(files, default_source, &reference.file),
            reference.span,
        ),
    })
}

pub(super) fn hints_json_with_edits_in(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    inspection: &Inspection,
) -> Vec<Value> {
    let mut items = match crate::ownership::hints_json(&inspection.ownership_hints) {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    for (hint, val) in inspection.ownership_hints.iter().zip(items.iter_mut()) {
        if hint.kind == "redundant-lifetime"
            && let Some(def) = inspection
                .definitions
                .iter()
                .find(|d| d.id == hint.function_id)
        {
            let item_source = resolve_file(files, default_source, &hint.file);
            let edits = crate::ownership::redundant_lifetime_edits(
                &item_source.text,
                def.span,
                &hint.target,
            );
            if !edits.is_empty() {
                val["edits"] = json!(
                    edits
                        .iter()
                        .map(|e| json!({
                            "startByte": e.start,
                            "endByte": e.end,
                            "replacement": e.replacement,
                        }))
                        .collect::<Vec<_>>()
                );
            }
        }
    }
    items
}

fn array_compact_len(item_lens: &[usize]) -> usize {
    2 + item_lens.iter().sum::<usize>() + item_lens.len().saturating_sub(1)
}

/// Populate an unfiltered `inspect` JSON envelope under a byte budget
/// without hashing or allocating JSON objects for trimmed definitions and
/// references. Output is byte-identical to building the full inspection and
/// passing it through `schema::apply_max_bytes`.
pub fn apply_inspection_budget(
    envelope: &mut serde_json::Map<String, Value>,
    files: &HashMap<String, SourceFile>,
    source: &SourceFile,
    inspection: &Inspection,
    max_bytes: usize,
    cursor: Option<usize>,
) {
    use crate::schema::{insert_delta, json_len, map_json_len};

    let start = cursor.unwrap_or(0);
    let budget = max_bytes.min(i64::MAX as usize) as i64;
    let hints = hints_json_with_edits_in(files, source, inspection);
    let hint_lens: Vec<usize> = hints.iter().map(json_len).collect();
    let def_lens: Vec<usize> = inspection
        .definitions
        .iter()
        .map(|d| def_json_len(files, source, &inspection.effects, d))
        .collect();
    let ref_lens: Vec<usize> = inspection
        .references
        .iter()
        .map(|r| ref_json_len(files, source, r))
        .collect();

    let defs_bytes = array_compact_len(&def_lens);
    let refs_bytes = array_compact_len(&ref_lens);
    let hints_bytes = array_compact_len(&hint_lens);

    let mut current = map_json_len(envelope) as i64
        + (("definitions".len() + 3 + defs_bytes + 1)
            + ("references".len() + 3 + refs_bytes + 1)
            + ("ownershipHints".len() + 3 + hints_bytes + 1)) as i64;

    if start == 0 && current <= budget {
        envelope.insert(
            "definitions".to_owned(),
            Value::Array(
                inspection
                    .definitions
                    .iter()
                    .map(|d| serialize_def_item(files, source, &inspection.effects, d))
                    .collect(),
            ),
        );
        envelope.insert(
            "references".to_owned(),
            Value::Array(
                inspection
                    .references
                    .iter()
                    .map(|r| serialize_ref_item(files, source, r))
                    .collect(),
            ),
        );
        envelope.insert("ownershipHints".to_owned(), Value::Array(hints));
        return;
    }

    // Order matches `schema::apply_max_bytes` `ARRAY_KEYS` tie-breaking.
    let mut order: Vec<(&'static str, usize)> = [
        ("definitions", defs_bytes, inspection.definitions.len()),
        ("references", refs_bytes, inspection.references.len()),
        ("ownershipHints", hints_bytes, hints.len()),
    ]
    .into_iter()
    .filter(|(_, _, len)| *len > 0 || start > 0)
    .map(|(k, bytes, _)| (k, bytes))
    .collect();
    order.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));

    let mut total_omitted = 0usize;
    let mut primary_next_cursor = Value::Null;
    let mut materialized = [false; 3];
    let slot = |k: &str| match k {
        "definitions" => 0,
        "references" => 1,
        _ => 2,
    };

    for (pass_idx, (key, arr_bytes)) in order.iter().enumerate() {
        let lens: &[usize] = match *key {
            "definitions" => &def_lens,
            "references" => &ref_lens,
            _ => &hint_lens,
        };
        let total = lens.len();
        let offset = if pass_idx == 0 { start.min(total) } else { 0 };
        let available = &lens[offset..];

        // Replace virtual full array with `[]`, then stage worst-case metadata.
        current -= *arr_bytes as i64;
        current += 2;
        envelope.insert((*key).to_owned(), Value::Array(Vec::new()));
        let worst_omitted = total_omitted + total;
        let worst_cursor = if pass_idx == 0 {
            Value::from(total)
        } else {
            primary_next_cursor.clone()
        };
        for (meta_key, meta_val) in [
            ("truncated", json!(true)),
            ("omittedCount", json!(worst_omitted)),
            ("nextCursor", worst_cursor),
            ("maxBytes", json!(max_bytes)),
        ] {
            let val_bytes = json_len(&meta_val);
            let delta = insert_delta(envelope, meta_key, val_bytes);
            envelope.insert(meta_key.to_owned(), meta_val);
            current += delta;
        }
        let base_bytes = current;

        let mut running = base_bytes;
        let mut best = 0usize;
        for (idx, &elem_bytes) in available.iter().enumerate() {
            let extra = elem_bytes + usize::from(idx > 0);
            if running + extra as i64 > budget {
                break;
            }
            running += extra as i64;
            best = idx + 1;
        }
        let this_omitted = offset + (available.len() - best);
        total_omitted += this_omitted;
        if pass_idx == 0 {
            primary_next_cursor = if offset + best < total {
                Value::from(offset + best)
            } else {
                Value::Null
            };
        }
        let kept = match *key {
            "definitions" => inspection.definitions[offset..offset + best]
                .iter()
                .map(|d| serialize_def_item(files, source, &inspection.effects, d))
                .collect(),
            "references" => inspection.references[offset..offset + best]
                .iter()
                .map(|r| serialize_ref_item(files, source, r))
                .collect(),
            _ => hints[offset..offset + best].to_vec(),
        };
        envelope.insert((*key).to_owned(), Value::Array(kept));
        materialized[slot(key)] = true;
        current += running - base_bytes;
        for (meta_key, meta_val) in [
            ("truncated", json!(total_omitted > 0)),
            ("omittedCount", json!(total_omitted)),
            ("nextCursor", primary_next_cursor.clone()),
            ("maxBytes", json!(max_bytes)),
        ] {
            let val_bytes = json_len(&meta_val);
            let delta = insert_delta(envelope, meta_key, val_bytes);
            envelope.insert(meta_key.to_owned(), meta_val);
            current += delta;
        }
        if current <= budget {
            break;
        }
    }

    if !materialized[0] {
        envelope.insert(
            "definitions".to_owned(),
            Value::Array(
                inspection
                    .definitions
                    .iter()
                    .map(|d| serialize_def_item(files, source, &inspection.effects, d))
                    .collect(),
            ),
        );
    }
    if !materialized[1] {
        envelope.insert(
            "references".to_owned(),
            Value::Array(
                inspection
                    .references
                    .iter()
                    .map(|r| serialize_ref_item(files, source, r))
                    .collect(),
            ),
        );
    }
    if !materialized[2] {
        envelope.insert("ownershipHints".to_owned(), Value::Array(hints));
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn apply_inspection_budget_matches_full_plus_apply_max_bytes() {
        let code = r#"
(defn add ((a i64) (b i64)) -> i64 (+ a b))
(defn caller ((x i64)) -> i64 (add (add x 1) (add x 2)))
(defn greet ((name string)) -> unit (println name))
(defstruct Point ((x f64) (y f64)))
(defn norm ((p Point)) -> f64 (+ (* p.x p.x) (* p.y p.y)))
"#;
        let compiled = crate::pipeline::compile_source("sample.lust", code);
        let checked = compiled.checked.as_ref().expect("sample compiles");
        let inspection = inspect_program(&checked.program);
        for budget in [64usize, 256, 512, 1024, 2048, 4096, 16384, 1_000_000] {
            for cursor in [None, Some(0), Some(1), Some(3), Some(999)] {
                let mut base = serde_json::Map::new();
                base.insert("schemaVersion".to_owned(), json!(1));
                base.insert("command".to_owned(), json!("inspect"));
                base.insert("input".to_owned(), json!("sample.lust"));
                base.insert("ok".to_owned(), json!(true));
                base.insert("diagnostics".to_owned(), json!([]));

                let mut fast = base.clone();
                apply_inspection_budget(
                    &mut fast,
                    &compiled.files,
                    &compiled.source,
                    &inspection,
                    budget,
                    cursor,
                );

                let mut slow = base;
                if let Value::Object(graph) =
                    inspection_json_in(&compiled.files, &compiled.source, &inspection)
                {
                    slow.extend(graph);
                }
                let mut slow_val = Value::Object(slow);
                crate::schema::apply_max_bytes(&mut slow_val, budget, cursor);

                assert_eq!(
                    serde_json::to_string(&Value::Object(fast)).unwrap(),
                    serde_json::to_string(&slow_val).unwrap(),
                    "mismatch for budget={budget} cursor={cursor:?}"
                );
            }
        }
    }
}
