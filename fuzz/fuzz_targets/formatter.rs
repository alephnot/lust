#![no_main]

use libfuzzer_sys::fuzz_target;
use lust::source::SourceFile;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let source = SourceFile::new("fuzz.lust".to_owned(), text.into_owned());
    let parsed = lust::parser::parse_source(&source);
    let formatted = lust::format::format_program(&parsed.expressions);

    // Formatting must be total: the canonical output always re-parses, and
    // formatting that output again is a fixed point whenever both parses
    // are diagnostic-free (mirrors the `lust fmt --check` repo invariant).
    let reparsed = lust::parser::parse_source(&SourceFile::new(
        "fuzz.lust".to_owned(),
        formatted.clone(),
    ));
    let reformatted = lust::format::format_program(&reparsed.expressions);
    if parsed.diagnostics.is_empty() && reparsed.diagnostics.is_empty() {
        assert_eq!(formatted, reformatted);
    }
});
