use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const JSON_SCHEMA_DRAFT: &str = "https://json-schema.org/draft/2020-12/schema";

pub fn content_etag(text: &str) -> String {
    crate::patch::sha256_hex(text)
}

pub fn new_session_id(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{}-{nanos}", std::process::id())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct JsonBudget {
    pub max_bytes: Option<usize>,
    pub cursor: Option<usize>,
}

impl JsonBudget {
    pub fn apply(self, value: &mut Value) {
        if let Some(limit) = self.max_bytes {
            apply_max_bytes(value, limit, self.cursor);
        } else if let Some(offset) = self.cursor
            && offset > 0
        {
            apply_max_bytes(value, usize::MAX, Some(offset));
        }
    }
}

pub const SCHEMA_COMMANDS: &[&str] = &[
    "check", "inspect", "patch", "fix", "test", "explain", "guide",
];

fn shared_defs() -> Value {
    json!({
        "toolInfo": {
            "type": "object",
            "required": ["name", "version"],
            "properties": {
                "name": { "const": "lust" },
                "version": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": true
        },
        "span": {
            "type": "object",
            "required": ["path", "startByte", "endByte", "line", "column", "endLine", "endColumn"],
            "properties": {
                "path": { "type": "string" },
                "startByte": { "type": "integer", "minimum": 0 },
                "endByte": { "type": "integer", "minimum": 0 },
                "line": { "type": "integer", "minimum": 1 },
                "column": { "type": "integer", "minimum": 1 },
                "endLine": { "type": "integer", "minimum": 1 },
                "endColumn": { "type": "integer", "minimum": 1 }
            },
            "additionalProperties": true
        },
        "textEdit": {
            "type": "object",
            "required": ["startByte", "endByte", "replacement"],
            "properties": {
                "startByte": { "type": "integer", "minimum": 0 },
                "endByte": { "type": "integer", "minimum": 0 },
                "replacement": { "type": "string" }
            },
            "additionalProperties": true
        },
        "fix": {
            "type": "object",
            "required": ["id", "summary", "safety", "edits"],
            "properties": {
                "id": { "type": "string", "minLength": 1 },
                "summary": { "type": "string" },
                "safety": { "enum": ["mechanical", "behavior-preserving", "manual-review"] },
                "cost": { "enum": ["zero", "allocation", "behavior-change"] },
                "edits": { "type": "array", "items": { "$ref": "#/$defs/textEdit" } }
            },
            "additionalProperties": true
        },
        "relatedInfo": {
            "type": "object",
            "required": ["message", "span"],
            "properties": {
                "message": { "type": "string" },
                "span": { "$ref": "#/$defs/span" }
            },
            "additionalProperties": true
        },
        "expansionContext": {
            "type": "object",
            "required": ["macro", "invocation"],
            "properties": {
                "macro": { "type": "string" },
                "invocation": { "$ref": "#/$defs/span" }
            },
            "additionalProperties": true
        },
        "diagnostic": {
            "type": "object",
            "required": ["severity", "code", "message"],
            "properties": {
                "severity": { "enum": ["error", "warning", "note"] },
                "code": { "type": "string", "minLength": 1 },
                "message": { "type": "string" },
                "file": { "type": "string" },
                "span": { "anyOf": [{ "$ref": "#/$defs/span" }, { "type": "null" }] },
                "expected": { "type": "string" },
                "actual": { "type": "string" },
                "help": { "type": "string" },
                "backendCode": { "type": "string" },
                "fixes": { "type": "array", "items": { "$ref": "#/$defs/fix" } },
                "expansion": { "$ref": "#/$defs/expansionContext" },
                "expansionStack": { "type": "array", "items": { "$ref": "#/$defs/expansionContext" } },
                "relatedInformation": { "type": "array", "items": { "$ref": "#/$defs/relatedInfo" } },
                "tags": { "type": "array", "items": { "enum": ["unnecessary", "deprecated"] } },
                "why": { "type": "string" }
            },
            "additionalProperties": true
        }
    })
}

fn envelope_properties(command: &str) -> Map<String, Value> {
    let mut props = Map::new();
    props.insert(
        "schemaVersion".to_owned(),
        json!({ "const": crate::diagnostic::SCHEMA_VERSION }),
    );
    props.insert("tool".to_owned(), json!({ "$ref": "#/$defs/toolInfo" }));
    props.insert("command".to_owned(), json!({ "const": command }));
    props.insert("ok".to_owned(), json!({ "type": "boolean" }));
    props.insert(
        "diagnostics".to_owned(),
        json!({ "type": "array", "items": { "$ref": "#/$defs/diagnostic" } }),
    );
    props.insert("truncated".to_owned(), json!({ "type": "boolean" }));
    props.insert(
        "omittedCount".to_owned(),
        json!({ "type": "integer", "minimum": 0 }),
    );
    props.insert(
        "nextCursor".to_owned(),
        json!({ "anyOf": [{ "type": "integer", "minimum": 0 }, { "type": "null" }] }),
    );
    props.insert(
        "maxBytes".to_owned(),
        json!({ "type": "integer", "minimum": 1 }),
    );
    props.insert("etag".to_owned(), json!({ "type": "string" }));
    props.insert("sessionId".to_owned(), json!({ "type": "string" }));
    props
}

pub fn schema_for(command: &str) -> Result<Value, String> {
    let mut props = match command {
        "guide" => {
            let mut m = Map::new();
            m.insert(
                "schemaVersion".to_owned(),
                json!({ "const": crate::diagnostic::SCHEMA_VERSION }),
            );
            m.insert("truncated".to_owned(), json!({ "type": "boolean" }));
            m.insert(
                "omittedCount".to_owned(),
                json!({ "type": "integer", "minimum": 0 }),
            );
            m.insert(
                "nextCursor".to_owned(),
                json!({ "anyOf": [{ "type": "integer", "minimum": 0 }, { "type": "null" }] }),
            );
            m.insert(
                "maxBytes".to_owned(),
                json!({ "type": "integer", "minimum": 1 }),
            );
            m
        }
        other => envelope_properties(other),
    };

    let required: Vec<&str> = match command {
        "check" => {
            props.insert("input".to_owned(), json!({ "type": "string" }));
            props.insert(
                "mode".to_owned(),
                json!({ "enum": ["frontend", "frontend+rustc"] }),
            );
            props.insert("target".to_owned(), json!({ "type": "string" }));
            props.insert("workspace".to_owned(), json!({ "type": "boolean" }));
            props.insert("members".to_owned(), json!({ "type": "array" }));
            vec![
                "schemaVersion",
                "tool",
                "command",
                "input",
                "ok",
                "diagnostics",
            ]
        }
        "inspect" => {
            props.insert("input".to_owned(), json!({ "type": "string" }));
            props.insert("definitions".to_owned(), json!({ "type": "array" }));
            props.insert("references".to_owned(), json!({ "type": "array" }));
            props.insert("effects".to_owned(), json!({ "type": "object" }));
            props.insert("ownershipHints".to_owned(), json!({ "type": "array" }));
            props.insert(
                "totalDefinitions".to_owned(),
                json!({ "type": "integer", "minimum": 0 }),
            );
            props.insert(
                "totalReferences".to_owned(),
                json!({ "type": "integer", "minimum": 0 }),
            );
            vec![
                "schemaVersion",
                "tool",
                "command",
                "input",
                "ok",
                "diagnostics",
            ]
        }
        "patch" => {
            props.insert("input".to_owned(), json!({ "type": "string" }));
            props.insert("applied".to_owned(), json!({ "type": "boolean" }));
            props.insert("dryRun".to_owned(), json!({ "type": "boolean" }));
            props.insert("verificationOk".to_owned(), json!({ "type": "boolean" }));
            props.insert("baseSha256".to_owned(), json!({ "type": "string" }));
            props.insert("patchedSha256".to_owned(), json!({ "type": "string" }));
            props.insert("edits".to_owned(), json!({ "type": "array" }));
            vec![
                "schemaVersion",
                "tool",
                "command",
                "input",
                "ok",
                "diagnostics",
            ]
        }
        "fix" => {
            props.insert("input".to_owned(), json!({ "type": "string" }));
            props.insert("applied".to_owned(), json!({ "type": "boolean" }));
            props.insert("dryRun".to_owned(), json!({ "type": "boolean" }));
            props.insert("appliedFixes".to_owned(), json!({ "type": "array" }));
            props.insert(
                "remainingDiagnostics".to_owned(),
                json!({ "type": "array" }),
            );
            vec![
                "schemaVersion",
                "tool",
                "command",
                "input",
                "ok",
                "diagnostics",
            ]
        }
        "test" => {
            props.insert("input".to_owned(), json!({ "type": "string" }));
            props.insert(
                "passed".to_owned(),
                json!({ "type": "integer", "minimum": 0 }),
            );
            props.insert(
                "failed".to_owned(),
                json!({ "type": "integer", "minimum": 0 }),
            );
            props.insert(
                "skipped".to_owned(),
                json!({ "type": "integer", "minimum": 0 }),
            );
            props.insert(
                "durationMs".to_owned(),
                json!({ "type": "number", "minimum": 0 }),
            );
            props.insert("tests".to_owned(), json!({ "type": "array" }));
            props.insert("bench".to_owned(), json!({ "type": "object" }));
            vec![
                "schemaVersion",
                "tool",
                "command",
                "input",
                "ok",
                "passed",
                "failed",
                "skipped",
                "tests",
                "diagnostics",
            ]
        }
        "explain" => {
            props.insert("code".to_owned(), json!({ "type": "string" }));
            props.insert("kind".to_owned(), json!({ "enum": ["lust", "rustc"] }));
            props.insert("category".to_owned(), json!({ "type": "string" }));
            props.insert("summary".to_owned(), json!({ "type": "string" }));
            props.insert("advice".to_owned(), json!({ "type": "string" }));
            props.insert("example".to_owned(), json!({ "type": "string" }));
            vec!["schemaVersion", "tool", "command", "ok", "diagnostics"]
        }
        "guide" => {
            props.insert("section".to_owned(), json!({ "type": "string" }));
            props.insert("lookup".to_owned(), json!({ "type": "string" }));
            props.insert("data".to_owned(), json!({}));
            props.insert("matches".to_owned(), json!({ "type": "object" }));
            props.insert("language".to_owned(), json!({ "type": "object" }));
            props.insert("agentContract".to_owned(), json!({ "type": "object" }));
            props.insert("grammar".to_owned(), json!({ "type": "object" }));
            props.insert("diagnosticRegistry".to_owned(), json!({ "type": "object" }));
            props.insert("ok".to_owned(), json!({ "type": "boolean" }));
            props.insert("command".to_owned(), json!({ "const": "guide" }));
            props.insert("tool".to_owned(), json!({ "$ref": "#/$defs/toolInfo" }));
            props.insert(
                "diagnostics".to_owned(),
                json!({ "type": "array", "items": { "$ref": "#/$defs/diagnostic" } }),
            );
            vec!["schemaVersion"]
        }
        other => {
            return Err(format!(
                "unknown schema command '{}'; expected one of: {}",
                other,
                SCHEMA_COMMANDS.join(", ")
            ));
        }
    };

    Ok(json!({
        "$schema": JSON_SCHEMA_DRAFT,
        "$id": format!("https://lust.dev/schemas/{command}.schema.json"),
        "title": format!("lust {command} JSON envelope (schemaVersion {})", crate::diagnostic::SCHEMA_VERSION),
        "type": "object",
        "required": required,
        "properties": Value::Object(props),
        "additionalProperties": true,
        "$defs": shared_defs(),
    }))
}

pub fn all_schemas() -> BTreeMap<&'static str, Value> {
    let mut map = BTreeMap::new();
    for cmd in SCHEMA_COMMANDS {
        map.insert(*cmd, schema_for(cmd).expect("known schema command"));
    }
    map
}

struct CountingWriter(usize);

impl std::io::Write for CountingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn encoded_len(value: &Value) -> usize {
    let mut counter = CountingWriter(0);
    if serde_json::to_writer(&mut counter, value).is_ok() {
        counter.0
    } else {
        usize::MAX
    }
}

fn map_encoded_len(map: &Map<String, Value>) -> usize {
    let mut counter = CountingWriter(0);
    if serde_json::to_writer(&mut counter, map).is_ok() {
        counter.0
    } else {
        usize::MAX
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

/// Apply a deterministic byte budget to any JSON envelope. When the compact
/// serialized payload already fits (and no cursor offset is requested), the
/// value is left untouched. Otherwise the largest sliceable collection (or
/// object/string payload) is trimmed with `truncated`, `omittedCount`,
/// `nextCursor`, and `maxBytes` metadata.
pub fn apply_max_bytes(value: &mut Value, max_bytes: usize, cursor: Option<usize>) {
    let start = cursor.unwrap_or(0);
    if start == 0 && encoded_len(value) <= max_bytes {
        return;
    }
    let Some(obj) = value.as_object_mut() else {
        return;
    };

    const ARRAY_KEYS: &[&str] = &[
        "definitions",
        "references",
        "diagnostics",
        "entries",
        "results",
        "tests",
        "ownershipHints",
        "items",
    ];
    let mut array_keys: Vec<(&str, usize)> = ARRAY_KEYS
        .iter()
        .copied()
        .filter_map(|key| {
            let val = obj.get(key)?;
            let arr = val.as_array()?;
            (!arr.is_empty() || start > 0).then(|| (key, encoded_len(val)))
        })
        .collect();
    array_keys.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));

    if !array_keys.is_empty() {
        let mut total_omitted = 0usize;
        let mut primary_next_cursor = Value::Null;
        for (pass_idx, (key, _)) in array_keys.iter().enumerate() {
            let full = obj
                .remove(*key)
                .and_then(|v| match v {
                    Value::Array(items) => Some(items),
                    _ => None,
                })
                .unwrap_or_default();
            let total = full.len();
            let offset = if pass_idx == 0 { start.min(total) } else { 0 };
            let available = &full[offset..];

            // Compute fixed overhead once with an empty array and worst-case metadata width.
            let worst_omitted = total_omitted + total;
            let worst_cursor = if pass_idx == 0 {
                Value::from(total)
            } else {
                primary_next_cursor.clone()
            };
            obj.insert((*key).to_owned(), Value::Array(Vec::new()));
            obj.insert("truncated".to_owned(), json!(true));
            obj.insert("omittedCount".to_owned(), json!(worst_omitted));
            obj.insert("nextCursor".to_owned(), worst_cursor);
            obj.insert("maxBytes".to_owned(), json!(max_bytes));
            let base_bytes = map_encoded_len(obj);

            // Single linear scan summing element sizes (plus comma separators).
            let mut running = base_bytes;
            let mut best = 0usize;
            for (idx, elem) in available.iter().enumerate() {
                let extra = encoded_len(elem) + usize::from(idx > 0);
                if running + extra > max_bytes {
                    break;
                }
                running += extra;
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
            obj.insert((*key).to_owned(), Value::Array(available[..best].to_vec()));
            obj.insert("truncated".to_owned(), json!(total_omitted > 0));
            obj.insert("omittedCount".to_owned(), json!(total_omitted));
            obj.insert("nextCursor".to_owned(), primary_next_cursor.clone());
            obj.insert("maxBytes".to_owned(), json!(max_bytes));
            if map_encoded_len(obj) <= max_bytes {
                return;
            }
        }
        // If object maps such as `effects` still push the envelope over budget, drop entries deterministically.
        for map_key in ["effects", "calls", "members"] {
            if map_encoded_len(obj) <= max_bytes {
                break;
            }
            if let Some(Value::Object(entries)) = obj.remove(map_key) {
                obj.insert(map_key.to_owned(), Value::Object(Map::new()));
                let mut running = map_encoded_len(obj);
                let mut kept = Map::new();
                for (k, v) in entries {
                    let pair_bytes = k.len() + 3 + encoded_len(&v) + usize::from(!kept.is_empty());
                    if running + pair_bytes <= max_bytes {
                        running += pair_bytes;
                        kept.insert(k, v);
                    } else {
                        total_omitted += 1;
                    }
                }
                obj.insert(map_key.to_owned(), Value::Object(kept));
                obj.insert("truncated".to_owned(), json!(total_omitted > 0));
                obj.insert("omittedCount".to_owned(), json!(total_omitted));
                obj.insert("maxBytes".to_owned(), json!(max_bytes));
            }
        }
        return;
    }

    // For `guide` envelopes (objects under `data` or top-level keys) or string payloads.
    if let Some(data_obj) = obj.get("data").and_then(Value::as_object).cloned() {
        let keys: Vec<String> = data_obj.keys().cloned().collect();
        let total = keys.len();
        let offset = start.min(total);
        let mut best = 0usize;
        let mut lo = 0usize;
        let mut hi = total - offset;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let mut sliced = Map::new();
            for k in &keys[offset..offset + mid] {
                if let Some(v) = data_obj.get(k) {
                    sliced.insert(k.clone(), v.clone());
                }
            }
            let omitted = total - mid;
            let next_cursor = if offset + mid < total {
                Value::from(offset + mid)
            } else {
                Value::Null
            };
            obj.insert("data".to_owned(), Value::Object(sliced));
            obj.insert("truncated".to_owned(), json!(omitted > 0));
            obj.insert("omittedCount".to_owned(), json!(omitted));
            obj.insert("nextCursor".to_owned(), next_cursor);
            obj.insert("maxBytes".to_owned(), json!(max_bytes));
            if encoded_len(&Value::Object(obj.clone())) <= max_bytes {
                best = mid;
                lo = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        }
        let mut sliced = Map::new();
        for k in &keys[offset..offset + best] {
            if let Some(v) = data_obj.get(k) {
                sliced.insert(k.clone(), v.clone());
            }
        }
        let omitted = total - best;
        let next_cursor = if offset + best < total {
            Value::from(offset + best)
        } else {
            Value::Null
        };
        obj.insert("data".to_owned(), Value::Object(sliced));
        obj.insert("truncated".to_owned(), json!(omitted > 0));
        obj.insert("omittedCount".to_owned(), json!(omitted));
        obj.insert("nextCursor".to_owned(), next_cursor);
        obj.insert("maxBytes".to_owned(), json!(max_bytes));
        return;
    }

    if let Some(s) = obj.get("data").and_then(Value::as_str).map(str::to_owned) {
        let keep = max_bytes.saturating_sub(128);
        let cut = truncate_utf8(&s, keep);
        let omitted = s.len().saturating_sub(cut.len());
        obj.insert("data".to_owned(), Value::String(cut));
        obj.insert("truncated".to_owned(), json!(omitted > 0));
        obj.insert("omittedCount".to_owned(), json!(omitted));
        obj.insert("nextCursor".to_owned(), Value::Null);
        obj.insert("maxBytes".to_owned(), json!(max_bytes));
        return;
    }

    // Fallback: slice top-level non-metadata keys (e.g. full `guide --json`).
    let reserved = [
        "schemaVersion",
        "tool",
        "command",
        "ok",
        "diagnostics",
        "truncated",
        "omittedCount",
        "nextCursor",
        "maxBytes",
    ];
    let keys: Vec<String> = obj
        .keys()
        .filter(|k| !reserved.contains(&k.as_str()))
        .cloned()
        .collect();
    if keys.is_empty() {
        obj.insert("truncated".to_owned(), json!(true));
        obj.insert("omittedCount".to_owned(), json!(0));
        obj.insert("nextCursor".to_owned(), Value::Null);
        obj.insert("maxBytes".to_owned(), json!(max_bytes));
        return;
    }
    let snapshot = obj.clone();
    let total = keys.len();
    let offset = start.min(total);
    let mut kept = 0usize;
    for k in &keys {
        obj.remove(k);
    }
    for k in &keys[offset..] {
        if let Some(v) = snapshot.get(k) {
            obj.insert(k.clone(), v.clone());
        }
        let omitted = total - (kept + 1);
        obj.insert("truncated".to_owned(), json!(omitted > 0));
        obj.insert("omittedCount".to_owned(), json!(omitted));
        obj.insert(
            "nextCursor".to_owned(),
            if offset + kept + 1 < total {
                Value::from(offset + kept + 1)
            } else {
                Value::Null
            },
        );
        obj.insert("maxBytes".to_owned(), json!(max_bytes));
        if encoded_len(&Value::Object(obj.clone())) > max_bytes {
            obj.remove(k);
            break;
        }
        kept += 1;
    }
    let omitted = total - kept;
    obj.insert("truncated".to_owned(), json!(omitted > 0));
    obj.insert("omittedCount".to_owned(), json!(omitted));
    obj.insert(
        "nextCursor".to_owned(),
        if offset + kept < total {
            Value::from(offset + kept)
        } else {
            Value::Null
        },
    );
    obj.insert("maxBytes".to_owned(), json!(max_bytes));
}

/// Minimal zero-dependency Draft 2020-12 validator covering the constructs
/// emitted by `schema_for` (`$ref`, `const`, `enum`, `type`, `required`,
/// `properties`, `items`, `minimum`, `minLength`, `anyOf`).
pub fn validate_against_schema(instance: &Value, root_schema: &Value) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    validate_node(instance, root_schema, root_schema, "$", &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_node(
    instance: &Value,
    schema: &Value,
    root: &Value,
    path: &str,
    errors: &mut Vec<String>,
) {
    let Some(obj) = schema.as_object() else {
        return;
    };
    if let Some(reference) = obj.get("$ref").and_then(Value::as_str) {
        let Some(pointer) = reference.strip_prefix('#') else {
            errors.push(format!("{path}: unsupported external $ref {reference}"));
            return;
        };
        let Some(target) = root.pointer(pointer) else {
            errors.push(format!("{path}: unresolved $ref {reference}"));
            return;
        };
        validate_node(instance, target, root, path, errors);
        return;
    }
    if let Some(alts) = obj.get("anyOf").and_then(Value::as_array) {
        let ok = alts.iter().any(|alt| {
            let mut sub = Vec::new();
            validate_node(instance, alt, root, path, &mut sub);
            sub.is_empty()
        });
        if !ok {
            errors.push(format!("{path}: value did not match anyOf schema"));
        }
        return;
    }
    if let Some(expected) = obj.get("const")
        && instance != expected
    {
        errors.push(format!("{path}: expected const {expected}, got {instance}"));
        return;
    }
    if let Some(allowed) = obj.get("enum").and_then(Value::as_array)
        && !allowed.contains(instance)
    {
        errors.push(format!("{path}: value {instance} not in enum {allowed:?}"));
        return;
    }
    if let Some(ty) = obj.get("type").and_then(Value::as_str) {
        let matches_type = match ty {
            "object" => instance.is_object(),
            "array" => instance.is_array(),
            "string" => instance.is_string(),
            "boolean" => instance.is_boolean(),
            "integer" => instance.is_i64() || instance.is_u64(),
            "number" => instance.is_number(),
            "null" => instance.is_null(),
            _ => true,
        };
        if !matches_type {
            errors.push(format!("{path}: expected type {ty}, got {instance}"));
            return;
        }
    }
    if let Some(min_len) = obj.get("minLength").and_then(Value::as_u64)
        && let Some(s) = instance.as_str()
        && (s.chars().count() as u64) < min_len
    {
        errors.push(format!("{path}: string shorter than minLength {min_len}"));
    }
    if let Some(min) = obj.get("minimum").and_then(Value::as_f64)
        && let Some(n) = instance.as_f64()
        && n < min
    {
        errors.push(format!("{path}: number {n} less than minimum {min}"));
    }
    if let Some(inst_obj) = instance.as_object() {
        if let Some(req) = obj.get("required").and_then(Value::as_array) {
            for r in req {
                if let Some(key) = r.as_str()
                    && !inst_obj.contains_key(key)
                {
                    errors.push(format!("{path}: missing required property '{key}'"));
                }
            }
        }
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            for (k, sub_schema) in props {
                if let Some(val) = inst_obj.get(k) {
                    validate_node(val, sub_schema, root, &format!("{path}.{k}"), errors);
                }
            }
        }
    }
    if let Some(inst_arr) = instance.as_array()
        && let Some(item_schema) = obj.get("items")
    {
        for (idx, item) in inst_arr.iter().enumerate() {
            validate_node(item, item_schema, root, &format!("{path}[{idx}]"), errors);
        }
    }
}
