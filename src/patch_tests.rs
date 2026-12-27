use super::*;
use serde_json::json;

fn document(value: Value) -> PatchDocument {
    let (document, diagnostics) = parse_patch_document(&value);
    assert!(diagnostics.is_empty(), "{:?}", diagnostics);
    document.expect("valid document")
}

fn patch(text: &str, value: Value) -> PatchOutcome {
    patch_source("test.lust", text, &document(value))
}

const SAMPLE: &str = "(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (let ((y i64 (helper 2)))\n    (println (helper y))))\n";

#[test]
fn replace_insert_delete_apply_against_original_spans() {
    let outcome = patch(
        "abcdef",
        json!({"schemaVersion": 1, "operations": [
            {"op": "replace", "span": {"startByte": 0, "endByte": 1}, "text": "X"},
            {"op": "insert", "atByte": 3, "text": "-"},
            {"op": "delete", "span": {"startByte": 4, "endByte": 5}}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    // Original coordinates: a->X, insert at 3 (after c), delete e.
    assert_eq!(outcome.patched_text.as_deref(), Some("Xbc-df"));
}

#[test]
fn overlapping_edits_are_rejected() {
    let outcome = patch(
        "abcdef",
        json!({"schemaVersion": 1, "operations": [
            {"op": "replace", "span": {"startByte": 0, "endByte": 3}, "text": "X"},
            {"op": "delete", "span": {"startByte": 2, "endByte": 4}}
        ]}),
    );
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST8005"),
        "{:?}",
        outcome.diagnostics
    );
    assert!(outcome.patched_text.is_none());
}

#[test]
fn base_hash_mismatch_is_rejected() {
    let outcome = patch(
        "abcdef",
        json!({"schemaVersion": 1, "baseSha256": "deadbeef", "operations": [
            {"op": "delete", "span": {"startByte": 0, "endByte": 1}}
        ]}),
    );
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST8002"),
        "{:?}",
        outcome.diagnostics
    );
    assert!(outcome.patched_text.is_none());
}

#[test]
fn matching_base_hash_is_accepted() {
    let hash = sha256_hex("abcdef");
    let outcome = patch(
        "abcdef",
        json!({"schemaVersion": 1, "baseSha256": hash, "operations": [
            {"op": "delete", "span": {"startByte": 0, "endByte": 1}}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    assert_eq!(outcome.patched_text.as_deref(), Some("bcdef"));
}

#[test]
fn rename_function_rewrites_definition_and_call_sites() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "function/helper", "newName": "assist"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(patched.contains("(defn assist"));
    assert!(patched.contains("(assist 2)"));
    assert!(patched.contains("(assist y)"));
    assert!(!patched.contains("helper"));
    let compile = outcome.compile.expect("compile");
    assert!(!compile.has_errors(), "{:?}", compile.diagnostics);
}

#[test]
fn rename_local_respects_shadowing() {
    let source = "(defn main () unit\n  (let ((x i64 1))\n    (let ((x i64 2))\n      (println x))\n    (println x)))\n";
    // Rename the outer x: find its id via inspect first.
    let compile = compile_source("test.lust".to_owned(), source.to_owned());
    let inspection = inspect_program(&compile.checked.expect("checked").program);
    let outer = inspection
        .definitions
        .iter()
        .find(|definition| definition.name == "x")
        .expect("outer x");
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": outer.id, "newName": "outer-x"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    // The outer binding and the outer println reference are renamed;
    // the inner shadowing binding and its reference are untouched.
    assert!(patched.contains("(outer-x i64 1)"));
    assert!(patched.contains("(x i64 2)"));
    assert!(patched.matches("outer-x").count() == 2, "{}", patched);
    assert!(patched.matches("(println x)").count() == 1, "{}", patched);
}

#[test]
fn rename_inside_macro_arguments_uses_natural_spans() {
    // Expansion keeps argument spans precise, so references inside macro
    // arguments slice exactly and rename proceeds; the rewritten source
    // re-expands to the new name in every substituted copy.
    let source = "(defmacro twice (body)\n  (quasiquote (do (unquote body) (unquote body))))\n\n(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (twice (println (helper 1))))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "function/helper", "newName": "assist"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(
        patched.contains("(twice (println (assist 1)))"),
        "{}",
        patched
    );
    assert!(patched.contains("(defn assist"));
    let compile = outcome.compile.expect("compile");
    assert!(!compile.has_errors(), "{:?}", compile.diagnostics);
}

#[test]
fn rename_inside_macro_templates_rewrites_the_definition() {
    // Template-generated references slice into the defmacro body, so
    // renaming rewrites the template itself and every invocation picks up
    // the new name on re-expansion.
    let source = "(defmacro call-it ()\n  (quasiquote (helper 1)))\n\n(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (println (call-it)))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "function/helper", "newName": "assist"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(patched.contains("(quasiquote (assist 1))"), "{}", patched);
    assert!(patched.contains("(defn assist"));
    assert!(patched.contains("(println (call-it))"), "{}", patched);
    let compile = outcome.compile.expect("compile");
    assert!(!compile.has_errors(), "{:?}", compile.diagnostics);
}

#[test]
fn insert_definition_at_eof_uses_blank_line_separation() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "insert-definition", "text": "(defn extra () unit pass)"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(
        patched.ends_with("    (println (helper y))))\n\n(defn extra () unit pass)\n"),
        "{}",
        patched
    );
}

#[test]
fn insert_definition_after_anchor() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "insert-definition", "text": "(defn extra () unit pass)", "after": "function/helper"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(
        patched.contains("(+ x 1))\n\n(defn extra () unit pass)\n\n(defn main"),
        "{}",
        patched
    );
}

#[test]
fn delete_definition_consumes_separation_whitespace() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "delete-definition", "id": "function/helper"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    assert_eq!(
        outcome.patched_text.as_deref(),
        Some("(defn main () unit\n  (let ((y i64 (helper 2)))\n    (println (helper y))))\n")
    );
}

#[test]
fn delete_last_definition_keeps_single_trailing_newline() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "delete-definition", "id": "function/main"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    assert_eq!(
        outcome.patched_text.as_deref(),
        Some("(defn helper ((x i64)) i64 (+ x 1))\n")
    );
}

#[test]
fn replace_definition_is_exact() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "replace-definition", "id": "function/helper", "text": "(defn helper ((x i64)) i64 (+ x 2))"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(patched.contains("(+ x 2)"));
    assert!(patched.starts_with("(defn helper ((x i64)) i64 (+ x 2))\n\n(defn main"));
}

#[test]
fn patched_result_is_recompiled() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "replace", "span": {"startByte": 25, "endByte": 26}, "text": "str"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let compile = outcome.compile.expect("compile");
    // x is declared i64 but annotated str now: the patched compile must
    // report the mismatch so agents see consequences immediately.
    assert!(compile.has_errors(), "{:?}", compile.diagnostics);
}

#[test]
fn malformed_operations_collect_errors() {
    let (_, diagnostics) = parse_patch_document(&json!({"schemaVersion": 1, "operations": [
        {"op": "replace", "span": {"startByte": 0}},
        {"op": "frobnicate"},
        {"text": "x"}
    ]}));
    assert!(diagnostics.len() >= 3, "{:?}", diagnostics);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST8003"),
        "{:?}",
        diagnostics
    );
}

#[test]
fn unknown_definition_id_lists_available() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "delete-definition", "id": "function/nope"}
        ]}),
    );
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST8006"),
        "{:?}",
        outcome.diagnostics
    );
}

#[test]
fn mid_character_spans_are_rejected() {
    // é is two bytes in UTF-8.
    let outcome = patch(
        "éabc",
        json!({"schemaVersion": 1, "operations": [
            {"op": "delete", "span": {"startByte": 1, "endByte": 3}}
        ]}),
    );
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST8004"),
        "{:?}",
        outcome.diagnostics
    );
}

#[test]
fn rename_parameter_rewrites_annotation_and_body_references() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "function/helper/param/x", "newName": "value"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(
        patched.contains("(defn helper ((value i64)) i64 (+ value 1))"),
        "{}",
        patched
    );
    // main's local y is untouched.
    assert!(patched.contains("(y i64"));
    let compile = outcome.compile.expect("compile");
    assert!(!compile.has_errors(), "{:?}", compile.diagnostics);
}

#[test]
fn rename_match_binding() {
    let source = "\n(defn main () unit\n  (match (make (Maybe i64) (Some 1))\n    ((Some x) (println x))\n    ((None) pass)))\n";
    let compile = compile_source("test.lust".to_owned(), source.to_owned());
    let inspection = inspect_program(&compile.checked.expect("checked").program);
    let binding = inspection
        .definitions
        .iter()
        .find(|definition| definition.kind == "match-binding")
        .expect("match binding");
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": binding.id, "newName": "inner"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(
        patched.contains("(Some inner) (println inner)"),
        "{}",
        patched
    );
}

#[test]
fn rename_overlapping_span_edit_is_rejected() {
    // A span edit covering the whole defn overlaps the rename's edits.
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "function/helper", "newName": "assist"},
            {"op": "replace", "span": {"startByte": 0, "endByte": 20}, "text": "(defn x"}
        ]}),
    );
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST8005"),
        "{:?}",
        outcome.diagnostics
    );
}

#[test]
fn rename_rejects_invalid_identifier() {
    let outcome = patch(
        SAMPLE,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "function/helper", "newName": "not valid"}
        ]}),
    );
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST8009"),
        "{:?}",
        outcome.diagnostics
    );
}

#[test]
fn generic_definition_ids_resolve() {
    let source = "(defstruct (Box T) (value T))\n\n(defn main () unit pass)\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "delete-definition", "id": "struct/Box"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    assert_eq!(
        outcome.patched_text.as_deref(),
        Some("(defn main () unit pass)\n")
    );
}

#[test]
fn struct_rename_rewrites_annotations_make_and_definitions() {
    let source = "(defstruct Point (x f64) (y f64))\n\n(defn move ((p Point)) Point\n  (make Point (x (field p x)) (y (field p y))))\n\n(defn main () unit\n  (let ((origin Point (move (make Point (x 1.0) (y 2.0)))))\n    (println (field origin x))))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "struct/Point", "newName": "Vec2"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(patched.contains("(defstruct Vec2"), "{}", patched);
    assert!(patched.contains("((p Vec2)) Vec2"), "{}", patched);
    assert!(patched.contains("(make Vec2"), "{}", patched);
    assert!(patched.contains("(origin Vec2"), "{}", patched);
    assert!(!patched.contains("Point"), "{}", patched);
    assert!(
        outcome
            .compile
            .as_ref()
            .is_some_and(|compile| !compile.has_errors())
    );
}

#[test]
fn struct_rename_reaches_nested_and_vector_annotations() {
    // User-type tokens inside (vec T), (ref T), casts, and vector element
    // annotations are all tracked references.
    let source = "(defstruct Node (value i64) (children (vec Node)))\n\n(defn first-node ((nodes (vec Node))) (ref Node)\n  (at-ref nodes 0))\n\n(defn main () unit\n  (let ((tree Node (make Node (value 1) (children (vector Node)))))\n    (println (field tree value))))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "struct/Node", "newName": "TreeNode"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(patched.contains("(children (vec TreeNode))"), "{}", patched);
    assert!(
        patched.contains("((nodes (vec TreeNode))) (ref TreeNode)"),
        "{}",
        patched
    );
    assert!(patched.contains("(vector TreeNode)"), "{}", patched);
    assert!(patched.contains("(tree TreeNode"), "{}", patched);
    assert!(!patched.contains("(vec Node)"), "{}", patched);
    assert!(!patched.contains("(ref Node)"), "{}", patched);
    assert!(!patched.contains("(vector Node)"), "{}", patched);
    assert!(
        outcome
            .compile
            .as_ref()
            .is_some_and(|compile| !compile.has_errors())
    );
}

#[test]
fn generic_struct_rename_rewrites_instantiated_annotations() {
    let source = "(defstruct (Pair2 A B) (first A) (second B))\n\n(defn make-pair (A B) ((a A) (b B)) (Pair2 A B)\n  (make (Pair2 A B) (first a) (second b)))\n\n(defn main () unit\n  (let ((pair (Pair2 i64 str) (make-pair 1 \"x\")))\n    (println (field pair second))))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "struct/Pair2", "newName": "Duo"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(patched.contains("(defstruct (Duo A B)"), "{}", patched);
    assert!(patched.contains("(Duo A B)"), "{}", patched);
    assert!(patched.contains("(pair (Duo i64 str)"), "{}", patched);
    // Type parameters are not type references and must be untouched.
    assert!(patched.contains("(first A)"), "{}", patched);
    assert!(
        outcome
            .compile
            .as_ref()
            .is_some_and(|compile| !compile.has_errors())
    );
}

#[test]
fn enum_rename_rewrites_annotations_and_construction() {
    let source = "(defenum (Opt T) (None) (Some T))\n\n(defn unwrap-or (T) ((value (Opt T)) (default T)) T\n  (match value\n    ((Some x) x)\n    ((None) default)))\n\n(defn main () unit\n  (println (unwrap-or (make (Opt i64) (Some 9)) 3)))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "enum/Opt", "newName": "Optional"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(patched.contains("(defenum (Optional T)"), "{}", patched);
    assert!(patched.contains("((value (Optional T))"), "{}", patched);
    assert!(patched.contains("(make (Optional i64)"), "{}", patched);
    // Variant names and pattern contents are unaffected by the enum rename.
    assert!(patched.contains("(Some 9)"), "{}", patched);
    assert!(patched.contains("((Some x) x)"), "{}", patched);
    assert!(
        outcome
            .compile
            .as_ref()
            .is_some_and(|compile| !compile.has_errors())
    );
}

#[test]
fn variant_rename_rewrites_patterns_and_construction() {
    let source = "(defenum (Opt T) (None) (Some T))\n\n(defn unwrap-or (T) ((value (Opt T)) (default T)) T\n  (match value\n    ((Some x) x)\n    ((None) default)))\n\n(defn main () unit\n  (println (unwrap-or (make (Opt i64) (Some 9)) 3)))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "enum/Opt/variant/Some", "newName": "Just"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(
        patched.contains("(Just T))"),
        "definition rewritten: {}",
        patched
    );
    assert!(
        patched.contains("((Just x) x)"),
        "pattern rewritten: {}",
        patched
    );
    assert!(
        patched.contains("(Just 9)"),
        "construction rewritten: {}",
        patched
    );
    assert!(
        patched.contains("(None)"),
        "sibling variant untouched: {}",
        patched
    );
    assert!(
        outcome
            .compile
            .as_ref()
            .is_some_and(|compile| !compile.has_errors())
    );
}

#[test]
fn field_rename_is_type_directed() {
    // Two structs share a field name; renaming one must not touch the other.
    let source = "(defstruct Alpha (count i64))\n(defstruct Beta (count i64))\n\n(defn main () unit\n  (let ((mut a Alpha (make Alpha (count 1))))\n    (set! (field a count) 2)\n    (println (field a count)))\n  (let ((b Beta (make Beta (count 3))))\n    (println (field b count))))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "struct/Alpha/field/count", "newName": "total"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    assert!(
        patched.contains("(defstruct Alpha (total i64))"),
        "{}",
        patched
    );
    assert!(patched.contains("(make Alpha (total 1))"), "{}", patched);
    assert!(
        patched.contains("(set! (field a total) 2)"),
        "assignment place rewritten: {}",
        patched
    );
    assert!(patched.contains("(println (field a total))"), "{}", patched);
    assert!(
        patched.contains("(defstruct Beta (count i64))"),
        "Beta untouched: {}",
        patched
    );
    assert!(
        patched.contains("(println (field b count))"),
        "Beta uses untouched: {}",
        patched
    );
    assert!(
        outcome
            .compile
            .as_ref()
            .is_some_and(|compile| !compile.has_errors())
    );
}

#[test]
fn type_rename_inside_macro_templates_and_arguments() {
    let source = "(defmacro make-maybe (value)\n  (quasiquote (make (Opt i64) (Some (unquote value)))))\n\n(defenum (Opt T) (None) (Some T))\n\n(defn main () unit\n  (let ((x (Opt i64) (make-maybe 4)))\n    (println 1)))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "enum/Opt", "newName": "Optional"}
        ]}),
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    let patched = outcome.patched_text.expect("patched");
    // Template occurrence rewritten inside the defmacro body.
    assert!(
        patched.contains("(make (Optional i64)"),
        "template rewritten: {}",
        patched
    );
    // Argument-position annotation in the invocation rewritten.
    assert!(
        patched.contains("(x (Optional i64)"),
        "invocation rewritten: {}",
        patched
    );
    assert!(
        outcome
            .compile
            .as_ref()
            .is_some_and(|compile| !compile.has_errors())
    );
}

#[test]
fn type_rename_rejects_lowercase_names() {
    let source = "(defstruct Point (x f64) (y f64))\n\n(defn main () unit pass)\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "struct/Point", "newName": "point2"}
        ]}),
    );
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST8009"),
        "{:?}",
        outcome.diagnostics
    );
}

#[test]
fn value_rename_rejects_invalid_identifiers() {
    let source =
        "(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit (println (helper 1)))\n";
    let outcome = patch(
        source,
        json!({"schemaVersion": 1, "operations": [
            {"op": "rename", "id": "function/helper", "newName": "9lives"}
        ]}),
    );
    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST8009"),
        "{:?}",
        outcome.diagnostics
    );
}
