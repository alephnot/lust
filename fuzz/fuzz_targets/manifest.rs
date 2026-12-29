#![no_main]

use libfuzzer_sys::fuzz_target;

// TOML manifest parsing must never panic on arbitrary input, and any
// diagnostic spans must stay inside the source text.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data).into_owned();
    let temp = std::env::temp_dir().join(format!("lust-fuzz-manifest-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&temp);
    let path = temp.join("lust.toml");
    if std::fs::write(&path, &text).is_err() {
        return;
    }
    let (_manifest, diagnostics) = lust::manifest::load_manifest(&path);
    for diagnostic in &diagnostics {
        if let Some(span) = diagnostic.span {
            assert!(span.start <= span.end, "{diagnostic:?}");
            assert!(span.end <= text.len(), "{diagnostic:?}");
        }
    }
});
