use super::*;
use crate::parser::parse_source;
use crate::source::SourceFile;

fn expand(source: &str) -> ExpandOutput {
    let source = SourceFile::new("test.lust", source);
    let parsed = parse_source(&source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    expand_program(&parsed.expressions)
}

#[test]
fn expands_template_macro_with_rest_args() {
    let output = expand(
        "(defmacro whenever (condition body ...)
           (quasiquote (if (unquote condition) (do (unquote-splicing body)) pass)))
         (defn main () unit (whenever true (println \"yes\")))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.expressions.len(), 1);
    assert!(
        output.expressions[0].flat().contains("(if true"),
        "{}",
        output.expressions[0].flat()
    );
}

#[test]
fn reports_macro_arity() {
    let output = expand(
        "(defmacro one (x) (quasiquote (unquote x)))
         (defn main () unit (one 1 2))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST4003")
    );
}
#[test]
fn expansion_keeps_natural_spans_and_tags_provenance() {
    let output = expand(
        "(defmacro twice (body) (quasiquote (do (unquote body) (unquote body))))
         (defn main () unit (twice (println 1)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    // Find the println call inside the expansion: its span must slice to
    // the argument text in the invocation, not the invocation itself.
    let source = "(defmacro twice (body) (quasiquote (do (unquote body) (unquote body))))
         (defn main () unit (twice (println 1)))";
    fn find<'a>(expression: &'a Expr, head: &str) -> Option<&'a Expr> {
        if expression.head_symbol() == Some(head) {
            return Some(expression);
        }
        expression
            .as_list()
            .and_then(|items| items.iter().find_map(|item| find(item, head)))
    }
    let println_expr = find(&output.expressions[0], "println").expect("println in expansion");
    assert_eq!(
        &source[println_expr.span.start..println_expr.span.end],
        "(println 1)",
        "argument copies keep their precise invocation-argument span"
    );
    assert!(
        println_expr
            .provenance
            .iter()
            .any(|provenance| provenance.macro_name == "twice"),
        "expansion nodes carry macro provenance"
    );
}

#[test]
fn user_template_nodes_keep_template_spans() {
    let output = expand(
        "(defmacro scoped () (quasiquote (+ 1 2)))
         (defn main () unit (println (scoped)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let source = "(defmacro scoped () (quasiquote (+ 1 2)))
         (defn main () unit (println (scoped)))";
    // The expanded (+ 1 2) list node should point at the template text.
    fn first_list_with_head<'a>(expression: &'a Expr, head: &str) -> Option<&'a Expr> {
        if expression.head_symbol() == Some(head) {
            return Some(expression);
        }
        expression.as_list().and_then(|items| {
            items
                .iter()
                .find_map(|item| first_list_with_head(item, head))
        })
    }
    let plus = first_list_with_head(&output.expressions[0], "+").expect("+ in expansion");
    assert_eq!(&source[plus.span.start..plus.span.end], "(+ 1 2)");
}
