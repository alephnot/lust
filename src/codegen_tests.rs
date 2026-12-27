use super::*;
use crate::check::check_program;
use crate::parser::parse_source;
use crate::source::SourceFile;

fn emit(source: &str) -> RustOutput {
    let source = SourceFile::new("test.lust", source);
    let parsed = parse_source(&source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let checked = check_program(&parsed.expressions);
    assert!(
        checked
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != crate::diagnostic::Severity::Error),
        "{:?}",
        checked.diagnostics
    );
    emit_rust(&checked.program, "ignored")
}

#[test]
fn emits_simple_function() {
    let rust = emit("(defn add ((x i64) (y i64)) i64 (+ x y))");
    assert!(
        rust.code.contains("fn add(x: i64, y: i64) -> i64"),
        "{}",
        rust.code
    );
    assert!(rust.code.contains("(x + y)"), "{}", rust.code);
}

#[test]
fn emitted_spans_can_be_mapped_back() {
    let rust = emit("(defn main () unit (println \"hello\"))");
    let position = rust.code.find("hello").unwrap();
    assert!(rust.map_byte(position).is_some());
}
