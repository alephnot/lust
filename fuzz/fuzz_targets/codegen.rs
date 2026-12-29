#![no_main]

use libfuzzer_sys::fuzz_target;
use lust::source::SourceFile;

// Panic-freedom of Rust emission for checker-accepted programs: any source
// the checker accepts without errors must emit without panicking, and
// emission must be deterministic.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let source = SourceFile::new("fuzz.lust".to_owned(), text.into_owned());
    let parsed = lust::parser::parse_source(&source);
    let expanded = lust::expand::expand_program(&parsed.expressions);
    let checked = lust::check::check_program(&expanded.expressions);
    if checked
        .diagnostics
        .iter()
        .any(|d| d.severity == lust::diagnostic::Severity::Error)
    {
        return;
    }
    let first = lust::codegen::emit_rust(&checked.program, &source.text);
    let second = lust::codegen::emit_rust(&checked.program, &source.text);
    assert_eq!(first.code, second.code, "emission must be deterministic");
});
