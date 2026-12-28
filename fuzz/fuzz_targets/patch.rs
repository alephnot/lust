#![no_main]

use libfuzzer_sys::fuzz_target;
use serde_json::json;

fuzz_target!(|data: &[u8]| {
    let split = data.len() / 2;
    let src = String::from_utf8_lossy(&data[..split]).into_owned();
    let tail = &data[split..];
    let len = src.len();
    let raw_start = tail.first().map_or(0, |b| usize::from(*b));
    let raw_end = tail.get(1).map_or(0, |b| usize::from(*b));
    let start = if len == 0 { 0 } else { raw_start % (len + 1) };
    let end = if len == 0 {
        0
    } else {
        raw_end % (len + 1)
    };
    let (s, e) = if start <= end { (start, end) } else { (end, start) };
    let replacement = String::from_utf8_lossy(tail.get(2..).unwrap_or(&[])).into_owned();
    let op_kind = match tail.first().map(|b| b % 3) {
        Some(1) => json!({
            "op": "insert",
            "byte": s,
            "text": replacement,
        }),
        Some(2) => json!({
            "op": "delete",
            "span": { "startByte": s, "endByte": e },
        }),
        _ => json!({
            "op": "replace",
            "span": { "startByte": s, "endByte": e },
            "text": replacement,
        }),
    };
    let doc_json = json!({
        "baseSha256": lust::patch::sha256_hex(&src),
        "ops": [op_kind],
    });
    let (doc_opt, _) = lust::patch::parse_patch_document(&doc_json);
    if let Some(doc) = doc_opt {
        let out = lust::patch::patch_source("fuzz.lust", &src, &doc);
        let again = lust::patch::patch_source("fuzz.lust", &src, &doc);
        assert_eq!(out.patched_sha256, again.patched_sha256);
        assert_eq!(out.patched_text, again.patched_text);
    }
});
