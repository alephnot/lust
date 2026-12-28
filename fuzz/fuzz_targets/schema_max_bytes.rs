#![no_main]

use libfuzzer_sys::fuzz_target;
use serde_json::{Value, json};

/// Build a JSON envelope worth trimming: real JSON inputs are used as-is
/// when they are objects, otherwise the bytes become a synthetic `items`
/// array so every input still exercises `apply_max_bytes`.
fn envelope(data: &[u8]) -> Value {
    if let Ok(value) = serde_json::from_slice::<Value>(data) {
        if value.is_object() {
            return value;
        }
    }
    let items: Vec<Value> = data
        .iter()
        .take(256)
        .map(|byte| json!({ "byte": byte, "note": "padding" }))
        .collect();
    json!({
        "schemaVersion": 1,
        "command": "inspect",
        "diagnostics": [],
        "definitions": items,
        "references": items,
        "ownershipHints": items,
    })
}

fuzz_target!(|data: &[u8]| {
    let mut value = envelope(data);
    let pristine = value.clone();
    let budget = match data.first() {
        Some(first) => usize::from(*first) * 64,
        None => 0,
    };
    let cursor = data.get(1).map(|byte| usize::from(*byte) * 8);
    lust::schema::apply_max_bytes(&mut value, budget, cursor);
    // Deterministic: identical input and budget must produce identical
    // output, and the trimmed envelope must remain serializable.
    let mut again = pristine;
    lust::schema::apply_max_bytes(&mut again, budget, cursor);
    assert_eq!(
        serde_json::to_string(&value).expect("trimmed value serializes"),
        serde_json::to_string(&again).expect("trimmed value serializes")
    );
});
