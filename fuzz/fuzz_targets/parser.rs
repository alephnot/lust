#![no_main]

use libfuzzer_sys::fuzz_target;
use lust::source::SourceFile;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let source = SourceFile::new("fuzz.lust".to_owned(), text.clone());
    let parsed = lust::parser::parse_source(&source);
    // Diagnostic spans are part of the compiler contract: they must be
    // ordered and bounded by the input (EOF-close fixes may sit exactly at
    // text.len()).
    for diagnostic in &parsed.diagnostics {
        if let Some(span) = diagnostic.span {
            assert!(span.start <= span.end, "{diagnostic:?}");
            assert!(span.end <= text.len(), "{diagnostic:?}");
        }
    }
    // The expression forest must survive a format+reparse round trip even
    // when the input had syntax errors (the formatter is total).
    let formatted = lust::format::format_program(&parsed.expressions);
    let reparsed = lust::parser::parse_source(&SourceFile::new(
        "fuzz.lust".to_owned(),
        formatted,
    ));
    assert!(!reparsed.expressions.is_empty() || parsed.expressions.is_empty());
});
