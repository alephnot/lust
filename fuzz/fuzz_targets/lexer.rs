#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let (tokens, diagnostics, _comments) = lust::lexer::lex(&text);
    // Every token span must stay inside the source it was lexed from.
    for token in &tokens {
        assert!(token.span.start <= token.span.end);
        assert!(token.span.end <= text.len());
    }
    for diagnostic in &diagnostics {
        if let Some(span) = diagnostic.span {
            assert!(span.start <= span.end);
            assert!(span.end <= text.len());
        }
    }
});
