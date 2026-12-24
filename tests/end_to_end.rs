use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn run_pth(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_parenthium"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("pth executable runs")
}

fn write(path: &Path, text: &str) {
    fs::write(path, text).expect("test source writes");
}

fn json_stdout(output: &Output) -> Value {
    assert!(
        !output.stdout.is_empty(),
        "missing JSON stdout: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("stdout is JSON")
}

#[test]
fn builds_and_runs_hello() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("hello.pth");
    write(&source, "(defn main () unit\n  (println \"hello\"))\n");
    let output = run_pth(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["ok"], true);
    assert_eq!(json["stdout"], "hello\n");
}

#[test]
fn prelude_macros_expand_and_execute() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("macros.pth");
    write(
        &source,
        "(defn main () unit\n  (when true (println \"when\"))\n  (unless false (println \"unless\")))\n",
    );
    let output = run_pth(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "when\nunless\n");
}

#[test]
fn ownership_error_is_structured_and_remapped() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bad.pth");
    write(
        &source,
        "(defn consume ((xs (vec i64))) unit\n  pass)\n\n(defn main () unit\n  (let ((values (vec i64) (vector i64 1 2 3)))\n    (consume values)\n    (consume values)))\n",
    );
    let output = run_pth(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let ownership = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["backendCode"] == "E0382")
        .expect("E0382 diagnostic");
    assert_eq!(ownership["span"]["path"], source.display().to_string());
    assert_eq!(ownership["span"]["line"], 7);
    assert!(ownership["fixes"].as_array().unwrap().iter().any(|fix| {
        fix["edits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edit| edit["replacement"] == "(clone ")
    }));
}

#[test]
fn inspect_reports_resolved_call_graph_facts() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("fib.pth");
    write(
        &source,
        "(defn fib ((n i64)) i64\n  (if (< n 2)\n    n\n    (+ (fib (- n 1)) (fib (- n 2)))))\n\n(defn main () unit\n  (println (fib 4)))\n",
    );
    let output = run_pth(
        &["inspect", source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = json_stdout(&output);
    assert!(
        json["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|definition| definition["id"] == "function/fib")
    );
    assert!(
        json["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reference| {
                reference["kind"] == "call" && reference["target"] == "function/fib"
            })
    );
}

#[test]
fn mechanical_parser_fix_merges_nested_missing_delimiters() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("broken.pth");
    write(&source, "(defn main () unit\n  (println \"x\"\n");
    let output = run_pth(
        &["fix", source.to_str().unwrap(), "--dry-run", "--json"],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let json = json_stdout(&output);
    assert_eq!(
        json["repairedSource"],
        "(defn main () unit\n  (println \"x\"\n))"
    );
}

#[test]
fn reviewed_backend_fixes_are_translated_to_surface_syntax_and_verified() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("ownership.pth");
    write(
        &source,
        "(defn consume ((xs (vec i64))) unit\n  pass)\n\n(defn main () unit\n  (let ((values (vec i64) (vector i64 1 2 3)))\n    (consume values)\n    (consume values)))\n",
    );
    let output = run_pth(
        &[
            "fix",
            source.to_str().unwrap(),
            "--apply-reviewed",
            "--json",
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(json["verificationOk"], true);
    let repaired = fs::read_to_string(&source).unwrap();
    assert!(repaired.contains("((_xs (vec i64)))"), "{repaired}");
    assert!(repaired.contains("(consume (clone values))"), "{repaired}");

    let verify = run_pth(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let verify_json = json_stdout(&verify);
    assert_eq!(verify_json["ok"], true);
}

#[test]
fn enums_construct_match_and_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("enums.pth");
    write(
        &source,
        "(defenum Maybe\n  (None)\n  (Some i64))\n\n(defn unwrap-or ((value Maybe) (default i64)) i64\n  (match value\n    ((Some x) x)\n    ((None) default)))\n\n(defn main () unit\n  (println (unwrap-or (make Maybe (Some 41)) 0))\n  (println (unwrap-or (make Maybe (None)) 7)))\n",
    );
    let output = run_pth(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(json["stdout"], "41\n7\n");
}

#[test]
fn non_exhaustive_match_is_a_frontend_diagnostic() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bad-match.pth");
    write(
        &source,
        "(defenum Maybe\n  (None)\n  (Some i64))\n\n(defn f ((value Maybe)) i64\n  (match value\n    ((Some x) x)))\n\n(defn main () unit pass)\n",
    );
    let output = run_pth(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| {
                diagnostic["code"] == "PTH3029"
                    && diagnostic["message"].as_str().unwrap().contains("None")
            })
    );
}

#[test]
fn formatter_preserves_supported_comments_and_rewrites_canonical_layout() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("comments.pth");
    write(
        &source,
        "; module docs\n(defn main () unit (println \"hi\")) ; trailing\n\n; footer\n",
    );
    let output = run_pth(
        &["fmt", source.to_str().unwrap(), "--write", "--json"],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        fs::read_to_string(&source).unwrap(),
        "; module docs\n(defn main () unit\n  (println \"hi\"))  ; trailing\n\n; footer\n"
    );
    let check = run_pth(&["fmt", source.to_str().unwrap(), "--json"], temp.path());
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
}

#[test]
fn mutable_places_and_for_loops_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("places.pth");
    write(
        &source,
        "(defstruct Counter\n  (count i64)\n  (values (vec i64)))\n\n(defn bump ((counter (mutref Counter))) unit\n  (set! (field counter count) (+ (field counter count) 1)))\n\n(defn main () unit\n  (let ((mut counter Counter (make Counter (count 0) (values (vector i64 1 2 3)))))\n    (bump (mutref counter))\n    (set! (at (field counter values) 0) 9)\n    (push! (field counter values) 4)\n    (println (field counter count))\n    (println (at (field counter values) 0))\n    (for ((value (mutref i64)) (mutref (field counter values)))\n      (set! (deref value) (+ (deref value) 10)))\n    (let ((mut total i64 0))\n      (for ((value (ref i64)) (ref (field counter values)))\n        (set! total (+ total (deref value))))\n      (println total))))\n",
    );
    let output = run_pth(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(json["stdout"], "1\n9\n58\n");
}

#[test]
fn inspect_reports_for_bindings_and_nested_writes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("inspect-places.pth");
    write(
        &source,
        "(defn main () unit\n  (let ((mut xs (vec i64) (vector i64 1)))\n    (for ((x (ref i64)) (ref xs))\n      (println (deref x)))\n    (set! (at xs 0) 2)))\n",
    );
    let output = run_pth(
        &["inspect", source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = json_stdout(&output);
    assert!(
        json["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|definition| definition["kind"] == "for-binding" && definition["name"] == "x")
    );
    assert!(
        json["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reference| {
                reference["kind"] == "write"
                    && reference["name"] == "xs"
                    && reference["target"].as_str().unwrap().contains("/local/xs@")
            }),
        "{}",
        json["references"]
    );
}

#[test]
fn matches_through_references_without_moving() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("refmatch.pth");
    write(
        &source,
        "(defenum Maybe\n  (None)\n  (Some i64))\n\n(defn read-or ((value (ref Maybe)) (default i64)) i64\n  (match value\n    ((Some x) (deref x))\n    ((None) default)))\n\n(defn increment ((value (mutref Maybe))) unit\n  (match value\n    ((Some x) (set! (deref x) (+ (deref x) 1)))\n    ((None) pass)))\n\n(defn main () unit\n  (let ((mut value Maybe (make Maybe (Some 41))))\n    (println (read-or (ref value) 0))\n    (increment (mutref value))\n    (println (read-or (ref value) 0))))\n",
    );
    let output = run_pth(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(json["stdout"], "41\n42\n");
}

#[test]
fn nested_patterns_execute_and_mutate_through_references() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("patterns.pth");
    write(
        &source,
        "(defenum Maybe\n  (None)\n  (Some i64))\n\n(defenum Response\n  (Empty)\n  (Single Maybe)\n  (Pair Maybe Maybe))\n\n(defn score ((response Response)) i64\n  (match response\n    ((Empty) -1)\n    ((Single (Some x)) x)\n    ((Single (None)) 0)\n    ((Pair (Some x) (Some y)) (+ x y))\n    ((Pair _ _) 9)))\n\n(defn increment ((response (mutref Response))) unit\n  (match response\n    ((Single (Some x)) (set! (deref x) (+ (deref x) 1)))\n    ((Single (None)) pass)\n    ((Pair _ _) pass)\n    ((Empty) pass)))\n\n(defn main () unit\n  (println (score (make Response (Empty))))\n  (let ((mut response Response (make Response (Single (make Maybe (Some 4))))))\n    (increment (mutref response))\n    (println (score response)))\n  (println (score (make Response (Pair (make Maybe (Some 2)) (make Maybe (Some 3))))))\n  (println (score (make Response (Pair (make Maybe (None)) (make Maybe (Some 3)))))))\n",
    );
    let output = run_pth(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(json["stdout"], "-1\n5\n5\n9\n");
}

#[test]
fn incomplete_nested_pattern_coverage_is_a_frontend_diagnostic() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bad-nested-match.pth");
    write(
        &source,
        "(defenum Maybe\n  (None)\n  (Some i64))\n\n(defenum Response\n  (Empty)\n  (Single Maybe))\n\n(defn score ((response Response)) i64\n  (match response\n    ((Empty) -1)\n    ((Single (Some x)) x)))\n\n(defn main () unit pass)\n",
    );
    let output = run_pth(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| {
                diagnostic["code"] == "PTH3029"
                    && diagnostic["message"]
                        .as_str()
                        .unwrap()
                        .contains("nested patterns")
            })
    );
}

#[test]
fn inspect_reports_nested_match_binding_reference_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("inspect-nested.pth");
    write(
        &source,
        "(defenum Maybe\n  (None)\n  (Some i64))\n\n(defenum Response\n  (Empty)\n  (Single Maybe))\n\n(defn f ((response (ref Response))) i64\n  (match response\n    ((Single (Some x)) (deref x))\n    ((Single (None)) 0)\n    ((Empty) -1)))\n\n(defn main () unit pass)\n",
    );
    let output = run_pth(
        &["inspect", source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = json_stdout(&output);
    assert!(
        json["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|definition| {
                definition["kind"] == "match-binding"
                    && definition["name"] == "x"
                    && definition["signature"] == "(ref i64)"
            }),
        "{}",
        json["definitions"]
    );
}

#[test]
fn generics_execute_and_infer_numeric_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("generics.pth");
    write(
        &source,
        "(defstruct (Pair2 A B)\n  (first A)\n  (second B))\n\n(defenum (Maybe T)\n  (None)\n  (Some T))\n\n(defn make-pair (A B) ((a A) (b B)) (Pair2 A B)\n  (make (Pair2 A B) (first a) (second b)))\n\n(defn second-of (A B) ((pair (Pair2 A B))) B\n  (field pair second))\n\n(defn unwrap-or (T) ((value (Maybe T)) (default T)) T\n  (match value\n    ((Some x) x)\n    ((None) default)))\n\n(defn identity (T) ((x T)) T\n  x)\n\n(defn main () unit\n  (println (second-of (make-pair 1 \"x\")))\n  (println (unwrap-or (make (Maybe i64) (Some 9)) 3))\n  (println (unwrap-or (make (Maybe i64) (None)) 3))\n  (let ((small u8 (identity 4)))\n    (println small)))\n",
    );
    let output = run_pth(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "x\n9\n3\n4\n");
}

#[test]
fn generic_inference_conflicts_are_frontend_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bad-generics.pth");
    write(
        &source,
        "(defn same (T) ((x T) (y T)) T\n  x)\n\n(defn main () unit\n  (println (same 1 true)))\n",
    );
    let output = run_pth(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["code"] == "PTH3033"),
        "{}",
        json["diagnostics"]
    );
}

#[test]
fn inspect_reports_generic_signatures_and_instantiated_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("inspect-generics.pth");
    write(
        &source,
        "(defstruct (Box T)\n  (value T))\n\n(defn identity (T) ((x T)) T\n  x)\n\n(defn main () unit\n  (let ((box (Box i64) (make (Box i64) (value 1))))\n    (println (identity (field box value)))))\n",
    );
    let output = run_pth(
        &["inspect", source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = json_stdout(&output);
    let definitions = json["definitions"].as_array().unwrap();
    assert!(
        definitions
            .iter()
            .any(|definition| definition["kind"] == "struct"
                && definition["signature"] == "(T) ((value T))"),
        "{}",
        json["definitions"]
    );
    assert!(
        definitions
            .iter()
            .any(|definition| definition["kind"] == "function"
                && definition["name"] == "identity"
                && definition["signature"] == "(T) ((x T)) T"),
        "{}",
        json["definitions"]
    );
    assert!(
        definitions
            .iter()
            .any(|definition| definition["kind"] == "local"
                && definition["name"] == "box"
                && definition["signature"] == "(Box i64)"),
        "{}",
        json["definitions"]
    );
}
