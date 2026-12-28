#![no_main]

use libfuzzer_sys::fuzz_target;
use lust::source::SourceFile;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let source = SourceFile::new("fuzz.lust".to_owned(), text.into_owned());
    let parsed = lust::parser::parse_source(&source);
    let expanded = lust::expand::expand_program(&parsed.expressions);
    let checked = lust::check::check_program(&expanded.expressions);
    for diagnostic in &checked.diagnostics {
        if let Some(span) = diagnostic.span {
            assert!(span.start <= span.end, "{diagnostic:?}");
            assert!(span.end <= source.text.len(), "{diagnostic:?}");
        }
    }
});
