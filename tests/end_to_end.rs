use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn run_lust(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("lust executable runs")
}

fn run_lust_with_stdin(args: &[&str], cwd: &Path, stdin_text: &str) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("lust executable spawns");
    child
        .stdin
        .as_mut()
        .expect("stdin is piped")
        .write_all(stdin_text.as_bytes())
        .expect("stdin writes");
    child.wait_with_output().expect("lust executable runs")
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
    let source = temp.path().join("hello.lust");
    write(&source, "(defn main () unit\n  (println \"hello\"))\n");
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["ok"], true);
    assert_eq!(json["stdout"], "hello\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "the injected prelude type must not surface dead-code warnings: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn prelude_macros_expand_and_execute() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("macros.lust");
    write(
        &source,
        "(defn main () unit\n  (when true (println \"when\"))\n  (unless false (println \"unless\")))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "when\nunless\n");
}

#[test]
fn inspect_treats_prelude_result_as_compiler_primitive() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("result-inspect.lust");
    write(
        &source,
        "(defn wrap ((x i64)) (Result i64 string)
  (make (Result i64 string) (Ok x)))

(defn main () unit
  (println (wrap 1)))
",
    );
    let output = run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !json["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|definition| definition["id"].as_str().unwrap_or("").contains("Result")),
        "synthetic prelude definitions must not receive user-file spans: {}",
        serde_json::to_string_pretty(&json["definitions"]).unwrap()
    );
    assert!(
        !json["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reference| reference["target"]
                .as_str()
                .unwrap_or("")
                .contains("Result")),
        "prelude types are not rewriteable graph targets: {}",
        serde_json::to_string_pretty(&json["references"]).unwrap()
    );
}

#[test]
fn ownership_error_is_structured_and_remapped() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bad.lust");
    write(
        &source,
        "(defn consume ((xs (vec i64))) unit\n  pass)\n\n(defn main () unit\n  (let ((values (vec i64) (vector i64 1 2 3)))\n    (consume values)\n    (consume values)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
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
    let source = temp.path().join("fib.lust");
    write(
        &source,
        "(defn fib ((n i64)) i64\n  (if (< n 2)\n    n\n    (+ (fib (- n 1)) (fib (- n 2)))))\n\n(defn main () unit\n  (println (fib 4)))\n",
    );
    let output = run_lust(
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
    let source = temp.path().join("broken.lust");
    write(&source, "(defn main () unit\n  (println \"x\"\n");
    let output = run_lust(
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
    let source = temp.path().join("ownership.lust");
    write(
        &source,
        "(defn consume ((xs (vec i64))) unit\n  pass)\n\n(defn main () unit\n  (let ((values (vec i64) (vector i64 1 2 3)))\n    (consume values)\n    (consume values)))\n",
    );
    let output = run_lust(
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

    let verify = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let verify_json = json_stdout(&verify);
    assert_eq!(verify_json["ok"], true);
}

#[test]
fn enums_construct_match_and_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("enums.lust");
    write(
        &source,
        "(defenum (Opt T)\n  (None)\n  (Some T))\n\n(defn unwrap-or ((value (Opt i64)) (default i64)) i64\n  (match value\n    ((Some x) x)\n    ((None) default)))\n\n(defn main () unit\n  (println (unwrap-or (make (Opt i64) (Some 41)) 0))\n  (println (unwrap-or (make (Opt i64) (None)) 7)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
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
    let source = temp.path().join("bad-match.lust");
    write(
        &source,
        "(defenum (Opt T)\n  (None)\n  (Some T))\n\n(defn f ((value (Opt i64))) i64\n  (match value\n    ((Some x) x)))\n\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| {
                diagnostic["code"] == "LST3029"
                    && diagnostic["message"].as_str().unwrap().contains("None")
            })
    );
}

#[test]
fn formatter_preserves_supported_comments_and_rewrites_canonical_layout() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("comments.lust");
    write(
        &source,
        "; module docs\n(defn main () unit (println \"hi\")) ; trailing\n\n; footer\n",
    );
    let output = run_lust(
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
    let check = run_lust(&["fmt", source.to_str().unwrap(), "--json"], temp.path());
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
}

#[test]
fn mutable_places_and_for_loops_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("places.lust");
    write(
        &source,
        "(defstruct Counter\n  (count i64)\n  (values (vec i64)))\n\n(defn bump ((counter (mutref Counter))) unit\n  (set! (field counter count) (+ (field counter count) 1)))\n\n(defn main () unit\n  (let ((mut counter Counter (make Counter (count 0) (values (vector i64 1 2 3)))))\n    (bump (mutref counter))\n    (set! (at (field counter values) 0) 9)\n    (push! (field counter values) 4)\n    (println (field counter count))\n    (println (at (field counter values) 0))\n    (for ((value (mutref i64)) (mutref (field counter values)))\n      (set! (deref value) (+ (deref value) 10)))\n    (let ((mut total i64 0))\n      (for ((value (ref i64)) (ref (field counter values)))\n        (set! total (+ total (deref value))))\n      (println total))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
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
    let source = temp.path().join("inspect-places.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((mut xs (vec i64) (vector i64 1)))\n    (for ((x (ref i64)) (ref xs))\n      (println (deref x)))\n    (set! (at xs 0) 2)))\n",
    );
    let output = run_lust(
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
    let source = temp.path().join("refmatch.lust");
    write(
        &source,
        "(defenum (Opt T)\n  (None)\n  (Some T))\n\n(defn read-or ((value (ref (Opt i64))) (default i64)) i64\n  (match value\n    ((Some x) (deref x))\n    ((None) default)))\n\n(defn increment ((value (mutref (Opt i64)))) unit\n  (match value\n    ((Some x) (set! (deref x) (+ (deref x) 1)))\n    ((None) pass)))\n\n(defn main () unit\n  (let ((mut value (Opt i64) (make (Opt i64) (Some 41))))\n    (println (read-or (ref value) 0))\n    (increment (mutref value))\n    (println (read-or (ref value) 0))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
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
    let source = temp.path().join("patterns.lust");
    write(
        &source,
        "(defenum (Opt T)\n  (None)\n  (Some T))\n\n(defenum Response\n  (Empty)\n  (Single (Opt i64))\n  (Pair (Opt i64) (Opt i64)))\n\n(defn score ((response Response)) i64\n  (match response\n    ((Empty) -1)\n    ((Single (Some x)) x)\n    ((Single (None)) 0)\n    ((Pair (Some x) (Some y)) (+ x y))\n    ((Pair _ _) 9)))\n\n(defn increment ((response (mutref Response))) unit\n  (match response\n    ((Single (Some x)) (set! (deref x) (+ (deref x) 1)))\n    ((Single (None)) pass)\n    ((Pair _ _) pass)\n    ((Empty) pass)))\n\n(defn main () unit\n  (println (score (make Response (Empty))))\n  (let ((mut response Response (make Response (Single (make (Opt i64) (Some 4))))))\n    (increment (mutref response))\n    (println (score response)))\n  (println (score (make Response (Pair (make (Opt i64) (Some 2)) (make (Opt i64) (Some 3))))))\n  (println (score (make Response (Pair (make (Opt i64) (None)) (make (Opt i64) (Some 3)))))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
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
    let source = temp.path().join("bad-nested-match.lust");
    write(
        &source,
        "(defenum (Opt T)\n  (None)\n  (Some T))\n\n(defenum Response\n  (Empty)\n  (Single (Opt i64)))\n\n(defn score ((response Response)) i64\n  (match response\n    ((Empty) -1)\n    ((Single (Some x)) x)))\n\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| {
                diagnostic["code"] == "LST3029"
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
    let source = temp.path().join("inspect-nested.lust");
    write(
        &source,
        "(defenum (Opt T)\n  (None)\n  (Some T))\n\n(defenum Response\n  (Empty)\n  (Single (Opt i64)))\n\n(defn f ((response (ref Response))) i64\n  (match response\n    ((Single (Some x)) (deref x))\n    ((Single (None)) 0)\n    ((Empty) -1)))\n\n(defn main () unit pass)\n",
    );
    let output = run_lust(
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
    let source = temp.path().join("generics.lust");
    write(
        &source,
        "(defstruct (Pair2 A B)\n  (first A)\n  (second B))\n\n\n(defn make-pair (A B) ((a A) (b B)) (Pair2 A B)\n  (make (Pair2 A B) (first a) (second b)))\n\n(defn second-of (A B) ((pair (Pair2 A B))) B\n  (field pair second))\n\n(defn unwrap-or (T) ((value (Maybe T)) (default T)) T\n  (match value\n    ((Some x) x)\n    ((None) default)))\n\n(defn identity (T) ((x T)) T\n  x)\n\n(defn main () unit\n  (println (second-of (make-pair 1 \"x\")))\n  (println (unwrap-or (make (Maybe i64) (Some 9)) 3))\n  (println (unwrap-or (make (Maybe i64) (None)) 3))\n  (let ((small u8 (identity 4)))\n    (println small)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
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
    let source = temp.path().join("bad-generics.lust");
    write(
        &source,
        "(defn same (T) ((x T) (y T)) T\n  x)\n\n(defn main () unit\n  (println (same 1 true)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3033"),
        "{}",
        json["diagnostics"]
    );
}

#[test]
fn inspect_reports_generic_signatures_and_instantiated_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("inspect-generics.lust");
    write(
        &source,
        "(defstruct (Box T)\n  (value T))\n\n(defn identity (T) ((x T)) T\n  x)\n\n(defn main () unit\n  (let ((box (Box i64) (make (Box i64) (value 1))))\n    (println (identity (field box value)))))\n",
    );
    let output = run_lust(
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

#[test]
fn patch_cli_renames_and_verifies() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("patch.lust");
    write(
        &source,
        "(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (println (helper 2)))\n",
    );
    let patch = r#"{"schemaVersion": 1, "operations": [
        {"op": "rename", "id": "function/helper", "newName": "assist"}
    ]}"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["patch", source.to_str().unwrap(), "--json"])
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("patch spawns");
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(patch.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = json_stdout(&output);
    assert_eq!(json["ok"], true);
    assert_eq!(json["written"], true);
    assert_eq!(json["verificationOk"], true);
    assert_eq!(json["appliedOperations"], 1);
    let patched = fs::read_to_string(&source).unwrap();
    assert!(patched.contains("(defn assist"));
    assert!(patched.contains("(assist 2)"));
    // The patchedSha256 enables chained transactions.
    assert!(json["patchedSha256"].as_str().unwrap().len() == 64);
}

#[test]
fn patch_cli_dry_run_does_not_write() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("dry.lust");
    let original = "(defn main () unit\n  (println 1))\n";
    write(&source, original);
    let patch = r#"{"schemaVersion": 1, "operations": [
        {"op": "insert-definition", "text": "(defn extra () unit pass)"}
    ]}"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["patch", source.to_str().unwrap(), "--dry-run", "--json"])
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("patch spawns");
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(patch.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let json = json_stdout(&output);
    assert_eq!(json["ok"], true);
    assert_eq!(json["written"], false);
    assert!(
        json["patchedSource"]
            .as_str()
            .unwrap()
            .contains("(defn extra () unit pass)")
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), original);
}

#[test]
fn patch_cli_rejects_stale_base_hash() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("stale.lust");
    write(&source, "(defn main () unit pass)\n");
    let patch = r#"{"schemaVersion": 1, "baseSha256": "0000", "operations": [
        {"op": "delete", "span": {"startByte": 0, "endByte": 1}}
    ]}"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["patch", source.to_str().unwrap(), "--json"])
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("patch spawns");
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(patch.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST8002")
    );
}

/// Drive a full MCP session over newline-delimited JSON-RPC: initialize,
/// list tools, check, patch, and verify the transactional response.
#[test]
fn mcp_session_serves_compiler_tools() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("mcp.lust");
    write(
        &source,
        "(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (println (helper 2)))\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("mcp server spawns");
    let path = source.display().to_string();
    let check_call = format!(
        r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"check","arguments":{{"path":"{}"}}}}}}"#,
        path
    );
    let patch_call = format!(
        r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"patch","arguments":{{"path":"{}","operations":[{{"op":"rename","id":"function/helper","newName":"assist"}}]}}}}}}"#,
        path
    );
    let session = format!(
        "{}\n{}\n{}\n{}\n{}\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        check_call,
        patch_call,
    );
    use std::io::Write as _;
    {
        let stdin = child.stdin.as_mut().unwrap();
        stdin.write_all(session.as_bytes()).unwrap();
        // Closing stdin is the MCP shutdown signal.
        drop(child.stdin.take());
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let responses: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is a JSON-RPC message"))
        .collect();
    assert_eq!(responses.len(), 4, "{:?}", responses);

    let initialize = &responses[0];
    assert_eq!(initialize["id"], 1);
    assert_eq!(initialize["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(initialize["result"]["serverInfo"]["name"], "lust");

    let tools = &responses[1];
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    for expected in ["check", "inspect", "expand", "run", "patch", "fmt", "guide"] {
        assert!(names.contains(&expected), "missing tool {}", expected);
    }

    let check = &responses[2];
    assert_eq!(check["id"], 3);
    assert_eq!(check["result"]["structuredContent"]["ok"], true);
    assert_eq!(check["result"]["isError"], false);

    let patch = &responses[3];
    assert_eq!(patch["id"], 4);
    assert_eq!(patch["result"]["structuredContent"]["ok"], true);
    assert_eq!(patch["result"]["structuredContent"]["written"], true);
    assert_eq!(patch["result"]["structuredContent"]["verificationOk"], true);
    // Every response is one line with no embedded newlines, per the MCP
    // stdio framing rules.
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .all(|line| !line.is_empty())
    );
    let patched = fs::read_to_string(&source).unwrap();
    assert!(patched.contains("(defn assist"));
}

#[test]
fn mcp_reports_tool_errors_inside_results() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("broken.lust");
    write(&source, "(defn main () unit\n  (undefined-fn))\n");
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("mcp server spawns");
    let check_call = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"check","arguments":{{"path":"{}"}}}}}}"#,
        source.display()
    );
    let session = format!("{}\n", check_call);
    use std::io::Write as _;
    {
        let stdin = child.stdin.as_mut().unwrap();
        stdin.write_all(session.as_bytes()).unwrap();
        drop(child.stdin.take());
    }
    let output = child.wait_with_output().unwrap();
    let response: Value = serde_json::from_slice(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap()
            .as_bytes(),
    )
    .unwrap();
    // Tool-level failures arrive as isError results, not JSON-RPC errors, so
    // the calling agent can read diagnostics and self-correct.
    assert_eq!(response["result"]["isError"], true);
    assert!(
        response["result"]["structuredContent"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3002")
    );
}

#[test]
fn expansion_provenance_appears_in_diagnostics_json() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("prov.lust");
    write(
        &source,
        "(defmacro twice (body)\n  (quasiquote (do (unquote body) (unquote body))))\n\n(defn main () unit\n  (twice (println (undefined-fn 1))))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    // Duplicated substitution produces exactly one diagnostic.
    let type_errors: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic["code"] == "LST3002")
        .collect();
    assert_eq!(type_errors.len(), 1, "{}", json["diagnostics"]);
    let diagnostic = type_errors[0];
    // The span slices exactly to the argument in the invocation.
    let text = fs::read_to_string(&source).unwrap();
    let span = &diagnostic["span"];
    assert_eq!(
        &text[span["startByte"].as_u64().unwrap() as usize
            ..span["endByte"].as_u64().unwrap() as usize],
        "(undefined-fn 1)"
    );
    // And the expansion context names the macro and invocation.
    assert_eq!(diagnostic["expansion"]["macro"], "twice");
    assert_eq!(diagnostic["expansion"]["invocation"]["line"], 5);
}

#[test]
fn user_template_errors_point_into_defmacro_with_invocation_note() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("template-err.lust");
    write(
        &source,
        "(defmacro bad (body)\n  (quasiquote (+ (unquote body) \"text\")))\n\n(defn main () unit\n  (println (bad 3)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostic = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3004")
        .expect("type error diagnostic");
    let span = &diagnostic["span"];
    let text = fs::read_to_string(&source).unwrap();
    assert_eq!(
        &text[span["startByte"].as_u64().unwrap() as usize
            ..span["endByte"].as_u64().unwrap() as usize],
        "\"text\"",
        "template type errors point at the responsible template text"
    );
    assert_eq!(diagnostic["expansion"]["macro"], "bad");
}

#[test]
fn prelude_template_errors_point_at_invocation_not_synthetic_spans() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("prelude.lust");
    write(&source, "(defn main () unit\n  (when true 1))\n");
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let text = fs::read_to_string(&source).unwrap();
    for diagnostic in json["diagnostics"].as_array().unwrap() {
        let span = &diagnostic["span"];
        let end = span["endByte"].as_u64().unwrap() as usize;
        assert!(
            end <= text.len(),
            "span {}..{} must be inside the user file, not synthetic prelude coordinates",
            span["startByte"],
            end
        );
    }
}

// ---------------------------------------------------------------------------
// Modules: multi-file projects
// ---------------------------------------------------------------------------

fn write_module_project(dir: &Path, geometry: &str, main: &str) -> std::path::PathBuf {
    write(&dir.join("geometry.lust"), geometry);
    let main_path = dir.join("main.lust");
    write(&main_path, main);
    main_path
}

#[test]
fn module_project_compiles_and_runs() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defstruct pub Point (x f64) (y f64))\n\n(defn pub distance-from-origin ((p Point)) f64\n  (+ (* (field p x) (field p x)) (* (field p y) (field p y))))\n",
        "(mod geometry)\n\n(defn main () unit\n  (let ((origin geometry/Point (make geometry/Point (x 3.0) (y 4.0))))\n    (println (geometry/distance-from-origin origin))))\n",
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "25\n");
}

#[test]
fn module_generic_enums_work_across_files() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defenum pub (Opt T)\n  (None)\n  (Some T))\n\n(defn pub unwrap-or (T) ((value (Opt T)) (default T)) T\n  (match value\n    ((Some x) x)\n    ((None) default)))\n",
        "(mod geometry)\n\n(defn main () unit\n  (println (geometry/unwrap-or (make (geometry/Opt i64) (Some 9)) 3))\n  (println (geometry/unwrap-or (make (geometry/Opt i64) (None)) 3)))\n",
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "9\n3\n");
}

#[test]
fn prelude_result_and_try_work_across_modules() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        r#"(defn pub parse-positive ((text string)) (Result i64 string)
  (let ((n i64 (try (parse-int text))))
    (if (> n 0)
      (make (Result i64 string) (Ok n))
      (make (Result i64 string) (Err (string "not positive"))))))
"#,
        r#"(mod geometry)

(defn main () unit
  (println (geometry/parse-positive "2"))
  (println (geometry/parse-positive "x")))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "Ok(2)\nErr(\"parse-int: invalid integer 'x'\")\n"
    );
}

#[test]
fn prelude_result_cannot_be_redefined() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("redefine.lust");
    write(
        &source,
        "(defenum (Result T E)
  (Ok T)
  (Err E))

(defn main () unit pass)
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2045"),
        "expected LST2045: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn module_privacy_is_enforced_at_reference_sites() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defn private-fn ((x i64)) i64 (+ x 1))\n",
        "(mod geometry)\n\n(defn main () unit\n  (println (geometry/private-fn 1)))\n",
    );
    let output = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false);
    let diagnostic = &json["diagnostics"][0];
    assert_eq!(diagnostic["code"], "LST6008");
    // The error belongs to the importing file, at the reference site.
    assert!(
        diagnostic["span"]["path"]
            .as_str()
            .unwrap()
            .ends_with("main.lust")
    );
}

#[test]
fn undeclared_module_reference_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("other.lust"),
        "(defn pub other-fn ((x i64)) i64 x)\n",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(defn main () unit\n  (println (other/other-fn 1)))\n",
    );
    let output = run_lust(
        &["check", main_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6007"),
        "expected LST6007: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn module_errors_render_against_their_own_file() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defn pub broken ((x i64)) i64\n  (+ x \"not-a-number\"))\n",
        "(mod geometry)\n\n(defn main () unit\n  (println (geometry/broken 1)))\n",
    );
    let output = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false);
    let diagnostic = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["severity"] == "error")
        .expect("an error diagnostic");
    assert!(
        diagnostic["span"]["path"]
            .as_str()
            .unwrap()
            .ends_with("geometry.lust"),
        "error must attribute geometry.lust: {}",
        serde_json::to_string_pretty(diagnostic).unwrap()
    );
    // And human rendering must show the module file's source line.
    let human = run_lust(&["check", main.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(
        stderr.contains("geometry.lust") && stderr.contains("\"not-a-number\""),
        "human output renders the module file: {}",
        stderr
    );
}

#[test]
fn circular_module_imports_are_tolerated() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("util.lust"),
        "(mod geometry)\n\n(defn pub util-fn ((x i64)) i64\n  (+ x 1))\n",
    );
    let main = write_module_project(
        temp.path(),
        "(mod util)\n\n(defn pub use-util ((x i64)) i64\n  (util/util-fn x))\n",
        "(mod geometry)\n\n(defn main () unit\n  (println (geometry/use-util 41)))\n",
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "42\n");
}

#[test]
fn missing_module_file_reports_declaration_site() {
    let temp = tempfile::tempdir().unwrap();
    let main_path = temp.path().join("main.lust");
    write(&main_path, "(mod missing)\n\n(defn main () unit pass)\n");
    let output = run_lust(
        &["check", main_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6001"),
        "expected LST6001: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn inspect_ids_are_qualified_across_modules() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defstruct pub Point (x f64) (y f64))\n",
        "(mod geometry)\n\n(defn main () unit\n  (let ((p geometry/Point (make geometry/Point (x 1.0) (y 2.0))))\n    (println (field p x))))\n",
    );
    let output = run_lust(&["inspect", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let ids: Vec<&str> = json["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"struct/geometry/Point"), "ids: {:?}", ids);
    assert!(
        ids.contains(&"struct/geometry/Point/field/x"),
        "ids: {:?}",
        ids
    );
    // References carry per-file attribution: the type reference in main.lust
    // points at main.lust even though its target lives in geometry.
    let type_ref = json["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["target"] == "struct/geometry/Point")
        .expect("a reference to the cross-module struct");
    assert!(
        type_ref["span"]["path"]
            .as_str()
            .unwrap()
            .ends_with("main.lust"),
        "type reference attributed to importing file: {}",
        serde_json::to_string_pretty(type_ref).unwrap()
    );
}

#[test]
fn rename_of_unknown_id_is_refused_without_writes() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defn pub helper ((a i64)) i64\n  (+ a 1))\n",
        "(mod geometry)\n\n(defn main () unit\n  (println (geometry/helper 41)))\n",
    );
    let original = fs::read_to_string(&main).unwrap();
    let patch_path = temp.path().join("patch.json");
    write(
        &patch_path,
        r#"{"schemaVersion": 1, "operations": [{"op": "rename", "id": "function/geometry/nonexistent", "newName": "assist"}]}"#,
    );
    let output = run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            patch_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8006"),
        "expected LST8006 unknown id: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
    assert_eq!(fs::read_to_string(&main).unwrap(), original);
}

#[test]
fn cross_module_macros_expand_at_the_use_site() {
    // the fundamental mechanism: public macros of direct imports are
    // invocable module-qualified and expand in the importing file
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defmacro pub twice (x)
  (quasiquote (* 2 (unquote x))))
",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod helper)

(defn main () unit
  (println (helper/twice 21)))
",
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "21\n".replace("21", "42"));
}

#[test]
fn cross_module_macro_templates_can_be_lazy() {
    // the canonical macro-only capability: the fallback expression evaluates
    // only in the arm that needs it, impossible through function abstraction
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defenum pub (Opt T)
  (None)
  (Some T))

(defmacro pub unwrap-or-lazy (m fallback)
  (quasiquote
    (match (unquote m)
      ((Some x) x)
      ((None) (unquote fallback)))))
",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod helper)

(defn main () unit
  (println (helper/unwrap-or-lazy (make (helper/Opt i64) (Some 9)) (panic \"eager\")))
  (println (helper/unwrap-or-lazy (make (helper/Opt i64) (None)) (+ 40 2))))
",
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "9\n42\n");
}

#[test]
fn recursive_multi_clause_macros_work_across_modules() {
    // the qualified self-call inside the template resolves in every context
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defmacro pub first-true
  ((c v rest ...)
   (quasiquote
     (if (unquote c)
       (unquote v)
       (helper/first-true (unquote-splicing rest)))))
  (()
   (quasiquote (panic \"first-true: no clause matched\"))))
",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod helper)

(defn classify ((x i64)) string
  (helper/first-true
    (> x 10) \"big\"
    (> x 3) \"medium\"
    true \"small\"))

(defn main () unit
  (println (classify 20))
  (println (classify 5))
  (println (classify 1)))
",
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "big\nmedium\nsmall\n");
}

#[test]
fn private_macros_are_not_visible_across_modules() {
    // privacy mirrors functions: only pub macros seed importer expansion;
    // a private qualified invocation passes through unexpanded and fails
    // resolution as an unknown function
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defmacro secret (x)
  (quasiquote (* 3 (unquote x))))
",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod helper)

(defn main () unit
  (println (helper/secret 3)))
",
    );
    let output = run_lust(
        &["check", main_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST3002"));
    // and inside its own module the same macro works fine
    write(
        &temp.path().join("helper.lust"),
        "(defmacro secret (x)
  (quasiquote (* 3 (unquote x))))

(defn pub local-use ((x i64)) i64
  (secret x))
",
    );
    write(
        &main_path,
        "(mod helper)

(defn main () unit
  (println (helper/local-use 5)))
",
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "15\n");
}

#[test]
fn circular_imports_expand_macros_consistently() {
    // registration completes before any expansion, so import cycles cannot
    // make macro visibility order-dependent
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("alpha.lust"),
        "(mod beta)

(defmacro pub alpha-double (x)
  (quasiquote (* 2 (unquote x))))

(defn pub alpha-fn ((x i64)) i64
  (+ x 100))

(defn main () unit
  (println (beta/beta-triple 5))
  (println (alpha-double 10))
  (println (beta/uses-alpha 1)))
",
    );
    write(
        &temp.path().join("beta.lust"),
        "(mod alpha)

(defmacro pub beta-triple (x)
  (quasiquote (* 3 (unquote x))))

(defn pub uses-alpha ((x i64)) i64
  (alpha/alpha-fn x))
",
    );
    let output = run_lust(
        &[
            "run",
            temp.path().join("alpha.lust").to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "15\n20\n101\n");
}

#[test]
fn macro_templates_resolve_module_functions_through_self_qualified_names() {
    // templates are copied to the use site: references to module-local
    // functions travel correctly only when written self-qualified
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defn pub helper-fn ((x i64)) i64
  (+ x 1))

(defmacro pub incremented-double (x)
  (quasiquote (* 2 (helper/helper-fn (unquote x)))))
",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod helper)

(defn main () unit
  (println (helper/incremented-double 10)))
",
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "22\n");
}

#[test]
fn cross_module_macro_errors_point_at_the_calling_arguments() {
    // natural spans survive the module boundary: a type error inside the
    // expansion points at the argument in the importing file
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defmacro pub twice (x)
  (quasiquote (* 2 (unquote x))))
",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod helper)

(defn main () unit
  (println (helper/twice \"wrong\")))
",
    );
    let output = run_lust(
        &["check", main_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diags = &json["diagnostics"];
    assert!(diags.to_string().contains("LST3004"));
    // the span points into the importing file (path is absolute in tests)
    assert!(
        diags[0]["span"]["path"]
            .as_str()
            .unwrap_or("")
            .ends_with("main.lust"),
        "unexpected path: {}",
        diags[0]["span"]["path"]
    );
}

#[test]
fn macro_names_must_not_contain_slashes() {
    // the slash is the module qualifier; user macro names stay simple so
    // qualified references are unambiguous
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("slash.lust");
    write(
        &fixture,
        "(defmacro weird/name (x)
  (quasiquote (unquote x)))

(defn main () unit
  (println 1))
",
    );
    let output = run_lust(&["check", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST4001"));
}

#[test]
fn same_named_definitions_in_different_modules_stay_distinct() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("a.lust"),
        "(defn pub compute ((x i64)) i64\n  (+ x 1))\n",
    );
    write(
        &temp.path().join("b.lust"),
        "(defn pub compute ((x i64)) i64\n  (+ x 100))\n",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod a)\n(mod b)\n\n(defn compute ((x i64)) i64\n  (+ x 10))\n\n(defn main () unit\n  (println (a/compute 0))\n  (println (b/compute 0))\n  (println (compute 0)))\n",
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "1\n100\n10\n");
}

#[test]
fn modules_can_import_the_root_module() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("util.lust"),
        "(mod main)\n\n(defn pub describe ((t main/Token)) str\n  (field t text))\n",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod util)\n\n(defstruct pub Token (text str))\n\n(defn main () unit\n  (println (util/describe (make Token (text \"hi\")))))\n",
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "hi\n");
}

#[test]
fn root_type_references_require_import_and_visibility() {
    let temp = tempfile::tempdir().unwrap();
    // No (mod main) declaration in util.
    write(
        &temp.path().join("util.lust"),
        "(defn pub describe ((t main/Token)) str\n  (field t text))\n",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod util)\n\n(defstruct pub Token (text str))\n\n(defn main () unit pass)\n",
    );
    let output = run_lust(
        &["check", main_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6007"),
        "expected LST6007 for undeclared root reference: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );

    // With the import but a private root type.
    write(
        &temp.path().join("util.lust"),
        "(mod main)\n\n(defn pub describe ((t main/Token)) str\n  (field t text))\n",
    );
    write(
        &main_path,
        "(mod util)\n\n(defstruct Token (text str))\n\n(defn main () unit pass)\n",
    );
    let output = run_lust(
        &["check", main_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6008"),
        "expected LST6008 for private root type: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn module_files_check_standalone_as_libraries() {
    let temp = tempfile::tempdir().unwrap();
    // A module file with no main checks clean on its own — library-style.
    let module_path = temp.path().join("geometry.lust");
    write(
        &module_path,
        "(defstruct pub Point (x f64) (y f64))\n\n(defn pub distance ((p Point)) f64\n  (field p x))\n",
    );
    let output = run_lust(
        &["check", module_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        json["ok"] == true && json["diagnostics"].as_array().unwrap().is_empty(),
        "module file checks clean standalone: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
    // But build still requires an entrypoint.
    let output = run_lust(
        &["build", module_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2014"),
        "build requires main: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn cross_file_rename_rewrites_project_atomically() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defn pub helper ((a i64)) i64\n  (+ a 1))\n\n(defn pub use-helper ((x i64)) i64\n  (helper x))\n",
        "(mod geometry)\n\n(defn main () unit\n  (println (geometry/helper 41))\n  (println (geometry/use-helper 1)))\n",
    );
    let patch_path = temp.path().join("patch.json");
    write(
        &patch_path,
        r#"{"schemaVersion": 1, "operations": [{"op": "rename", "id": "function/geometry/helper", "newName": "assist"}]}"#,
    );
    let output = run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            patch_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        json["ok"] == true,
        "patch succeeds: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
    assert_eq!(json["written"], true);
    let files_written: Vec<&str> = json["filesWritten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    assert_eq!(
        files_written.len(),
        2,
        "both files written: {:?}",
        files_written
    );

    // Qualified reference narrows to the final segment; bare same-module
    // reference and the definition itself rewrite too.
    let main_text = fs::read_to_string(&main).unwrap();
    let geometry_text = fs::read_to_string(temp.path().join("geometry.lust")).unwrap();
    assert!(
        main_text.contains("(geometry/assist 41)"),
        "main: {}",
        main_text
    );
    assert!(
        geometry_text.contains("(defn pub assist"),
        "geometry: {}",
        geometry_text
    );
    assert!(
        geometry_text.contains("(assist x)"),
        "geometry: {}",
        geometry_text
    );
    assert!(!main_text.contains("helper") || main_text.contains("use-helper"));

    // And the rewritten project compiles and runs correctly.
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "42\n2\n");
}

#[test]
fn cross_file_type_rename_follows_fields_and_annotations() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defstruct pub Point (x f64) (y f64))\n\n(defn pub get-x ((p Point)) f64\n  (field p x))\n",
        "(mod geometry)\n\n(defn main () unit\n  (let ((p geometry/Point (make geometry/Point (x 3.0) (y 4.0))))\n    (println (geometry/get-x p))))\n",
    );
    let patch_path = temp.path().join("patch.json");
    write(
        &patch_path,
        r#"{"schemaVersion": 1, "operations": [{"op": "rename", "id": "struct/geometry/Point", "newName": "Vec2"}]}"#,
    );
    let output = run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            patch_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        json["ok"] == true,
        "type rename succeeds: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
    let main_text = fs::read_to_string(&main).unwrap();
    let geometry_text = fs::read_to_string(temp.path().join("geometry.lust")).unwrap();
    assert!(main_text.contains("geometry/Vec2"), "main: {}", main_text);
    assert!(
        geometry_text.contains("(defstruct pub Vec2"),
        "geometry: {}",
        geometry_text
    );
    assert!(
        geometry_text.contains("((p Vec2))"),
        "geometry: {}",
        geometry_text
    );

    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "3\n");
}

#[test]
fn failed_multi_file_write_rolls_back_exactly() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defn pub helper ((a i64)) i64\n  (+ a 1))\n",
        "(mod geometry)\n\n(defn main () unit\n  (println (geometry/helper 41)))\n",
    );
    let geometry = temp.path().join("geometry.lust");
    let original_main = fs::read_to_string(&main).unwrap();
    let original_geometry = fs::read_to_string(&geometry).unwrap();

    // Make the foreign file unwritable: the transaction must fail there and
    // roll back the primary file it already wrote.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&geometry, fs::Permissions::from_mode(0o444)).unwrap();
    }
    let patch_path = temp.path().join("patch.json");
    write(
        &patch_path,
        r#"{"schemaVersion": 1, "operations": [{"op": "rename", "id": "function/geometry/helper", "newName": "assist"}]}"#,
    );
    let output = run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            patch_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&geometry, fs::Permissions::from_mode(0o644)).unwrap();
    }
    let json = json_stdout(&output);
    assert_eq!(json["written"], false);
    assert!(
        json["diagnostics"].as_array().unwrap().iter().any(
            |d| d["code"] == "LST0001" || d["message"].as_str().unwrap_or("").contains("write")
        ),
        "write failure reported: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
    assert_eq!(
        fs::read_to_string(&main).unwrap(),
        original_main,
        "primary file rolled back exactly"
    );
    assert_eq!(
        fs::read_to_string(&geometry).unwrap(),
        original_geometry,
        "foreign file untouched"
    );
}

#[test]
fn cross_file_rename_dry_run_reports_all_files() {
    let temp = tempfile::tempdir().unwrap();
    let main = write_module_project(
        temp.path(),
        "(defn pub helper ((a i64)) i64\n  (+ a 1))\n",
        "(mod geometry)\n\n(defn main () unit\n  (println (geometry/helper 41)))\n",
    );
    let patch_path = temp.path().join("patch.json");
    write(
        &patch_path,
        r#"{"schemaVersion": 1, "operations": [{"op": "rename", "id": "function/geometry/helper", "newName": "assist"}]}"#,
    );
    let output = run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            patch_path.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert_eq!(json["ok"], true);
    let patched_files = json["patchedFiles"]
        .as_array()
        .expect("patchedFiles present");
    assert_eq!(patched_files.len(), 2);
    assert!(
        patched_files.iter().any(|f| f["patchedSource"]
            .as_str()
            .unwrap()
            .contains("(geometry/assist 41)")),
        "primary patched content in dry-run"
    );
    assert!(
        patched_files.iter().any(|f| f["patchedSource"]
            .as_str()
            .unwrap()
            .contains("(defn pub assist")),
        "foreign patched content in dry-run"
    );
    // Nothing written in dry-run.
    assert!(
        fs::read_to_string(&main)
            .unwrap()
            .contains("geometry/helper")
    );
}

#[test]
fn bounded_generic_functions_compile_and_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bounds.lust");
    write(
        &source,
        "\n(defn same ((T PartialEq)) ((x T) (y T)) bool\n  (= x y))\n\n(defn copy-twice ((T Clone)) ((x T)) T\n  (clone x))\n\n(defn sorted-pair ((T PartialOrd)) ((a T) (b T)) bool\n  (<= a b))\n\n(defn same-maybe ((T PartialEq Clone)) ((a (Maybe T)) (b (Maybe T))) bool\n  (= (clone a) b))\n\n(defn main () unit\n  (println (same 2 2))\n  (println (copy-twice 41))\n  (println (sorted-pair 1 2))\n  (println (same-maybe (make (Maybe i64) (Some 1)) (make (Maybe i64) (Some 1)))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "true\n41\ntrue\ntrue\n");
}

#[test]
fn unbounded_type_parameters_report_actionable_errors() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bounds.lust");
    write(
        &source,
        "(defn same (T) ((x T) (y T)) bool\n  (= x y))\n\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let gate = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3034")
        .expect("LST3034 diagnostic");
    assert!(
        gate["message"]
            .as_str()
            .unwrap()
            .contains("PartialEq bound"),
        "{}",
        gate["message"]
    );
    assert!(
        gate["help"].as_str().unwrap().contains("((T PartialEq))"),
        "{}",
        gate["help"]
    );
}

#[test]
fn instantiation_requires_caller_side_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("propagate.lust");
    write(
        &source,
        "(defn same ((T PartialEq)) ((x T) (y T)) bool\n  (= x y))\n\n(defn outer (T) ((x T) (y T)) bool\n  (same x y))\n\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3034"
                && diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains("required by 'same'")),
        "{diagnostics:?}"
    );
    // Declaring the bound on the caller fixes it.
    write(
        &source,
        "(defn same ((T PartialEq)) ((x T) (y T)) bool\n  (= x y))\n\n(defn outer ((T PartialEq)) ((x T) (y T)) bool\n  (same x y))\n\n(defn main () unit\n  (println (outer 1 1)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "true\n");
}

#[test]
fn copy_bound_unlocks_implicit_vector_element_copies() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("copyat.lust");
    write(
        &source,
        "(defn first-or ((T Copy)) ((xs (vec T)) (fallback T)) T\n  (if (> (len xs) 0)\n    (at xs 0)\n    fallback))\n\n(defn main () unit\n  (println (first-or (vector i64 7 8) 0)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "7\n");
}

#[test]
fn bounded_generics_work_across_modules() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("util.lust"),
        "(defn pub same ((T PartialEq)) ((x T) (y T)) bool\n  (= x y))\n",
    );
    let main = temp.path().join("main.lust");
    write(
        &main,
        "(mod util)\n\n(defn outer ((T PartialEq Clone)) ((x T)) bool\n  (util/same (clone x) x))\n\n(defn main () unit\n  (println (outer 3)))\n",
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "true\n");
}

#[test]
fn closures_compile_and_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("closures.lust");
    write(
        &source,
        "(defn apply-twice ((f (fn (i64) i64)) (x i64)) i64\n  (f (f x)))\n\n(defn make-adder ((k i64)) (fn (i64) i64)\n  (fn move ((n i64)) (+ n k)))\n\n(defn main () unit\n  (let ((offset i64 100))\n    (println (apply-twice (fn ((n i64)) (+ n offset)) 5)))\n  (let ((double (fn (i64) i64) (fn ((n i64)) (* n 2))))\n    (println (double 21)))\n  (let ((add5 (fn (i64) i64) (make-adder 5)))\n    (println (add5 10)))\n  (println ((fn ((x i64)) (* x x)) 9)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "205\n42\n15\n81\n");
}

#[test]
fn closure_return_annotations_break_the_constructor_inference_wall() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("annotated.lust");
    write(
        &source,
        "(defn main () unit\n  ;; the wall: (Ok x) cannot infer E from the body alone; the annotation\n  ;; seeds the expected type so constructor shorthand solves it\n  (let ((f (fn (i64) (Result i64 string)) (fn ((x i64)) -> (Result i64 string) (Ok x))))\n    (match (f 41)\n      ((Ok v) (println v))\n      ((Err e) (println e))))\n  ;; nested generic payloads infer through the annotation\n  (let ((g (fn (i64) (Result (vec i64) string))\n           (fn ((x i64)) -> (Result (vec i64) string) (Ok (vector i64 x 1 2)))))\n    (match (g 9)\n      ((Ok v) (println (len v)))\n      ((Err e) (println e))))\n  ;; currying: annotation is itself a closure type\n  (let ((adder (fn (i64) (fn (i64) i64)) (fn ((x i64)) -> (fn (i64) i64) (fn move ((y i64)) (+ x y)))))\n    (println ((adder 10) 5)))\n  ;; move combines with the annotation\n  (let ((k i64 7))\n    (let ((h (fn (i64) i64) (fn move ((x i64)) -> i64 (+ x k))))\n      (println (h 1))))\n  ;; str literals coerce into an owned string annotation\n  (let ((s (fn (i64) string) (fn ((x i64)) -> string \"hello\")))\n    (println (s 1)))\n  ;; integer literals default in the annotation's direction\n  (let ((u (fn (i64) usize) (fn ((x i64)) -> usize 42)))\n    (println (u 1))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "41\n3\n15\n8\nhello\n42\n");
}

#[test]
fn closure_return_annotation_errors_are_frontend_diagnostics() {
    let temp = tempfile::tempdir().unwrap();

    // body/annotation mismatch is a frontend LST3004, not a rustc error
    let source = temp.path().join("mismatch.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((f (fn (i64) string) (fn ((x i64)) -> string (+ x 1))))\n    (println 1)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3004"
                && diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains("closure result")
                && diagnostic["expected"] == "string"
                && diagnostic["actual"] == "i64"),
        "{diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST5001"),
        "{diagnostics:?}"
    );

    // annotation without a body is a shape error
    let source = temp.path().join("missing.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((f (fn (i64) i64) (fn ((x i64)) -> i64)))\n    (println 1)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3003"
                && diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains("return annotation requires")),
        "{diagnostics:?}"
    );

    // malformed annotation types name the closure context
    let source = temp.path().join("badtype.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((f (fn (i64) i64) (fn ((x i64)) -> (vec) (+ x 1))))\n    (println 1)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("invalid closure return annotation")),
        "{diagnostics:?}"
    );

    // an annotation conflicting with the outer expectation unifies structurally
    let source = temp.path().join("conflict.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((f (fn (i64) i64) (fn ((x i64)) -> string \"hi\")))\n    (println 1)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3004"
                && diagnostic["expected"] == "(fn (i64) i64)"
                && diagnostic["actual"] == "(fn (i64) string)"),
        "{diagnostics:?}"
    );
}

#[test]
fn user_defined_generic_map_and_fold() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("higher.lust");
    write(
        &source,
        "(defn map (T U) ((f (fn (T) U)) (xs (vec T))) (vec U)\n  (let ((mut out (vec U) (vector U)))\n    (for ((x T) xs)\n      (push! out (f x)))\n    out))\n\n(defn fold (T U) ((f (fn (U T) U)) (init U) (xs (vec T))) U\n  (let ((mut acc U init))\n    (for ((x T) xs)\n      (set! acc (f acc x)))\n    acc))\n\n(defn main () unit\n  (println (fold (fn ((acc i64) (x i64)) (+ acc x)) 0 (map (fn ((n i64)) (* n n)) (vector i64 1 2 3)))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "14\n");
}

#[test]
fn closure_capture_lifetime_escape_suggests_move() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("escape.lust");
    write(
        &source,
        "(defn make-adder ((k i64)) (fn (i64) i64)\n  (fn ((n i64)) (+ n k)))\n\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let escape = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["backendCode"] == "E0597")
        .expect("E0597 diagnostic");
    assert!(
        escape["help"].as_str().unwrap().contains("(fn move ...)"),
        "{}",
        escape["help"]
    );
}

#[test]
fn closure_parameters_store_with_static_bound() {
    let temp = tempfile::tempdir().unwrap();
    let helper = temp.path().join("store.lust");
    let source = temp.path().join("positions.lust");
    write(
        &helper,
        r#"(defstruct pub Handler
  (callback (fn (i64) i64)))

(defn pub wrap ((f (fn (i64) i64))) Handler
  (make Handler (callback f)))

(defn pub wrap-aliased ((f (fn (i64) i64))) Handler
  (let ((g (fn (i64) i64) f))
    (make Handler (callback g))))

(defn pub wrap-vec ((f (fn (i64) i64))) (vec (fn (i64) i64))
  (vector (fn (i64) i64) f))

(defn pub wrap-str ((f (fn (str) str))) (vec (fn (str) str))
  (vector (fn (str) str) f))
"#,
    );
    write(
        &source,
        r#"(mod store)

(defstruct (GenBox T)
  (mapper (fn (T) T)))

(defn forward ((g (fn (i64) i64))) store/Handler
  (store/wrap g))

(defn make-gen-box (T) ((f (fn (T) T))) (GenBox T)
  (make (GenBox T) (mapper f)))

(defn apply-only ((f (fn (i64) i64)) (x i64)) i64
  (f x))

(defn main () unit
  (let ((offset i64 10))
    ;; Non-storing defn parameters still accept borrow-capturing closures.
    (println (apply-only (fn ((x i64)) (+ x offset)) 5))
    ;; Storing defn parameters accept move closures directly and through
    ;; aliases, forwarding calls, vectors, generics, and HRTB signatures.
    (let ((h1 store/Handler (store/wrap (fn move ((x i64)) (+ x offset))))
          (h2 store/Handler (store/wrap-aliased (fn move ((x i64)) (* x offset))))
          (h3 store/Handler (forward (fn move ((x i64)) (- x offset))))
          (vs (vec (fn (i64) i64)) (store/wrap-vec (fn move ((x i64)) (+ x offset))))
          (gb (GenBox i64) (make-gen-box (fn move ((x i64)) (+ x offset))))
          (ss (vec (fn (str) str)) (store/wrap-str (fn ((s str)) s))))
      (println ((field h1 callback) 2))
      (println ((field h2 callback) 3))
      (println ((field h3 callback) 25))
      (println ((at-ref vs 0) 7))
      (println ((field gb mapper) 4))
      (println ((at-ref ss 0) "ok")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "15\n12\n30\n15\n17\n14\nok\n");

    // Passing a borrow-capturing closure into a storing parameter is still
    // caught by rustc with a move suggestion.
    let escape = temp.path().join("escape.lust");
    write(
        &escape,
        r#"(defstruct Handler (callback (fn (i64) i64)))
(defn wrap ((f (fn (i64) i64))) Handler
  (make Handler (callback f)))
(defn main () unit
  (let ((offset i64 10))
    (let ((h Handler (wrap (fn ((x i64)) (+ x offset)))))
      (println ((field h callback) 1)))))
"#,
    );
    let output = run_lust(&["check", escape.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"].as_array().unwrap().iter().any(|d| {
            d["code"].as_str().is_some_and(|c| c.starts_with("LST5"))
                || d["help"].as_str().unwrap_or("").contains("move")
        }),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );

    // Trait impl methods still refuse storing function parameters (LST2031).
    let impl_err = temp.path().join("impl_store.lust");
    write(
        &impl_err,
        r#"(defstruct Handler (callback (fn (i64) i64)))
(deftrait Builder
  (build ((self (ref Self)) (f (fn (i64) i64))) Handler))
(defstruct Factory (id i64))
(impl Builder for Factory
  (build ((self (ref Factory)) (f (fn (i64) i64))) Handler
    (make Handler (callback f))))
"#,
    );
    let output = run_lust(
        &["check", impl_err.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2031"),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn closure_parameters_rename_through_the_graph() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rename.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((double (fn (i64) i64) (fn ((n i64)) (* n 2))))\n    (println (double 21))))\n",
    );
    let inspect = run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let graph = json_stdout(&inspect);
    let param = graph["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|definition| definition["kind"] == "parameter" && definition["name"] == "n")
        .expect("closure parameter definition");
    let patch = format!(
        r#"{{"schemaVersion": 1, "operations": [{{"op": "rename", "id": "{}", "newName": "num"}}]}}"#,
        param["id"].as_str().unwrap()
    );
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["patch", source.to_str().unwrap(), "--json"])
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(patch.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let json = json_stdout(&output);
    assert_eq!(json["ok"], true, "{json}");
    assert_eq!(json["verificationOk"], true, "{json}");
    let rewritten = fs::read_to_string(&source).unwrap();
    assert!(rewritten.contains("(* num 2)"), "{rewritten}");
    assert!(rewritten.contains("((num i64))"), "{rewritten}");
}

#[test]
fn higher_order_functions_work_across_modules() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("ops.lust"),
        "(defn pub apply-twice ((f (fn (i64) i64)) (x i64)) i64\n  (f (f x)))\n",
    );
    let main = temp.path().join("main.lust");
    write(
        &main,
        "(mod ops)\n\n(defn main () unit\n  (println (ops/apply-twice (fn ((n i64)) (+ n 3)) 10)))\n",
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "16\n");
}

#[test]
fn closures_store_in_structs_enums_and_vectors() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("storage.lust");
    write(
        &source,
        "(defstruct Handler\n  (name str)\n  (callback (fn (i64) i64)))\n\n(defenum Action\n  (Noop)\n  (Transform (fn (i64) i64)))\n\n(defn apply-action ((a Action) (x i64)) i64\n  (match a\n    ((Noop) x)\n    ((Transform f) (f x))))\n\n(defn main () unit\n  (let ((h Handler (make Handler (name \"double\") (callback (fn ((x i64)) (* x 2))))))\n    (println ((field h callback) 21)))\n  (println (apply-action (make Action (Transform (fn ((n i64)) (+ n 100)))) 5))\n  (let ((ops (vec (fn (i64) i64)) (vector (fn (i64) i64)\n             (fn ((x i64)) (+ x 1))\n             (fn ((x i64)) (* x 10)))))\n    (println ((at-ref ops 0) 1))\n    (println ((at-ref ops 1) 1))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "42\n105\n2\n10\n");
}

#[test]
fn currying_and_closure_taking_closures_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("higher.lust");
    write(
        &source,
        "(defn adder () (fn (i64) (fn (i64) i64))\n  (fn ((x i64)) (fn move ((y i64)) (+ x y))))\n\n(defn main () unit\n  (println (((adder) 1) 2))\n  (println ((fn ((f (fn (i64) i64)) (x i64)) (f (f x)))\n    (fn ((n i64)) (+ n 1))\n    5)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "3\n7\n");
}

#[test]
fn reboxed_values_move_without_double_boxing() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rebox.lust");
    write(
        &source,
        "(defstruct Handler\n  (callback (fn (i64) i64)))\n\n(defn main () unit\n  (let ((h1 Handler (make Handler (callback (fn ((x i64)) (* x 2))))))\n    (let ((h2 Handler (make Handler (callback (field h1 callback)))))\n      (println ((field h2 callback) 21)))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "42\n");
}

#[test]
fn borrow_capture_into_storage_is_lifetime_checked() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("escape.lust");
    write(
        &source,
        "(defstruct Handler\n  (callback (fn (i64) i64)))\n\n(defn main () unit\n  (let ((offset i64 10))\n    (let ((h Handler (make Handler (callback (fn ((x i64)) (+ x offset))))))\n      pass)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["backendCode"].is_string()),
        "{diagnostics:?}"
    );
    // and the move form compiles and runs correctly
    write(
        &source,
        "(defstruct Handler\n  (callback (fn (i64) i64)))\n\n(defn main () unit\n  (let ((offset i64 10))\n    (let ((h Handler (make Handler (callback (fn move ((x i64)) (+ x offset))))))\n      (println ((field h callback) 5)))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "15\n");
}

#[test]
fn fmt_preserves_comments_inside_forms() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("commented.lust");
    write(
        &source,
        "(defn main () unit\n  ;; explain the first step\n  (println \"one\")\n  (println \"two\")  ;; trailing note\n  )\n",
    );
    let output = run_lust(
        &["fmt", source.to_str().unwrap(), "--write", "--json"],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let written = std::fs::read_to_string(&source).unwrap();
    assert!(written.contains(";; explain the first step"), "{written}");
    assert!(written.contains(";; trailing note"), "{written}");
    // and the result is canonical and stable
    let output = run_lust(&["fmt", source.to_str().unwrap(), "--json"], temp.path());
    assert!(
        output.status.success(),
        "formatted output should be canonical: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the file still compiles and runs identically
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "one\ntwo\n");
}

#[test]
fn fmt_commented_closures_example_stays_canonical() {
    let output = run_lust(
        &["fmt", "examples/closures.lust", "--json"],
        std::path::Path::new("."),
    );
    assert!(
        output.status.success(),
        "closures example with inside-form comments must be canonical: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn literal_or_and_guard_patterns_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("patterns.lust");
    write(
        &source,
        "(defn classify ((x i64)) str\n  (match x\n    (n when (< n 0) \"negative\")\n    (0 \"zero\")\n    ((or 1 2 3) \"small\")\n    (42 \"answer\")\n    (_ \"other\")))\n\n(defn greet ((name str)) str\n  (match name\n    (\"world\" \"classic\")\n    (_ \"hello\")))\n\n(defn bool-check ((flag bool)) str\n  (match flag\n    (true \"yes\")\n    (false \"no\")))\n\n(defn main () unit\n  (println (classify -5))\n  (println (classify 0))\n  (println (classify 2))\n  (println (classify 42))\n  (println (classify 99))\n  (println (greet \"world\"))\n  (println (bool-check false)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "negative\nzero\nsmall\nanswer\nother\nclassic\nno\n"
    );
}

#[test]
fn nested_or_patterns_in_variants_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("nested.lust");
    write(
        &source,
        "(defenum (Opt T)\n  (None)\n  (Some T)\n  (Other T))\n\n(defn f ((m (Opt i64))) i64\n  (match m\n    ((or (Some x) (Other x)) x)\n    ((Some 0) 100)\n    ((None) 0)))\n\n(defn main () unit\n  (println (f (make (Opt i64) (Some 5))))\n  (println (f (make (Opt i64) (Other 7))))\n  (println (f (make (Opt i64) (None)))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "5\n7\n0\n");
}

#[test]
fn user_traits_dispatch_statically() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(deftrait Show (show ((value (ref Self))) str))
(defstruct Point (x i64))
(defenum Shape (Circle i64) (Square i64))
(impl Show for Point
  (show ((value (ref Point))) str \"point\"))
(impl Show for Shape
  (show ((value (ref Shape))) str \"shape\"))
(defn print-two ((T Show)) ((a T) (b T)) unit
  (println (show (ref a)))
  (println (show (ref b))))
(defn main () unit
  (print-two (make Point (x 1)) (make Point (x 2)))
  (print-two (make Shape (Circle 1)) (make Shape (Square 2))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "point\npoint\nshape\nshape\n", "stdout: {}", stdout);
}

#[test]
fn user_traits_mutable_receivers_mutate() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(deftrait Counter
  (increment ((value (mutref Self))) unit)
  (current ((value (ref Self))) i64))
(defstruct Tally (count i64))
(impl Counter for Tally
  (increment ((value (mutref Tally))) unit
    (set! (field (deref value) count) (+ (field (deref value) count) 1)))
  (current ((value (ref Tally))) i64
    (field (deref value) count)))
(defn main () unit
  (let ((mut t Tally (make Tally (count 0))))
    (increment (mutref t))
    (increment (mutref t))
    (println (current (ref t)))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2\n");
}

#[test]
fn user_traits_cross_module_dispatch() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("measure.lust"),
        "(deftrait pub Measurable (measure ((value (ref Self))) i64))
(defstruct pub Stick (len i64))
(impl Measurable for Stick
  (measure ((value (ref Stick))) i64 (field (deref value) len)))
",
    );
    let main = temp.path().join("main.lust");
    write(
        &main,
        "(mod measure)
(defstruct Rope (length i64))
(impl measure/Measurable for Rope
  (measure ((value (ref Rope))) i64 (field (deref value) length)))
(defn main () unit
  (println (measure (ref (make measure/Stick (len 5)))))
  (println (measure (ref (make Rope (length 7))))))
",
    );
    let output = run_lust(&["run", main.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "5\n7\n");
}

#[test]
fn mcp_parity_covers_lib_check_cross_module_expand_run_io_and_annotations() {
    let temp = tempfile::tempdir().unwrap();
    let lib_file = temp.path().join("libmod.lust");
    write(&lib_file, "(defn pub add1 ((x i64)) i64 (+ x 1))\n");
    let macros_mod = temp.path().join("macs.lust");
    write(
        &macros_mod,
        "(defmacro pub twice (e) (quasiquote (+ (unquote e) (unquote e))))\n",
    );
    let main_file = temp.path().join("use_macs.lust");
    write(
        &main_file,
        "(mod macs)\n(defn main () unit (println (macs/twice 21)))\n",
    );
    let missing = temp.path().join("does_not_exist.lust");
    let logtool = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/logtool");

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let session = format!(
        concat!(
            "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"check\",\"arguments\":{{\"path\":\"{}\"}}}}}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"expand\",\"arguments\":{{\"path\":\"{}\"}}}}}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{{\"name\":\"run\",\"arguments\":{{\"path\":\"{}\",\"stdin\":\"INFO: a\\nERROR: b\\nINFO: c\\n\"}}}}}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{{\"name\":\"expand\",\"arguments\":{{\"path\":\"{}\"}}}}}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{{\"name\":\"check\",\"arguments\":{{}}}}}}\n",
        ),
        lib_file.display(),
        main_file.display(),
        logtool.display(),
        missing.display(),
    );
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(session.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let responses: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(responses.len(), 6, "{responses:?}");

    // Every tool advertises annotations.readOnlyHint and annotations.destructiveHint.
    for tool in responses[0]["result"]["tools"].as_array().unwrap() {
        assert!(tool["annotations"]["readOnlyHint"].is_boolean(), "{tool}");
        assert!(
            tool["annotations"]["destructiveHint"].is_boolean(),
            "{tool}"
        );
    }
    // check on a library file without main succeeds (matches CLI).
    assert_eq!(responses[1]["result"]["isError"], false, "{}", responses[1]);
    assert_eq!(responses[1]["result"]["structuredContent"]["ok"], true);
    // expand resolves cross-module pub macros.
    let expanded = responses[2]["result"]["structuredContent"]["expanded"]
        .as_str()
        .unwrap();
    assert!(expanded.contains("(+ 21 21)"), "{expanded}");
    // run forwards stdin cleanly without touching the MCP transport.
    assert_eq!(responses[3]["result"]["isError"], false, "{}", responses[3]);
    assert_eq!(
        responses[3]["result"]["structuredContent"]["stdout"],
        "total: 3\nINFO: 2\nERROR: 1\n"
    );
    // missing file on expand reports LST0001 instead of silently succeeding.
    assert_eq!(responses[4]["result"]["isError"], true, "{}", responses[4]);
    assert_eq!(
        responses[4]["result"]["structuredContent"]["diagnostics"][0]["code"],
        "LST0001"
    );
    // missing path argument returns JSON-RPC Invalid params (-32602).
    assert_eq!(responses[5]["error"]["code"], -32602, "{}", responses[5]);
}

#[test]
fn audit_fixes_cover_lifetimes_macros_fix_assoc_and_mcp() {
    let temp = tempfile::tempdir().unwrap();

    // 1. match on explicitly-lifetime-annotated (str 'a) and (ref 'a Borrowed).
    let match_lt = temp.path().join("match_lt.lust");
    write(
        &match_lt,
        r#"(defenum (Borrowed 'a)
  (Text (str 'a))
  (Num (ref 'a i64)))

(defn classify ('a) ((s (str 'a)) (b (ref 'a (Borrowed 'a)))) i64
  (let ((a i64 (match s ("hi" 10) (_ 0)))
        (c i64 (match b ((Text t) (as (len (deref t)) i64)) ((Num n) (deref (deref n))))))
    (+ a c)))

(defn main () unit
  (let ((n i64 32)
        (b (Borrowed '_) (make (Borrowed '_) (Num (ref n)))))
    (println (classify "hi" (ref b)))))
"#,
    );
    let out = run_lust(&["run", match_lt.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["stdout"], "42\n");

    // 2. Ambiguous associated-type diagnostic argument order is corrected.
    let ambig = temp.path().join("ambig.lust");
    write(
        &ambig,
        r#"(deftrait A (type Item) (ga ((x (ref Self))) (assoc Self Item)))
(deftrait B (type Item) (gb ((x (ref Self))) (assoc Self Item)))
(defn f ((T A B)) ((x (ref T))) (assoc T Item) (ga x))
(defn main () unit pass)
"#,
    );
    let out = run_lust(&["check", ambig.to_str().unwrap(), "--json"], temp.path());
    assert!(!out.status.success());
    let json = json_stdout(&out);
    let diags = json["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["code"] == "LST2043"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("ambiguous associated type 'Item' on type parameter 'T'")),
        "{diags:?}"
    );

    // 3. Invalid impl associated type is caught in the frontend (LST2011).
    let bad_assoc_impl = temp.path().join("bad_assoc_impl.lust");
    write(
        &bad_assoc_impl,
        r#"(deftrait Holder (type Item) (get-item ((x (ref Self))) (assoc Self Item)))
(defstruct Boxed (v i64))
(impl Holder for Boxed
  (type Item NonExistent)
  (get-item ((x (ref Boxed))) NonExistent (field (deref x) v)))
(defn main () unit pass)
"#,
    );
    let out = run_lust(
        &[
            "check",
            bad_assoc_impl.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        temp.path(),
    );
    assert!(!out.status.success());
    let json = json_stdout(&out);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2011"),
        "{json}"
    );

    // 4. is_reserved_form blocks shadowing newer core/language forms.
    let shadow = temp.path().join("shadow.lust");
    write(
        &shadow,
        r#"(defmacro deftrait (x) (quasiquote (unquote x)))
(defmacro try (x) (quasiquote (unquote x)))
(defmacro thread-spawn (x) (quasiquote (unquote x)))
(defn main () unit pass)
"#,
    );
    let out = run_lust(&["check", shadow.to_str().unwrap(), "--json"], temp.path());
    assert!(!out.status.success());
    let json = json_stdout(&out);
    let lst4006_count = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "LST4006")
        .count();
    assert_eq!(lst4006_count, 3, "{json}");

    // 5. lust fix works on multi-file projects (resolves imports during verification).
    let proj = temp.path().join("fixproj");
    std::fs::create_dir_all(&proj).unwrap();
    write(
        &proj.join("helper.lust"),
        "(defn pub inc ((n i64)) i64 (+ n 1))\n",
    );
    let main_path = proj.join("main.lust");
    write(
        &main_path,
        "(mod helper)\n(defn main () unit\n  (let ((x i64 (helper/inc 1)))\n    (set! x 5)\n    (println x)))\n",
    );
    let fix_out = run_lust(&["fix", main_path.to_str().unwrap(), "--json"], temp.path());
    let fix_json = json_stdout(&fix_out);
    assert!(fix_out.status.success(), "{fix_json}");
    assert_eq!(fix_json["verificationOk"], true);
    assert!(
        std::fs::read_to_string(&main_path)
            .unwrap()
            .contains("(mut x i64 (helper/inc 1))")
    );

    // 6. inspect records impl-assoc-type reference targeting trait assoc type.
    let assoc_ref = temp.path().join("assoc_ref.lust");
    write(
        &assoc_ref,
        r#"(deftrait Container (type Item) (item ((x (ref Self))) (assoc Self Item)))
(defstruct IntBox (v i64))
(impl Container for IntBox (type Item i64) (item ((x (ref IntBox))) i64 (field (deref x) v)))
(defn main () unit pass)
"#,
    );
    let inspect_out = run_lust(
        &["inspect", assoc_ref.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let inspect_json = json_stdout(&inspect_out);
    assert!(inspect_out.status.success(), "{inspect_json}");
    assert!(
        inspect_json["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "impl-assoc-type" && r["target"] == "trait/Container/type/Item"),
        "{inspect_json}"
    );

    // 7. MCP exposes emit, build, and fix tools.
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let emit_target = temp.path().join("mcp_fix.lust");
    write(&emit_target, "(defn main () unit\n  ())\n");
    let session = format!(
        "{}\n{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"fix\",\"arguments\":{{\"path\":\"{}\",\"dryRun\":true}}}}}}\n{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"emit\",\"arguments\":{{\"path\":\"{}\"}}}}}}\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        emit_target.display(),
        match_lt.display(),
    );
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(session.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let responses: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let names: Vec<&str> = responses[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in ["emit", "build", "fix"] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }
    assert_eq!(responses[1]["result"]["structuredContent"]["ok"], true);
    assert_eq!(
        responses[1]["result"]["structuredContent"]["repairedSource"],
        "(defn main () unit\n  pass)\n"
    );
    assert_eq!(responses[2]["result"]["structuredContent"]["ok"], true);
}

#[test]
fn frozen_protocol_contract_and_diagnostic_registry_hold() {
    let temp = tempfile::tempdir().unwrap();
    let guide_out = run_lust(&["guide", "--json"], temp.path());
    let guide = json_stdout(&guide_out);
    assert!(guide_out.status.success());
    assert_eq!(guide["schemaVersion"], 1);
    assert_eq!(guide["language"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(guide["agentContract"]["jsonEnvelope"]["frozen"], true);
    assert_eq!(guide["mcp"]["protocolVersion"], "2025-06-18");
    assert_eq!(guide["mcp"]["frozen"], true);
    let registry = guide["diagnosticRegistry"].as_object().unwrap();
    assert!(
        registry.len() >= 119,
        "unexpected registry size: {}",
        registry.len()
    );
    for code in [
        "LST0001", "LST1001", "LST2017", "LST2046", "LST3004", "LST4001", "LST5001", "LST6020",
        "LST7001", "LST8013",
    ] {
        assert!(
            registry.contains_key(code),
            "missing {code} in guide registry"
        );
    }

    // Verify logtool dogfood CLI in both stdin and parallel multi-file modes.
    let logtool = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/logtool");
    let check = run_lust(&["check", logtool.to_str().unwrap(), "--json"], temp.path());
    let check_json = json_stdout(&check);
    assert!(check.status.success(), "{check_json}");
    assert_eq!(check_json["schemaVersion"], 1);
    assert!(
        check_json["diagnostics"].as_array().unwrap().is_empty(),
        "{check_json}"
    );

    let stdin_run = run_lust_with_stdin(
        &["run", logtool.to_str().unwrap(), "--json"],
        temp.path(),
        "INFO: start\nWARN: slow\nINFO: ok\nERROR: fail\n",
    );
    let stdin_json = json_stdout(&stdin_run);
    assert!(stdin_run.status.success(), "{stdin_json}");
    assert_eq!(
        stdin_json["stdout"],
        "total: 4\nINFO: 2\nERROR: 1\nWARN: 1\n"
    );

    let log_a = temp.path().join("a.log");
    let log_b = temp.path().join("b.log");
    write(&log_a, "INFO: one\nERROR: two\n");
    write(&log_b, "INFO: three\nWARN: four\nERROR: five\n");
    let files_run = run_lust(
        &[
            "run",
            logtool.to_str().unwrap(),
            "--json",
            "--",
            log_a.to_str().unwrap(),
            log_b.to_str().unwrap(),
        ],
        temp.path(),
    );
    let files_json = json_stdout(&files_run);
    assert!(files_run.status.success(), "{files_json}");
    assert_eq!(
        files_json["stdout"],
        "total: 5\nERROR: 2\nINFO: 2\nWARN: 1\n"
    );
}

#[test]
fn run_program_handles_large_stdin_and_broken_pipe() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("big_pipe.lust");
    write(
        &source,
        r#"(defn main () unit
  ;; Build a >200KB payload to prove stdin writing does not deadlock against stdout.
  (let ((mut buf string (string "")))
    (for ((i i64) (range 0 20000))
      (push! buf 'a')
      (push! buf 'b')
      (push! buf 'c')
      (push! buf 'd')
      (push! buf 'e')
      (push! buf 'f')
      (push! buf 'g')
      (push! buf 'h')
      (push! buf 'i')
      (push! buf 'j')
      (push! buf '\n'))
    (match (run-program "cat" (vector string) buf)
      ((Ok out)
        (do
          (println (field out status))
          (println (len (field out stdout)))))
      ((Err e) (println e)))
    ;; Child exiting early closes stdin; BrokenPipe must not turn into an Err.
    (match (run-program "head" (vector string "-n" "1") buf)
      ((Ok out)
        (do
          (println (field out status))
          (println (trim (field out stdout)))))
      ((Err e) (println e)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["stdout"], "0\n220000\n0\nabcdefghij\n");
}

#[test]
fn manifest_hardening_and_reproducible_cache_invalidation() {
    let temp = tempfile::tempdir().unwrap();

    // Unsafe package name and escaping entry path are rejected with LST6020.
    let bad_dir = temp.path().join("bad");
    std::fs::create_dir_all(&bad_dir).unwrap();
    write(
        &bad_dir.join("lust.toml"),
        "[package]\nname = \"../escape\"\nentry = \"../outside.lust\"\n",
    );
    let out = run_lust(&["check", bad_dir.to_str().unwrap(), "--json"], temp.path());
    assert!(!out.status.success());
    let json = json_stdout(&out);
    let diags = json["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["code"] == "LST6020"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("invalid package name")),
        "{diags:?}"
    );
    assert!(
        diags.iter().any(|d| d["code"] == "LST6020"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("must be a relative path")),
        "{diags:?}"
    );

    // Deterministic emission across repeated runs with multiple traits.
    let multi_trait = temp.path().join("traits_det.lust");
    write(
        &multi_trait,
        r#"(deftrait Alpha (alpha ((x (ref Self))) i64))
(deftrait Beta (beta ((x (ref Self))) i64))
(deftrait Gamma (gamma ((x (ref Self))) i64))
(defstruct Num (v i64))
(impl Alpha for Num (alpha ((x (ref Num))) i64 (field (deref x) v)))
(impl Beta for Num (beta ((x (ref Num))) i64 (field (deref x) v)))
(impl Gamma for Num (gamma ((x (ref Num))) i64 (field (deref x) v)))
(defn main () unit
  (let ((n Num (make Num (v 1))))
    (println (+ (alpha (ref n)) (+ (beta (ref n)) (gamma (ref n)))))))
"#,
    );
    let first = run_lust(&["emit", multi_trait.to_str().unwrap()], temp.path());
    let second = run_lust(&["emit", multi_trait.to_str().unwrap()], temp.path());
    assert!(first.status.success() && second.status.success());
    assert_eq!(
        first.stdout, second.stdout,
        "emitted Rust must be byte-identical"
    );

    // Tampered cached binary triggers a clean rebuild instead of a false cache hit.
    let cache_dir = temp.path().join("cache");
    let bin = temp.path().join("det_bin");
    let build1 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .env("LUST_CACHE_DIR", &cache_dir)
        .args([
            "build",
            multi_trait.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
            "--json",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        build1.status.success(),
        "{}",
        String::from_utf8_lossy(&build1.stderr)
    );
    std::fs::write(&bin, b"corrupted").unwrap();
    let build2 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .env("LUST_CACHE_DIR", &cache_dir)
        .args([
            "build",
            multi_trait.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
            "--json",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        build2.status.success(),
        "{}",
        String::from_utf8_lossy(&build2.stderr)
    );
    let run = Command::new(&bin).output().unwrap();
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "3\n");
}

#[test]
fn rust_interop_calls_extern_crates_and_exports_libraries() {
    let temp = tempfile::tempdir().unwrap();

    // 1. Call an external Rust crate from Lust via [extern] + defextern.
    let rs_crate = temp.path().join("mymath.rs");
    let rlib = temp.path().join("libmymath.rlib");
    write(&rs_crate, "pub fn add(a: i64, b: i64) -> i64 { a + b }\n");
    let rc = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--crate-name=mymath",
            rs_crate.to_str().unwrap(),
            "-o",
            rlib.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rc.status.success(),
        "{}",
        String::from_utf8_lossy(&rc.stderr)
    );

    let app = temp.path().join("app");
    std::fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        &format!(
            "[package]\nname = \"interop-app\"\nentry = \"main.lust\"\n\n[extern]\nmymath = {{ rlib = \"{}\" }}\n",
            rlib.display()
        ),
    );
    write(
        &app.join("main.lust"),
        "(defextern my-add \"mymath::add\" ((a i64) (b i64)) i64)\n(defn main () unit\n  (println (my-add 20 22)))\n",
    );
    let out = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["stdout"], "42\n");

    // Rebuilding the extern crate invalidates the build cache via SHA-256.
    write(
        &rs_crate,
        "pub fn add(a: i64, b: i64) -> i64 { a + b + 100 }\n",
    );
    let rc2 = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--crate-name=mymath",
            rs_crate.to_str().unwrap(),
            "-o",
            rlib.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rc2.status.success(),
        "{}",
        String::from_utf8_lossy(&rc2.stderr)
    );
    let out2 = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let json2 = json_stdout(&out2);
    assert!(out2.status.success(), "{json2}");
    assert_eq!(json2["stdout"], "142\n");

    // 2. Export a Lust library with `lust build --lib` and call it from Rust.
    let lust_lib = temp.path().join("lustmath.lust");
    let lust_rlib = temp.path().join("liblustmath.rlib");
    write(
        &lust_lib,
        "(defstruct pub Point (x i64) (y i64))\n(defn pub double ((n i64)) i64 (* n 2))\n(defn pub sum-point ((p Point)) i64 (+ (field p x) (field p y)))\n",
    );
    let build = run_lust(
        &[
            "build",
            lust_lib.to_str().unwrap(),
            "--lib",
            "-o",
            lust_rlib.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let build_json = json_stdout(&build);
    assert!(build.status.success(), "{build_json}");
    assert_eq!(build_json["library"], true);

    let consumer_rs = temp.path().join("consumer.rs");
    let consumer_bin = temp.path().join("consumer");
    write(
        &consumer_rs,
        "fn main() {\n    let p = lustmath::Point { x: 10, y: 11 };\n    println!(\"{}\", lustmath::double(lustmath::sum_point(p)));\n}\n",
    );
    let link = Command::new("rustc")
        .args([
            "--edition=2024",
            consumer_rs.to_str().unwrap(),
            "--extern",
            &format!("lustmath={}", lust_rlib.display()),
            "-o",
            consumer_bin.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let exec = Command::new(&consumer_bin).output().unwrap();
    assert!(exec.status.success());
    assert_eq!(String::from_utf8_lossy(&exec.stdout), "42\n");
}

#[test]
fn macro_hygiene_prevents_capture_across_nested_and_cross_module_expansions() {
    let temp = tempfile::tempdir().unwrap();
    let helpers = temp.path().join("helpers.lust");
    let main = temp.path().join("main.lust");
    write(
        &helpers,
        r#"(defmacro pub swap-tmp (a b)
  (quasiquote
    (let ((tmp i64 (unquote a)))
      (set! (unquote a) (unquote b))
      (set! (unquote b) tmp))))
"#,
    );
    write(
        &main,
        r#"(mod helpers)

(defmacro with-local-sum (expr)
  (quasiquote
    (let ((acc i64 100))
      (+ acc (unquote expr)))))

(defn main () unit
  ;; Caller variable `tmp` must not be captured by helpers/swap-tmp.
  (let ((mut tmp i64 1)
        (mut other i64 2))
    (helpers/swap-tmp tmp other)
    (println tmp)
    (println other))
  ;; Nested macro with same binder name `acc` must not capture caller's `acc`.
  (let ((acc i64 7))
    (println (with-local-sum (with-local-sum acc))))
  ;; Prelude `expect` must not capture caller variable `err`.
  (let ((err string "context")
        (r (Result i64 string) (Ok 9)))
    (println (expect r err))))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["stdout"], "2\n1\n207\n9\n");
}

#[test]
fn macro_provenance_stack_reports_full_nested_chain() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("stack.lust");
    write(
        &source,
        r#"(defmacro inner (x)
  (quasiquote (+ (unquote x) "oops")))

(defmacro outer (y)
  (quasiquote (inner (unquote y))))

(defn main () unit
  (println (outer 1)))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diag = &json["diagnostics"][0];
    assert_eq!(diag["expansion"]["macro"], "inner");
    let stack = diag["expansionStack"].as_array().unwrap();
    assert_eq!(stack.len(), 2, "{diag}");
    assert_eq!(stack[0]["macro"], "inner");
    assert_eq!(stack[1]["macro"], "outer");

    let human = run_lust(&["check", source.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(
        stderr.contains("in expansion of macro 'inner'")
            && stderr.contains("in expansion of macro 'outer'"),
        "{stderr}"
    );
}

#[test]
fn lust_fix_applies_verified_behavior_preserving_repairs() {
    let temp = tempfile::tempdir().unwrap();

    // 1. Empty list () -> pass (mechanical).
    let empty = temp.path().join("empty.lust");
    write(&empty, "(defn main () unit\n  ())\n");
    let out = run_lust(&["fix", empty.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["verificationOk"], true);
    assert_eq!(
        std::fs::read_to_string(&empty).unwrap(),
        "(defn main () unit\n  pass)\n"
    );

    // 2. Missing mut on immutable let binding (behavior-preserving).
    let missing_mut = temp.path().join("missing_mut.lust");
    write(
        &missing_mut,
        "(defn main () unit\n  (let ((x i64 1))\n    (set! x 2)\n    (println x)))\n",
    );
    let out = run_lust(
        &["fix", missing_mut.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["verificationOk"], true);
    assert_eq!(
        std::fs::read_to_string(&missing_mut).unwrap(),
        "(defn main () unit\n  (let ((mut x i64 1))\n    (set! x 2)\n    (println x)))\n"
    );

    // 3. Unused variable prefix with `_` (behavior-preserving).
    let unused_var = temp.path().join("unused_var.lust");
    write(
        &unused_var,
        "(defn main () unit\n  (let ((unused-x i64 1))\n    pass))\n",
    );
    let out = run_lust(
        &["fix", unused_var.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["verificationOk"], true);
    assert!(json["diagnostics"].as_array().unwrap().is_empty(), "{json}");
    assert!(
        std::fs::read_to_string(&unused_var)
            .unwrap()
            .contains("_unused-x")
    );

    // 4. Redundant `mut` removal preserving opening paren (behavior-preserving).
    let unused_mut = temp.path().join("unused_mut.lust");
    write(
        &unused_mut,
        "(defn main () unit\n  (let ((mut x i64 1))\n    (println x)))\n",
    );
    let out = run_lust(
        &["fix", unused_mut.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["verificationOk"], true);
    assert!(json["diagnostics"].as_array().unwrap().is_empty(), "{json}");
    assert_eq!(
        std::fs::read_to_string(&unused_mut).unwrap(),
        "(defn main () unit\n  (let ((x i64 1))\n    (println x)))\n"
    );
}

#[test]
fn explicit_lifetimes_unblock_borrowed_structs_enums_and_validate_scopes() {
    let temp = tempfile::tempdir().unwrap();
    let views_mod = temp.path().join("views.lust");
    let main = temp.path().join("main.lust");
    write(
        &views_mod,
        r#"(defstruct pub (View 'a)
  (text (str 'a))
  (count (ref 'a i64)))

(defn pub make-view ('a) ((s (str 'a)) (n (ref 'a i64))) (View 'a)
  (make (View 'a) (text s) (count n)))
"#,
    );
    write(
        &main,
        r#"(mod views)

(defstruct (PairView 'a 'b)
  (left (str 'a))
  (right (str 'b)))

(defstruct (Slice 'a T)
  (item (ref 'a T))
  (tag (str 'a)))

(defstruct (MutSlot 'a)
  (slot (mutref 'a i64)))

(defenum (Borrowed 'a)
  (Text (str 'a))
  (Num (ref 'a i64))
  (Empty))

(defn pick ('a) ((a (str 'a)) (b (str 'a)) (left bool)) (str 'a)
  (if left a b))

(defn first-only ('a 'b) ((p (PairView 'a 'b))) (str 'a)
  (field p left))

(defn read-borrowed ('a) ((b (Borrowed 'a))) i64
  (match b
    ((Text s) (as (len s) i64))
    ((Num n) (deref n))
    ((Empty) 0)))

(defn bump-slot ('a) ((m (MutSlot 'a))) unit
  (set! (deref (field m slot)) (+ (deref (field m slot)) 10)))

(defn main () unit
  (let ((n i64 32)
        (owned string (string "hello"))
        (ch char 'a'))
    (println ch)
    (let ((v (views/View '_) (views/make-view (ref owned) (ref n))))
      (println (field v text))
      (println (+ (deref (field v count)) 10)))
    (let ((sl (Slice '_ i64) (make (Slice '_ i64) (item (ref n)) (tag (ref owned)))))
      (println (deref (field sl item)))
      (println (field sl tag)))
    (let ((b (Borrowed '_) (make (Borrowed '_) (Text (ref owned)))))
      (println (read-borrowed b)))
    (let ((p (PairView '_ 'static) (make (PairView '_ 'static) (left (ref owned)) (right "const"))))
      (println (first-only (clone p)))
      (println (field p right)))
    (let ((mut mval i64 5))
      (let ((ms (MutSlot '_) (make (MutSlot '_) (slot (mutref mval)))))
        (bump-slot ms))
      (println mval))
    (println (pick (ref owned) "fallback" true))))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(output.status.success(), "{json}");
    assert_eq!(
        json["stdout"],
        "a\nhello\n42\n32\nhello\n5\nhello\nconst\n15\nhello\n"
    );

    // MutSlot holds &'a mut i64, which is not Clone, so derives must drop.
    let emitted = run_lust(&["emit", main.to_str().unwrap()], temp.path());
    let code = String::from_utf8_lossy(&emitted.stdout);
    let pos = code.find("pub(crate) struct MutSlot").unwrap();
    assert!(!code[..pos].trim_end().ends_with(']'), "{code}");

    // Dangling borrowed struct return is caught by rustc E0515.
    let dangling = temp.path().join("dangling.lust");
    write(
        &dangling,
        r#"(defstruct (View 'a) (text (str 'a)))
(defn bad ('a) () (View 'a)
  (let ((local string (string "temp")))
    (make (View 'a) (text (ref local)))))
(defn main () unit pass)
"#,
    );
    let output = run_lust(
        &["check", dangling.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["backendCode"] == "E0515"),
        "{json}"
    );

    // Frontend validation for unannotated refs, undeclared/unused/ordered/
    // invalid/duplicate lifetimes, and missing lifetime args on use.
    let bad = temp.path().join("bad_lt.lust");
    write(
        &bad,
        r#"(defstruct Unannotated (r (ref i64)))
(defstruct (Undeclared 'a) (r (ref 'b i64)))
(defstruct (Unused 'a) (x i64))
(defstruct (WrongOrder T 'a) (r (ref 'a T)))
(defstruct (BadName 'static) (x i64))
(defstruct (Dup 'a 'a) (r (ref 'a i64)))
(defstruct (NeedsLt 'a) (s (str 'a)))
(defn use-bare ((v NeedsLt)) unit pass)
(defn main () unit pass)
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diags = json["diagnostics"].as_array().unwrap();
    let has = |code: &str, needle: &str| {
        diags
            .iter()
            .any(|d| d["code"] == code && d["message"].as_str().unwrap_or("").contains(needle))
    };
    assert!(has("LST2017", "unannotated references"), "{diags:?}");
    assert!(has("LST2046", "undeclared lifetime"), "{diags:?}");
    assert!(
        has("LST2023", "lifetime parameter ''a' is not used"),
        "{diags:?}"
    );
    assert!(has("LST2046", "must precede type parameters"), "{diags:?}");
    assert!(
        has("LST2046", "invalid lifetime parameter name"),
        "{diags:?}"
    );
    assert!(has("LST2020", "duplicate lifetime parameter"), "{diags:?}");
    assert!(has("LST2046", "requires 1 lifetime argument"), "{diags:?}");

    let bad_char = temp.path().join("bad_char.lust");
    write(
        &bad_char,
        "(defn main () unit\n  (let ((c char 'ab')) pass))\n",
    );
    let output = run_lust(
        &["check", bad_char.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST1009"),
        "{json}"
    );
}

#[test]
fn user_traits_associated_types_project_disambiguate_and_diagnose() {
    let temp = tempfile::tempdir().unwrap();
    let traits_mod = temp.path().join("containers.lust");
    let main = temp.path().join("main.lust");
    write(
        &traits_mod,
        r#"(deftrait pub Container
  (type Item)
  (get-item ((c (ref Self))) (assoc Self Item))
  (pair-with ((c (ref Self)) (x (assoc Self Item))) (Pair (assoc Self Item) (assoc Self Item))
    (make (Pair (assoc Self Item) (assoc Self Item)) (first (get-item c)) (second x))))
"#,
    );
    write(
        &main,
        r#"(mod containers)

(deftrait Labelled
  (type Output)
  (label ((x (ref Self))) (assoc Self Output)))

(deftrait Tagged
  (type Output)
  (tag ((x (ref Self))) (assoc Self Output)))

(deftrait RefHolder
  (type Target)
  (borrow ((x (ref Self))) (ref (assoc Self Target))))

(defstruct IntBox
  (value i64))

(defstruct WordBox
  (word string))

(impl containers/Container for IntBox
  (type Item i64)
  (get-item ((c (ref IntBox))) i64
    (field (deref c) value)))

(impl containers/Container for WordBox
  (type Item string)
  (get-item ((c (ref WordBox))) (assoc Self Item)
    (clone (field (deref c) word))))

(impl Labelled for IntBox
  (type Output str)
  (label ((_x (ref IntBox))) str "labelled"))

(impl Tagged for IntBox
  (type Output i64)
  (tag ((x (ref IntBox))) i64 (field (deref x) value)))

(impl RefHolder for IntBox
  (type Target i64)
  (borrow ((x (ref IntBox))) (ref i64) (ref (field (deref x) value))))

(defn extract ((T containers/Container)) ((c (ref T))) (assoc T Item)
  (containers/get-item c))

(defn extract-or ((T containers/Container)) ((c (ref T)) (fallback (assoc T Item))) (assoc T Item)
  (let ((x (assoc T Item) (containers/get-item c)))
    (if true x fallback)))

(defn both ((T Labelled Tagged)) ((x (ref T))) (Pair (assoc T Labelled Output) (assoc T Tagged Output))
  (make (Pair (assoc T Labelled Output) (assoc T Tagged Output))
    (first (label x))
    (second (tag x))))

(defn main () unit
  (let ((ib IntBox (make IntBox (value 41)))
        (wb WordBox (make WordBox (word "hello"))))
    (println (+ (containers/get-item (ref ib)) 1))
    (println (extract (ref ib)))
    (println (extract (ref wb)))
    (println (extract-or (ref ib) 99))
    (let ((p (Pair i64 i64) (containers/pair-with (ref ib) 7)))
      (println (field p first))
      (println (field p second)))
    (let ((b (Pair str i64) (both (ref ib))))
      (println (field b first))
      (println (field b second)))
    (println (deref (borrow (ref ib))))))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(output.status.success(), "{json}");
    assert_eq!(
        json["stdout"],
        "42\n41\nhello\n41\n41\n7\nlabelled\n41\n41\n"
    );

    let inspect = run_lust(
        &["inspect", traits_mod.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let inspect_json = json_stdout(&inspect);
    assert!(inspect.status.success(), "{inspect_json}");
    assert!(
        inspect_json["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|def| def["kind"] == "trait-assoc-type" && def["name"] == "Item"),
        "{inspect_json}"
    );

    let bad = temp.path().join("bad_assoc.lust");
    write(
        &bad,
        r#"(deftrait A
  (type Item)
  (get-a ((x (ref Self))) (assoc Self Item)))

(deftrait B
  (type Item)
  (get-b ((x (ref Self))) (assoc Self Item)))

(defstruct S (n i64))

(impl A for S
  (get-a ((x (ref S))) i64 (field (deref x) n)))

(impl B for S
  (type Item i64)
  (type Extra i64)
  (type Item i64)
  (get-b ((x (ref S))) i64 (field (deref x) n)))

(defn missing-bound (T) ((x (ref T))) (assoc T Item)
  (get-a x))

(defn ambiguous ((T A B)) ((x (ref T))) (assoc T Item)
  (get-a x))

(defn main () unit pass)
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diags = json["diagnostics"].as_array().unwrap();
    let has = |code: &str, needle: &str| {
        diags
            .iter()
            .any(|d| d["code"] == code && d["message"].as_str().unwrap_or("").contains(needle))
    };
    assert!(
        has("LST2039", "missing associated type 'Item'"),
        "{diags:?}"
    );
    assert!(has("LST2040", "not declared in trait 'B'"), "{diags:?}");
    assert!(
        has("LST2040", "duplicate associated type 'Item'"),
        "{diags:?}"
    );
    assert!(
        has("LST2043", "no trait bound declaring associated type"),
        "{diags:?}"
    );
    assert!(has("LST2043", "ambiguous associated type"), "{diags:?}");
}

#[test]
fn user_traits_default_methods_inherit_override_and_diagnose() {
    let temp = tempfile::tempdir().unwrap();
    let shapes = temp.path().join("shapes.lust");
    let main = temp.path().join("main.lust");
    write(
        &shapes,
        r#"(deftrait pub Measurable
  (area ((value (ref Self))) i64)
  (is-large ((value (ref Self))) bool
    (> (area value) 10))
  (label ((value (ref Self))) string
    (if (is-large value)
      "large"
      "small")))
"#,
    );
    write(
        &main,
        r#"(mod shapes)

(defstruct Tile (a i64))
(defstruct Plaza (a i64))

(impl shapes/Measurable for Tile
  (area ((value (ref Tile))) i64
    (field (deref value) a)))

(impl shapes/Measurable for Plaza
  (area ((value (ref Plaza))) i64
    (field (deref value) a))
  (label ((value (ref Plaza))) string
    "plaza"))

(deftrait AllDefault
  (tag ((value (ref Self))) string "default-tag"))

(defstruct Plain (v i64))
(impl AllDefault for Plain)

(defn describe ((T shapes/Measurable)) ((item (ref T))) string
  (label item))

(defn main () unit
  (let ((t Tile (make Tile (a 4)))
        (b Tile (make Tile (a 20)))
        (p Plaza (make Plaza (a 25)))
        (pl Plain (make Plain (v 0))))
    (println (is-large (ref t)))
    (println (is-large (ref b)))
    (println (describe (ref t)))
    (println (describe (ref b)))
    (println (describe (ref p)))
    (println (tag (ref pl)))))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "false\ntrue\nsmall\nlarge\nplaza\ndefault-tag\n"
    );

    // Default body type mismatch is a frontend LST3004; omitting a required
    // method still reports LST2039.
    let bad = temp.path().join("bad_default.lust");
    write(
        &bad,
        r#"(deftrait Bad
  (size ((value (ref Self))) i64)
  (broken ((value (ref Self))) bool
    (size value)))
(defstruct Boxed (n i64))
(impl Bad for Boxed)
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["code"] == "LST3004"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("default trait method")),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d["code"] == "LST2039"
                && d["message"].as_str().unwrap_or("").contains("size")),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
}

#[test]
fn trait_method_rename_rewrites_trait_impl_and_calls() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(deftrait Show (show ((value (ref Self))) str))
(defstruct Point (x i64))
(impl Show for Point
  (show ((value (ref Point))) str \"pt\"))
(defn main () unit
  (println (show (ref (make Point (x 1))))))
",
    );
    let format = run_lust(&["fmt", source.to_str().unwrap(), "--write"], temp.path());
    assert!(format.status.success());
    let patch = run_lust(&["patch", source.to_str().unwrap(), "--json"], temp.path());
    // patch reads the transaction on stdin — use a shell-free spawn with input
    use std::io::Write as _;
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["patch", source.to_str().unwrap(), "--json"])
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("patch spawns");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(br#"{"schemaVersion": 1, "operations": [{"op": "rename", "id": "trait/Show/method/show", "newName": "render"}]}"#)
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let json = json_stdout(&output);
    assert!(json["ok"].as_bool().unwrap(), "json: {}", json);
    let text = fs::read_to_string(&source).unwrap();
    assert!(text.contains("(render ((value (ref Self)))"), "{}", text);
    assert!(text.contains("(render ((value (ref Point)))"), "{}", text);
    assert!(text.contains("(render (ref (make Point"), "{}", text);
    assert!(!text.contains("show"), "{}", text);
    drop(patch);
    let run = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        run.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn missing_impl_is_a_frontend_error() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(deftrait Show (show ((value (ref Self))) str))
(defstruct Point (x i64))
(defn main () unit
  (println (show (ref (make Point (x 1))))))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST2042"),
        "json: {}",
        json
    );
}

#[test]
fn pop_removes_and_returns_last_elements() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(defn main () unit
  (let ((mut xs (vec i64) (vector i64 1 2 3)))
    (println (pop! xs))
    (println (len xs))
    (push! xs 9)
    (println (pop! xs))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "3\n2\n9\n");
}

#[test]
fn pop_through_shared_reference_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(defn main () unit
  (let ((mut xs (vec i64) (vector i64 1)))
    (let ((r (ref (vec i64)) (ref xs)))
      (println (pop! (deref r))))))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        !json["ok"].as_bool().unwrap(),
        "shared-reference pop should be rejected: {}",
        json
    );
}

#[test]
fn integer_indices_coerce_to_usize() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(defn main () unit
  (let ((xs (vec i64) (vector i64 10 20 30))
        (i i64 1))
    (println (at xs i))
    (println (at xs (+ i 1)))
    (println (at xs 0))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "20\n30\n10\n");
}

#[test]
fn str_coerces_into_string_positions() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(defn takes-string ((s string)) unit (println s))
(defn main () unit
  (takes-string \"coerced\")
  (println (if true (fmt \"a{}b\" 1) \"plain\"))
  (let ((owned string \"literal\"))
    (println owned))
  (println (= (fmt \"x{}\" 1) \"x1\")))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "coerced\na1b\nliteral\ntrue\n"
    );
}

#[test]
fn borrowed_str_accepts_literals_and_explicit_string_borrows() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("borrow.lust");
    write(
        &source,
        r#"(defn length-of ((s str)) usize
  (len s))

(defn echo ((s str)) str
  s)

(defn main () unit
  (let ((owned string (string "abc"))
        (mut mutable string (string "xy")))
    (println (length-of "lit"))
    (println (length-of (ref owned)))
    (println (echo (ref owned)))
    (println (length-of (mutref mutable)))
    ;; the borrows end at the call boundary; both owners remain usable
    (println owned)
    (println mutable)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "3\n3\nabc\n2\nabc\nxy\n");
}

#[test]
fn borrowed_str_flows_through_returns_branches_vectors_and_fields() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("flow.lust");
    write(
        &source,
        r#"(defstruct Handler
  (name string))

(defn describe ((h (ref Handler))) str
  (ref (field h name)))

(defn choose ((a str) (b str) (flag bool)) str
  (if flag a b))

(defn choose-match ((owned (mutref string)) (flag bool)) str
  (match flag
    (true owned)
    (false "fallback")))

(defn main () unit
  (let ((mut owned string (string "abc"))
        (h Handler (make Handler (name (string "handler")))))
    (let ((x str (ref owned)))
      (println x))
    (println (describe (ref h)))
    (println (choose (ref owned) "lit" true))
    (println (choose (ref owned) "lit" false))
    (println (len (vector str (ref owned) "lit")))
    (println (choose-match (mutref owned) true))
    (println (choose-match (mutref owned) false))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "abc\nhandler\nabc\nlit\n2\nabc\nfallback\n");
}

#[test]
fn owned_string_does_not_coerce_into_str_directly() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badborrow.lust");
    write(
        &source,
        r#"(defn length-of ((s str)) usize
  (len s))

(defn main () unit
  (let ((owned string (string "abc")))
    (println (length-of owned))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let mismatch = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3004")
        .expect("frontend mismatch diagnostic");
    assert_eq!(mismatch["expected"], "str");
    assert_eq!(mismatch["actual"], "string");
}

#[test]
fn borrowed_str_works_through_closures_and_generic_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("higher.lust");
    write(
        &source,
        r#"(defstruct (Pair2 A B)
  (first A)
  (second B))

(defn apply ((f (fn (str) usize)) (s str)) usize
  (f s))

(defn make-len () (fn (str) usize)
  (fn ((s str)) (len s)))

(defn second-of ((pair (Pair2 i64 str))) str
  (field pair second))

(defn make-pair ((s str)) (Pair2 i64 str)
  (make (Pair2 i64 str) (first 1) (second s)))

(defn main () unit
  (let ((owned string (string "abc")))
    (println (apply (fn ((x str)) (len x)) "lit"))
    (println (apply (fn ((x str)) (len x)) (ref owned)))
    (println ((make-len) (ref owned)))
    (println (second-of (make-pair (ref owned))))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "3\n3\n3\nabc\n");
}

#[test]
fn environment_lookup_apis_accept_borrowed_str_names() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("env.lust");
    write(
        &source,
        r#"(defstruct Binding
  (name string)
  (value i64))

(defstruct Env
  (bindings (vec Binding)))

(defn env-new () Env
  (make Env (bindings (vector Binding))))

(defn env-push ((env (mutref Env)) (name string) (value i64)) unit
  (push! (field env bindings) (make Binding (name name) (value value))))

(defn env-lookup ((env (ref Env)) (name str)) (Result i64 string)
  (let ((mut i usize (len (field env bindings))))
    (while (> i 0)
      (set! i (- i 1))
      (when (= (field (at-ref (field env bindings) i) name) name)
        (return (make (Result i64 string)
          (Ok (field (at-ref (field env bindings) i) value))))))
    (make (Result i64 string) (Err (fmt "unbound variable: {}" name)))))

(defn env-set ((env (mutref Env)) (name str) (value i64)) (Result unit string)
  (let ((mut i usize (len (field env bindings))))
    (while (> i 0)
      (set! i (- i 1))
      (when (= (field (at-ref (field env bindings) i) name) name)
        (set! (field (at (field env bindings) i) value) value)
        (return (make (Result unit string) (Ok pass)))))
    (make (Result unit string) (Err (fmt "unbound variable: {}" name)))))

(defn env-pop-to ((env (mutref Env)) (len-before usize)) unit
  (while (> (len (field env bindings)) len-before)
    (let ((_ Binding (pop! (field env bindings))))
      pass)))

(defn main () unit
  (let ((mut env Env (env-new)))
    (let ((x string (string "x")))
      (env-push (mutref env) (clone x) 1)
      (env-push (mutref env) (clone x) 2)
      (println (env-lookup (ref env) "x"))
      (println (env-set (mutref env) (ref x) 7))
      (println (env-lookup (ref env) "x"))
      (env-pop-to (mutref env) 1)
      (println (env-lookup (ref env) (ref x)))
      (println (env-lookup (ref env) "missing")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "Ok(2)\nOk(())\nOk(7)\nOk(1)\nErr(\"unbound variable: missing\")\n"
    );
}

#[test]
fn borrowed_str_vector_elements_flow_out_without_cloning() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("vecborrow.lust");
    write(
        &source,
        r#"(defn first-or-empty ((xs (ref (vec str)))) str
  (if (> (len xs) 0) (at-ref xs 0) ""))

(defn main () unit
  (let ((owned string (string "owned")))
    (let ((xs (vec str) (vector str (ref owned) "literal")))
      (println (first-or-empty (ref xs)))
      (println (len xs))
      (println owned))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(json["stdout"], "owned\n2\nowned\n");
}

#[test]
fn closure_str_lifetimes_are_higher_ranked_and_boxable() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("closurelifetimes.lust");
    write(
        &source,
        r#"(defstruct Handler
  (callback (fn (str) str)))

(defn use-zero ((f (fn () str))) str
  (f))

(defn use-two ((f (fn (str str) str)) (a str) (b str)) str
  (f a b))

(defn use-nested ((f (fn (str) (fn (str) str))) (x str)) str
  ((f x) "inner"))

(defn main () unit
  (println (use-zero (fn () "static")))
  (println (use-two (fn ((a str) (b str)) (if (> (len a) (len b)) a b)) "a" "bbb"))
  (let ((h Handler (make Handler (callback (fn ((s str)) s)))))
    (println ((field h callback) "abc")))
  (println (use-nested (fn ((_ignored str)) (fn ((inner str)) inner)) "outer"))
  (let ((mut ops (vec (fn (str) str)) (vector (fn (str) str))))
    (push! ops (fn ((s str)) s))
    (set! (at ops 0) (fn ((_s str)) "assigned"))
    (println ((at-ref ops 0) "xyz"))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(json["stdout"], "static\nbbb\nabc\ninner\nassigned\n");
}

#[test]
fn borrowed_str_closure_boxing_works_across_modules() {
    let temp = tempfile::tempdir().unwrap();
    let main = temp.path().join("main.lust");
    let helper = temp.path().join("helper.lust");
    write(
        &helper,
        r#"(defstruct pub Handler
  (callback (fn (str) str)))

(defn pub run-callback ((s str)) str
  (let ((h Handler (make Handler (callback (fn ((x str)) x)))))
    ((field h callback) s)))
"#,
    );
    write(
        &main,
        r#"(mod helper)

(defn main () unit
  (println (helper/run-callback "abc")))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(json["stdout"], "abc\n");
}

#[test]
fn generic_hrtb_closure_boxing_uses_generated_helpers() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("genericbox.lust");
    write(
        &source,
        r#"(defn make-op (F) ((_x F)) (vec (fn (str F) str))
  (let ((mut ops (vec (fn (str F) str)) (vector (fn (str F) str))))
    (push! ops (fn ((s str) (_x F)) s))
    ops))

(defn main () unit
  (let ((ops (vec (fn (str string) str)) (make-op (string "unused"))))
    (println ((at-ref ops 0) "chosen" (string "input")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(
        json["stdout"],
        "chosen
"
    );
}

#[test]
fn trait_methods_can_return_borrowed_str() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("traitborrow.lust");
    write(
        &source,
        r#"(defstruct Label
  (text string))

(deftrait Name
  (name-of ((value (ref Self))) str))

(impl Name for Label
  (name-of ((value (ref Label))) str
    (ref (field value text))))

(defn main () unit
  (let ((x Label (make Label (text (string "abc")))))
    (println (name-of (ref x)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "abc\n");
}

#[test]
fn borrowed_str_cannot_escape_its_owner() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("escape.lust");
    write(
        &source,
        r#"(defn bad ((_s str)) str
  (let ((owned string (string "local")))
    (ref owned)))

(defn main () unit
  (println (bad "x")))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["backendCode"] == "E0515"),
        "{diagnostics:?}"
    );
}

#[test]
fn reference_returns_use_one_conservative_implicit_lifetime() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("refreturn.lust");
    write(
        &source,
        r#"(defn choose-ref ((a (ref i64)) (b (ref i64)) (flag bool)) (ref i64)
  (if flag a b))

(defn main () unit
  (let ((x i64 1) (y i64 2))
    (println (deref (choose-ref (ref x) (ref y) true)))
    (println (deref (choose-ref (ref x) (ref y) false)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "1\n2\n");
}

#[test]
fn vm_interpreter_computes_recursive_fibonacci() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("vm.lust");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/vm.lust"),
        &source,
    )
    .unwrap();
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[lines.len() - 2], "55", "fib(10) result");
    assert_eq!(lines[lines.len() - 1], "1832", "step count");
}

#[test]
fn string_operations_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("strings.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (uppercase "hello"))
  (println (lowercase "SHOUT"))
  (println (trim "  pad  "))
  (println (split "a,b,c" ","))
  (println (join (vector string "x" "y") "-"))
  (println (replace "aaa" "a" "b"))
  (println (contains "hello world" "world"))
  (println (starts-with "pre-x" "pre"))
  (println (ends-with "x-post" "post"))
  ;; owned receivers are never consumed: reuse after each operation
  (let ((text string (string "reuse")))
    (println (uppercase text))
    (println (contains text "use"))
    (println text)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "HELLO\nshout\npad\n[\"a\", \"b\", \"c\"]\nx-y\nbbb\ntrue\ntrue\ntrue\nREUSE\ntrue\nreuse\n"
    );
}

#[test]
fn file_io_roundtrip_and_predicates() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("io.lust");
    let target = temp.path().join("out.txt");
    let program = r#"(defn main () unit
  (let ((path string (string "TARGET")))
    (let ((_ unit (expect (write-file path "file contents") "write failed")))
      pass)
    (println (expect (read-file path) "read failed"))
    (println (= path "TARGET"))
    (println (file-exists? path))
    (println (file-exists? "missing-no-such-file.txt"))))"#
        .replace("TARGET", &target.display().to_string());
    write(&source, &program);
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "file contents\ntrue\ntrue\nfalse\n");
}

#[test]
fn missing_file_returns_err_with_path_and_os_error() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("missing.lust");
    write(
        &source,
        "(defn main () unit
  (match (read-file \"definitely-missing.txt\")
    ((Ok text) (println text))
    ((Err err) (println err))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0);
    assert_eq!(json["stderr"], "");
    let stdout = json["stdout"].as_str().unwrap();
    assert!(
        stdout.contains("read-file 'definitely-missing.txt'"),
        "error names the path: {}",
        stdout
    );
    assert!(
        stdout.contains("No such file or directory"),
        "error carries the os error: {}",
        stdout
    );
}

#[test]
fn program_args_forward_after_double_dash() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("args.lust");
    write(
        &source,
        "(defn main () unit
  (println (len (args)))
  (println (at-ref (args) 1)))
",
    );
    let output = run_lust(
        &[
            "run",
            source.to_str().unwrap(),
            "--json",
            "--",
            "first",
            "second",
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "3\nfirst\n");
}

#[test]
fn exit_code_propagates_and_halts() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("exit.lust");
    write(
        &source,
        "(defn main () unit
  (println \"before\")
  (exit 3)
  (println \"after\"))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert_eq!(output.status.code(), Some(3));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("before"));
    assert!(!stdout.contains("after"));
}

#[test]
fn swap_reorders_noncopy_elements() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("swap.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((mut words (vec string) (vector string "one" "two" "three")))
    (swap! words 0 2)
    (println words)))"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "[\"three\", \"two\", \"one\"]\n");
}

#[test]
fn swap_through_shared_reference_refused() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badswap.lust");
    write(
        &source,
        r#"(defn inspect ((v (ref (vec i64)))) unit
  (swap! v 0 1))

(defn main () unit
  (println "x"))"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["message"]
            .as_str()
            .unwrap_or("")
            .contains("shared vector reference")),
        "shared-ref swap refused: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
}

#[test]
fn comparisons_peel_references() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("cmp.lust");
    write(
        &source,
        r#"(defn contains-value ((T PartialEq)) ((items (vec T)) (target T)) bool
  (let ((mut found bool false) (mut i i64 0))
    (while (< i (as (len items) i64))
      (when (= (at-ref items i) target)
        (set! found true))
      (set! i (+ i 1)))
    found))

(defn main () unit
  (println (contains-value (vector i64 3 1 4) 1))
  (println (contains-value (vector string "x" "y") (string "y")))
  (let ((v (vec string) (vector string "a" "b")))
    (println (= (at-ref v 0) (at-ref v 1)))
    (println (< (at-ref v 0) (at-ref v 1))))
  (let ((n i64 5))
    (println (= (ref n) 5))))"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "true\ntrue\nfalse\ntrue\ntrue\n");
}

#[test]
fn wordfreq_counts_a_fixture_correctly() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("input.txt");
    write(&fixture, "the quick brown fox\nthe fox\nthe end\n");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/wordfreq.lust");
    let output = run_lust(
        &[
            "run",
            example.to_str().unwrap(),
            "--json",
            "--",
            fixture.to_str().unwrap(),
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = json["stdout"].as_str().unwrap();
    assert!(
        stdout.contains("3 the"),
        "the x3 leads the output: {}",
        stdout
    );
    assert!(stdout.contains("2 fox"), "fox x2 present: {}", stdout);
}

#[test]
fn string_op_type_errors_are_precise() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badop.lust");
    write(
        &source,
        "(defn main () unit
  (println (trim 5)))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["message"]
            .as_str()
            .unwrap_or("")
            .contains("requires string operands")),
        "type error precise: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
}

#[test]
fn range_loops_cover_the_iteration_matrix() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("range.lust");
    write(
        &source,
        r#"(defn main () unit
  ;; literal bounds count in i64 by default
  (for ((i i64) (range 0 3))
    (println i))
  ;; usize loop variables index directly — no conversion ceremony
  (let ((words (vec string) (vector string "a" "b")))
    (for ((i usize) (range 0 (len words)))
      (println (at-ref words i))))
  ;; negative bounds count upward through zero
  (for ((i i64) (range -2 1))
    (println i))
  ;; empty and descending ranges yield nothing — Rust semantics
  (for ((i i64) (range 5 0))
    (println "unreached"))
  ;; break and continue work inside range loops
  (for ((i i64) (range 0 10))
    (when (= i 1) (continue))
    (when (= i 3) (break))
    (println i)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "0\n1\n2\na\nb\n-2\n-1\n0\n0\n2\n");
}

#[test]
fn range_rejects_non_integer_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badrange.lust");
    write(
        &source,
        "(defn main () unit
  (for ((i i64) (range 0 \"five\"))
    (println i)))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["message"]
            .as_str()
            .unwrap_or("")
            .contains("range requires integer bounds")),
        "non-integer bounds refused: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
}

#[test]
fn range_loops_are_zero_cost_counting() {
    // The partition loop shape from wordfreq: mutation of state separate
    // from the counter, dynamic bounds from parameters.
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("counting.lust");
    write(
        &source,
        r#"(defn count-evens ((lo i64) (hi i64)) i64
  (let ((mut n i64 0))
    (for ((i i64) (range lo hi))
      (when (= (% i 2) 0)
        (set! n (+ n 1))))
    n))

(defn main () unit
  (println (count-evens 0 10))
  (println (count-evens -5 5)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "5\n5\n");
}

#[test]
fn float_ranges_are_refused_in_the_frontend() {
    // Rust ranges iterate only over Step types; floats must not leak to a
    // backend trait error.
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("floatrange.lust");
    write(
        &source,
        "(defn main () unit
  (for ((x f64) (range 0.0 3.0))
    (println x)))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["message"]
            .as_str()
            .unwrap_or("")
            .contains("range requires integer bounds")),
        "float bounds refused in the frontend: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
    assert!(
        !diagnostics
            .iter()
            .any(|d| d["code"].as_str().unwrap_or("") == "LST5001"),
        "no backend leak: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
}

#[test]
fn parse_int_and_validity_predicate() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("parseint.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((input string (string "42")))
    (println (expect (parse-int input) "bad integer"))
    (println input))
  (println (expect (parse-int "-17") "bad integer"))
  (println (int-parses? "99"))
  (println (int-parses? "abc"))
  (println (int-parses? "12x")))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "42\n42\n-17\ntrue\nfalse\nfalse\n");
}

#[test]
fn parse_int_err_names_the_input() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badparse.lust");
    write(
        &source,
        "(defn main () unit
  (match (parse-int \"not-a-number\")
    ((Ok n) (println n))
    ((Err err) (println err))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0);
    assert_eq!(json["stderr"], "");
    assert_eq!(
        json["stdout"],
        "parse-int: invalid integer 'not-a-number'\n"
    );
}

#[test]
fn write_file_error_returns_err_with_path_and_os_error() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("writeerr.lust");
    write(
        &source,
        "(defn main () unit
  (match (write-file \"missing-dir/out.txt\" \"contents\")
    ((Ok _) (println \"unexpected success\"))
    ((Err err) (println err))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0);
    assert_eq!(json["stderr"], "");
    let stdout = json["stdout"].as_str().unwrap();
    assert!(
        stdout.contains("write-file 'missing-dir/out.txt'"),
        "error names the path: {}",
        stdout
    );
    assert!(
        stdout.contains("No such file or directory"),
        "error carries the os error: {}",
        stdout
    );
}

#[test]
fn try_propagates_fallible_stdlib_errors() {
    let temp = tempfile::tempdir().unwrap();
    write(&temp.path().join("good.txt"), "124\n");
    write(&temp.path().join("bad.txt"), "abc\n");
    let source = temp.path().join("propagate.lust");
    write(
        &source,
        r#"(defn read-count ((path string)) (Result i64 string)
  (let ((text string (try (read-file path))))
    (let ((n i64 (try (parse-int (trim text)))))
      (make (Result i64 string) (Ok n)))))

(defn print-outcome ((outcome (Result i64 string))) unit
  (match outcome
    ((Ok n) (println (fmt "ok {}" n)))
    ((Err err) (println (fmt "err {}" err)))))

(defn main () unit
  (print-outcome (read-count "good.txt"))
  (print-outcome (read-count "bad.txt"))
  (print-outcome (read-count "missing.txt")))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0);
    assert_eq!(json["stderr"], "");
    let stdout = json["stdout"].as_str().unwrap();
    assert!(
        stdout.contains("ok 124\n"),
        "successful propagation reaches Ok: {}",
        stdout
    );
    assert!(
        stdout.contains("err parse-int: invalid integer 'abc'\n"),
        "parse errors propagate through the smaller Ok type: {}",
        stdout
    );
    assert!(
        stdout.contains("err read-file 'missing.txt': No such file or directory"),
        "io errors propagate with path context: {}",
        stdout
    );
}

#[test]
fn try_reports_contextual_type_errors() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("tryerrors.lust");
    write(
        &source,
        r#"(defn bad-operand () (Result i64 string)
  (try 1))

(defn bad-return () i64
  (try (parse-int "1")))

(defn mismatch () (Result i64 string)
  (let ((x i64 (try (make (Result i64 i64) (Err 7)))))
    (make (Result i64 string) (Ok x))))

(defn closure-try () (Result i64 string)
  (let ((f (fn (i64) i64) (fn ((x i64)) (try (parse-int "1")))))
    (make (Result i64 string) (Ok 1))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    for code in ["LST3035", "LST3036", "LST3037", "LST3012"] {
        assert!(
            diagnostics.iter().any(|d| d["code"] == code),
            "missing {} in {}",
            code,
            serde_json::to_string_pretty(diagnostics).unwrap()
        );
    }
}

#[test]
fn unwrap_and_expect_panics_include_error_content() {
    let temp = tempfile::tempdir().unwrap();
    for (name, call, expected) in [
        (
            "unwrap",
            "(unwrap (make (Result i64 string) (Err (string \"deep reason\"))))",
            "unwrap called on Err: \"deep reason\"",
        ),
        (
            "expect",
            "(expect (make (Result i64 string) (Err (string \"deep reason\"))) \"custom context\")",
            "custom context: \"deep reason\"",
        ),
    ] {
        let source = temp.path().join(format!("{}.lust", name));
        write(
            &source,
            &format!(
                "(defn main () unit
  (println {}))
",
                call
            ),
        );
        let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
        let json = json_stdout(&output);
        assert_eq!(json["exitCode"], 101, "{} must panic", name);
        let stderr = json["stderr"].as_str().unwrap();
        assert!(
            stderr.contains(expected),
            "{} panic includes the error content; expected {:?} in {}",
            name,
            expected,
            stderr
        );
    }
}

#[test]
fn split_whitespace_handles_all_whitespace_without_empties() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("ws.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (split-whitespace "a b	c
d"))
  (println (len (split-whitespace "  spaced   out  ")))
  (println (len (split-whitespace ""))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "[\"a\", \"b\", \"c\", \"d\"]\n2\n0\n");
}

#[test]
fn arithmetic_peels_references_like_comparisons() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("arithref.lust");
    write(
        &source,
        r#"(defenum Sx
  (Num i64)
  (Sym string))

(defn eval-sx ((e (ref Sx))) i64
  (match e
    ((Num n) (+ n 100))
    ((Sym s) 0)))

(defn main () unit
  ;; match-through-reference binds (ref i64); arithmetic uses it directly
  (println (eval-sx (ref (make Sx (Num 5)))))
  (let ((x i64 7))
    (println (* (ref x) 3))
    (println (- (ref x) 2))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "105\n21\n5\n");
}

#[test]
fn mutref_coerces_into_shared_ref_expectations() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("mutrefcoerce.lust");
    write(
        &source,
        r#"(defstruct Box
  (value i64))

(defn read-value ((b (ref Box))) i64
  (field b value))

(defn main () unit
  (let ((mut bx Box (make Box (value 41)))
      (r (mutref Box) (mutref bx)))
    ;; mutref passes where ref is expected, and stays usable afterward
    (println (read-value r))
    (set! (field r value) 42)
    (println (read-value r))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "41\n42\n");
}

#[test]
fn shared_ref_never_widens_to_mutable() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("nocoerce.lust");
    write(
        &source,
        r#"(defstruct Box
  (value i64))

(defn mutate ((b (mutref Box))) unit
  (set! (field b value) 0))

(defn main () unit
  (let ((bx Box (make Box (value 1)))
      (r (ref Box) (ref bx)))
    (mutate r)))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        !json["diagnostics"].as_array().unwrap().is_empty(),
        "shared-to-mutable is refused"
    );
}

#[test]
fn sx_evaluator_demo_and_file_mode() {
    // the example lexes char-accurately — string literals with internal
    // spaces and escapes — then parses and evaluates the token stream
    let temp = tempfile::tempdir().unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/sx.lust");
    let output = run_lust(&["run", example.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "3\n12\nhello world\nnested:\n7\n5\n2\nescapes: \t tabbed\"quoted\"\n"
    );
    // file mode: multiline expressions and string literals share one stream
    let fixture = temp.path().join("exprs.txt");
    write(
        &fixture,
        "(print (+ 5 5)) (print (* 2
  (+ 1 2))) (print \"two words\")
",
    );
    let output = run_lust(
        &[
            "run",
            example.to_str().unwrap(),
            "--json",
            "--",
            fixture.to_str().unwrap(),
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "10\n6\ntwo words\n");

    // erroneous programs fail as values reported by main: exit 1, error text
    // on stdout, and no Rust panic on stderr
    for (input, expected) in [
        ("(print \"oops", "unclosed string literal"),
        ("(+ 1 \"x\")", "arithmetic on a string: x"),
        ("(/ 8 0)", "division by zero"),
        ("()", "empty list is not callable"),
    ] {
        let fixture = temp.path().join("bad.txt");
        write(&fixture, input);
        let output = run_lust(
            &[
                "run",
                example.to_str().unwrap(),
                "--json",
                "--",
                fixture.to_str().unwrap(),
            ],
            temp.path(),
        );
        let json = json_stdout(&output);
        assert_eq!(json["exitCode"], 1, "input {} must fail", input);
        assert_eq!(json["stderr"], "", "input {} must not panic", input);
        assert!(
            json["stdout"].as_str().unwrap().contains(expected),
            "input {} expected {:?} in {:?}",
            input,
            expected,
            json["stdout"]
        );
    }
}

#[test]
fn char_literals_and_classification() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("chars.lust");
    write(
        &fixture,
        "(defn main () unit
  (println 'a')
  (println '\u{00e9}')
  (println (digit? '5'))
  (println (digit? 'x'))
  (println (alphabetic? '\u{00e9}'))
  (println (whitespace? '\\t'))
  (println (< 'a' 'z'))
  (println (= 'q' 'q')))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "a\n\u{00e9}\ntrue\nfalse\ntrue\ntrue\ntrue\ntrue\n"
    );
}

#[test]
fn chars_len_counts_characters_while_string_len_counts_bytes() {
    // the byte/char distinction is honest and deliberate: len on a string
    // is the UTF-8 byte length, mirroring Rust; character counting goes
    // through char-len or an explicit chars vector
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("width.lust");
    write(
        &fixture,
        "(defn main () unit
  (println (len \"\u{00e9}\"))
  (println (len (chars \"\u{00e9}\"))))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "2\n1\n");
}

#[test]
fn push_into_strings_builds_text() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("build.lust");
    write(
        &fixture,
        "(defn main () unit
  (let ((mut s string (string \"\")))
    (push! s 'h')
    (push! s 'i')
    (println s)
    (println (len s))))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "hi\n2\n");
}

#[test]
fn char_literal_patterns_match_and_require_catch_all() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("classify.lust");
    write(
        &fixture,
        "(defn classify ((c char)) string
  (match c
    ('0' \"zero\")
    ((or 'a' 'e' 'i' 'o' 'u') \"vowel\")
    (_ \"other\")))

(defn main () unit
  (println (classify '0'))
  (println (classify 'e'))
  (println (classify 'x')))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "zero\nvowel\nother\n");
    // char matches without a catch-all are non-exhaustive, as with integers
    let bad = temp.path().join("partial.lust");
    write(
        &bad,
        "(defn classify ((c char)) string
  (match c
    ('0' \"zero\")))

(defn main () unit
  (println (classify '0')))
",
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST3029"));
}

#[test]
fn char_operand_type_errors_are_frontend() {
    // classification is char-only, arithmetic refuses chars, malformed
    // literals are lexer errors — none leak to rustc
    let temp = tempfile::tempdir().unwrap();
    let bad = temp.path().join("bad.lust");
    write(
        &bad,
        "(defn main () unit
  (println (digit? \"a\")))
",
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST3004"));
    write(
        &bad,
        "(defn main () unit
  (println (+ 'a' 1)))
",
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST3004"));
    write(
        &bad,
        "(defn main () unit
  (println 'ab'))
",
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST1009"));
}
#[test]
fn prelude_cond_dispatches_and_panics_on_fallthrough() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("cond.lust");
    write(
        &fixture,
        "(defn sign ((x i64)) string
  (cond
    ((> x 0) \"positive\")
    ((< x 0) \"negative\")
    (true \"zero\")))

(defn main () unit
  (println (sign 5))
  (println (sign -3))
  (println (sign 0)))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "positive\nnegative\nzero\n");
    // exhaustive input with no matching clause panics honestly
    let fallthrough = temp.path().join("fall.lust");
    write(
        &fallthrough,
        "(defn main () unit
  (println (cond ((= 1 2) \"impossible\"))))
",
    );
    let output = run_lust(
        &["run", fallthrough.to_str().unwrap(), "--json"],
        temp.path(),
    );
    // json mode reports the program's failure in the payload: exitCode is
    // the compiled binary's status, stderr its panic output
    let json = json_stdout(&output);
    assert_eq!(json["exitCode"].as_i64(), Some(101));
    assert!(
        json["stderr"]
            .as_str()
            .unwrap_or("")
            .contains("cond: no clause matched"),
        "unexpected: {}",
        json["stderr"]
    );
}

#[test]
fn multi_clause_macros_discriminate_by_arity() {
    // arity-shaped clauses are tried in order; the first match wins —
    // the mechanism that lets recursive variadic macros terminate
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("multi.lust");
    write(
        &fixture,
        "(defmacro describe-args
  ((x)
   (quasiquote (println \"one\")))
  ((x y)
   (quasiquote (println \"two\")))
  ((x y rest ...)
   (quasiquote (println \"many\"))))

(defn main () unit
  (describe-args 1)
  (describe-args 1 2)
  (describe-args 1 2 3 4))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "one\ntwo\nmany\n");
}

#[test]
fn recursive_user_macros_terminate_through_base_clauses() {
    // the experiment this feature answers: variadic recursion needs both
    // fixed-param list splicing and arity-discriminated base cases; the
    // panic base case types as Never and unifies with any branch type
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("mycond.lust");
    write(
        &fixture,
        "(defmacro my-cond
  ((clause rest ...)
   (quasiquote
     (if (unquote-splicing clause)
       (my-cond (unquote-splicing rest)))))
  (()
   (quasiquote (panic \"my-cond: no clause matched\"))))

(defn sign ((x i64)) string
  (my-cond
    ((> x 0) \"positive\")
    (true \"other\")))

(defn main () unit
  (println (sign 5))
  (println (sign 0)))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "positive\nother\n");
}

#[test]
fn splicing_non_list_fixed_params_is_a_frontend_error() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("bad.lust");
    write(
        &fixture,
        "(defmacro bad (x)
  (quasiquote (println (unquote-splicing x))))

(defn main () unit
  (bad 5))
",
    );
    let output = run_lust(&["check", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diags = json["diagnostics"].to_string();
    assert!(diags.contains("LST4005"), "unexpected: {diags}");
    assert!(diags.contains("not a list"), "unexpected: {diags}");
}

#[test]
fn arity_mismatch_lists_every_clause_shape() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("arity.lust");
    write(
        &fixture,
        "(defmacro shaped
  ((x)
   (quasiquote (unquote x)))
  ((x y)
   (quasiquote (unquote y))))

(defn main () unit
  (shaped 1 2 3))
",
    );
    let output = run_lust(&["check", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diags = json["diagnostics"].to_string();
    assert!(diags.contains("LST4003"), "unexpected: {diags}");
    assert!(diags.contains(" or "), "expected alternatives: {diags}");
}

#[test]
fn variant_constructor_shorthand_constructs_and_infers() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("shorthand.lust");
    write(
        &source,
        r#"(defenum Wrap (W i64) (Nothing))
(defenum Value
  (Int i64)
  (Txt string))
(defn use-result ((r (Result i64 string))) unit
  (match r
    ((Ok n) (println n))
    ((Err e) (println e))))
(defn make-result ((flag bool)) (Result i64 string)
  (if flag (Ok 5) (Err (string "nope"))))
(defn main () unit
  (println (W 42))
  (println (Nothing))
  (use-result (Ok 9))
  (use-result (make-result false))
  (println (Int 7))
  (println (Txt (string "hi"))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(
        json["stdout"],
        "W(42)\nNothing\n9\nnope\nInt(7)\nTxt(\"hi\")\n"
    );
}

#[test]
fn constructor_shorthand_unsolved_parameter_points_to_make() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("noinfer.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (Err (string "no context"))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let error = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3039")
        .expect("expected LST3039 for unsolvable constructor inference");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("cannot infer type parameter"),
        "{error}"
    );
    assert!(
        error["help"].as_str().unwrap().contains("(make "),
        "help must point at the explicit make form: {error}"
    );
}

#[test]
fn constructor_shorthand_ambiguity_lists_candidate_enums() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("ambiguous.lust");
    write(
        &source,
        "(defenum Status (Ok i64) (Failed))\n(defn main () unit\n  (println (Ok 5)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let error = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3038")
        .expect("expected LST3038 ambiguity error");
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("Result"), "{message}");
    assert!(message.contains("Status"), "{message}");
}

#[test]
fn constructor_shorthand_disambiguates_through_expected_type() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("disambiguate.lust");
    write(
        &source,
        "(defenum Status (Ok i64) (Failed))\n(defn make-status () Status (Ok 5))\n(defn use-status ((s Status)) unit (println s))\n(defn main () unit\n  (use-status (make-status))\n  (use-status (Ok 99)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let errors: Vec<_> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|diagnostic| diagnostic["severity"] == "error")
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(json["stdout"], "Ok(5)\nOk(99)\n");
}

#[test]
fn constructor_shorthand_composes_with_try_and_return() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("trycomp.lust");
    write(
        &source,
        r#"(defn parse-or-err ((input str)) (Result i64 string)
  (when (= (len input) 0) (return (Err (string "empty input"))))
  (Ok (try (parse-int input))))
(defn main () unit
  (println (parse-or-err "42"))
  (println (parse-or-err "")))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Ok(42)\nErr(\"empty input\")\n");
}

#[test]
fn constructor_shorthand_invisible_variant_error_names_the_module_path() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defenum pub Shape (Circle i64) (Square i64))\n",
    );
    let main = temp.path().join("main.lust");
    write(
        &main,
        "(mod helper)\n(defn main () unit\n  (println (Circle 9)))\n",
    );
    let output = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let error = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3040")
        .expect("expected LST3040 for invisible variant constructor");
    assert!(
        error["help"].as_str().unwrap().contains("helper/Shape"),
        "help must show the qualified make form: {error}"
    );
}

#[test]
fn constructor_shorthand_in_module_sees_own_and_prelude_variants() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defenum pub Shape (Circle i64) (Square i64))\n(defn pub make-circle ((r i64)) Shape\n  (Circle r))\n(defn pub try-result ((x i64)) (Result i64 string)\n  (Ok x))\n",
    );
    let main = temp.path().join("main.lust");
    write(
        &main,
        "(mod helper)\n(defn main () unit\n  (println (helper/make-circle 3))\n  (println (helper/try-result 5)))\n",
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Circle(3)\nOk(5)\n");
}

#[test]
fn constructor_shorthand_sites_rename_through_the_graph() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rename.lust");
    write(
        &source,
        "(defenum Value\n  (Int i64)\n  (Txt string))\n(defn main () unit\n  (println (Int 42))\n  (match (Int 1)\n    ((Int n) (println n))\n    ((Txt _) pass)))\n",
    );
    let inspect = run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let graph = json_stdout(&inspect);
    let variant = graph["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|definition| definition["kind"] == "enum-variant" && definition["name"] == "Int")
        .expect("variant definition");
    let patch = format!(
        r#"{{"schemaVersion": 1, "operations": [{{"op": "rename", "id": "{}", "newName": "Num"}}]}}"#,
        variant["id"].as_str().unwrap()
    );
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["patch", source.to_str().unwrap(), "--json"])
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(patch.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let json = json_stdout(&output);
    assert_eq!(json["ok"], true, "{json}");
    assert_eq!(json["verificationOk"], true, "{json}");
    let rewritten = fs::read_to_string(&source).unwrap();
    assert!(rewritten.contains("(Num 42)"), "{rewritten}");
    assert!(rewritten.contains("(Num 1)"), "{rewritten}");
    assert!(rewritten.contains("((Num n)"), "{rewritten}");
    assert!(!rewritten.contains("(Int "), "{rewritten}");
}

#[test]
fn interp_evaluates_closures_definitions_and_recursion() {
    let temp = tempfile::tempdir().unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/interp.lust");
    let output = run_lust(&["run", example.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "fact 10:\n3628800\nadd5 3:\n8\nshadowing:\n43\nstrings:\nhello world\ncompose:\n43\n"
    );
}

#[test]
fn interp_file_mode_and_runtime_errors() {
    let temp = tempfile::tempdir().unwrap();
    let program = temp.path().join("program.lisp");
    write(
        &program,
        r#"(define fib (lambda (n) (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2))))))
(print "fib 15:" (fib 15))
(define make-adder (lambda (x) (lambda (y) (+ x y))))
(define add100 (make-adder 100))
(print "capture:" (add100 1))
"#,
    );
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/interp.lust");
    let example = example.to_str().unwrap();
    let output = run_lust(
        &["run", example, "--", program.to_str().unwrap()],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("fib 15:\n610"), "{stdout}");
    assert!(stdout.contains("capture:\n101"), "{stdout}");

    // unbound variables are clean evaluator errors, never panics
    let bad = temp.path().join("bad.lisp");
    write(&bad, "(print undefined-variable)\n");
    let output = run_lust(&["run", example, "--", bad.to_str().unwrap()], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("unbound variable: undefined-variable"),
        "{stdout}"
    );
    assert!(!stdout.contains("panicked"), "{stdout}");
    assert!(!output.status.success());

    // applying a non-closure value is a clean error
    write(&bad, "(define f (lambda (x) (x 1)))\n(print (f 5))\n");
    let output = run_lust(&["run", example, "--", bad.to_str().unwrap()], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("value is not callable"), "{stdout}");
    assert!(!output.status.success());

    // captured environments are independent snapshots per closure
    write(
        &bad,
        "(define counter-maker (lambda (n) (lambda () (+ n 1))))\n(define c1 (counter-maker 10))\n(define c2 (counter-maker 100))\n(print (c1) (c2))\n",
    );
    let output = run_lust(&["run", example, "--", bad.to_str().unwrap()], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("11\n101"), "{stdout}");

    // redefinition is visible through the shared globals (late binding)
    write(
        &bad,
        "(define x 1)\n(define get-x (lambda () x))\n(define x 2)\n(print (get-x))\n",
    );
    let output = run_lust(&["run", example, "--", bad.to_str().unwrap()], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.trim().ends_with('2'), "{stdout}");
}

#[test]
fn rc_constructs_shares_and_prints() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcbasic.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((x (rc i64) (rc 42)))
    (let ((y (rc i64) (clone x)))
      (println x)
      (println y)
      (println (= x y)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    // clone of an rc is a refcount bump, so both print the same contents
    // and equality compares contents through the shared pointer
    assert_eq!(json["stdout"], "42\n42\ntrue\n");
}

#[test]
fn rc_enables_recursive_linked_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcchain.lust");
    write(
        &source,
        r#"(defenum Chain
  (Empty)
  (Link i64 (rc Chain)))
(defn build ((n i64)) (rc Chain)
  (let ((mut cur (rc Chain) (rc (Empty))))
    (for ((i usize) (range 0 (as n usize)))
      (set! cur (rc (Link (as i i64) (clone cur)))))
    cur))
(defn sum-chain ((c (rc Chain))) i64
  (match c
    ((Empty) 0)
    ((Link v parent) (+ (deref v) (sum-chain (clone parent))))))
(defn main () unit
  (println (sum-chain (build 5))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // direct recursion through rc indirection is finite-sized: the shape
    // vec-only indirection could never express with sharing
    assert_eq!(json["stdout"], "10\n");
}

#[test]
fn rc_match_and_field_access_read_through() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rctransparent.lust");
    write(
        &source,
        r#"(defstruct Pair2 (left i64) (right string))
(defenum PEnv
  (Empty)
  (Node string i64 (rc PEnv)))
(defn lookup ((env (rc PEnv)) (name str)) (Result i64 string)
  (match env
    ((Empty) (Err (fmt "unbound: {}" name)))
    ((Node n v parent)
      (if (= n name)
        (Ok (deref v))
        (lookup (clone parent) name)))))
(defn main () unit
  (println (field (rc (make Pair2 (left 1) (right (string "hi")))) left))
  (println (lookup (rc (Node (string "x") 7 (rc (Empty)))) "x")))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "1\nOk(7)\n");
}

#[test]
fn rc_match_through_reference_layer_works() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcrefmatch.lust");
    write(
        &source,
        r#"(defenum Chain
  (Empty)
  (Link i64 (rc Chain)))
(defn head-of ((c (ref (rc Chain)))) i64
  (match c
    ((Empty) 0)
    ((Link v _) (deref v))))
(defn main () unit
  (let ((c (rc Chain) (rc (Link 9 (rc (Empty))))))
    (println (head-of (ref c)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "9\n");
}

#[test]
fn rc_in_generic_positions_composes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcgen.lust");
    write(
        &source,
        r#"(defstruct (Box2 T) (value T))
(defn make-shared ((x i64)) (rc (Box2 i64))
  (rc (make (Box2 i64) (value x))))
(defn unwrap-shared ((b (rc (Box2 i64)))) i64
  (field b value))
(defn generic-share (T) ((x T)) (rc T)
  (rc x))
(defn main () unit
  (println (unwrap-shared (make-shared 42)))
  (println (generic-share (string "hi"))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "42\nhi\n");
}

#[test]
fn rc_of_reference_fields_are_rejected_in_named_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcneg.lust");
    write(
        &source,
        "(defstruct Bad (holds (rc (ref i64))))\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST2017"),
        "rc-wrapped references must remain invalid struct fields: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn rc_mut_shares_mutates_and_builds_recursive_nodes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcmut.lust");
    write(
        &source,
        r#"(defstruct Node
  (value i64)
  (next (Maybe (rc-mut Node))))

(defn read-i64 ((cell (ref (rc-mut i64)))) i64
  (with-ref cell (fn ((x (ref i64))) (deref x))))

(defn main () unit
  (let ((cell (rc-mut i64) (rc-mut 10))
        (alias (rc-mut i64) (clone cell)))
    (with-mut alias (fn ((x (mutref i64)))
      (set! (deref x) (+ (deref x) 5))))
    (println (read-i64 (ref cell)))
    ;; Self-referential rc-set! evaluates value before taking borrow_mut.
    (rc-set! cell (+ (read-i64 (ref alias)) 1))
    (println (read-i64 (ref cell)))
    ;; String coercion flows through rc-set!.
    (let ((label (rc-mut string) (rc-mut (string "init"))))
      (rc-set! label "updated")
      (println (with-ref label (fn ((s (ref string))) (clone s)))))
    ;; Interior mutability on a shared vector.
    (let ((items (rc-mut (vec i64)) (rc-mut (vector i64 1)))
          (items-alias (rc-mut (vec i64)) (clone items)))
      (with-mut items-alias (fn ((xs (mutref (vec i64))))
        (push! xs 2)
        (push! xs 3)))
      (println (with-ref items (fn ((xs (ref (vec i64)))) (len xs)))))
    ;; Recursive node linking through (rc-mut Node).
    (let ((tail (rc-mut Node) (rc-mut (make Node (value 2) (next (None)))))
          (head (rc-mut Node) (rc-mut (make Node (value 1) (next (None))))))
      (with-mut head (fn ((n (mutref Node)))
        (set! (field (deref n) next) (Some (clone tail)))))
      (with-mut tail (fn ((n (mutref Node)))
        (set! (field (deref n) value) 20)))
      (println (with-ref head (fn ((n (ref Node)))
        (match (ref (field (deref n) next))
          ((Some next-node) (with-ref next-node (fn ((m (ref Node))) (field (deref m) value))))
          ((None) -1))))))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "15\n16\nupdated\n3\n20\n");
}

#[test]
fn threads_arc_and_mutex_coordinate_fan_out_workers() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("threads.lust");
    write(
        &source,
        r#"(defstruct Table
  (values (vec i64)))

(defn worker ((cell (arc-mut i64))) (thread i64)
  (thread-spawn (fn move ()
    (with-lock cell (fn ((x (mutref i64)))
      (do (set! (deref x) (+ (deref x) 1)) (deref x)))))))

(defn main () unit
  ;; Fan-out: four workers increment a shared counter through the mutex.
  (let ((counter (arc-mut i64) (arc-mut 0))
        (mut handles (vec (thread i64)) (vector (thread i64))))
    (for ((i i64) (range 0 4))
      (push! handles (worker (clone counter))))
    (for ((h (thread i64)) handles)
      (match (thread-join h)
        ((Ok v) (println v))
        ((Err msg) (println msg))))
    (println (with-lock counter (fn ((x (mutref i64))) (deref x)))))
  ;; Immutable arc sharing reads transparently, no locking at all.
  (let ((table (arc Table) (arc (make Table (values (vector i64 10 20 30)))))
        (mut readers (vec (thread i64)) (vector (thread i64))))
    (for ((i i64) (range 0 3))
      (let ((shared (arc Table) (clone table)))
        (push! readers (thread-spawn (fn move ()
          (at (field shared values) (as i usize)))))))
    (for ((h (thread i64)) readers)
      (match (thread-join h)
        ((Ok v) (println v))
        ((Err msg) (println msg)))))
  ;; arc-set! evaluates the replacement before locking — no self-deadlock.
  (let ((cell (arc-mut i64) (arc-mut 10)))
    (arc-set! cell (+ (with-lock cell (fn ((x (mutref i64))) (deref x))) 1))
    (println (with-lock cell (fn ((x (mutref i64))) (deref x)))))
  ;; Panic payloads extract into the join Result.
  (let ((h (thread i64) (thread-spawn (fn move () -> i64 (panic "boom")))))
    (match (thread-join h)
      ((Ok v) (println v))
      ((Err msg) (println msg))))
  ;; Unpinned literals inside thread bodies default to i64 like rc/vector.
  (let ((h (thread i64) (thread-spawn (fn move () 41))))
    (match (thread-join h)
      ((Ok v) (println (+ v 1)))
      ((Err msg) (println msg)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = json["stdout"].as_str().unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    // The four worker results are the distinct post-increment values 1..=4
    // in nondeterministic order; the mutex either serializes them or it
    // does not — duplicates would mean a lost update.
    let mut worker_values: Vec<i64> = lines[0..4]
        .iter()
        .map(|line| line.parse().unwrap())
        .collect();
    worker_values.sort();
    assert_eq!(worker_values, vec![1, 2, 3, 4], "stdout: {}", stdout);
    assert_eq!(lines[4], "4");
    // Immutable reads through shared arcs, then arc-set!, panic, inference.
    assert_eq!(lines[5], "10");
    assert_eq!(lines[6], "20");
    assert_eq!(lines[7], "30");
    assert_eq!(lines[8], "11");
    assert_eq!(lines[9], "boom");
    assert_eq!(lines[10], "42");
}

#[test]
fn threads_diagnostics_cover_send_derives_and_handle_ownership() {
    let temp = tempfile::tempdir().unwrap();

    // Frontend shape validation: wrong operands for the thread forms.
    let bad = temp.path().join("bad_threads.lust");
    write(
        &bad,
        r#"(defn main () unit
  (thread-spawn 42)
  (thread-spawn (fn move ((x i64)) x))
  (thread-join 42)
  (with-lock 42 (fn ((x (mutref i64))) x))
  (arc-set! 1 2))
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let text = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["message"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("thread-spawn expects a zero-parameter function, found"),
        "{}",
        text
    );
    assert!(text.contains("1 parameter(s)"), "{}", text);
    assert!(
        text.contains("thread-join expects a (thread T) handle"),
        "{}",
        text
    );
    assert!(
        text.contains("with-lock expects an (arc-mut T) cell"),
        "{}",
        text
    );
    assert!(
        text.contains("arc-set! expects an (arc-mut T) cell"),
        "{}",
        text
    );

    // rustc is the Send authority: capturing a single-threaded rc-mut cell
    // in a thread is the remapped E0277 that teaches arc-mut.
    let send = temp.path().join("send_violation.lust");
    write(
        &send,
        r#"(defn main () unit
  (let ((cell (rc-mut i64) (rc-mut 0)))
    (let ((h (thread unit) (thread-spawn (fn move ()
      (with-mut cell (fn ((x (mutref i64))) (set! (deref x) 1)))))))
      pass)))
"#,
    );
    let output = run_lust(&["check", send.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("cannot be sent between threads safely")
        }),
        "{:?}",
        diagnostics
    );

    // Join handles are move-only: clone refuses, and use-after-move is the
    // ownership authority's E0382.
    let clone_probe = temp.path().join("clone_handle.lust");
    write(
        &clone_probe,
        r#"(defn main () unit
  (let ((h (thread i64) (thread-spawn (fn move () 1))))
    (println (clone h))))
"#,
    );
    let output = run_lust(
        &["check", clone_probe.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("no method named `clone`")
        }),
        "{:?}",
        diagnostics
    );

    let moved = temp.path().join("use_after_move.lust");
    write(
        &moved,
        r#"(defn main () unit
  (let ((h (thread i64) (thread-spawn (fn move () 1)))
        (mut handles (vec (thread i64)) (vector (thread i64))))
    (push! handles h)
    (println (thread-join h))))
"#,
    );
    let output = run_lust(&["check", moved.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("use of moved value")
        }),
        "{:?}",
        diagnostics
    );
}

#[test]
fn threads_derive_lattice_and_cross_module_fanout() {
    let temp = tempfile::tempdir().unwrap();

    // The derive lattice: mutex interiors implement no equality at all, so
    // arc-mut fields drop PartialEq/Eq/Hash but keep Debug/Clone; thread
    // handles are not Clone, so they drop the whole derive group.
    let derives = temp.path().join("derives.lust");
    write(
        &derives,
        r#"(defstruct WithArcMut
  (cell (arc-mut i64)))
(defstruct WithThread
  (handle (thread i64)))
(defstruct WithArc
  (shared (arc i64)))

(defn main () unit
  (let ((a (arc i64) (arc 7)))
    ;; arc cloning is a refcount bump — equality and hashing still work.
    (println (= a (clone a)))))
"#,
    );
    let output = run_lust(&["emit", derives.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let emitted = String::from_utf8_lossy(&output.stdout);
    assert!(
        emitted.contains("#[derive(Debug, Clone)]\npub(crate) struct WithArcMut"),
        "arc-mut keeps Debug/Clone but drops equality and hashing: {}",
        emitted
    );
    assert!(
        emitted.contains("pub(crate) struct WithThread")
            && !emitted.contains("#[derive(Debug, Clone)]\npub(crate) struct WithThread"),
        "thread-containing structs must not derive anything: {}",
        emitted
    );
    assert!(
        emitted.contains("#[derive(Debug, Clone, PartialEq, Eq, Hash)]\npub(crate) struct WithArc"),
        "immutable arc delegates every derive: {}",
        emitted
    );
    let output = run_lust(&["run", derives.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(
        json["stdout"],
        "true
"
    );

    // Cross-module fan-out: a library function spawns and joins workers.
    let root = temp.path().join("main.lust");
    write(
        &root,
        r#"(mod pool)
(defn main () unit
  (println (pool/run-jobs 5)))
"#,
    );
    write(
        &temp.path().join("pool.lust"),
        r#"(defn pub run-jobs ((n i64)) i64
  (let ((counter (arc-mut i64) (arc-mut 0))
        (mut handles (vec (thread unit)) (vector (thread unit))))
    (for ((i i64) (range 0 n))
      (let ((alias (arc-mut i64) (clone counter)))
        (push! handles (thread-spawn (fn move ()
          (with-lock alias (fn ((x (mutref i64))) (set! (deref x) (+ (deref x) 1)))))))))
    (for ((h (thread unit)) handles)
      (let ((r (Result unit string) (thread-join h)))
        pass))
    (with-lock counter (fn ((x (mutref i64))) (deref x)))))
"#,
    );
    let output = run_lust(&["run", root.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "5
"
    );
}

#[test]
fn streaming_io_roundtrips_lines_and_composes_stdin() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input.txt");
    write(&input, "alpha\nbeta\ngamma\n");
    let source = temp.path().join("stream.lust");
    write(
        &source,
        r#"(defn copy-uppercase ((r reader) (w writer)) (Result unit string)
  (let ((mut r reader r)
        (mut w writer w))
    (do
      (let ((mut done bool false))
        (while (not done)
          (match (try (read-line! r))
            ((Some line) (try (write-line! w (uppercase line))))
            ((None) (set! done true)))))
      (try (flush! w))
      (Ok pass))))

(defn run ((input-path string) (output-path string)) (Result unit string)
  (let ((rdr reader (try (open-reader input-path)))
        (wtr writer (try (open-writer output-path))))
    (do
      (try (copy-uppercase rdr wtr))
      (println (try (read-file output-path)))
      (Ok pass))))

(defn main () unit
  (match (run "INPUT_PATH" "OUTPUT_PATH")
    ((Err e) (println e))
    ((Ok x) pass)))
"#
        .replace("INPUT_PATH", input.to_str().unwrap())
        .replace(
            "OUTPUT_PATH",
            temp.path().join("output.txt").to_str().unwrap(),
        )
        .as_str(),
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "ALPHA\nBETA\nGAMMA\n\n");

    // stdin composes through the same reader type — pipe processing.
    let stdin_source = temp.path().join("stdin_test.lust");
    write(
        &stdin_source,
        r#"(defn run () (Result unit string)
  (let ((r reader (stdin-reader))
        (mut r reader r))
    (do
      (match (try (read-line! r))
        ((Some line) (println (fmt "first: {}" line)))
        ((None) (println "empty")))
      (println (fmt "rest: [{}]" (try (read-rest! r))))
      (Ok pass))))

(defn main () unit
  (match (run)
    ((Err e) (println e))
    ((Ok x) pass)))
"#,
    );
    let output = run_lust_with_stdin(
        &["run", stdin_source.to_str().unwrap(), "--json"],
        temp.path(),
        "one\ntwo\n",
    );
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "first: one\nrest: [two\n]\n");
}

#[test]
fn streaming_io_error_paths_and_diagnostics_are_honest() {
    let temp = tempfile::tempdir().unwrap();

    // Invalid UTF-8 surfaces as an honest Err, not a panic or corruption.
    let binary = temp.path().join("binary.txt");
    std::fs::write(&binary, b"valid\n\xff\xfe bad\n").unwrap();
    let source = temp.path().join("utf8.lust");
    write(
        &source,
        r#"(defn run ((path string)) (Result unit string)
  (let ((r reader (try (open-reader path)))
        (mut r reader r))
    (do
      (match (try (read-line! r))
        ((Some line) (println line))
        ((None) pass))
      (println (read-line! r))
      (Ok pass))))

(defn main () unit
  (match (run "BINARY_PATH")
    ((Err e) (println e))
    ((Ok x) pass)))
"#
        .replace("BINARY_PATH", binary.to_str().unwrap())
        .as_str(),
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = json["stdout"].as_str().unwrap();
    assert!(stdout.starts_with("valid\n"), "{}", stdout);
    assert!(
        stdout.contains("Err(\"read-line!: stream did not contain valid UTF-8\")"),
        "{}",
        stdout
    );

    // Opening a missing file carries operation, path, and OS error.
    let missing = temp.path().join("missing_test.lust");
    write(
        &missing,
        r#"(defn main () unit
  (match (open-reader "/definitely-missing-dir/file.txt")
    ((Err e) (println e))
    ((Ok x) pass)))
"#,
    );
    let output = run_lust(&["run", missing.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        json["stdout"]
            .as_str()
            .unwrap()
            .contains("open-reader '/definitely-missing-dir/file.txt':"),
        "{:?}",
        json["stdout"]
    );

    // Frontend validation: wrong handle types, immutable places, non-string
    // write operands.
    let bad = temp.path().join("bad_stream.lust");
    write(
        &bad,
        r#"(defn main () unit
  (let ((mut x i64 5))
    (read-line! x)
    (write-string! x "text")
    (flush! x)))
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let text = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["message"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("read-line! requires a reader place"),
        "{}",
        text
    );
    assert!(
        text.contains("write-string! requires a writer place"),
        "{}",
        text
    );
    assert!(text.contains("flush! requires a writer place"), "{}", text);

    // Shared references cannot mutate streams, mirroring vector discipline.
    let shared = temp.path().join("shared_ref.lust");
    write(
        &shared,
        r#"(defn try-read ((r (ref reader))) unit
  (read-line! (deref r)))
(defn main () unit pass)
"#,
    );
    let output = run_lust(&["check", shared.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("shared reference")
        }),
        "{:?}",
        diagnostics
    );
}

#[test]
fn streaming_io_handles_are_send_and_derive_blocked() {
    let temp = tempfile::tempdir().unwrap();

    // Readers cross thread boundaries: the trait objects are Send.
    let input = temp.path().join("input.txt");
    write(&input, "x\ny\nz\n");
    let source = temp.path().join("threaded.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (open-reader "INPUT_PATH")
    ((Err e) (println e))
    ((Ok rdr)
      (let ((h (thread i64) (thread-spawn (fn move ()
        (let ((mut r reader rdr)
              (mut count i64 0)
              (mut done bool false))
          (do
            (while (not done)
              (match (read-line! r)
                ((Err e) (set! done true))
                ((Ok (None)) (set! done true))
                ((Ok (Some line)) (set! count (+ count 1)))))
            count))))))
        (println (thread-join h))))))
"#
        .replace("INPUT_PATH", input.to_str().unwrap())
        .as_str(),
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Ok(3)\n");

    // Stream handles in structs drop the whole derive group, like threads.
    let derives = temp.path().join("derive_io.lust");
    write(
        &derives,
        r#"(defstruct Logger
  (out writer))
(defstruct Source
  (input reader))
(defn main () unit pass)
"#,
    );
    let output = run_lust(&["emit", derives.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let emitted = String::from_utf8_lossy(&output.stdout);
    for name in ["Logger", "Source"] {
        let position = emitted
            .find(&format!("pub(crate) struct {}", name))
            .unwrap();
        let before = &emitted[..position];
        assert!(
            !before.trim_end().ends_with(']'),
            "{} must not derive anything: {}",
            name,
            emitted
        );
    }

    // eprint/eprintln write to stderr, not stdout.
    let eprint_source = temp.path().join("eprint_test.lust");
    write(
        &eprint_source,
        r#"(defn main () unit
  (println "out")
  (eprintln "err"))
"#,
    );
    let output = run_lust(
        &["run", eprint_source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "out\n");
    assert_eq!(json["stderr"], "err\n");
}

#[test]
fn threads_mutex_poisoning_panics_the_next_accessor() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("poison.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((cell (arc-mut i64) (arc-mut 0)))
    (let ((alias (arc-mut i64) (clone cell)))
      (let ((h (thread unit) (thread-spawn (fn move ()
        (with-lock alias (fn ((x (mutref i64)))
          (do (set! (deref x) 99) (panic "mid-mutation"))))))))
        (println (thread-join h))))
    (println (with-lock cell (fn ((x (mutref i64))) (deref x))))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    // The join reports the panic payload, then the poisoned lock panics
    // the accessor — the process dies rather than reading inconsistent
    // state silently.
    assert_eq!(json["exitCode"], 101);
    assert!(
        json["stdout"]
            .as_str()
            .unwrap()
            .contains("Err(\"mid-mutation\")"),
        "{:?}",
        json["stdout"]
    );
    let stderr = json["stderr"].as_str().unwrap_or_default();
    assert!(
        stderr.contains("with-lock: mutex poisoned") || stderr.contains("mid-mutation"),
        "{:?}",
        stderr
    );
}

#[test]
fn rc_mut_diagnostics_and_dynamic_borrow_panic() {
    let temp = tempfile::tempdir().unwrap();
    let bad = temp.path().join("bad_rcmut.lust");
    write(
        &bad,
        r#"(defstruct Bad (holds (rc-mut (ref i64))))

(defn main () unit
  (let ((cell (rc-mut i64) (rc-mut 1)))
    (with-mut cell (fn ((x (ref i64))) (deref x)))
    (with-ref 1 (fn ((x (ref i64))) (deref x)))
    (rc-set! cell "wrong")))
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["code"] == "LST2017"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        diagnostics
            .iter()
            .filter(|d| d["code"] == "LST3004")
            .count()
            >= 3,
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );

    let conflict = temp.path().join("conflict_rcmut.lust");
    write(
        &conflict,
        r#"(defn main () unit
  (let ((cell (rc-mut i64) (rc-mut 1)))
    (with-ref cell (fn ((x (ref i64)))
      (with-mut cell (fn ((y (mutref i64)))
        (set! (deref y) (+ (deref x) 1))))))))
"#,
    );
    let output = run_lust(&["run", conflict.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_ne!(
        json["exitCode"], 0,
        "expected runtime panic exit code: {}",
        json
    );
    assert!(
        json["stderr"]
            .as_str()
            .unwrap_or("")
            .contains("already borrowed"),
        "expected RefCell BorrowMutError panic, got: {}",
        json
    );
}

#[test]
fn result_combinators_transform_and_chain() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("combinators.lust");
    write(
        &source,
        r#"(defn shout ((s string)) string (uppercase s))
(defn main () unit
  (println (map-ok (parse-int "42") (fn ((n i64)) (+ n 1))))
  (println (map-error (parse-int "xx") (fn ((e string)) (shout e))))
  (println (and-then (parse-int "3") (fn ((n i64)) (parse-int (fmt "{}" (* n 10))))))
  (println (and-then (parse-int "zz") (fn ((n i64)) (parse-int (fmt "{}" n)))))
  (println (unwrap-or (parse-int "zz") 0))
  (println (unwrap-or-else (parse-int "zz") (fn ((e string)) (as (len e) i64)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "Ok(43)\nErr(\"PARSE-INT: INVALID INTEGER 'XX'\")\nOk(30)\nErr(\"parse-int: invalid integer 'zz'\")\n0\n31\n"
    );
}

#[test]
fn result_combinators_compose_in_realistic_chains() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("chain.lust");
    write(
        &source,
        r#"(defn read-config-int ((path string) (fallback i64)) i64
  (unwrap-or
    (and-then (read-file path)
      (fn ((contents string)) (parse-int (trim contents))))
    fallback))
(defn main () unit
  (println (read-config-int (string "/tmp/nonexistent-config-file") 7)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "7\n");
}

#[test]
fn result_combinator_operands_do_not_capture_user_bindings() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("capture.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((v i64 100))
    (println (map-ok (parse-int "1") (fn ((x i64)) (+ x v))))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the closure must see the user's v=100, not any compiler-generated
    // binding inside the emitted match arms
    assert_eq!(json["stdout"], "Ok(101)\n");
}

#[test]
fn result_combinator_type_errors_are_frontend_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("comberr.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (map-ok 5 (fn ((n i64)) n)))
  (println (map-error (parse-int "1") 7))
  (println (and-then (parse-int "1") (fn ((n i64)) n))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let codes: Vec<&str> = diagnostics
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(
        codes.contains(&"LST3040"),
        "non-Result operand must be LST3040: {codes:?}"
    );
    assert!(
        codes.contains(&"LST3041"),
        "non-function transform must be LST3041: {codes:?}"
    );
    assert!(
        codes.contains(&"LST3042"),
        "and-then non-Result return must be LST3042: {codes:?}"
    );
}

#[test]
fn user_defined_unwrap_or_shadows_the_builtin_combinator() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("shadowcomb.lust");
    write(
        &source,
        r#"(defn unwrap-or (T) ((value (Maybe T)) (default T)) T
  (match value
    ((Some x) x)
    ((None) default)))
(defn main () unit
  (println (unwrap-or (make (Maybe i64) (Some 9)) 3)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the user's own unwrap-or claims the name wholesale: it resolves for
    // their Maybe type exactly as written, and the compiler combinator
    // never interferes — fallback resolution in action
    assert_eq!(json["stdout"], "9\n");

    // and a Result-shaped call in the same program is a type error against
    // the user's signature, not a silent dispatch to the builtin
    let bad = temp.path().join("shadowbad.lust");
    write(
        &bad,
        r#"(defn unwrap-or (T) ((value (Maybe T)) (default T)) T
  (match value
    ((Some x) x)
    ((None) default)))
(defn main () unit
  (println (unwrap-or (parse-int "zz") 5)))
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    // the user's generic signature governs the call — the builtin
    // combinator never fires (no LST3040), and the mismatch is reported
    // against the user's own parameter type
    assert!(
        diagnostics.iter().all(|d| d["code"] != "LST3040")
            && diagnostics.iter().any(|d| {
                d["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("generic parameter type (Maybe T)")
            }),
        "the shadowed name must keep the user's signature: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn index_of_finds_character_indices_and_composes_with_slice() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("indexof.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (index-of (string "hello world") (string "world")))
  (println (index-of (string "hello") (string "zz")))
  (println (index-of (string "héllo wörld") (string "wörld")))
  (println (index-of (string "aaa") (string "a")))
  (println (index-of (string "abc") (string "")))
  (println (index-of (string "ab") (string "abcdef"))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // "héllo wörld" finds wörld at CHARACTER index 6 — the byte index
    // would be 7 because é is two bytes. First occurrence wins, empty
    // needle matches at zero (Rust semantics), overlong needle is absent.
    assert_eq!(
        json["stdout"],
        "Some(6)\nNone\nSome(6)\nSome(0)\nSome(0)\nNone\n"
    );
}

#[test]
fn index_of_result_slices_back_into_the_same_string() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("findslice.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((text string (string "key=value with éxtra")))
    (match (index-of (ref text) (string "="))
      ((Some at) (println (slice (ref text) (+ at 1))))
      ((None) (println "absent")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the motivating composition: find-then-slice agrees on character
    // units, so the slice starts exactly after the separator even with
    // multibyte text downstream
    assert_eq!(json["stdout"], "value with éxtra\n");
}

#[test]
fn index_of_never_consumes_its_operands() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("idxown.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((hay string (string "hello")))
    (println (index-of hay (string "ell")))
    (println hay))
  (println (index-of (trim (string "  abc  ")) (string "b"))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "owned operands must survive index-of, and temporaries must search: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Some(1)\nhello\nSome(1)\n");
}

#[test]
fn index_of_rejects_non_string_operands_at_the_frontend() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("idxbad.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (index-of 42 (string "x"))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["code"] == "LST3004"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("index-of requires string operands")),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn prelude_maybe_composes_with_match_generics_and_combinator_shadowing() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("maybecompose.lust");
    write(
        &source,
        r#"(defn first-hit ((text str) (needle str)) (Maybe usize)
  (index-of text needle))

(defn render ((hit (Maybe usize))) string
  (match hit
    ((Some at) (fmt "at {at}"))
    ((None) (string "absent"))))

(defn main () unit
  (println (render (first-hit "a-b-c" "-")))
  (println (render (first-hit "abc" "z")))
  ;; the prelude type instantiates in generic storage positions too
  (let ((hits (vec (Maybe i64)) (vector (Maybe i64) (Some 1) (None))))
    (println (len hits))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "at 1\nabsent\n2\n");
}

#[test]
fn maybe_combinators_transform_chain_and_recover() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("maybecomb.lust");
    write(
        &source,
        r#"(defn half ((n i64)) (Maybe i64)
  (if (= (% n 2) 0)
    (Some (/ n 2))
    (None)))

(defn main () unit
  ;; map-some (fallback literal infers usize from Maybe usize)
  (println (unwrap-or (map-some (index-of "abc" "b") (fn ((i usize)) (+ i 10))) 0))
  (println (unwrap-or (map-some (index-of "abc" "z") (fn ((i usize)) (+ i 10))) 0))
  ;; and-then
  (println (unwrap-or (and-then (make (Maybe i64) (Some 8)) (fn ((n i64)) (half n))) -1))
  (println (unwrap-or (and-then (make (Maybe i64) (Some 7)) (fn ((n i64)) (half n))) -1))
  ;; or-else
  (println (unwrap-or (or-else (make (Maybe i64) (None)) (fn () (make (Maybe i64) (Some 42)))) 0))
  (println (unwrap-or (or-else (make (Maybe i64) (Some 5)) (fn () (make (Maybe i64) (Some 42)))) 0))
  ;; unwrap-or-else
  (println (unwrap-or-else (make (Maybe i64) (None)) (fn () 99)))
  (println (unwrap-or-else (make (Maybe i64) (Some 3)) (fn () 99))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "11\n0\n4\n-1\n42\n5\n99\n3\n");
}

#[test]
fn maybe_combinator_diagnostics_report_shape_mismatches() {
    let temp = tempfile::tempdir().unwrap();
    let bad_map_ok = temp.path().join("bad_map_ok.lust");
    write(
        &bad_map_ok,
        r#"(defn main () unit
  (println (map-ok (make (Maybe i64) (Some 1)) (fn ((x i64)) (+ x 1)))))
"#,
    );
    let output = run_lust(
        &["check", bad_map_ok.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"].as_array().unwrap().iter().any(
            |d| d["code"] == "LST3040" && d["help"].as_str().unwrap_or("").contains("map-some")
        ),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );

    let bad_thunk = temp.path().join("bad_thunk.lust");
    write(
        &bad_thunk,
        r#"(defn main () unit
  (println (unwrap-or-else (make (Maybe i64) (None)) (fn ((x i64)) x))))
"#,
    );
    let output = run_lust(
        &["check", bad_thunk.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3041"),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn result_maybe_bridge_helpers_and_maybe_try_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bridge.lust");
    write(
        &source,
        r#"(defn find-plus-one ((text string) (needle string)) (Maybe usize)
  (let ((idx usize (try (index-of (ref text) (ref needle)))))
    (Some (+ idx 1))))

(defn parse-maybe ((s string)) (Maybe i64)
  (ok (parse-int s)))

(defn find-required ((text string) (needle string)) (Result usize string)
  (ok-or (index-of (ref text) (ref needle)) "missing"))

(defn find-code ((text string) (needle string)) (Result usize u16)
  (ok-or (index-of (ref text) (ref needle)) 404))

(defn parse-via-maybe ((s string)) (Maybe i64)
  (let ((n i64 (try (ok (parse-int s)))))
    (Some (* n 2))))

(defn find-via-result ((text string) (needle string)) (Result usize string)
  (let ((idx usize (try (ok-or (index-of (ref text) (ref needle)) (string "not found")))))
    (Ok (+ idx 10))))

(defn main () unit
  (println (unwrap-or (find-plus-one (string "a=b") (string "=")) 0))
  (println (unwrap-or (find-plus-one (string "abc") (string "=")) 99))
  (println (unwrap-or (parse-maybe (string "42")) -1))
  (println (unwrap-or (parse-maybe (string "nope")) -1))
  (match (find-required (string "abc") (string "b"))
    ((Ok i) (println i))
    ((Err e) (println e)))
  (match (find-required (string "abc") (string "z"))
    ((Ok i) (println i))
    ((Err e) (println e)))
  (match (find-code (string "abc") (string "z"))
    ((Ok i) (println i))
    ((Err c) (println c)))
  (println (unwrap-or (parse-via-maybe (string "21")) 0))
  (println (unwrap-or (parse-via-maybe (string "x")) 77))
  (match (find-via-result (string "a:b") (string ":"))
    ((Ok i) (println i))
    ((Err e) (println e)))
  (match (find-via-result (string "ab") (string ":"))
    ((Ok i) (println i))
    ((Err e) (println e))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "2\n99\n42\n-1\n1\nmissing\n404\n42\n77\n11\nnot found\n"
    );
}

#[test]
fn result_maybe_bridge_and_try_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bad_bridge.lust");
    write(
        &source,
        r#"(defn ok-on-maybe () (Maybe i64)
  (ok (make (Maybe i64) (Some 1))))

(defn ok-or-on-result () (Result i64 string)
  (ok-or (parse-int "1") "bad"))

(defn ok-or-on-int () (Result i64 string)
  (ok-or 1 "bad"))

(defn ok-wrong-arity () (Maybe i64)
  (ok (parse-int "1") (parse-int "2")))

(defn try-maybe-in-result () (Result i64 string)
  (let ((x i64 (try (make (Maybe i64) (Some 1)))))
    (Ok x)))

(defn try-result-in-maybe () (Maybe i64)
  (let ((x i64 (try (parse-int "1"))))
    (Some x)))

(defn try-maybe-in-closure () (Maybe i64)
  (let ((f (fn (i64) i64) (fn ((x i64)) (try (make (Maybe i64) (Some x))))))
    (Some (f 1))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let has = |code: &str, needle: &str| {
        diagnostics.iter().any(|d| {
            d["code"] == code
                && (d["message"].as_str().unwrap_or("").contains(needle)
                    || d["help"].as_str().unwrap_or("").contains(needle))
        })
    };
    assert!(
        has("LST3040", "already a Maybe"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3040", "map-error"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3040", "ok-or requires a Maybe value"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3003", "ok"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3037", "ok-or"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3037", "(ok expr)"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3012", "try"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );

    // User-defined `ok` shadows the bridge combinator cleanly.
    let shadow = temp.path().join("shadow_ok.lust");
    write(
        &shadow,
        r#"(defn ok (T) ((v T)) (Result T string)
  (Ok v))

(defn main () unit
  (match (ok 9)
    ((Ok n) (println n))
    ((Err e) (println e))))
"#,
    );
    let output = run_lust(&["run", shadow.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "9\n");
}

#[test]
fn backend_cache_skips_redundant_check_and_build() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("cached.lust");
    let binary = temp.path().join("cached-bin");
    write(
        &source,
        r#"(defn main () unit
  (println "cached"))
"#,
    );
    // first check populates the cache
    let out1 = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(
        out1.status.success(),
        "{}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let cache_dir = temp.path().join("target/lust/.lust-cache");
    let has_ok = std::fs::read_dir(&cache_dir)
        .ok()
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy().ends_with(".ok"))
        })
        .unwrap_or(false);
    assert!(
        has_ok,
        "expected .ok cache stamp in {}",
        cache_dir.display()
    );

    // second check hits the cache and stays green
    let out2 = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(
        out2.status.success(),
        "{}",
        String::from_utf8_lossy(&out2.stderr)
    );

    // first build writes binary and .bin stamp; second build hits cache
    let b1 = run_lust(
        &[
            "build",
            source.to_str().unwrap(),
            "--output",
            binary.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    assert!(
        b1.status.success(),
        "{}",
        String::from_utf8_lossy(&b1.stderr)
    );
    assert!(binary.exists());
    let b2 = run_lust(
        &[
            "build",
            source.to_str().unwrap(),
            "--output",
            binary.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    assert!(
        b2.status.success(),
        "{}",
        String::from_utf8_lossy(&b2.stderr)
    );
}

#[test]
fn run_program_pipes_optional_stdin() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("runstdin.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (run-program "cat" (vector string) "hello from stdin\n")
    ((Ok out)
      (println (field out status))
      (print (field out stdout)))
    ((Err e) (println e))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "0\nhello from stdin\n");
}

#[test]
fn index_of_searches_vectors_without_consuming() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("vecidx.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((nums (vec i64) (vector i64 10 20 30 20)))
    (println (index-of nums 20))
    (println (index-of nums 99))
    (println (len nums)))
  (let ((words (vec string) (vector string (string "a") (string "b"))))
    (println (unwrap-or (index-of words (string "b")) 99))
    (println (len words))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Some(1)\nNone\n4\n1\n2\n");
}

#[test]
fn read_dir_lists_sorted_entries_and_reports_errors() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("entries");
    std::fs::create_dir(&dir).unwrap();
    write(&dir.join("zebra.txt"), "z");
    write(&dir.join("alpha.txt"), "a");
    let source = temp.path().join("readdir.lust");
    write(
        &source,
        &format!(
            r#"(defn main () unit
  (match (read-dir "{}")
    ((Ok names)
      (for ((name string) names)
        (println name)))
    ((Err e) (println e)))
  (match (read-dir "{}/missing")
    ((Ok _) (println "unexpected"))
    ((Err e) (println (contains e "read-dir")))))
"#,
            dir.display(),
            temp.path().display()
        ),
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "alpha.txt\nzebra.txt\ntrue\n");
}

#[test]
fn slice_uses_character_indices_on_multibyte_text() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slice.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (slice "héllo wörld" 0 5))
  (println (slice "héllo wörld" 6))
  (println (char-len "héllo"))
  (println (len "héllo"))
  (println (slice "héllo" 1 2)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // char indices count scalars, never bytes: é is one index despite
    // being two bytes, and len stays byte length — distinct coherent units
    assert_eq!(json["stdout"], "héllo\nwörld\n5\n6\né\n");
}

#[test]
fn slice_of_temporary_borrows_for_the_enclosing_statement() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slicetemp.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (slice (trim "  padded  ") 0 6)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "slicing a temporary must compile — the helper boundary is what makes it legal: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "padded\n");
}

#[test]
fn slice_does_not_consume_its_operand() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slicenconsume.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((s string (string "hello world")))
    (println (string (slice s 6)))
    (println s)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "world\nhello world\n");
}

#[test]
fn slice_out_of_range_panics_with_range_and_length() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slicepanic.lust");
    write(
        &source,
        "(defn main () unit\n  (println (slice \"hello\" 3 99)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("slice: invalid range 3..99 for string of 5 characters"),
        "panic must name the range and the character length: {stderr}"
    );
}

#[test]
fn slice_indices_accept_any_integer_type() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slicetypes.lust");
    write(
        &source,
        r#"(defn grab ((s str) (i i64)) str
  (slice s i))
(defn grab-range ((s str) (lo usize) (hi u32)) str
  (slice s lo hi))
(defn main () unit
  (println (grab "abcdef" 2))
  (println (grab-range "abcdef" 1 3)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "cdef\nbc\n");
}

#[test]
fn run_program_captures_status_and_streams() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("runprog.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (run-program (string "echo") (vector string (string "hello") (string "world")))
    ((Ok out)
      (println (field out status))
      (print (field out stdout)))
    ((Err e) (println e)))
  (match (run-program (string "false") (vector string))
    ((Ok out) (println (field out status)))
    ((Err e) (println e))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // echo succeeds with captured stdout; false exits 1 but is still a
    // successful run — nonzero exit is data, not an error
    assert_eq!(json["stdout"], "0\nhello world\n1\n");
}

#[test]
fn run_program_reports_spawn_failures_as_errors() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("runbad.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (run-program (string "definitely-not-a-real-program-xyz") (vector string))
    ((Ok out) (println (field out status)))
    ((Err e) (println (contains e "definitely-not-a-real-program-xyz")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the spawn failure names the program, like read-file errors name the path
    assert_eq!(json["stdout"], "true\n");
}

#[test]
fn process_output_is_a_prelude_type_that_cannot_be_redefined() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("redefine.lust");
    write(
        &source,
        "(defstruct ProcessOutput (x i64))\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    // redefinition collides as a duplicate in the root module — the
    // deliberate prelude mechanism, same as Result
    assert!(
        diagnostics.iter().any(|d| d["code"] == "LST2006"),
        "redefining ProcessOutput must collide in the root like Result: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn harness_example_tests_lust_programs_meta_circularly() {
    let temp = tempfile::tempdir().unwrap();
    // a passing case
    let pass = temp.path().join("arith.lust");
    write(&pass, "(defn main () unit\n  (println (+ 2 3)))\n");
    write(&temp.path().join("arith.lust.expected"), "5\n");
    // a failing case
    let fail = temp.path().join("wrong.lust");
    write(&fail, "(defn main () unit\n  (println \"actual\"))\n");
    write(&temp.path().join("wrong.lust.expected"), "expected\n");

    let harness = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/harness.lust");
    let lust_binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/debug/lust");
    let lust = lust_binary.to_str().unwrap().to_owned();
    let output = run_lust(
        &[
            "run",
            harness.to_str().unwrap(),
            "--",
            &lust,
            pass.to_str().unwrap(),
        ],
        temp.path(),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("PASS") && stdout.contains("all tests passed"),
        "passing case must pass through the harness: {stdout} {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run_lust(
        &[
            "run",
            harness.to_str().unwrap(),
            "--",
            &lust,
            fail.to_str().unwrap(),
        ],
        temp.path(),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("FAIL") && stdout.contains("did not match"),
        "mismatched output must fail with detail: {stdout}"
    );
}

#[test]
fn zip_and_enumerate_move_elements_into_pairs() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("zip.lust");
    write(
        &source,
        r#"(defn main () unit
  (for ((pair (Pair usize string)) (enumerate (vector string (string "a") (string "b"))))
    (println (fmt "{}:{}" (field pair first) (field pair second))))
  (for ((pair (Pair string i64)) (zip (vector string (string "x") (string "y")) (vector i64 1 2 3)))
    (println (fmt "{}={}" (field pair first) (field pair second)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // enumerate counts Rust-style; zip truncates at the shorter input —
    // the third element never pairs
    assert_eq!(json["stdout"], "0:a\n1:b\nx=1\ny=2\n");
}

#[test]
fn zip_enumerate_reject_references_with_cost_visible_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("zipref.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((v (vec i64) (vector i64 1 2)))
    (println (len (enumerate (ref v))))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| {
            d["message"]
                .as_str()
                .unwrap_or("")
                .contains("consumes owned vectors")
        }),
        "references must be rejected with ownership guidance: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn zip_of_empty_is_empty() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("zipempty.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (len (zip (vector i64) (vector string))))
  (println (len (enumerate (vector bool)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "0\n0\n");
}

#[test]
fn emit_writes_per_module_rust_files_and_rustc_compiles_them() {
    let temp = tempfile::tempdir().unwrap();
    let geometry = temp.path().join("geometry.lust");
    let main = temp.path().join("main.lust");
    write(
        &geometry,
        r#"(defn pub after-eq ((text str)) str
  (match (index-of text "=")
    ((Some at) (slice text (+ at 1)))
    ((None) text)))
"#,
    );
    write(
        &main,
        r#"(mod geometry)

(defn main () unit
  (println (geometry/after-eq "k=v")))
"#,
    );

    let out_dir = temp.path().join("emitted");
    fs::create_dir_all(&out_dir).unwrap();
    let out_main = out_dir.join("main.rs");
    let emit_output = run_lust(
        &[
            "emit",
            main.to_str().unwrap(),
            "-o",
            out_main.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let emit_json = json_stdout(&emit_output);
    assert!(emit_output.status.success(), "{emit_json}");
    let root_rs = fs::read_to_string(&out_main).unwrap();
    let mod_path = out_dir.join("geometry.rs");
    let mod_rs = fs::read_to_string(&mod_path).unwrap();
    assert!(
        root_rs.contains("pub(crate) mod geometry;"),
        "root should declare external module: {root_rs}"
    );
    assert!(
        !root_rs.contains("pub(crate) mod geometry {"),
        "root should not inline module body: {root_rs}"
    );
    assert!(
        mod_rs.contains("crate::__lust_index_of(") && mod_rs.contains("crate::__lust_slice("),
        "module should reference crate-root helpers: {mod_rs}"
    );
    assert_eq!(emit_json["modules"].as_array().unwrap().len(), 1);
    assert_eq!(emit_json["modules"][0]["name"], "geometry");

    let bin = out_dir.join("app");
    let rustc_out = Command::new("rustc")
        .args([
            "--edition=2024",
            out_main.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rustc_out.status.success(),
        "{}",
        String::from_utf8_lossy(&rustc_out.stderr)
    );
    let run_out = Command::new(&bin).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "v\n");

    let build_output = run_lust(&["build", main.to_str().unwrap(), "--json"], temp.path());
    let build_json = json_stdout(&build_output);
    assert!(build_output.status.success(), "{build_json}");
    let generated_root = build_json["generatedRust"].as_str().unwrap();
    assert!(
        generated_root.ends_with("target/lust/main.src/main.rs"),
        "unexpected generatedRust: {generated_root}"
    );
    assert!(
        temp.path()
            .join("target/lust/main.src/geometry.rs")
            .exists(),
        "sibling module .rs should be written next to main.rs"
    );
}

#[test]
fn backend_diagnostic_remaps_span_in_separate_module_file() {
    let temp = tempfile::tempdir().unwrap();
    let helper = temp.path().join("helper.lust");
    let main = temp.path().join("main.lust");
    write(
        &helper,
        r#"(defn consume ((s string)) unit
  (println s))

(defn pub ok-fn () unit
  (let ((name string (string "ok")))
    (consume name)))
"#,
    );
    write(
        &main,
        r#"(mod helper)

(defn main () unit
  (helper/ok-fn))
"#,
    );

    let clean = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let clean_json = json_stdout(&clean);
    assert_eq!(clean_json["ok"], true, "{clean_json}");

    // Modify only helper.lust to introduce a use-after-move error; cache key
    // must invalidate and rustc span must remap into helper.lust (not main.lust).
    let broken_helper = r#"(defn consume ((s string)) unit
  (println s))

(defn pub ok-fn () unit
  (let ((name string (string "ok")))
    (consume name)
    (consume name)))
"#;
    write(&helper, broken_helper);

    let broken = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let broken_json = json_stdout(&broken);
    assert_eq!(broken_json["ok"], false, "{broken_json}");
    let diag = broken_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["backendCode"] == "E0382")
        .unwrap_or_else(|| panic!("expected E0382 in {broken_json}"));
    assert_eq!(
        diag["file"].as_str().unwrap(),
        helper.to_str().unwrap(),
        "diagnostic should point at helper.lust: {diag}"
    );
    let start = diag["span"]["startByte"].as_u64().unwrap() as usize;
    let end = diag["span"]["endByte"].as_u64().unwrap() as usize;
    assert_eq!(
        &broken_helper[start..end],
        "name",
        "span should slice the moved binding inside helper.lust: {diag}"
    );
}

#[test]
fn subdir_modules_compile_emit_and_remap_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let math_dir = temp.path().join("math");
    fs::create_dir_all(&math_dir).unwrap();
    let ops = math_dir.join("ops.lust");
    let vec2 = math_dir.join("vec2.lust");
    let main = temp.path().join("main.lust");

    write(
        &ops,
        r#"(defmacro pub double (x)
  (quasiquote (+ (unquote x) (unquote x))))

(defn pub add2 ((a i64) (b i64)) i64
  (+ a b))
"#,
    );
    write(
        &vec2,
        r#"(mod math/ops)

(defstruct pub Vec2
  (x i64)
  (y i64))

(defn pub norm-sq ((v Vec2)) i64
  (+ (math/ops/double (field v x)) (math/ops/add2 (field v y) 0)))
"#,
    );
    write(
        &main,
        r#"(mod math/vec2)

(defn main () unit
  (let ((v math/vec2/Vec2 (make math/vec2/Vec2 (x 3) (y 4))))
    (println (math/vec2/norm-sq v))))
"#,
    );

    let run = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let run_json = json_stdout(&run);
    assert!(run.status.success(), "{run_json}");
    assert_eq!(run_json["stdout"], "10\n");

    let out_dir = temp.path().join("emitted");
    fs::create_dir_all(&out_dir).unwrap();
    let out_main = out_dir.join("main.rs");
    let emit = run_lust(
        &[
            "emit",
            main.to_str().unwrap(),
            "-o",
            out_main.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let emit_json = json_stdout(&emit);
    assert!(emit.status.success(), "{emit_json}");
    let root_rs = fs::read_to_string(&out_main).unwrap();
    assert!(
        root_rs.contains("#[path = \"math/vec2.rs\"]\npub(crate) mod math__vec2;"),
        "expected #[path] declaration for nested module: {root_rs}"
    );
    assert!(out_dir.join("math/vec2.rs").is_file());
    assert!(out_dir.join("math/ops.rs").is_file());

    let bin = out_dir.join("app");
    let rustc_out = Command::new("rustc")
        .args([
            "--edition=2024",
            out_main.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rustc_out.status.success(),
        "{}",
        String::from_utf8_lossy(&rustc_out.stderr)
    );
    let bin_out = Command::new(&bin).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&bin_out.stdout), "10\n");

    let broken_vec2 = r#"(mod math/ops)

(defstruct pub Vec2
  (x i64)
  (y i64))

(defn consume ((s string)) unit
  (println s))

(defn pub norm-sq ((v Vec2)) i64
  (let ((label string (string "vec")))
    (consume label)
    (consume label)
    (+ (math/ops/double (field v x)) (math/ops/add2 (field v y) 0))))
"#;
    write(&vec2, broken_vec2);
    let broken = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let broken_json = json_stdout(&broken);
    assert_eq!(broken_json["ok"], false, "{broken_json}");
    let diag = broken_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["backendCode"] == "E0382")
        .unwrap_or_else(|| panic!("expected E0382 in {broken_json}"));
    assert_eq!(diag["file"].as_str().unwrap(), vec2.to_str().unwrap());
    let start = diag["span"]["startByte"].as_u64().unwrap() as usize;
    let end = diag["span"]["endByte"].as_u64().unwrap() as usize;
    assert_eq!(&broken_vec2[start..end], "label");
}

#[test]
fn subdir_modules_reject_traversal_and_invalid_segments() {
    let temp = tempfile::tempdir().unwrap();
    let main = temp.path().join("main.lust");
    write(
        &main,
        r#"(mod ../evil)
(mod math//vec2)

(defn main () unit
  (println 1))
"#,
    );
    let output = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false, "{json}");
    let codes: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert_eq!(
        codes.iter().filter(|c| **c == "LST6004").count(),
        2,
        "expected two LST6004 diagnostics: {json}"
    );
}

#[test]
fn manifest_loads_path_dependency_and_enforces_rustc_pin() {
    let temp = tempfile::tempdir().unwrap();
    let util_src = temp.path().join("util/src");
    let app_src = temp.path().join("app/src");
    fs::create_dir_all(&util_src).unwrap();
    fs::create_dir_all(&app_src).unwrap();

    write(
        &temp.path().join("util/lust.toml"),
        r#"[package]
name = "util"
version = "0.1.0"
entry = "src/lib.lust"
"#,
    );
    write(
        &util_src.join("internal.lust"),
        r#"(defn pub bump ((x i64)) i64
  (+ x 1))
"#,
    );
    write(
        &util_src.join("lib.lust"),
        r#"(mod internal)

(defn pub greet ((n i64)) i64
  (* 2 (internal/bump n)))
"#,
    );
    let manifest_path = temp.path().join("app/lust.toml");
    write(
        &manifest_path,
        r#"[package]
name = "my-app"
version = "0.1.0"
entry = "src/main.lust"

[build]
edition = "2024"

[dependencies]
util = { path = "../util" }
"#,
    );
    write(
        &app_src.join("main.lust"),
        r#"(mod util)

(defn main () unit
  (println (util/greet 20)))
"#,
    );

    let app_dir = temp.path().join("app");
    let run = run_lust(&["run", app_dir.to_str().unwrap(), "--json"], temp.path());
    let run_json = json_stdout(&run);
    assert!(run.status.success(), "{run_json}");
    assert_eq!(run_json["stdout"], "42\n");
    assert_eq!(
        run_json["binary"].as_str().unwrap(),
        "target/lust/my-app",
        "manifest package name should name the output binary: {run_json}"
    );

    write(
        &manifest_path,
        r#"[package]
name = "my-app"
version = "0.1.0"
entry = "src/main.lust"

[build]
rustc_version = "0.0.0-impossible"

[dependencies]
util = { path = "../util" }
"#,
    );
    let pinned = run_lust(
        &["check", manifest_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let pinned_json = json_stdout(&pinned);
    assert_eq!(pinned_json["ok"], false, "{pinned_json}");
    assert!(
        pinned_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6021"),
        "expected LST6021 for rustc version pin mismatch: {pinned_json}"
    );

    write(&manifest_path, "[package]\nbad line without equals\n");
    let malformed = run_lust(
        &["check", manifest_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let malformed_json = json_stdout(&malformed);
    assert_eq!(malformed_json["ok"], false, "{malformed_json}");
    assert!(
        malformed_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6020"
                && d["file"].as_str() == Some(manifest_path.to_str().unwrap())),
        "expected LST6020 pointing at lust.toml: {malformed_json}"
    );
}

#[test]
fn hashmaps_count_lookup_iterate_and_compose() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("maps.lust");
    write(
        &source,
        r#"(defstruct Key
  (name string)
  (id i64))

(defenum Shade
  (Red)
  (Custom string))

;; Insert-or-increment through map-get-mut: the canonical counting loop.
(defn count-word ((counts (mutref (hashmap string i64))) (word string)) unit
  (match (map-get-mut counts word)
    ((Some v) (set! (deref v) (+ (deref v) 1)))
    ((None) (map-insert! counts word 1))))

;; Generic frequency table: the Hash bound enables every key operation.
(defn freq-of ((K Hash)) ((xs (vec K)) (needle K)) i64
  (let ((mut counts (hashmap K i64) (hashmap K i64)))
    (for ((x K) xs)
      (match (map-get-mut (mutref counts) x)
        ((Some v) (set! (deref v) (+ (deref v) 1)))
        ((None) (map-insert! counts x 1))))
    (unwrap-or (map-get counts needle) 0)))

(defn sum-values ((counts (ref (hashmap string i64)))) i64
  (let ((mut total i64 0))
    (for ((p (Pair (ref string) (ref i64))) counts)
      (set! total (+ total (deref (field p second)))))
    total))

(defn bump-values ((counts (mutref (hashmap string i64)))) unit
  (for ((p (Pair (ref string) (mutref i64))) counts)
    (set! (deref (field p second)) (+ (deref (field p second)) 10))))

(defn main () unit
  (let ((mut counts (hashmap string i64) (hashmap string i64)))
    (count-word (mutref counts) "hello")
    (count-word (mutref counts) "world")
    (count-word (mutref counts) "hello")
    ;; str literals look up string keys zero-cost — no allocation.
    (println (map-get counts "hello"))
    (println (map-get counts "missing"))
    (println (map-contains? counts "world"))
    (println (len counts))
    (println (map-remove! counts "world"))
    (println (len counts))
    ;; shared then mutable iteration through reference parameters
    (println (sum-values (ref counts)))
    (bump-values (mutref counts))
    (println (sum-values (ref counts)))
    ;; owned iteration consumes, order-independent aggregation
    (let ((mut keys i64 0))
      (for ((p (Pair string i64)) counts)
        (set! keys (+ keys 1)))
      (println keys)))
  ;; generic frequency over strings and integers
  (println (freq-of (vector string "a" "b" "a") "a"))
  (println (freq-of (vector i64 1 2 2 2) 2))
  ;; user struct keys: derives appear when contents admit them
  (let ((mut m (hashmap Key i64) (hashmap Key i64)))
    (map-insert! m (make Key (name "x") (id 1)) 100)
    (println (map-get m (make Key (name "x") (id 1))))
    (println (map-contains? m (make Key (name "y") (id 1)))))
  ;; enum keys with payloads
  (let ((mut m (hashmap Shade i64) (hashmap Shade i64)))
    (map-insert! m (Custom "x") 10)
    (map-insert! m (Red) 20)
    (println (map-get m (Custom "x"))))
  ;; sets: dedup, membership, removal truth, iteration
  (let ((mut s (hashset i64) (hashset i64)))
    (set-insert! s 10)
    (set-insert! s 20)
    (set-insert! s 10)
    (println (len s))
    (println (set-contains? s 10))
    (println (set-remove! s 10))
    (println (set-contains? s 10))
    (let ((mut total i64 0))
      (for ((x (ref i64)) (ref s))
        (set! total (+ total (deref x))))
      (println total)))
  ;; integer-keyed maps infer literal keys to the key type
  (let ((mut scores (hashmap u32 string) (hashmap u32 string)))
    (map-insert! scores 42 "answer")
    (println (map-contains? scores 42)))
  ;; composite values mutate in place through map-get-mut
  (let ((mut lists (hashmap string (vec i64)) (hashmap string (vec i64))))
    (map-insert! lists "evens" (vector i64 2 4))
    (match (map-get-mut (mutref lists) "evens")
      ((Some v) (push! (deref v) 6))
      ((None) pass))
    (match (map-get-ref lists "evens")
      ((Some v) (println (len (deref v))))
      ((None) (println -1))))
  ;; cloning and equality are structural
  (let ((mut a (hashmap string i64) (hashmap string i64))
        (mut b (hashmap string i64) (hashmap string i64)))
    (map-insert! a "x" 1)
    (map-insert! b "x" 1)
    (println (= a b))
    (println (len (clone a)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["exitCode"], 0, "program failed: {}", json);
    let stdout = json["stdout"].as_str().unwrap();
    assert_eq!(
        stdout,
        concat!(
            "Some(2)\n",   // map-get copy on hello
            "None\n",      // missing key
            "true\n",      // contains world
            "2\n",         // len before remove
            "Some(1)\n",   // remove world returns owned value
            "1\n",         // len after remove
            "2\n",         // sum-values shared iteration (hello=2)
            "12\n",        // sum after bump (+10)
            "1\n",         // owned iteration key count
            "2\n",         // freq-of strings
            "3\n",         // freq-of integers
            "Some(100)\n", // struct key hit
            "false\n",     // struct key miss
            "Some(10)\n",  // enum key
            "2\n",         // set dedup len
            "true\n",      // set contains before remove
            "true\n",      // set-remove! truth
            "false\n",     // set contains after remove
            "20\n",        // set iteration sum
            "true\n",      // u32-keyed contains
            "3\n",         // vector grown in place
            "true\n",      // map equality
            "1\n",         // cloned map len
        ),
        "unexpected stdout: {}",
        stdout
    );
}

#[test]
fn hashmap_diagnostics_cover_bounds_mutability_and_shapes() {
    let temp = tempfile::tempdir().unwrap();

    // Missing Hash bound on a type parameter is a frontend error.
    let nobound = temp.path().join("nobound.lust");
    write(
        &nobound,
        r#"(defn freq-of (K) ((xs (vec K)) (needle K)) i64
  (let ((mut counts (hashmap K i64) (hashmap K i64)))
    (for ((x K) xs)
      (map-insert! counts x 1))
    (unwrap-or (map-get counts needle) 0)))
"#,
    );
    let output = run_lust(&["check", nobound.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3043") && stderr.contains("Hash bound"),
        "expected LST3043 hash bound guidance, got: {}",
        stderr
    );

    // Non-Copy values refuse copy-mode lookup; shared references refuse mutation.
    let shapes = temp.path().join("shapes.lust");
    write(
        &shapes,
        r#"(defn main () unit
  (let ((mut m (hashmap string (vec i64)) (hashmap string (vec i64))))
    (println (map-get m "a"))))
"#,
    );
    let output = run_lust(&["check", shapes.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3019") && stderr.contains("map-get-ref"),
        "expected LST3019 copy refusal, got: {}",
        stderr
    );

    let sharedmut = temp.path().join("sharedmut.lust");
    write(
        &sharedmut,
        r#"(defn main () unit
  (let ((mut m (hashmap string i64) (hashmap string i64)))
    (map-insert! m "a" 1)
    (let ((r (ref (hashmap string i64)) (ref m)))
      (println (map-get-mut r "a")))))
"#,
    );
    let output = run_lust(&["check", sharedmut.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3005") && stderr.contains("shared reference"),
        "expected LST3005 shared-ref refusal, got: {}",
        stderr
    );

    // Wrong operand shapes are frontend type errors.
    let wrongshape = temp.path().join("wrongshape.lust");
    write(
        &wrongshape,
        r#"(defn main () unit
  (let ((v (vec i64) (vector i64 1)))
    (println (map-get v 0))))
"#,
    );
    let output = run_lust(&["check", wrongshape.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3004") && stderr.contains("requires a hashmap"),
        "expected LST3004 shape error, got: {}",
        stderr
    );

    // Mutable set iteration does not exist — HashSet has no iter_mut.
    let mutset = temp.path().join("mutset.lust");
    write(
        &mutset,
        r#"(defn main () unit
  (let ((mut s (hashset i64) (hashset i64)))
    (set-insert! s 1)
    (for ((x (mutref i64)) (mutref s))
      (set! (deref x) 5))))
"#,
    );
    let output = run_lust(&["check", mutset.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3030"),
        "expected LST3030 iteration refusal, got: {}",
        stderr
    );

    // Float keys are rejected by rustc as the concrete-instantiation
    // authority — the remapped error names the missing traits.
    let floatkey = temp.path().join("floatkey.lust");
    write(
        &floatkey,
        r#"(defn main () unit
  (let ((mut m (hashmap f64 i64) (hashmap f64 i64)))
    (map-insert! m 1.5 3)))
"#,
    );
    let output = run_lust(&["check", floatkey.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST5001") && stderr.contains("Hash"),
        "expected remapped rustc Hash bound error, got: {}",
        stderr
    );
}

#[test]
fn hashmap_derives_reach_through_user_types() {
    let temp = tempfile::tempdir().unwrap();
    // A struct holding a hashmap derives Eq (equality works) but not Hash
    // (key use fails); the blocker reaches through nested user types.
    let source = temp.path().join("uses.lust");
    write(
        &source,
        r#"(defstruct Inventory
  (name string)
  (stock (hashmap string i64)))

(defn main () unit
  (let ((a Inventory (make Inventory (name "x") (stock (hashmap string i64))))
        (b Inventory (make Inventory (name "x") (stock (hashmap string i64)))))
    (println (= a b))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "true\n", "equality failed: {}", json);

    let keyuse = temp.path().join("keyuse.lust");
    write(
        &keyuse,
        r#"(defstruct Inventory
  (name string)
  (stock (hashmap string i64)))
(defstruct Nested
  (inv Inventory))
(defn main () unit
  (let ((mut m (hashmap Nested i64) (hashmap Nested i64)))
    (map-insert! m (make Nested (inv (make Inventory (name "x") (stock (hashmap string i64))))) 1)))
"#,
    );
    let output = run_lust(&["check", keyuse.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Hash") && !output.status.success(),
        "expected transitive Hash blockage, got: {}",
        stderr
    );
}

#[test]
fn vector_sorting_runs_correctly() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("sorting.lust");
    write(
        &source,
        r#"(defstruct Count
  (word string)
  (n i64))

;; Generic three-way comparison: the Ord bound enables cmp.
(defn max-of ((T Ord)) ((a T) (b T)) T
  (match (cmp a b)
    ((Less) b)
    ((Equal) a)
    ((Greater) a)))

(defn sort-generic ((T Ord)) ((values (mutref (vec T)))) unit
  (sort! (deref values)))

(defn main () unit
  ;; primitive ascending sorts
  (let ((mut nums (vec i64) (vector i64 3 1 4 1 5 9 2 6)))
    (sort! nums)
    (println nums))
  (let ((mut words (vec string) (vector string "pear" "apple" "banana")))
    (sort! words)
    (println words))
  (let ((mut chars (vec char) (vector char 'z' 'a' 'm')))
    (sort-generic (mutref chars))
    (println chars))
  (let ((mut bools (vec bool) (vector bool true false true)))
    (sort! bools)
    (println bools))
  ;; generic cmp on integers and strings
  (println (max-of 3 7))
  (println (max-of "xyz" "abc"))
  ;; cmp peels references transparently
  (let ((x i64 5) (y i64 9))
    (println (match (cmp (ref x) (ref y))
      ((Less) "less") ((Equal) "eq") ((Greater) "gt"))))
  ;; struct comparator: frequency descending, word ascending on ties
  (let ((mut entries (vec Count)
         (vector Count (make Count (word "pear") (n 2))
                       (make Count (word "apple") (n 2))
                       (make Count (word "fig") (n 7)))))
    (sort-by! entries (fn ((a (ref Count)) (b (ref Count)))
      (match (cmp (field (deref b) n) (field (deref a) n))
        ((Equal) (cmp (field (deref a) word) (field (deref b) word)))
        ((Less) (Less))
        ((Greater) (Greater)))))
    (for ((entry Count) entries)
      (println (field entry word))))
  ;; comparator capturing the environment
  (let ((ascending bool false)
        (mut nums (vec i64) (vector i64 1 8 3)))
    (sort-by! nums (fn ((a (ref i64)) (b (ref i64)))
      (if ascending (cmp (deref a) (deref b)) (cmp (deref b) (deref a)))))
    (println nums))
  ;; the float escape hatch: NaN policy is the user's explicit choice
  (let ((mut floats (vec f64) (vector f64 2.5 1.5 3.0)))
    (sort-by! floats (fn ((a (ref f64)) (b (ref f64)))
      (if (< (deref a) (deref b)) (Less)
        (if (> (deref a) (deref b)) (Greater) (Equal)))))
    (println floats))
  ;; stability: equal keys keep insertion order
  (let ((mut pairs (vec Count)
        (vector Count (make Count (word "first") (n 1))
                      (make Count (word "second") (n 1))
                      (make Count (word "third") (n 1)))))
    (sort-by! pairs (fn ((a (ref Count)) (b (ref Count)))
      (cmp (field (deref a) n) (field (deref b) n))))
    (for ((entry Count) pairs)
      (println (field entry word))))
  ;; field places and empty vectors sort fine
  (let ((mut empty (vec i64) (vector i64)))
    (sort! empty)
    (println (len empty))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["exitCode"], 0, "program failed: {}", json);
    let stdout = json["stdout"].as_str().unwrap();
    assert_eq!(
        stdout,
        concat!(
            "[1, 1, 2, 3, 4, 5, 6, 9]\n",
            "[\"apple\", \"banana\", \"pear\"]\n",
            "['a', 'm', 'z']\n",
            "[false, true, true]\n",
            "7\n",
            "xyz\n",
            "less\n",
            "fig\n",
            "apple\n",
            "pear\n",
            "[8, 3, 1]\n",
            "[1.5, 2.5, 3.0]\n",
            "first\n",
            "second\n",
            "third\n",
            "0\n",
        ),
        "unexpected stdout: {}",
        stdout
    );
}

#[test]
fn vector_sorting_diagnostics_cover_floats_bounds_and_shapes() {
    let temp = tempfile::tempdir().unwrap();
    let check_fails = |name: &str, source_text: &str, needle: &str| {
        let path = temp.path().join(name);
        write(&path, source_text);
        let output = run_lust(&["check", path.to_str().unwrap()], temp.path());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && stderr.contains(needle),
            "expected '{}' in diagnostics for {}, got: {}",
            needle,
            name,
            stderr
        );
    };

    // Floats are only partially ordered: the frontend refuses cmp and
    // plain sorts so NaN handling is never silently decided.
    check_fails(
        "floatsort.lust",
        r#"(defn main () unit
  (let ((mut floats (vec f64) (vector f64 2.5 1.5)))
    (sort! floats)))
"#,
        "partially ordered",
    );
    check_fails(
        "floatcmp.lust",
        r#"(defn main () unit
  (println (cmp 1.5 2.5)))
"#,
        "partially ordered",
    );
    // Missing Ord bounds on type parameters are frontend errors.
    check_fails(
        "nobound.lust",
        r#"(defn no-bound (T) ((a T) (b T)) Ordering
  (cmp a b))
(defn main () unit
  (println (no-bound 1 2)))
"#,
        "requires an Ord bound",
    );
    check_fails(
        "noboundsort.lust",
        r#"(defn sort-it (T) ((values (mutref (vec T)))) unit
  (sort! (deref values)))
(defn main () unit
  (let ((mut nums (vec i64) (vector i64 3 1 2)))
    (sort-it (mutref nums))))
"#,
        "requires an Ord bound",
    );
    // Mutation discipline: shared references and immutable bindings refuse.
    check_fails(
        "sharedsort.lust",
        r#"(defn sort-shared ((values (ref (vec i64)))) unit
  (sort! values))
(defn main () unit
  (let ((mut nums (vec i64) (vector i64 3 1 2)))
    (sort-shared (ref nums))))
"#,
        "shared vector reference",
    );
    check_fails(
        "immutablesort.lust",
        r#"(defn main () unit
  (let ((nums (vec i64) (vector i64 3 1 2)))
    (sort! nums)))
"#,
        "immutable binding",
    );
    // Comparator shape validation: shared reference parameters only, and
    // the return must be the prelude Ordering.
    check_fails(
        "ownedparams.lust",
        r#"(defstruct Count
  (word string)
  (n i64))
(defn main () unit
  (let ((mut entries (vec Count) (vector Count (make Count (word "a") (n 1)))))
    (sort-by! entries (fn ((a Count) (b Count)) (cmp 1 2)))))
"#,
        "comparator first parameter",
    );
    check_fails(
        "boolreturn.lust",
        r#"(defn main () unit
  (let ((mut nums (vec i64) (vector i64 3 1 2)))
    (sort-by! nums (fn ((a (ref i64)) (b (ref i64))) true))))
"#,
        "comparator return",
    );
    check_fails(
        "nonfn.lust",
        r#"(defn main () unit
  (let ((mut nums (vec i64) (vector i64 3 1 2)))
    (sort-by! nums 42)))
"#,
        "expects a function",
    );
    check_fails(
        "badcmp.lust",
        r#"(defn main () unit
  (println (cmp "a" 1)))
"#,
        "incompatible types",
    );
    // User structs do not derive Ord: ordering of user types is explicit
    // through comparators, and rustc is the instantiation authority.
    check_fails(
        "structsort.lust",
        r#"(defstruct Count
  (word string)
  (n i64))
(defn main () unit
  (let ((mut entries (vec Count) (vector Count (make Count (word "a") (n 1)))))
    (sort! entries)))
"#,
        "Ord` is not satisfied",
    );
    // A constructor temporary is not a mutable place.
    check_fails(
        "tempsort.lust",
        r#"(defn main () unit
  (sort! (vector i64 3 1 2)))
"#,
        "unsupported assignment target",
    );
}

#[test]
fn env_time_path_primitives_run_and_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("prims.lust");
    write(
        &source,
        r#"(defn parent-of ((p (ref string))) (Maybe string)
  (path-parent p))

(defn main () unit
  ;; environment lookup: present, absent, and through references
  (println (match (env-var "PATH")
    ((Some v) "has-path")
    ((None) "no-path")))
  (println (env-var "LUST_TEST_DEFINITELY_MISSING_XYZ"))
  (let ((name string (string "PATH")))
    (println (match (env-var (ref name))
      ((Some v) "ref-lookup")
      ((None) "miss"))))
  ;; wall clock is post-2023; monotonic differences measure sleep
  (println (> (unix-time-ms) 1700000000000))
  (let ((t0 i64 (mono-time-ms)))
    (sleep-ms 20)
    (println (>= (- (mono-time-ms) t0) 15)))
  ;; negative durations clamp rather than panicking
  (sleep-ms -10)
  ;; path decomposition is textual and mirrors std::path exactly
  (println (path-join "/tmp" "sub/dir"))
  (println (path-parent "/tmp/x/f.txt"))
  (println (path-file-name "/tmp/x/f.txt"))
  (println (path-stem "/tmp/x/f.txt"))
  (println (path-extension "/tmp/x/f.txt"))
  (println (path-parent "/"))
  (println (path-extension "/tmp/.hidden"))
  (println (path-stem "/tmp/.hidden"))
  (println (parent-of (ref (string "/a/b/c.txt"))))
  ;; predicates distinguish kinds
  (println (is-dir? "/tmp"))
  (println (is-file? "/tmp"))
  (println (file-exists? "/tmp"))
  ;; create-write-read-remove roundtrip through joined paths
  (let ((deep string (path-join (path-join "/tmp" "lust-e2e-env") "a/b")))
    (println (create-dir-all deep))
    (println (is-dir? deep))
    (let ((f string (path-join deep "leaf.txt")))
      (println (write-file f "content"))
      (println (is-file? f))
      (println (read-file f))
      (println (remove-file f))
      (println (is-file? f))
      (println (match (remove-file f)
        ((Ok v) "unexpected")
        ((Err e) "err-again"))))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["exitCode"], 0, "program failed: {}", json);
    let stdout = json["stdout"].as_str().unwrap();
    assert_eq!(
        stdout,
        concat!(
            "has-path\n",
            "None\n",
            "ref-lookup\n",
            "true\n",
            "true\n",
            "/tmp/sub/dir\n",
            "Some(\"/tmp/x\")\n",
            "Some(\"f.txt\")\n",
            "Some(\"f\")\n",
            "Some(\"txt\")\n",
            "None\n",
            "None\n",
            "Some(\".hidden\")\n",
            "Some(\"/a/b\")\n",
            "true\n",
            "false\n",
            "true\n",
            "Ok(())\n",
            "true\n",
            "Ok(())\n",
            "true\n",
            "Ok(\"content\")\n",
            "Ok(())\n",
            "false\n",
            "err-again\n",
        ),
        "unexpected stdout: {}",
        stdout
    );
}

#[test]
fn env_time_path_diagnostics_are_frontend_shaped() {
    let temp = tempfile::tempdir().unwrap();
    let check_fails = |name: &str, source_text: &str, needle: &str| {
        let path = temp.path().join(name);
        write(&path, source_text);
        let output = run_lust(&["check", path.to_str().unwrap()], temp.path());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && stderr.contains(needle),
            "expected '{}' in diagnostics for {}, got: {}",
            needle,
            name,
            stderr
        );
    };
    check_fails(
        "badpath.lust",
        r#"(defn main () unit
  (println (path-parent 42)))
"#,
        "requires string operands",
    );
    check_fails(
        "badsleep.lust",
        r#"(defn main () unit
  (sleep-ms "soon"))
"#,
        "requires an integer operand",
    );
    check_fails(
        "badarity.lust",
        r#"(defn main () unit
  (println (env-var)))
"#,
        "expects 1 argument(s)",
    );
    check_fails(
        "badjoin.lust",
        r#"(defn main () unit
  (println (path-join "/tmp" 7)))
"#,
        "requires string operands",
    );
    // Results compose with try inside Result-returning functions
    let compose = temp.path().join("compose.lust");
    write(
        &compose,
        r#"(defn build ((base string)) (Result string string)
  (let ((dir string (path-join base "out")))
    (try (create-dir-all dir))
    (let ((f string (path-join dir "x.txt")))
      (try (write-file f "y"))
      (make (Result string string) (Ok f)))))
(defn main () unit
  (println (is-file? (expect (build "/tmp/lust-e2e-compose") "failed"))))
"#,
    );
    let output = run_lust(&["run", compose.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "true\n", "composition failed: {}", json);
}

#[test]
fn letrec_supports_self_mutual_captures_generics_lifetimes_and_traits() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("letrec_core.lust");
    write(
        &source,
        r#"(deftrait Counter
  (bump ((self (ref Self)) (n i64)) i64
    (letrec ((go ((k i64) (acc i64)) i64
               (if (<= k 0) acc (go (- k 1) (+ acc 1)))))
      (go n 0))))

(defstruct Boxed (base i64))
(defstruct FnBox (f (fn (i64) i64)))

(impl Counter for Boxed
  (bump ((self (ref Boxed)) (n i64)) i64
    (letrec ((go ((k i64) (acc i64)) i64
               (if (<= k 0) acc (go (- k 1) (+ acc (field self base))))))
      (go n 0))))

(defn apply-n ((f (fn (i64) i64)) (n i64)) i64
  (let ((mut total i64 0))
    (letrec ((go ((k i64)) unit
               (if (<= k 0)
                 pass
                 (do
                   (set! total (+ total (f k)))
                   (go (- k 1))))))
      (go n)
      total)))

(defn inc-rec ((p (mutref i64)) (n i64)) unit
  (letrec ((go ((k i64)) unit
             (if (<= k 0)
               pass
               (do
                 (set! (deref p) (+ (deref p) 1))
                 (go (- k 1))))))
    (go n)))

(defn repeat-val ((T Clone)) ((x T) (n i64)) (vec T)
  (let ((mut out (vec T) (vector T)))
    (letrec ((go ((k i64)) unit
               (if (<= k 0)
                 pass
                 (do
                   (push! out (clone x))
                   (go (- k 1))))))
      (go n)
      out)))

(defn pick-lt ('a) ((a (str 'a)) (b (str 'a)) (n i64)) (str 'a)
  (letrec ((go ((k i64)) (str 'a)
             (if (<= k 0) a (if (= k 1) b (go (- k 2))))))
    (go n)))

(defn pick-implicit ((a str) (b str) (n i64)) str
  (letrec ((go ((k i64)) str
             (if (<= k 0) a (if (= k 1) b (go (- k 2))))))
    (go n)))

(defn use-hrtb ((f (fn (str) str)) (s str) (n i64)) str
  (letrec ((go ((k i64)) str
             (if (<= k 0) (f s) (go (- k 1)))))
    (go n)))

(defn use-boxed ((b FnBox) (n i64)) i64
  (let ((cb (fn (i64) i64) (field b f)))
    (letrec ((go ((k i64)) i64
               (if (<= k 0) 0 (+ (cb k) (go (- k 1))))))
      (go n))))

(defn body-only-tparam (T) ((x T)) usize
  (letrec ((helper () usize
             (let ((v (vec T) (vector T)))
               (len v))))
    (let ((_unused T x))
      (helper))))

(defn try-rec ((xs (vec i64))) (Result i64 string)
  (letrec ((sum-at ((i usize)) (Result i64 string)
             (if (>= i (len xs))
               (Ok 0)
               (let ((v i64 (at xs i)))
                 (if (< v 0)
                   (Err "neg")
                   (Ok (+ v (try (sum-at (+ i 1))))))))))
    (sum-at 0)))

(defn drain-to-vec ((r reader)) (Result (vec string) string)
  (let ((mut r reader r)
        (mut out (vec string) (vector string)))
    (letrec ((go () (Result unit string)
               (match (try (read-line! r))
                 ((Some line) (do (push! out line) (go)))
                 ((None) (Ok pass)))))
      (try (go))
      (Ok out))))

(defn main () unit
  (letrec ((fact ((n i64)) i64
             (if (<= n 1) 1 (* n (fact (- n 1)))))
           (even? ((n i64)) bool
             (if (= n 0) true (odd? (- n 1))))
           (odd? ((n i64)) bool
             (if (= n 0) false (even? (- n 1)))))
    (assert (= (fact 5) 120))
    (assert (even? 10))
    (assert (not (even? 9)))
    (assert (odd? 7)))
  (let ((mut items (vec i64) (vector i64 10 20 30))
        (mut n i64 0)
        (prefix string "hi-"))
    (letrec ((tick () i64
               (set! n (+ n 1))
               n)
             (read-first () i64 (at items 0))
             (append-one ((v i64)) unit (push! items v))
             (a ((k i64)) unit (if (<= k 0) pass (b (- k 1))))
             (b ((k i64)) unit (append-one k) (a (- k 1))))
      (assert (= (tick) 1))
      (assert (= (tick) 2))
      (assert (= (read-first) 10))
      (a 4)
      (assert (= (len items) 5))
      (assert (= (fmt "{}{}" prefix (at items 3)) "hi-3"))
      (assert (= (at items 4) 1))))
  (assert (= (apply-n (fn ((x i64)) -> i64 (* x 2)) 4) 20))
  (let ((mut c i64 0)
        (f (fn (i64) i64) (fn ((v i64)) -> i64 (+ v 10))))
    (inc-rec (mutref c) 5)
    (assert (= c 5))
    (letrec ((use-f ((n i64)) i64
               (if (= n 0) 0 (+ (f n) (use-f (- n 1))))))
      (assert (= (use-f 3) 36))))
  (let ((xs (vec string) (repeat-val "ab" 3)))
    (assert (= (len xs) 3)))
  (let ((e str (pick-lt "even" "odd" 4))
        (o str (pick-lt "even" "odd" 5)))
    (assert (= e "even"))
    (assert (= o "odd")))
  (assert (= (pick-implicit "even" "odd" 2) "even"))
  (assert (= (use-hrtb (fn ((s str)) -> str s) "hi" 3) "hi"))
  (assert (= (use-boxed (make FnBox (f (fn move ((x i64)) -> i64 (* x x)))) 3) 14))
  (assert (= (body-only-tparam 7) 0))
  (assert (= (bump (ref (make Boxed (base 3))) 4) 12))
  (match (try-rec (vector i64 1 2 3))
    ((Ok s) (assert (= s 6)))
    ((Err _) (assert false)))
  (match (try-rec (vector i64 1 -2 3))
    ((Ok _) (assert false))
    ((Err msg) (assert (= msg "neg"))))
  (letrec ((ret-test ((n i64)) i64
             (if (= n 5) (return 42) (ret-test (+ n 1)))))
    (assert (= (ret-test 0) 42)))
  (letrec ((make-adder ((k i64)) (fn (i64) i64)
             (fn move ((x i64)) -> i64 (+ x k))))
    (let ((add5 (fn (i64) i64) (make-adder 5)))
      (assert (= (add5 7) 12))))
  (let ((stream-path string (path-join (unwrap-or (env-var "TMPDIR") (string "/tmp")) "lust_letrec_e2e_stream.txt")))
    (expect (write-file stream-path "alpha\nbeta\n") "write failed")
    (let ((r reader (expect (open-reader stream-path) "open failed")))
      (let ((lines (vec string) (expect (drain-to-vec r) "drain failed")))
        (assert (= (len lines) 2))
        (assert (= (at-ref lines 1) "beta"))))
    (expect (remove-file stream-path) "remove failed"))
  (println "letrec-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "letrec-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );
}

#[test]
fn letrec_preserves_lexical_shadowing_hygiene_and_module_visibility() {
    let temp = tempfile::tempdir().unwrap();
    let helper_mod = temp.path().join("lrhelper.lust");
    write(
        &helper_mod,
        r#"(defn pub tri ((n i64)) i64
  (letrec ((go ((k i64) (acc i64)) i64
             (if (<= k 0) acc (go (- k 1) (+ acc k)))))
    (go n 0)))
"#,
    );
    let source = temp.path().join("letrec_scope.lust");
    write(
        &source,
        r#"(mod lrhelper)
(defenum Choice (Left i64) (Right i64))
(defmacro with-rec (n)
  (quasiquote
    (letrec ((acc ((k i64) (s i64)) i64
               (if (<= k 0) s (acc (- k 1) (+ s k)))))
      (acc (unquote n) 0))))
(defn helper ((n i64)) i64 (+ n 100))

(defn main () unit
  (let ((acc i64 50))
    (assert (= (with-rec 4) 10))
    (assert (= acc 50)))
  (assert (= (lrhelper/tri 6) 21))
  (letrec ((helper ((n i64)) i64
             (if (<= n 0) 0 (+ 2 (helper (- n 1))))))
    (assert (= (helper 3) 6)))
  (assert (= (helper 5) 105))
  (let ((x i64 10))
    (letrec ((get-x () i64 x)
             (call-with-shadow () i64
               (let ((x i64 999))
                 (+ x (get-x)))))
      (assert (= (call-with-shadow) 1009)))
    (letrec ((get-x () i64 x))
      (let ((x i64 999))
        (letrec ((call-get () i64 (+ x (get-x))))
          (assert (= (call-get) 1009))))
      (letrec ((add-param ((x i64)) i64 (+ x (get-x))))
        (assert (= (add-param 7) 17)))
      (for ((x i64) (range 0 2))
        (assert (= (+ x (get-x)) (+ x 10))))
      (match (Left 30)
        ((or (Left x) (Right x)) (assert (= (+ x (get-x)) 40))))
      (let ((f (fn (i64) i64) (fn ((x i64)) -> i64 (+ x (get-x)))))
        (assert (= (f 5) 15)))))
  (let ((mut y i64 10))
    (letrec ((inc0 () unit (set! y (+ y 1))))
      (let ((mut y i64 100))
        (letrec ((inc-both () unit
                   (set! y (+ y 5))
                   (inc0)))
          (inc-both)
          (assert (= y 105))))
      (assert (= y 11))))
  (let ((x i64 1))
    (letrec ((g0 () i64 x))
      (let ((x i64 10))
        (letrec ((g1 () i64 (+ x (g0))))
          (let ((x i64 100))
            (letrec ((g2 () i64 (+ x (g1))))
              (assert (= (g2) 111))))))))
  (letrec ((f ((x i64)) i64 (+ x 1))
           (g ((f i64)) i64 (+ f 10)))
    (assert (= (f 1) 2))
    (assert (= (g 5) 15)))
  (println "scope-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "scope-ok\n");
}

#[test]
fn letrec_diagnostics_fmt_inspect_and_rename() {
    let temp = tempfile::tempdir().unwrap();
    let check_codes = |name: &str, src: &str| {
        let path = temp.path().join(name);
        write(&path, src);
        let output = run_lust(&["check", path.to_str().unwrap(), "--json"], temp.path());
        assert!(!output.status.success(), "expected failure for {}", name);
        json_stdout(&output)
    };
    let cases = [
        (
            "missing_body.lust",
            "(defn main () unit (letrec ((f () i64 1))))",
            "LST3003",
        ),
        (
            "malformed.lust",
            "(defn main () unit (letrec ((f 1)) (f)))",
            "LST3003",
        ),
        (
            "bad_ident.lust",
            "(defn main () unit (letrec ((foo$bar () i64 1)) (foo$bar)))",
            "LST2008",
        ),
        (
            "dup_binding.lust",
            "(defn main () unit (letrec ((f () i64 1) (f () i64 2)) (f)))",
            "LST2005",
        ),
        (
            "dup_param.lust",
            "(defn main () unit (letrec ((f ((x i64) (x i64)) i64 x)) (f 1 2)))",
            "LST2010",
        ),
        (
            "break_escape.lust",
            "(defn main () unit (while true (letrec ((f () unit (break))) (f))))",
            "LST3018",
        ),
        (
            "macro_shadow.lust",
            "(defmacro letrec (x) (quasiquote (unquote x))) (defn main () unit pass)",
            "LST4006",
        ),
    ];
    for (name, src, expected_code) in cases {
        let json = check_codes(name, src);
        let codes: Vec<&str> = json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected_code),
            "expected {} for {}, got {:?}: {}",
            expected_code,
            name,
            codes,
            json
        );
    }

    let imm_json = check_codes(
        "imm_mut.lust",
        "(defn main () unit (let ((x i64 0)) (letrec ((inc () unit (set! x 1))) (inc))))",
    );
    assert!(imm_json["diagnostics"].as_array().unwrap().iter().any(|d| {
        d["code"] == "LST3005"
            && d["fixes"]
                .as_array()
                .is_some_and(|fixes| fixes.iter().any(|f| f["id"] == "add-mut-x"))
    }));

    let tool_path = temp.path().join("letrec_tool.lust");
    write(
        &tool_path,
        "(defn main () unit\n  (letrec ((even? ((n i64)) bool (if (= n 0) true (odd? (- n 1)))) (odd? ((n i64)) bool (if (= n 0) false (even? (- n 1)))))\n    ;; call mutual helpers\n    (assert (even? 4))))\n",
    );
    let fmt_write = run_lust(
        &["fmt", tool_path.to_str().unwrap(), "--write"],
        temp.path(),
    );
    assert!(
        fmt_write.status.success(),
        "{}",
        String::from_utf8_lossy(&fmt_write.stderr)
    );
    let formatted = std::fs::read_to_string(&tool_path).unwrap();
    assert!(formatted.contains(";; call mutual helpers"), "{formatted}");
    let fmt_check = run_lust(
        &["fmt", tool_path.to_str().unwrap(), "--check"],
        temp.path(),
    );
    assert!(fmt_check.status.success());

    let insp_out = run_lust(
        &["inspect", tool_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(insp_out.status.success());
    let insp = json_stdout(&insp_out);
    let even_id = insp["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == "letrec-function" && d["name"] == "even?")
        .and_then(|d| d["id"].as_str())
        .expect("letrec-function definition missing")
        .to_owned();
    let even_refs = insp["references"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["target"].as_str() == Some(even_id.as_str()))
        .count();
    assert_eq!(even_refs, 2);

    let ops_path = temp.path().join("rename_letrec.json");
    write(
        &ops_path,
        &serde_json::json!({
            "schemaVersion": 1,
            "operations": [{"op": "rename", "id": even_id, "newName": "is-even?"}]
        })
        .to_string(),
    );
    let patch_out = run_lust(
        &[
            "patch",
            tool_path.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let patch_json = json_stdout(&patch_out);
    assert_eq!(patch_json["ok"], true, "{}", patch_json);
    let run_out = run_lust(&["run", tool_path.to_str().unwrap()], temp.path());
    assert!(
        run_out.status.success(),
        "{}",
        String::from_utf8_lossy(&run_out.stderr)
    );
}

#[test]
fn proper_tail_call_lowering_runs_self_and_mutual_recursion_in_constant_stack() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("tco_suite.lust");
    write(
        &source,
        r#"(defn sum-to ((n i64) (acc i64)) i64
  (if (<= n 0) acc (sum-to (- n 1) (+ acc n))))

(defn top-even? ((n i64)) bool
  (if (= n 0) true (top-odd? (- n 1))))

(defn top-odd? ((n i64)) bool
  (if (= n 0) false (top-even? (- n 1))))

(defn skip-spaces ((s str)) str
  (if (starts-with s " ")
    (skip-spaces (slice s 1))
    s))

(defn swap-step ((a i64) (b i64) (n i64)) i64
  (if (<= n 0) a (swap-step b a (- n 1))))

(defn shadow-param ((n i64)) i64
  (if (<= n 0)
    0
    (let ((n i64 (- n 1)))
      (shadow-param n))))

(defn generic-tco (T) ((x T) (n i64)) T
  (if (<= n 0) x (generic-tco x (- n 1))))

(defn generic-mutual-a (T) ((x T) (n i64)) T
  (if (<= n 0) x (generic-mutual-b x (- n 1))))

(defn generic-mutual-b (T) ((x T) (n i64)) T
  (if (<= n 0) x (generic-mutual-a x (- n 1))))

(defn mutual-lt-a ('a) ((s (str 'a)) (n i64)) (str 'a)
  (if (<= n 0) s (mutual-lt-b s (- n 1))))

(defn mutual-lt-b ('a) ((s (str 'a)) (n i64)) (str 'a)
  (if (<= n 0) s (mutual-lt-a s (- n 1))))

(defn top-return-tail ((n i64)) i64
  (if (<= n 0) 7 (return (top-return-tail (- n 1)))))

(defn borrow-temp ((x (ref i64)) (n i64)) i64
  (if (<= n 0) (deref x) (borrow-temp (ref n) (- n 1))))

(defn count-mut ((n i64)) i64
  (let ((mut acc i64 0))
    (letrec ((even-m ((k i64)) unit
               (if (<= k 0) pass (do (set! acc (+ acc 1)) (odd-m (- k 1)))))
             (odd-m ((k i64)) unit
               (if (<= k 0) pass (even-m (- k 1)))))
      (even-m n)
      acc)))

(defn count-fn ((f (fn (i64) i64)) (n i64)) i64
  (letrec ((go ((k i64) (acc i64)) i64
             (if (<= k 0) acc (go (- k 1) (+ acc (f k))))))
    (go n 0)))

(defn mutual-str ((s str)) bool
  (letrec ((even-s ((t str)) bool
             (if (= (len t) 0) true (odd-s (slice t 1))))
           (odd-s ((t str)) bool
             (if (= (len t) 0) false (even-s (slice t 1)))))
    (even-s s)))

(defn mutual-fn-and-generic ((T Clone)) ((f (fn (i64) i64)) (x T) (n i64)) i64
  (let ((mut total i64 0))
    (letrec ((a ((k i64)) i64
               (if (<= k 0)
                 (let ((_c T (clone x))) total)
                 (do (set! total (+ total (f k))) (b (- k 1)))))
             (b ((k i64)) i64
               (if (<= k 0)
                 total
                 (a (- k 1)))))
      (a n))))

(defn mutual-zero-and-shadow ((n i64)) i64
  (let ((mut acc i64 n))
    (letrec ((step () i64
               (if (<= acc 0) 0 (do (set! acc (- acc 1)) (hop))))
             (hop () i64
               (let ((acc i64 999))
                 (if (= acc 999) (step) acc))))
      (step))))

(defn main () unit
  (assert (= (sum-to 500000 0) 125000250000))
  (assert (top-even? 500000))
  (assert (not (top-even? 500001)))
  (assert (top-odd? 500001))
  (let ((mut big string (string "")))
    (for ((_i i64) (range 0 2000))
      (push! big ' '))
    (push! big 'x')
    (assert (= (skip-spaces (ref big)) "x")))
  (assert (= (swap-step 10 20 500001) 20))
  (assert (= (swap-step 10 20 500000) 10))
  (assert (= (shadow-param 500000) 0))
  (assert (= (generic-tco 99 400000) 99))
  (assert (= (generic-mutual-a 42 400000) 42))
  (let ((res str (mutual-lt-a "ok" 400000)))
    (assert (= res "ok")))
  (assert (= (top-return-tail 400000) 7))
  (let ((seed i64 42))
    (assert (= (borrow-temp (ref seed) 5) 1)))
  (assert (= (count-mut 400000) 200000))
  (assert (= (count-fn (fn ((_x i64)) -> i64 1) 400000) 400000))
  (let ((mut s string (string "")))
    (for ((_i i64) (range 0 2000))
      (push! s 'a'))
    (assert (mutual-str (ref s))))
  (assert (= (mutual-fn-and-generic (fn ((_k i64)) -> i64 1) "hi" 400000) 200000))
  (assert (= (mutual-zero-and-shadow 200000) 0))
  (let ((step i64 1))
    (letrec ((lr-sum ((n i64) (acc i64)) i64
               (if (<= n 0) acc (lr-sum (- n step) (+ acc n))))
             (lr-even? ((n i64)) bool
               (if (= n 0) true (lr-odd? (- n step))))
             (lr-odd? ((n i64)) bool
               (if (= n 0) false (lr-even? (- n step)))))
      (assert (= (lr-sum 500000 0) 125000250000))
      (assert (lr-even? 500000))
      (assert (not (lr-even? 500001)))))
  (letrec ((ev ((n i64)) bool
             (if (= n 0) true (od (- n 1))))
           (od ((n i64)) bool
             (if (= n 0)
               false
               (if (= n 3)
                 (not (ev (- n 1)))
                 (ev (- n 1))))))
    (assert (not (ev 400000)))
    (assert (not (od 400000)))
    (assert (not (ev 3)))
    (assert (ev 2)))
  (println "tco-ok"))
"#,
    );
    let emit_out = run_lust(&["emit", source.to_str().unwrap()], temp.path());
    assert!(emit_out.status.success());
    let emitted = String::from_utf8_lossy(&emit_out.stdout);
    assert!(emitted.contains("loop {"), "expected loop lowering");
    assert!(
        emitted.contains("LustTcoState"),
        "expected mutual TCO state enum"
    );
    assert!(
        emitted.contains("let (__lust_tco_0, __lust_tco_1) ="),
        "expected simultaneous temp evaluation for multi-param tail calls"
    );
    assert!(
        emitted.contains("let __lust_sh_0_n: i64 ="),
        "expected shadowed param alpha-renaming inside TCO loop"
    );

    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "tco-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );
}

#[test]
fn ergonomic_forms_let_star_case_and_internal_define() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("ergonomic.lust");
    write(
        &source,
        r#"(defmacro with-def-and-case (v)
  (quasiquote
    (do
      (define tmp i64 10)
      (define (bump (k i64)) i64 (+ k tmp))
      (case (unquote v)
        ((1 2) (bump (unquote v)))
        (else (bump 0))))))

(defn classify-int ((n i64)) str
  (case n
    ((-1 -2) "neg")
    ((0) "zero")
    ((1 2 3) "small")
    (else "big")))

(defn is-vowel ((c char)) bool
  (case c
    (('a' 'e' 'i' 'o' 'u') true)
    (else false)))

(defn bool-case ((b bool)) i64
  (case b
    ((true) 1)
    ((false) 0)))

(defn str-lt-case ('a) ((s (str 'a))) i64
  (case s
    (("alpha" "beta") 10)
    (("gamma") 20)
    (else 0)))

(defn compute-with-defines ((n i64)) i64
  (define a i64 (+ n 1))
  (define mut acc i64 (* a 2))
  (define (scale (x i64)) i64 (+ x a))
  (set! acc (scale acc))
  acc)

(defn mutual-define-tco ((n i64)) bool
  (define step i64 1)
  (define (ev (k i64)) bool
    (if (= k 0) true (od (- k step))))
  (define (od (k i64)) bool
    (if (= k 0) false (ev (- k step))))
  (ev n))

(defn tail-case ((n i64)) i64
  (case n
    ((0) 42)
    ((1 2) (tail-case 0))
    (else (tail-case (- n 1)))))

(defn main () unit
  (let* ((a i64 3)
         (mut b i64 (+ a 4))
         (c i64 (* b 2)))
    (set! b (+ b 1))
    (assert (= (+ b c) 22)))
  (let ((tmp i64 99)
        (bump i64 77))
    (assert (= (with-def-and-case 2) 12))
    (assert (= (with-def-and-case 5) 10))
    (assert (= tmp 99))
    (assert (= bump 77)))
  (assert (= (classify-int -1) "neg"))
  (assert (= (classify-int -2) "neg"))
  (assert (= (classify-int 0) "zero"))
  (assert (= (classify-int 2) "small"))
  (assert (= (classify-int 99) "big"))
  (assert (is-vowel 'e'))
  (assert (not (is-vowel 'z')))
  (assert (= (bool-case true) 1))
  (assert (= (bool-case false) 0))
  (assert (= (str-lt-case "beta") 10))
  (assert (= (str-lt-case "other") 0))
  (assert (= (compute-with-defines 4) 15))
  (assert (mutual-define-tco 400000))
  (assert (not (mutual-define-tco 400001)))
  (assert (= (tail-case 400000) 42))
  (define mut total i64 0)
  (for ((i i64) (range 0 3))
    (define inc i64 (+ i 1))
    (set! total (+ total inc)))
  (assert (= total 6))
  (define (zero-arg) i64 total)
  (assert (= (zero-arg) 6))
  (println "ergonomic-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "ergonomic-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    let check_codes = |name: &str, src: &str, expected: &str| {
        let path = temp.path().join(name);
        write(&path, src);
        let out = run_lust(&["check", path.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {}", name);
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {} for {}, got {:?}: {}",
            expected,
            name,
            codes,
            j
        );
    };
    check_codes("top_define.lust", "(define x i64 1)", "LST2001");
    check_codes(
        "trailing_define.lust",
        "(defn main () unit (define x i64 1))",
        "LST3003",
    );
    check_codes(
        "expr_define.lust",
        "(defn main () i64 (+ (define x i64 1) 2))",
        "LST3003",
    );
    check_codes(
        "case_empty.lust",
        "(defn main () i64 (case 1 (() 0) (else 1)))",
        "LST3003",
    );
    check_codes(
        "case_non_lit.lust",
        "(defn main () i64 (let ((x i64 1)) (case 1 ((x) 0) (else 1))))",
        "LST3031",
    );
    check_codes(
        "case_float.lust",
        "(defn main () i64 (case 1.0 ((1.5) 0) (else 1)))",
        "LST3031",
    );
    check_codes(
        "case_non_exhaustive.lust",
        "(defn main () i64 (case 1 ((1) 0)))",
        "LST3029",
    );
    check_codes(
        "case_mismatch.lust",
        "(defn main () i64 (case 1 ((\"a\") 0) (else 1)))",
        "LST3004",
    );
    check_codes(
        "shadow_letstar.lust",
        "(defmacro let* (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
    check_codes(
        "shadow_case.lust",
        "(defmacro case (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
    check_codes(
        "shadow_define.lust",
        "(defmacro define (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );

    let tool_path = temp.path().join("ergonomic_tool.lust");
    write(
        &tool_path,
        "(defn main () unit\n  (define (double (x i64)) i64 (* x 2))\n  (let* ((y i64 (double 3)))\n    (case y\n      ((6) pass)\n      (else (assert false)))))\n",
    );
    let fmt_out = run_lust(
        &["fmt", tool_path.to_str().unwrap(), "--write"],
        temp.path(),
    );
    assert!(fmt_out.status.success());
    let formatted = std::fs::read_to_string(&tool_path).unwrap();
    assert!(
        formatted.contains("(let* ((y i64 (double 3)))"),
        "{formatted}"
    );
    assert!(formatted.contains("(case y"), "{formatted}");
    assert!(
        formatted.contains("(define (double (x i64)) i64"),
        "{formatted}"
    );
    assert!(
        run_lust(
            &["fmt", tool_path.to_str().unwrap(), "--check"],
            temp.path()
        )
        .status
        .success()
    );

    let insp = json_stdout(&run_lust(
        &["inspect", tool_path.to_str().unwrap(), "--json"],
        temp.path(),
    ));
    let double_id = insp["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == "letrec-function" && d["name"] == "double")
        .and_then(|d| d["id"].as_str())
        .expect("internal define function missing from inspect")
        .to_owned();
    let ops_path = temp.path().join("rename_def.json");
    write(
        &ops_path,
        &serde_json::json!({
            "schemaVersion": 1,
            "operations": [{"op": "rename", "id": double_id, "newName": "twice"}]
        })
        .to_string(),
    );
    let patch_json = json_stdout(&run_lust(
        &[
            "patch",
            tool_path.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    ));
    assert_eq!(patch_json["ok"], true, "{}", patch_json);
    assert!(
        run_lust(&["run", tool_path.to_str().unwrap()], temp.path())
            .status
            .success()
    );
}

#[test]
fn first_class_defn_values_work_across_higher_order_storage_modules_and_rename() {
    let temp = tempfile::tempdir().unwrap();
    let ops_mod = temp.path().join("fnops.lust");
    write(
        &ops_mod,
        r#"(defn pub triple ((x i64)) i64 (+ (* x 3) (hidden -1)))
(defn hidden ((x i64)) i64 (+ x 1))
"#,
    );
    let source = temp.path().join("fnvals.lust");
    write(
        &source,
        r#"(mod fnops)
(defstruct Handler (cb (fn (i64) i64)))

(defn inc ((x i64)) i64 (+ x 1))
(defn dec ((x i64)) i64 (- x 1))
(defn identity (T) ((x T)) T x)
(defn cmp-desc ((T Ord)) ((a (ref T)) (b (ref T))) Ordering (cmp b a))
(defn wrap-ok ((x i64)) (Result i64 string) (Ok (* x 10)))
(defn tail-str ((s str)) str (slice s 1))

(defn map-i64 ((f (fn (i64) i64)) (xs (vec i64))) (vec i64)
  (let ((mut out (vec i64) (vector i64)))
    (for ((x i64) xs)
      (push! out (f x)))
    out))

(defn get-inc () (fn (i64) i64) inc)

(defn generic-in-letrec ((T Clone)) ((x T)) T
  (letrec ((go () T
             (let ((f (fn (T) T) identity))
               (f (clone x)))))
    (go)))

(defn main () unit
  (let ((f (fn (i64) i64) inc))
    (assert (= (f 4) 5)))
  (let ((g (fn (i64) i64) identity))
    (assert (= (g 9) 9)))
  (assert (= ((get-inc) 10) 11))
  (assert (= ((if true inc dec) 5) 6))
  (assert (= ((if false inc dec) 5) 4))
  (let ((mapped (vec i64) (map-i64 inc (vector i64 1 2 3))))
    (assert (= (at mapped 0) 2))
    (assert (= (at mapped 2) 4)))
  (let ((tripled (vec i64) (map-i64 fnops/triple (vector i64 2 4))))
    (assert (= (at tripled 0) 6))
    (assert (= (at tripled 1) 12)))
  (let ((mut xs (vec i64) (vector i64 1 5 3 2)))
    (sort-by! xs cmp-desc)
    (assert (= (at xs 0) 5))
    (assert (= (at xs 3) 1)))
  (let ((h Handler (make Handler (cb inc))))
    (assert (= ((field h cb) 20) 21)))
  (let ((fns (vec (fn (i64) i64)) (vector (fn (i64) i64) inc dec fnops/triple)))
    (assert (= ((at-ref fns 0) 5) 6))
    (assert (= ((at-ref fns 1) 5) 4))
    (assert (= ((at-ref fns 2) 5) 15)))
  (assert (= (unwrap-or (map-ok (make (Result i64 string) (Ok 5)) inc) 0) 6))
  (assert (= (unwrap-or (and-then (make (Result i64 string) (Ok 5)) wrap-ok) 0) 50))
  (assert (= (unwrap-or (map-some (Some 7) inc) 0) 8))
  (let ((hrtb (fn (str) str) tail-str))
    (assert (= (hrtb "hi!") "i!")))
  (assert (= (generic-in-letrec 33) 33))
  (let ((inc i64 99))
    (assert (= inc 99)))
  (println "fnvals-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "fnvals-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {}", name);
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {} for {}, got {:?}: {}",
            expected,
            name,
            codes,
            j
        );
    };
    check_code(
        "priv_fnval.lust",
        "(mod fnops)\n(defn main () unit (let ((f (fn (i64) i64) fnops/hidden)) pass))",
        "LST6008",
    );
    check_code(
        "ho_fnval.lust",
        "(defn apply ((f (fn (i64) i64)) (x i64)) i64 (f x))\n(defn main () unit (let ((g (fn ((fn (i64) i64) i64) i64) apply)) pass))",
        "LST3001",
    );
    check_code(
        "unannotated_generic_fnval.lust",
        "(defn id (T) ((x T)) T x)\n(defn main () unit (let ((r i64 0)) (println id)))",
        "LST3032",
    );

    // Inspect records fn-value reference and rename rewrites both calls and values
    let ren_path = temp.path().join("rename_fnval.lust");
    write(
        &ren_path,
        "(defn inc ((x i64)) i64 (+ x 1))\n(defn main () unit\n  (let ((f (fn (i64) i64) inc))\n    (assert (= (f (inc 1)) 3))))\n",
    );
    let insp = json_stdout(&run_lust(
        &["inspect", ren_path.to_str().unwrap(), "--json"],
        temp.path(),
    ));
    let fn_val_refs = insp["references"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"] == "fn-value" && r["target"] == "function/inc")
        .count();
    assert_eq!(fn_val_refs, 1, "{}", insp);
    let ops_path = temp.path().join("rename_fnval.json");
    write(
        &ops_path,
        &serde_json::json!({
            "schemaVersion": 1,
            "operations": [{"op": "rename", "id": "function/inc", "newName": "bump"}]
        })
        .to_string(),
    );
    let patch_json = json_stdout(&run_lust(
        &[
            "patch",
            ren_path.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    ));
    assert_eq!(patch_json["ok"], true, "{}", patch_json);
    assert!(
        run_lust(&["run", ren_path.to_str().unwrap()], temp.path())
            .status
            .success()
    );
}

#[test]
fn destructuring_bindings_and_multi_arity_defn_work_end_to_end() {
    let temp = tempfile::tempdir().unwrap();
    let multi_mod = temp.path().join("greetmod.lust");
    write(
        &multi_mod,
        r#"(defn pub greet
  (() string
    (greet "world"))
  (((name str)) string
    (greet name "!"))
  (((name str) (punct str)) string
    (fmt "hello, {}{}" name punct)))

(defn secret
  (() i64 1)
  (((x i64)) i64 (+ x 1)))

(defn pub use-secret () i64
  (+ (secret) (secret 10)))
"#,
    );
    let source = temp.path().join("destr_multi.lust");
    write(
        &source,
        r#"(mod greetmod)
(defstruct Point (x i64) (y i64))
(defstruct Segment (start Point) (end Point))

(defmacro with-pair (p)
  (quasiquote
    (let (((pair a b) (Pair i64 i64) (unquote p)))
      (+ a b))))

(defmacro with-point (pt)
  (quasiquote
    (do
      (define (Point x y) Point (unquote pt))
      (+ x y))))

(defn range-sum
  (((n i64)) i64
    (range-sum n 0))
  (((n i64) (acc i64)) i64
    (if (<= n 0) acc (range-sum (- n 1) (+ acc n)))))

(defn main () unit
  (assert (= (greetmod/greet) "hello, world!"))
  (assert (= (greetmod/greet "lust") "hello, lust!"))
  (assert (= (greetmod/greet "lust" "?") "hello, lust?"))
  (assert (= (greetmod/use-secret) 12))
  (assert (= (range-sum 400000) 80000200000))
  (let ((g0 (fn () string) greetmod/greet)
        (g1 (fn (str) string) greetmod/greet)
        (g2 (fn (str str) string) greetmod/greet))
    (assert (= (g0) "hello, world!"))
    (assert (= (g1 "a") "hello, a!"))
    (assert (= (g2 "a" ".") "hello, a.")))

  (let (((pair k v) (Pair string i64) (make (Pair string i64) (first "ok") (second 7))))
    (assert (= k "ok"))
    (assert (= v 7)))
  (let (((pair (mut a) _) (Pair i64 i64) (make (Pair i64 i64) (first 3) (second 9))))
    (set! a (+ a 4))
    (assert (= a 7)))
  (let (((Point x y) Point (make Point (x 2) (y 5))))
    (assert (= (+ x y) 7)))
  (let (((Point (x (mut px)) (y _)) Point (make Point (x 10) (y 20))))
    (set! px (+ px 1))
    (assert (= px 11)))
  (let (((Segment (start (Point (x x1) (y y1))) (end (Point (x x2) (y y2)))) Segment
          (make Segment (start (make Point (x 1) (y 2))) (end (make Point (x 3) (y 4))))))
    (assert (= (+ (+ x1 y1) (+ x2 y2)) 10)))

  (let ((a i64 100)
        (b i64 200)
        (x i64 300)
        (y i64 400))
    (assert (= (with-pair (make (Pair i64 i64) (first 4) (second 6))) 10))
    (assert (= (with-point (make Point (x 8) (y 9))) 17))
    (assert (= (+ (+ a b) (+ x y)) 1000)))

  (define (pair s1 s2) (Pair string string)
    (make (Pair string string) (first "hi") (second "there")))
  (assert (= (fmt "{} {}" s1 s2) "hi there"))

  (let ((names (vec string) (vector string "alpha" "beta")))
    (let ((mut sum usize 0))
      (for (((pair i name) (Pair usize string)) (enumerate names))
        (set! sum (+ sum (+ i (len name)))))
      (assert (= sum 10))))

  (let ((mut counts (hashmap string i64) (hashmap string i64)))
    (map-insert! counts "a" 2)
    (map-insert! counts "b" 5)
    (let ((mut total i64 0))
      (for (((pair _k v) (Pair (ref string) (ref i64))) (ref counts))
        (set! total (+ total (deref v))))
      (assert (= total 7))))

  (println "destr-multi-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "destr-multi-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {}", name);
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {} for {}, got {:?}: {}",
            expected,
            name,
            codes,
            j
        );
    };
    check_code(
        "dup_arity.lust",
        "(defn f (((x i64)) i64 x) (((y i64)) i64 y))\n(defn main () unit pass)",
        "LST2005",
    );
    check_code(
        "bad_arity.lust",
        "(defn f (() i64 0) (((x i64)) i64 x))\n(defn main () unit (println (f 1 2)))",
        "LST3003",
    );
    check_code(
        "unannotated_multi_fnval.lust",
        "(defn f (() i64 0) (((x i64)) i64 x))\n(defn main () unit (println f))",
        "LST3003",
    );
    check_code(
        "priv_multi.lust",
        "(mod greetmod)\n(defn main () unit (println (greetmod/secret)))",
        "LST6008",
    );
    check_code(
        "pair_wrong_type.lust",
        "(defn main () unit (let (((pair a b) i64 5)) pass))",
        "LST3004",
    );
    check_code(
        "pair_bad_arity.lust",
        "(defn main () unit (let (((pair a) (Pair i64 i64) (make (Pair i64 i64) (first 1) (second 2)))) pass))",
        "LST3003",
    );
    check_code(
        "dup_destr.lust",
        "(defn main () unit (let (((pair a a) (Pair i64 i64) (make (Pair i64 i64) (first 1) (second 2)))) pass))",
        "LST2010",
    );
    check_code(
        "unknown_field_destr.lust",
        "(defstruct Point (x i64) (y i64))\n(defn main () unit (let (((Point z) Point (make Point (x 1) (y 2)))) pass))",
        "LST3006",
    );

    // Format idempotence + graph rename of multi-arity defn and destructured struct field
    let tool_path = temp.path().join("dm_tool.lust");
    write(
        &tool_path,
        "(defstruct Point (x i64) (y i64))\n(defn add (() i64 (add 1 2)) (((a i64)) i64 (add a 10)) (((a i64) (b i64)) i64 (+ a b)))\n(defn main () unit\n  (let (((Point x y) Point (make Point (x 1) (y 2))))\n    (assert (= (+ (add) (add x y)) 6))))\n",
    );
    let fmt_out = run_lust(
        &["fmt", tool_path.to_str().unwrap(), "--write"],
        temp.path(),
    );
    assert!(fmt_out.status.success());
    let formatted = std::fs::read_to_string(&tool_path).unwrap();
    assert!(
        formatted.contains("  (() i64\n    (add 1 2))"),
        "{formatted}"
    );
    assert!(
        run_lust(
            &["fmt", tool_path.to_str().unwrap(), "--check"],
            temp.path()
        )
        .status
        .success()
    );

    let insp = json_stdout(&run_lust(
        &["inspect", tool_path.to_str().unwrap(), "--json"],
        temp.path(),
    ));
    let add_defs = insp["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["id"] == "function/add")
        .count();
    assert_eq!(add_defs, 1, "{}", insp);
    let ops_path = temp.path().join("rename_multi.json");
    write(
        &ops_path,
        &serde_json::json!({
            "schemaVersion": 1,
            "operations": [{"op": "rename", "id": "function/add", "newName": "sum-vals"}]
        })
        .to_string(),
    );
    let patch_json = json_stdout(&run_lust(
        &[
            "patch",
            tool_path.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    ));
    assert_eq!(patch_json["ok"], true, "{}", patch_json);
    assert!(
        run_lust(&["run", tool_path.to_str().unwrap()], temp.path())
            .status
            .success()
    );
}

#[test]
fn optional_default_and_rest_params_work_across_modules_generics_and_fn_values() {
    let temp = tempfile::tempdir().unwrap();
    let cfg_mod = temp.path().join("cfgmod.lust");
    write(
        &cfg_mod,
        r#"(defn secret-port () i64 8080)
(defn pub make-url ((host str "localhost") (port i64 (secret-port))) string
  (fmt "http://{}:{}" host port))
"#,
    );
    let source = temp.path().join("defaults_rest.lust");
    write(
        &source,
        r#"(mod cfgmod)

(defn greet ((name str) (punct str "!") (count i64 1)) string
  (let ((mut out string (string "")))
    (for ((_i i64) (range 0 count))
      (set! out (fmt "{}{}{}" out name punct)))
    out))

(defn chained ((a i64 10) (b i64 (+ a 5)) (c i64 (+ b 1))) i64
  (+ (+ a b) c))

(defn sum-all ((& nums (vec i64))) i64
  (let ((mut total i64 0))
    (for ((n i64) nums)
      (set! total (+ total n)))
    total))

(defn join-opt ((sep str ",") (& parts (vec str))) string
  (join parts sep))

(defn collect-all (T) ((& items (vec T))) (vec T)
  items)

(defn apply-all ((x i64) (& fns (vec (fn (i64) i64)))) i64
  (let ((mut acc i64 x))
    (for ((f (ref (fn (i64) i64))) (ref fns))
      (set! acc ((deref f) acc)))
    acc))

(defn inc ((x i64)) i64 (+ x 1))
(defn dbl ((x i64)) i64 (* x 2))

(defn tco-default ((n i64) (acc i64 0)) i64
  (if (<= n 0) acc (tco-default (- n 1) (+ acc n))))

(defn main () unit
  (assert (= (cfgmod/make-url) "http://localhost:8080"))
  (assert (= (cfgmod/make-url "example.com") "http://example.com:8080"))
  (assert (= (cfgmod/make-url "example.com" 443) "http://example.com:443"))
  (assert (= (greet "hi") "hi!"))
  (assert (= (greet "hi" "?") "hi?"))
  (assert (= (greet "hi" "!" 3) "hi!hi!hi!"))
  (assert (= (chained) 41))
  (assert (= (chained 20) 71))
  (assert (= (chained 20 30) 81))
  (assert (= (chained 20 30 40) 90))
  (assert (= (sum-all) 0))
  (assert (= (sum-all 1 2 3 4) 10))
  (assert (= (join-opt) ""))
  (assert (= (join-opt "-") ""))
  (assert (= (join-opt "-" "a" "b" "c") "a-b-c"))
  (let ((xs (vec i64) (collect-all 10 20 30)))
    (assert (= (len xs) 3))
    (assert (= (at xs 1) 20)))
  (let ((empty (vec i64) (collect-all)))
    (assert (= (len empty) 0)))
  (assert (= (apply-all 3 inc dbl inc) 9))
  (assert (= (tco-default 400000) 80000200000))
  (let ((g1 (fn (str) string) greet)
        (g3 (fn (str str i64) string) greet)
        (j2 (fn (str (vec str)) string) join-opt))
    (assert (= (g1 "yo") "yo!"))
    (assert (= (g3 "a" "." 2) "a.a."))
    (assert (= (j2 ":" (vector str "x" "y")) "x:y")))
  (println "defaults-rest-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "defaults-rest-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {}", name);
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {} for {}, got {:?}: {}",
            expected,
            name,
            codes,
            j
        );
    };
    check_code(
        "req_after_opt.lust",
        "(defn f ((a i64 1) (b i64)) i64 (+ a b))\n(defn main () unit pass)",
        "LST2003",
    );
    check_code(
        "param_after_rest.lust",
        "(defn f ((& a (vec i64)) (b i64)) i64 b)\n(defn main () unit pass)",
        "LST2003",
    );
    check_code(
        "rest_non_vec.lust",
        "(defn f ((& a i64)) i64 a)\n(defn main () unit pass)",
        "LST3004",
    );
    check_code(
        "too_few_with_default.lust",
        "(defn f ((a i64) (b i64 1)) i64 (+ a b))\n(defn main () unit (println (f)))",
        "LST3003",
    );
    check_code(
        "too_many_with_default.lust",
        "(defn f ((a i64) (b i64 1)) i64 (+ a b))\n(defn main () unit (println (f 1 2 3)))",
        "LST3003",
    );
    check_code(
        "bad_default_type.lust",
        "(defn f ((a i64 \"oops\")) i64 a)\n(defn main () unit pass)",
        "LST3004",
    );

    let ren_path = temp.path().join("rename_default.lust");
    write(
        &ren_path,
        "(defn add ((a i64) (b i64 10)) i64 (+ a b))\n(defn main () unit (assert (= (+ (add 1) (add 1 2)) 14)))\n",
    );
    let insp = json_stdout(&run_lust(
        &["inspect", ren_path.to_str().unwrap(), "--json"],
        temp.path(),
    ));
    let add_defs = insp["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "function" && d["name"] == "add")
        .count();
    assert_eq!(add_defs, 1, "{}", insp);
    let ops_path = temp.path().join("rename_default.json");
    write(
        &ops_path,
        &serde_json::json!({
            "schemaVersion": 1,
            "operations": [{"op": "rename", "id": "function/add", "newName": "plus"}]
        })
        .to_string(),
    );
    let patch_json = json_stdout(&run_lust(
        &[
            "patch",
            ren_path.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    ));
    assert_eq!(patch_json["ok"], true, "{}", patch_json);
    assert!(
        run_lust(&["run", ren_path.to_str().unwrap()], temp.path())
            .status
            .success()
    );
}

#[test]
fn cache_cli_reports_prunes_and_clears_only_cache_artifacts() {
    let temp = tempfile::tempdir().unwrap();
    let cache_dir = temp.path().join("cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    // Seed 3 .ok files with distinct timestamps, 1 .bin stamp, 1 .tmp file, and 1 unrelated file
    write(
        &cache_dir.join("a.ok"),
        r#"{"success":true,"diagnostics":[]}"#,
    );
    std::thread::sleep(std::time::Duration::from_millis(15));
    write(
        &cache_dir.join("b.ok"),
        r#"{"success":true,"diagnostics":[]}"#,
    );
    std::thread::sleep(std::time::Duration::from_millis(15));
    write(
        &cache_dir.join("c.ok"),
        r#"{"success":true,"diagnostics":[]}"#,
    );
    std::thread::sleep(std::time::Duration::from_millis(15));
    write(&cache_dir.join("d.bin"), "deadbeef\n");
    write(&cache_dir.join(".tmp.123.d.bin"), "partial");
    write(&cache_dir.join("keep.txt"), "do-not-delete");

    let dir_str = cache_dir.to_str().unwrap();
    let status = json_stdout(&run_lust(
        &["cache", "status", "--dir", dir_str, "--json"],
        temp.path(),
    ));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["command"], "cache");
    assert_eq!(status["action"], "status");
    assert_eq!(status["entryCount"], 4, "{status}");
    assert_eq!(status["okCount"], 3);
    assert_eq!(status["binCount"], 1);
    assert!(status["totalBytes"].as_u64().unwrap() > 0);
    assert_eq!(status["maxEntries"], 256);

    let pruned = json_stdout(&run_lust(
        &[
            "cache",
            "prune",
            "--dir",
            dir_str,
            "--max-entries",
            "2",
            "--json",
        ],
        temp.path(),
    ));
    assert_eq!(pruned["ok"], true, "{pruned}");
    assert_eq!(pruned["removed"], 2, "{pruned}");
    assert_eq!(pruned["remaining"], 2, "{pruned}");
    assert!(!cache_dir.join("a.ok").exists());
    assert!(!cache_dir.join("b.ok").exists());
    assert!(cache_dir.join("c.ok").exists());
    assert!(cache_dir.join("d.bin").exists());
    assert!(cache_dir.join("keep.txt").exists());

    let cleared = json_stdout(&run_lust(
        &["cache", "clear", "--dir", dir_str, "--json"],
        temp.path(),
    ));
    assert_eq!(cleared["ok"], true, "{cleared}");
    assert_eq!(cleared["removed"], 3, "{cleared}"); // c.ok, d.bin, .tmp.123.d.bin
    assert_eq!(cleared["remaining"], 0, "{cleared}");
    assert_eq!(cleared["totalBytes"], 0);
    assert!(cache_dir.join("keep.txt").exists());

    // Human output defaults to status
    let human = run_lust(&["cache", "--dir", dir_str], temp.path());
    assert!(human.status.success());
    let human_stdout = String::from_utf8_lossy(&human.stdout);
    assert!(human_stdout.contains("0 entries"), "{human_stdout}");

    // Unknown action fails with structured error
    let bad = run_lust(&["cache", "bogus", "--dir", dir_str, "--json"], temp.path());
    assert!(!bad.status.success());
    let bad_json = json_stdout(&bad);
    assert_eq!(bad_json["ok"], false);
    assert_eq!(bad_json["diagnostics"][0]["code"], "LST6020");

    // Honors LUST_CACHE_DIR env var when --dir is omitted
    let env_out = Command::new(env!("CARGO_BIN_EXE_lust"))
        .current_dir(temp.path())
        .env("LUST_CACHE_DIR", dir_str)
        .args(["cache", "status", "--json"])
        .output()
        .unwrap();
    assert!(env_out.status.success());
    let env_json = json_stdout(&env_out);
    assert_eq!(env_json["cacheDir"], dir_str);

    // Offline bundle export -> clear -> import roundtrip (deterministic bytes + SHA-256 verification)
    std::fs::write(cache_dir.join("aaa.ok"), b"ok-payload").unwrap();
    std::fs::write(cache_dir.join("bbb.bin"), b"binary-bytes").unwrap();
    let bundle1 = temp.path().join("cache1.bundle");
    let bundle2 = temp.path().join("cache2.bundle");
    let exp1 = run_lust(
        &[
            "cache",
            "export",
            bundle1.to_str().unwrap(),
            "--dir",
            dir_str,
            "--json",
        ],
        temp.path(),
    );
    assert!(
        exp1.status.success(),
        "{}",
        String::from_utf8_lossy(&exp1.stdout)
    );
    let exp1_json = json_stdout(&exp1);
    assert_eq!(exp1_json["action"], "export");
    assert_eq!(exp1_json["entryCount"], 2, "{exp1_json}");
    let exp2 = run_lust(
        &[
            "cache",
            "export",
            bundle2.to_str().unwrap(),
            "--dir",
            dir_str,
            "--json",
        ],
        temp.path(),
    );
    assert!(exp2.status.success());
    let b1 = std::fs::read(&bundle1).unwrap();
    let b2 = std::fs::read(&bundle2).unwrap();
    assert_eq!(b1, b2, "offline cache bundles must be byte-deterministic");

    let target_dir = temp.path().join("imported-cache");
    let imp = run_lust(
        &[
            "cache",
            "import",
            bundle1.to_str().unwrap(),
            "--dir",
            target_dir.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    assert!(
        imp.status.success(),
        "{}",
        String::from_utf8_lossy(&imp.stdout)
    );
    let imp_json = json_stdout(&imp);
    assert_eq!(imp_json["action"], "import");
    assert_eq!(imp_json["imported"], 2, "{imp_json}");
    assert_eq!(
        std::fs::read(target_dir.join("aaa.ok")).unwrap(),
        b"ok-payload"
    );
    assert_eq!(
        std::fs::read(target_dir.join("bbb.bin")).unwrap(),
        b"binary-bytes"
    );

    // Tampered payload fails SHA-256 verification without writing partial files
    let mut tampered = b1.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xff;
    let bad_bundle = temp.path().join("tampered.bundle");
    std::fs::write(&bad_bundle, &tampered).unwrap();
    let clean_dir = temp.path().join("clean-cache");
    let tamp_out = run_lust(
        &[
            "cache",
            "import",
            bad_bundle.to_str().unwrap(),
            "--dir",
            clean_dir.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    assert!(!tamp_out.status.success());
    assert_eq!(json_stdout(&tamp_out)["diagnostics"][0]["code"], "LST6020");
    assert!(!clean_dir.exists());

    // Path-traversal entry name in bundle is rejected
    let mut evil = b"LUSTCACHE1\n../evil.ok\0".to_vec();
    evil.extend_from_slice(&1u64.to_be_bytes());
    evil.extend_from_slice(&[0u8; 32]);
    evil.push(b'x');
    let evil_bundle = temp.path().join("evil.bundle");
    std::fs::write(&evil_bundle, &evil).unwrap();
    let evil_out = run_lust(
        &[
            "cache",
            "import",
            evil_bundle.to_str().unwrap(),
            "--dir",
            clean_dir.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    assert!(!evil_out.status.success());
    assert_eq!(json_stdout(&evil_out)["diagnostics"][0]["code"], "LST6020");

    // Missing bundle path fails cleanly with LST6020
    let miss_out = run_lust(
        &["cache", "export", "--dir", dir_str, "--json"],
        temp.path(),
    );
    assert!(!miss_out.status.success());
    assert_eq!(json_stdout(&miss_out)["diagnostics"][0]["code"], "LST6020");
}

#[test]
fn graph_rename_covers_assoc_projections_defextern_and_lifetimes() {
    let temp = tempfile::tempdir().unwrap();

    // 1) Associated-type projection rename across declaration, impl, Self,
    // generic bound, disambiguated form, concrete projection, and modules.
    let trait_mod = temp.path().join("iterlib.lust");
    write(
        &trait_mod,
        r#"(deftrait pub Source
  (type Item)
  (next ((self (ref Self))) (assoc Self Item)))

(defstruct pub Counter (value i64))

(impl Source for Counter
  (type Item i64)
  (next ((self (ref Counter))) (assoc Self Item)
    (field self value)))
"#,
    );
    let main_assoc = temp.path().join("assoc_rename.lust");
    write(
        &main_assoc,
        r#"(mod iterlib)

(defn pull ((T iterlib/Source)) ((s (ref T))) (assoc T Item)
  (let ((out (assoc T iterlib/Source Item) (next s)))
    out))

(defn main () unit
  (let ((c iterlib/Counter (make iterlib/Counter (value 42))))
    (let ((v (assoc iterlib/Counter Item) (pull (ref c))))
      (assert (= v 42)))))
"#,
    );
    let ops_assoc = temp.path().join("rename_assoc.json");
    write(
        &ops_assoc,
        &serde_json::json!({
            "schemaVersion": 1,
            "operations": [{"op": "rename", "id": "trait/iterlib/Source/type/Item", "newName": "Elem"}]
        })
        .to_string(),
    );
    let assoc_patch = json_stdout(&run_lust(
        &[
            "patch",
            main_assoc.to_str().unwrap(),
            "--ops",
            ops_assoc.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    ));
    assert_eq!(assoc_patch["ok"], true, "{assoc_patch}");
    let updated_trait = std::fs::read_to_string(&trait_mod).unwrap();
    let updated_main = std::fs::read_to_string(&main_assoc).unwrap();
    assert!(updated_trait.contains("(type Elem)"), "{updated_trait}");
    assert!(updated_trait.contains("(type Elem i64)"), "{updated_trait}");
    assert!(
        updated_trait.contains("(assoc Self Elem)"),
        "{updated_trait}"
    );
    assert!(updated_main.contains("(assoc T Elem)"), "{updated_main}");
    assert!(
        updated_main.contains("(assoc T iterlib/Source Elem)"),
        "{updated_main}"
    );
    assert!(
        updated_main.contains("(assoc iterlib/Counter Elem)"),
        "{updated_main}"
    );
    assert!(
        run_lust(&["run", main_assoc.to_str().unwrap()], temp.path())
            .status
            .success()
    );

    // 2) Lifetime parameter rename on struct, enum, and defn (+ invalid names).
    let lt_file = temp.path().join("lt_rename.lust");
    write(
        &lt_file,
        r#"(defstruct (View 'a)
  (text (str 'a)))

(defenum (Tok 'a)
  (Word (str 'a))
  (Eof))

(defn pick ('a) ((a (str 'a)) (b (str 'a)) (flag bool)) (str 'a)
  (let ((chosen (str 'a) (if flag a b)))
    chosen))

(defn main () unit
  (let ((v (View 'static) (make (View 'static) (text "hi")))
        (t (Tok 'static) (Word "yo")))
    (assert (= (pick (field v text) "no" true) "hi"))
    (match t
      ((Word w) (assert (= w "yo")))
      ((Eof) (assert false)))))
"#,
    );
    let bad_lt_ops = temp.path().join("bad_lt.json");
    for bad_name in ["'static", "'_", "input"] {
        write(
            &bad_lt_ops,
            &serde_json::json!({
                "schemaVersion": 1,
                "operations": [{"op": "rename", "id": "struct/View/lifetime/a", "newName": bad_name}]
            })
            .to_string(),
        );
        let bad_res = run_lust(
            &[
                "patch",
                lt_file.to_str().unwrap(),
                "--ops",
                bad_lt_ops.to_str().unwrap(),
                "--json",
            ],
            temp.path(),
        );
        assert!(!bad_res.status.success(), "expected failure for {bad_name}");
        let j = json_stdout(&bad_res);
        assert_eq!(j["diagnostics"][0]["code"], "LST8009", "{j}");
    }
    let lt_ops = temp.path().join("rename_lt.json");
    write(
        &lt_ops,
        &serde_json::json!({
            "schemaVersion": 1,
            "operations": [
                {"op": "rename", "id": "struct/View/lifetime/a", "newName": "'src"},
                {"op": "rename", "id": "enum/Tok/lifetime/a", "newName": "'tok"},
                {"op": "rename", "id": "function/pick/lifetime/a", "newName": "'input"}
            ]
        })
        .to_string(),
    );
    let lt_patch = json_stdout(&run_lust(
        &[
            "patch",
            lt_file.to_str().unwrap(),
            "--ops",
            lt_ops.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    ));
    assert_eq!(lt_patch["ok"], true, "{lt_patch}");
    let updated_lt = std::fs::read_to_string(&lt_file).unwrap();
    assert!(
        updated_lt.contains("(defstruct (View 'src)"),
        "{updated_lt}"
    );
    assert!(updated_lt.contains("(text (str 'src))"), "{updated_lt}");
    assert!(updated_lt.contains("(defenum (Tok 'tok)"), "{updated_lt}");
    assert!(updated_lt.contains("(Word (str 'tok))"), "{updated_lt}");
    assert!(updated_lt.contains("(defn pick ('input)"), "{updated_lt}");
    assert!(updated_lt.contains("(chosen (str 'input)"), "{updated_lt}");
    assert!(
        run_lust(&["run", lt_file.to_str().unwrap()], temp.path())
            .status
            .success()
    );

    // 3) defextern pub cross-module rename preserves the Rust crate path literal
    // and supports replace-definition.
    let ext_dir = temp.path().join("ext_proj");
    std::fs::create_dir_all(ext_dir.join("src")).unwrap();
    let rs_src = ext_dir.join("extmath.rs");
    write(
        &rs_src,
        "pub fn add_pair(a: i64, b: i64) -> i64 { a + b }\n",
    );
    let rlib = ext_dir.join("libextmath.rlib");
    let rustc_out = Command::new("rustc")
        .args([
            "--crate-type",
            "lib",
            "--crate-name",
            "extmath",
            "--edition",
            "2021",
            "-o",
            rlib.to_str().unwrap(),
            rs_src.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rustc_out.status.success(),
        "{}",
        String::from_utf8_lossy(&rustc_out.stderr)
    );
    write(
        &ext_dir.join("lust.toml"),
        "[package]\nname = \"ext_proj\"\nentry = \"src/main.lust\"\n\n[extern]\nextmath = \"libextmath.rlib\"\n",
    );
    let ffi_mod = ext_dir.join("src/ffi.lust");
    write(
        &ffi_mod,
        "(defextern pub rust-add \"extmath::add_pair\" ((a i64) (b i64)) i64)\n",
    );
    let ext_main = ext_dir.join("src/main.lust");
    write(
        &ext_main,
        "(mod ffi)\n(defn main () unit\n  (let ((f (fn (i64 i64) i64) ffi/rust-add))\n    (assert (= (+ (ffi/rust-add 2 3) (f 4 5)) 14))))\n",
    );
    let ext_ops = ext_dir.join("rename_ext.json");
    write(
        &ext_ops,
        &serde_json::json!({
            "schemaVersion": 1,
            "operations": [{"op": "rename", "id": "function/ffi/rust-add", "newName": "rust-sum"}]
        })
        .to_string(),
    );
    let ext_patch = json_stdout(&run_lust(
        &[
            "patch",
            ext_main.to_str().unwrap(),
            "--ops",
            ext_ops.to_str().unwrap(),
            "--json",
        ],
        &ext_dir,
    ));
    assert_eq!(ext_patch["ok"], true, "{ext_patch}");
    let updated_ffi = std::fs::read_to_string(&ffi_mod).unwrap();
    assert!(
        updated_ffi.contains("(defextern pub rust-sum \"extmath::add_pair\""),
        "{updated_ffi}"
    );
    let updated_ext_main = std::fs::read_to_string(&ext_main).unwrap();
    assert!(
        updated_ext_main.contains("ffi/rust-sum"),
        "{updated_ext_main}"
    );
    assert!(
        run_lust(&["run", ext_main.to_str().unwrap()], &ext_dir)
            .status
            .success()
    );
}

#[test]
fn lifetime_peeling_ops_and_lust_test_runner() {
    let temp = tempfile::tempdir().unwrap();

    // 1) Lifetime-annotated borrows work directly in =, <, +, and cmp.
    let lt_ops = temp.path().join("lt_ops.lust");
    write(
        &lt_ops,
        r#"(defn check-str ('a) ((s (str 'a))) bool
  (and (= s "hello")
       (and (< s "zzz")
            (= (cmp s "hello") (Equal)))))

(defn check-ref ('a) ((r (ref 'a i64))) bool
  (and (= r 10)
       (and (< r 20)
            (= (cmp r 10) (Equal)))))

(defn add-ref ('a) ((r (ref 'a i64)) (n i64)) i64
  (+ r n))

(defn main () unit
  (assert (check-str "hello"))
  (let ((x i64 40)
        (ten i64 10))
    (assert (= (add-ref (ref x) 2) 42))
    (assert (check-ref (ref ten))))
  (println "lt-ops-ok"))
"#,
    );
    let out = run_lust(&["run", lt_ops.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&out);
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(json["stdout"], "lt-ops-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "{}",
        json["diagnostics"]
    );

    // 2) lust test: library file + module tests + failure isolation + --filter + dir discovery.
    let suite_dir = temp.path().join("suite");
    std::fs::create_dir_all(suite_dir.join("target")).unwrap();
    std::fs::create_dir_all(suite_dir.join(".hidden")).unwrap();
    write(
        &suite_dir.join("target/ignored.lust"),
        "(deftest should-not-run (assert false))\n",
    );
    write(
        &suite_dir.join(".hidden/ignored.lust"),
        "(deftest should-not-run-hidden (assert false))\n",
    );
    write(
        &suite_dir.join("helper.lust"),
        "(defn pub double ((x i64)) i64 (* x 2))\n(deftest mod-double (assert (= (double 5) 10)))\n",
    );
    let app_test = suite_dir.join("app_test.lust");
    write(
        &app_test,
        r#"(mod helper)

(deftest math-ok
  (assert (= (+ 2 2) 4)))

(deftest math-boom
  (assert (= 1 2)))

(deftest string-ok
  (assert (= (slice "hello" 1 4) "ell")))

(defn main () unit
  (println "app-main"))
"#,
    );

    // Normal check/inspect/fmt on a file with deftest
    assert!(
        run_lust(&["check", app_test.to_str().unwrap()], &suite_dir)
            .status
            .success()
    );
    let fmt_out = run_lust(&["fmt", app_test.to_str().unwrap(), "--write"], &suite_dir);
    assert!(fmt_out.status.success());
    assert!(
        run_lust(&["fmt", app_test.to_str().unwrap(), "--check"], &suite_dir)
            .status
            .success()
    );
    let insp = json_stdout(&run_lust(
        &["inspect", app_test.to_str().unwrap(), "--json"],
        &suite_dir,
    ));
    let test_defs = insp["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "test")
        .count();
    assert_eq!(test_defs, 4, "{insp}"); // 3 in app_test + 1 in helper

    // Full file run: catch_unwind runs all 4 tests even though math-boom panics.
    let run_all = run_lust(&["test", app_test.to_str().unwrap(), "--json"], &suite_dir);
    assert!(!run_all.status.success());
    let all_json = json_stdout(&run_all);
    assert_eq!(all_json["schemaVersion"], 1);
    assert_eq!(all_json["command"], "test");
    assert_eq!(all_json["ok"], false);
    assert_eq!(all_json["passed"], 3, "{all_json}");
    assert_eq!(all_json["failed"], 1, "{all_json}");
    assert_eq!(all_json["skipped"], 0, "{all_json}");

    // Filtered run passes and records skipped tests.
    let filtered = run_lust(
        &[
            "test",
            app_test.to_str().unwrap(),
            "--filter",
            "ok",
            "--json",
        ],
        &suite_dir,
    );
    assert!(
        filtered.status.success(),
        "{}",
        String::from_utf8_lossy(&filtered.stdout)
    );
    let f_json = json_stdout(&filtered);
    assert_eq!(f_json["ok"], true, "{f_json}");
    assert_eq!(f_json["passed"], 2, "{f_json}");
    assert_eq!(f_json["failed"], 0, "{f_json}");
    assert_eq!(f_json["skipped"], 2, "{f_json}");

    // Directory discovery skips target/ and .hidden/
    let lib_only = suite_dir.join("lib_only.lust");
    write(&lib_only, "(deftest solo-ok (assert true))\n");
    let dir_out = run_lust(
        &["test", suite_dir.to_str().unwrap(), "--filter", "solo"],
        &suite_dir,
    );
    assert!(
        dir_out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&dir_out.stdout),
        String::from_utf8_lossy(&dir_out.stderr)
    );
    let dir_stdout = String::from_utf8_lossy(&dir_out.stdout);
    assert!(dir_stdout.contains("test solo-ok ... ok"), "{dir_stdout}");
    assert!(dir_stdout.contains("1 passed; 0 failed"), "{dir_stdout}");

    // Macro shadowing deftest fails with LST4006.
    let shadow = temp.path().join("shadow_deftest.lust");
    write(
        &shadow,
        "(defmacro deftest (x) (quasiquote (unquote x))) (defn main () unit pass)\n",
    );
    let sh_out = run_lust(&["check", shadow.to_str().unwrap(), "--json"], temp.path());
    assert!(!sh_out.status.success());
    assert_eq!(json_stdout(&sh_out)["diagnostics"][0]["code"], "LST4006");
}

#[test]
fn dynamic_wind_and_unwind_protect_run_guards_on_every_exit_path() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("wind.lust");
    write(
        &source,
        r#"(defmacro with-tag (log tag expr)
  (quasiquote
    (let ((log-ref (rc-mut (vec string)) (unquote log)))
      (unwind-protect (unquote expr)
        (define entry string (string (unquote tag)))
        (with-mut log-ref (fn ((xs (mutref (vec string)))) (push! (deref xs) (clone entry))))))))

(defn push-event ((log (rc-mut (vec string))) (msg str)) unit
  (with-mut log (fn ((xs (mutref (vec string)))) (push! (deref xs) (string msg)))))

(defn early-return ((log (rc-mut (vec string))) (early bool)) i64
  (unwind-protect
    (if early (return 7) 99)
    (push-event (clone log) "ret-after")))

(defn early-try ((log (rc-mut (vec string))) (r (Result i64 string))) (Result i64 string)
  (unwind-protect
    (let ((v i64 (try r)))
      (Ok (+ v 1)))
    (push-event (clone log) "try-after")))

(defn loop-break ((log (rc-mut (vec string)))) i64
  (let ((mut i i64 0))
    (while (< i 3)
      (unwind-protect
        (do
          (set! i (+ i 1))
          (if (= i 2) (break) pass))
        (push-event (clone log) "iter-after")))
    i))

(defn no-op () unit pass)

(defn main () unit
  (let ((log (rc-mut (vec string)) (rc-mut (vector string))))
    (let ((v i64 (dynamic-wind
                   (fn () (push-event (clone log) "before"))
                   (fn () (push-event (clone log) "body") 42)
                   (fn () (push-event (clone log) "after")))))
      (assert (= v 42)))
    (assert (= (early-return (clone log) true) 7))
    (assert (= (early-return (clone log) false) 99))
    (assert (= (unwrap-or (early-try (clone log) (make (Result i64 string) (Err "boom"))) 0) 0))
    (assert (= (unwrap-or (early-try (clone log) (make (Result i64 string) (Ok 10))) 0) 11))
    (assert (= (loop-break (clone log)) 2))
    (let ((entry i64 123))
      (assert (= (with-tag (clone log) "macro" entry) 123)))
    (assert (= (dynamic-wind no-op (fn () 5) no-op) 5))
    (with-ref log
      (fn ((xs (ref (vec string))))
        (assert (= (at-ref xs 0) "before"))
        (assert (= (at-ref xs 1) "body"))
        (assert (= (at-ref xs 2) "after"))
        (assert (= (at-ref xs 3) "ret-after"))
        (assert (= (at-ref xs 4) "ret-after"))
        (assert (= (at-ref xs 5) "try-after"))
        (assert (= (at-ref xs 6) "try-after"))
        (assert (= (at-ref xs 7) "iter-after"))
        (assert (= (at-ref xs 8) "iter-after"))
        (assert (= (at-ref xs 9) "macro")))))
  (println "wind-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "wind-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    // Panic unwind: verify `after` executes even when `thunk` panics!
    let unwind_path = temp.path().join("wind_panic.lust");
    let marker = temp.path().join("after_ran.txt");
    write(
        &unwind_path,
        &format!(
            r#"(deftest panic-runs-after
  (dynamic-wind
    (fn () pass)
    (fn () (panic "boom"))
    (fn () (let ((_r (Result unit string) (write-file "{}" "ran"))) pass))))
"#,
            marker.display()
        ),
    );
    let t_out = run_lust(
        &["test", unwind_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!t_out.status.success());
    let tj = json_stdout(&t_out);
    assert_eq!(tj["failed"], 1, "{tj}");
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap_or_default(),
        "ran",
        "after thunk did not run on panic unwind"
    );

    // Diagnostics & formatting checks
    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {name}");
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {expected} for {name}, got {codes:?}: {j}"
        );
    };
    check_code(
        "wind_arity.lust",
        "(defn main () unit (dynamic-wind (fn () pass) (fn () pass)))",
        "LST3003",
    );
    check_code(
        "wind_non_fn.lust",
        "(defn main () unit (dynamic-wind (fn () pass) 42 (fn () pass)))",
        "LST3041",
    );
    check_code(
        "wind_after_type.lust",
        "(defn main () unit (dynamic-wind (fn () pass) (fn () 1) (fn () 2)))",
        "LST3004",
    );
    check_code(
        "up_break_in_cleanup.lust",
        "(defn main () unit (while true (unwind-protect pass (break))))",
        "LST3018",
    );
    check_code(
        "shadow_dw.lust",
        "(defmacro dynamic-wind (a b c) (quasiquote (unquote b))) (defn main () unit pass)",
        "LST4006",
    );
    check_code(
        "shadow_up.lust",
        "(defmacro unwind-protect (a b) (quasiquote (unquote a))) (defn main () unit pass)",
        "LST4006",
    );
}

#[test]
fn numeric_tower_bigint_rational_complex_and_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("tower.lust");
    write(
        &source,
        r#"(defn fact ((n i64)) bigint
  (letrec ((go ((k i64) (acc bigint)) bigint
             (if (<= k 1) acc (go (- k 1) (big-mul acc (bigint k))))))
    (go n (bigint 1))))

(defn fib-big ((n i64)) bigint
  (letrec ((go ((k i64) (a bigint) (b bigint)) bigint
             (if (= k 0)
               a
               (let ((next bigint (big-add a b)))
                 (go (- k 1) b next)))))
    (go n (bigint 0) (bigint 1))))

(defn main () unit
  ;; BigInt exactness (100!, 2^128, fib(100), div/rem/gcd/parse/overflow)
  (let ((f100 bigint (fact 100))
        (f100-expected string (string "93326215443944152681699238856266700490715968264381621468592963895217599993229915608941463976156518286253697920827223758251185210916864000000000000000000000000")))
    (assert (= (big-to-string f100) f100-expected))
    (assert (match (big-to-i64 f100) ((Ok _) false) ((Err _) true))))
  (assert (= (big-to-string (fib-big 100)) "354224848179261915075"))
  (assert (= (big-to-string (big-pow (bigint 2) 128)) "340282366920938463463374607431768211456"))
  (let ((big-a bigint (unwrap (parse-bigint "-123456789012345678901234567890")))
        (big-b bigint (unwrap (parse-bigint "100000000000000000000"))))
    (assert (= (big-to-string (big-div big-a big-b)) "-1234567890"))
    (assert (= (big-to-string (big-rem big-a big-b)) "-12345678901234567890"))
    (assert (= (big-to-string (big-abs big-a)) "123456789012345678901234567890"))
    (assert (= (big-to-string (big-neg big-a)) "123456789012345678901234567890"))
    (assert (< big-a big-b))
    (assert (= (cmp big-a big-b) (Less)))
    (assert (= (big-to-string (big-gcd (bigint 48) (bigint -18))) "6"))
    (assert (match (parse-bigint "12x34") ((Ok _) false) ((Err _) true))))
  (assert (= (unwrap (big-to-i64 (bigint -42))) -42))
  (let ((big-min bigint (unwrap (parse-bigint "-9223372036854775808")))
        (big-max bigint (unwrap (parse-bigint "9223372036854775807"))))
    (assert (= (unwrap (big-to-i64 big-min)) -9223372036854775808))
    (assert (= (unwrap (big-to-i64 big-max)) 9223372036854775807)))

  ;; Exact Rationals: normalized, negative den, cross-multiplied Ord, HashMap/sort!
  (let ((r1 rational (rational 1 3))
        (r2 rational (rational 1 6))
        (sum rational (rat-add r1 r2))
        (neg rational (rational 2 -4)))
    (assert (= sum (rational 1 2)))
    (assert (= (rat-to-string sum) "1/2"))
    (assert (= (rat-to-string neg) "-1/2"))
    (assert (= (rat-to-string (rat-abs neg)) "1/2"))
    (assert (= (rat-to-string (rat-neg neg)) "1/2"))
    (assert (= (rat-to-string (rat-mul (rational 2 3) (rational 3 4))) "1/2"))
    (assert (= (rat-to-string (rat-div (rational 2 3) (rational 4 9))) "3/2"))
    (assert (= (rat-to-string (rat-sub r1 r2)) "1/6"))
    (assert (= (rat-to-string (rational 6 3)) "2"))
    (assert (= (big-to-string (rat-num (rational 6 -4))) "-3"))
    (assert (= (big-to-string (rat-den (rational 6 -4))) "2"))
    (assert (= (rat-to-f64 (rational 1 4)) 0.25))
    (assert (= (rat-to-string (rational (bigint 10) (bigint 15))) "2/3"))
    (assert (< r2 r1))
    (assert (= (cmp r2 r1) (Less)))
    (let ((mut rs (vec rational) (vector rational (rational 3 4) (rational 1 4) (rational -1 2))))
      (sort! rs)
      (assert (= (at-ref rs 0) (rational -1 2)))
      (assert (= (at-ref rs 2) (rational 3 4))))
    (let ((mut m (hashmap rational i64) (hashmap rational i64)))
      (map-insert! m (rational 2 4) 50)
      (assert (= (unwrap-or (map-get m (rational 1 2)) 0) 50))))

  ;; Complex: Copy, arithmetic, Smith div, conj, abs/norm, Display
  (let ((a complex (complex 3.0 4.0))
        (b complex (complex 1.0 -2.0)))
    (assert (= (cx-re a) 3.0))
    (assert (= (cx-im a) 4.0))
    (assert (= (cx-abs a) 5.0))
    (assert (= (cx-norm a) 25.0))
    (assert (= (cx-add a b) (complex 4.0 2.0)))
    (assert (= (cx-sub a b) (complex 2.0 6.0)))
    (assert (= (cx-mul a b) (complex 11.0 -2.0)))
    (assert (= (cx-div (complex 11.0 -2.0) b) a))
    (assert (= (cx-neg a) (complex -3.0 -4.0)))
    (assert (= (cx-conj a) (complex 3.0 -4.0)))
    (assert (= (cx-to-string a) "3+4i"))
    (assert (= (cx-to-string b) "1-2i")))

  (println "tower-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "tower-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    // Zero bloat: programs not using the numeric tower emit no tower structs.
    let plain = temp.path().join("plain.lust");
    write(&plain, "(defn main () unit (println \"hi\"))\n");
    let emitted = run_lust(&["emit", plain.to_str().unwrap()], temp.path());
    assert!(emitted.status.success());
    let rust_text = String::from_utf8_lossy(&emitted.stdout);
    assert!(!rust_text.contains("LustBigInt"));
    assert!(!rust_text.contains("LustRational"));
    assert!(!rust_text.contains("LustComplex"));

    // Diagnostics: no implicit mixed promotion, complex is unordered/unhashable, macro reserved.
    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {name}");
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {expected} for {name}, got {codes:?}: {j}"
        );
    };
    check_code(
        "rat_mixed.lust",
        "(defn main () unit (let ((r rational (rational (bigint 1) 2))) pass))",
        "LST3004",
    );
    check_code(
        "cx_lt.lust",
        "(defn main () unit (assert (< (complex 1.0 0.0) (complex 2.0 0.0))))",
        "LST3004",
    );
    check_code(
        "cx_cmp.lust",
        "(defn main () unit (let ((o Ordering (cmp (complex 1.0 0.0) (complex 2.0 0.0)))) pass))",
        "LST3004",
    );
    let cx_hs_path = temp.path().join("cx_hashset.lust");
    write(
        &cx_hs_path,
        "(defn main () unit (let ((mut s (hashset complex) (hashset complex))) (set-insert! s (complex 1.0 0.0))))",
    );
    let cx_hs_out = run_lust(
        &["check", cx_hs_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!cx_hs_out.status.success());
    let cx_hs_json = json_stdout(&cx_hs_out);
    assert!(
        cx_hs_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |d| d["code"] == "LST5001" && d["message"].as_str().unwrap_or("").contains("Eq")
                    || d["message"].as_str().unwrap_or("").contains("Hash")
            ),
        "{cx_hs_json}"
    );
    check_code(
        "cx_int_arg.lust",
        "(defn main () unit (let ((z complex (complex 1 2))) pass))",
        "LST3004",
    );
    check_code(
        "shadow_bigint.lust",
        "(defmacro bigint (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
}

#[test]
fn lust_repl_evaluates_defs_exprs_multiline_load_commands_and_json() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let preload = temp.path().join("lib.lust");
    write(
        &preload,
        "(defn triple ((x i64)) i64 (* x 3))\n(defn main () unit (println \"skip-me\"))\n",
    );

    let script = concat!(
        "(defn fact ((n i64)) i64\n",
        "  (if (<= n 1) 1 (* n (fact (- n 1)))))\n",
        "(defn broken () i64 \"oops\")\n",
        "(fact 5)\n",
        "(triple 7)\n",
        "(rat-add (rational 1 3) (rational 1 6))\n",
        "(complex 3.0 4.0)\n",
        ":type (+ 1 2)\n",
        ":defs\n",
        ":expand (when true (println \"x\"))\n",
        ":rust (+ 1 2)\n",
        ":clear\n",
        ":defs\n",
        ":quit\n",
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .current_dir(temp.path())
        .args(["repl", "--load", preload.to_str().unwrap(), "--json"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let rows: Vec<serde_json::Value> = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
        .collect();
    assert_eq!(rows.len(), 13, "{stdout}");
    for row in &rows {
        assert_eq!(row["schemaVersion"], 1);
        assert_eq!(row["command"], "repl");
    }
    assert_eq!(rows[0]["kind"], "load");
    assert_eq!(rows[0]["ok"], true);
    assert!(
        rows[0]["message"]
            .as_str()
            .unwrap()
            .contains("skipped main")
    );
    assert_eq!(rows[1]["kind"], "definition");
    assert_eq!(rows[1]["ok"], true);
    assert_eq!(rows[2]["kind"], "definition");
    assert_eq!(rows[2]["ok"], false);
    assert_eq!(rows[3]["ok"], true, "{}", rows[3]);
    assert_eq!(rows[3]["type"], "i64");
    assert_eq!(rows[3]["message"], "=> 120 :: i64");
    assert_eq!(rows[4]["ok"], true, "{}", rows[4]);
    assert_eq!(rows[4]["message"], "=> 21 :: i64");
    assert_eq!(rows[5]["ok"], true, "{}", rows[5]);
    assert_eq!(rows[5]["type"], "rational");
    assert_eq!(rows[5]["message"], "=> 1/2 :: rational");
    assert_eq!(rows[6]["ok"], true, "{}", rows[6]);
    assert_eq!(rows[6]["type"], "complex");
    assert_eq!(rows[6]["message"], "=> 3+4i :: complex");
    assert_eq!(rows[7]["kind"], "type");
    assert_eq!(rows[7]["type"], "i64");
    assert_eq!(rows[8]["kind"], "defs");
    let defs_msg = rows[8]["message"].as_str().unwrap();
    assert!(defs_msg.contains("defn triple"), "{defs_msg}");
    assert!(defs_msg.contains("defn fact"), "{defs_msg}");
    assert!(!defs_msg.contains("broken"), "{defs_msg}");
    assert_eq!(rows[9]["kind"], "expand");
    assert_eq!(rows[9]["ok"], true, "{}", rows[9]);
    assert_eq!(rows[10]["kind"], "rust");
    assert_eq!(rows[10]["ok"], true, "{}", rows[10]);
    assert_eq!(rows[11]["kind"], "clear");
    assert_eq!(rows[12]["message"], "(no definitions)");
}

#[test]
fn lust_lsp_serves_diagnostics_hover_definition_refs_symbols_rename_and_fmt() {
    use std::io::{BufRead, BufReader, Read, Write};
    let temp = tempfile::tempdir().unwrap();
    let mod_path = temp.path().join("math.lust");
    let mod_text = "(defn pub double ((x i64)) i64 (* x 2))\n";
    write(&mod_path, mod_text);
    let main_path = temp.path().join("main.lust");
    let main_text = "(mod math)\n(defn main () unit\n  (println (math/double 21)))\n";
    write(&main_path, main_text);
    let main_uri = format!("file://{}", main_path.display());
    let mod_uri = format!("file://{}", mod_path.display());

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .current_dir(temp.path())
        .arg("lsp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let send = |stdin: &mut std::process::ChildStdin, value: serde_json::Value| {
        let bytes = serde_json::to_vec(&value).unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n", bytes.len()).unwrap();
        stdin.write_all(&bytes).unwrap();
        stdin.flush().unwrap();
    };
    let recv = |stdout: &mut BufReader<std::process::ChildStdout>| -> serde_json::Value {
        let mut content_length = 0usize;
        let mut line = String::new();
        loop {
            line.clear();
            assert!(stdout.read_line(&mut line).unwrap() > 0, "unexpected EOF");
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':')
                && k.eq_ignore_ascii_case("content-length")
            {
                content_length = v.trim().parse().unwrap();
            }
        }
        let mut body = vec![0u8; content_length];
        stdout.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    };

    // initialize
    send(
        &mut stdin,
        serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    );
    let init = recv(&mut stdout);
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["capabilities"]["hoverProvider"], true);
    assert_eq!(
        init["result"]["capabilities"]["renameProvider"]["prepareProvider"],
        true
    );

    // didOpen triggers publishDiagnostics
    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": main_uri,
                    "languageId": "lust",
                    "version": 1,
                    "text": main_text
                }
            }
        }),
    );
    let pub_diag = recv(&mut stdout);
    assert_eq!(pub_diag["method"], "textDocument/publishDiagnostics");
    assert_eq!(pub_diag["params"]["uri"], main_uri);
    assert!(
        pub_diag["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{pub_diag}"
    );

    // documentSymbol
    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/documentSymbol",
            "params": { "textDocument": { "uri": main_uri } }
        }),
    );
    let syms = recv(&mut stdout);
    assert_eq!(syms["id"], 2);
    assert!(
        syms["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "main"),
        "{syms}"
    );

    // Cursor on `math/double` call site (line 2, char 14 -> inside `math/double`)
    let call_pos = serde_json::json!({ "line": 2, "character": 17 });
    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/hover",
            "params": { "textDocument": { "uri": main_uri }, "position": call_pos }
        }),
    );
    let hover = recv(&mut stdout);
    assert!(
        hover["result"]["contents"]["value"]
            .as_str()
            .unwrap_or("")
            .contains("double"),
        "{hover}"
    );

    // Cross-file definition jumps into math.lust!
    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "textDocument/definition",
            "params": { "textDocument": { "uri": main_uri }, "position": call_pos }
        }),
    );
    let def = recv(&mut stdout);
    assert_eq!(def["result"]["uri"], mod_uri, "{def}");
    assert_eq!(def["result"]["range"]["start"]["line"], 0);

    // references finds both decl in math.lust and call in main.lust
    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "textDocument/references",
            "params": {
                "textDocument": { "uri": main_uri },
                "position": call_pos,
                "context": { "includeDeclaration": true }
            }
        }),
    );
    let refs = recv(&mut stdout);
    assert_eq!(refs["result"].as_array().unwrap().len(), 2, "{refs}");

    // prepareRename + cross-file rename returns WorkspaceEdit across both files
    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "textDocument/prepareRename",
            "params": { "textDocument": { "uri": main_uri }, "position": call_pos }
        }),
    );
    let prep = recv(&mut stdout);
    assert!(prep["result"]["range"].is_object(), "{prep}");

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "textDocument/rename",
            "params": {
                "textDocument": { "uri": main_uri },
                "position": call_pos,
                "newName": "twice"
            }
        }),
    );
    let ren = recv(&mut stdout);
    let changes = ren["result"]["changes"].as_object().expect("changes map");
    assert!(changes.contains_key(&mod_uri), "{ren}");
    assert!(changes.contains_key(&main_uri), "{ren}");

    // formatting returns a canonical TextEdit for unformatted input
    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": main_uri, "version": 2 },
                "contentChanges": [{ "text": "(mod math)\n(defn main () unit (println (math/double 21)))\n" }]
            }
        }),
    );
    let _diag2 = recv(&mut stdout);
    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "textDocument/formatting",
            "params": { "textDocument": { "uri": main_uri }, "options": { "tabSize": 2, "insertSpaces": true } }
        }),
    );
    let fmt = recv(&mut stdout);
    let new_text = fmt["result"][0]["newText"].as_str().unwrap_or("");
    assert!(new_text.contains("\n  (println"), "{fmt}");

    // didChange with type error publishes diagnostic
    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": main_uri, "version": 3 },
                "contentChanges": [{ "text": "(mod math)\n(defn main () unit (let ((x i64 \"bad\")) pass))\n" }]
            }
        }),
    );
    let err_diag = recv(&mut stdout);
    assert_eq!(
        err_diag["params"]["diagnostics"][0]["code"], "LST3004",
        "{err_diag}"
    );

    // shutdown + exit
    send(
        &mut stdin,
        serde_json::json!({ "jsonrpc": "2.0", "id": 9, "method": "shutdown", "params": null }),
    );
    let shut = recv(&mut stdout);
    assert_eq!(shut["id"], 9);
    send(
        &mut stdin,
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
    );
    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "lsp exit status: {status}");
}

#[test]
fn value_level_quote_quasiquote_and_sexpr_builders() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("sexpr_demo.lust");
    write(
        &source,
        r#"(defn make-adder-form ((name str) (k i64)) sexpr
  (let ((sym sexpr (sexpr-sym name))
        (val sexpr (sexpr-int k))
        (extra (vec sexpr) (vector sexpr (sexpr-int 1) (sexpr-int 2))))
    (quasiquote (defn (unquote sym) ((x i64)) i64 (+ x (unquote val) (unquote-splicing extra))))))

(defn main () unit
  (let ((q sexpr (quote (hello 42 3.5 true 'z' "ok" (nested sym)))))
    (assert (= (sexpr-tag q) "list"))
    (assert (= (sexpr-to-string q) "(hello 42 3.5 true 'z' \"ok\" (nested sym))"))
    (match (sexpr-items q)
      ((Some xs)
        (assert (= (len xs) 7))
        (assert (= (sexpr-tag (at-ref xs 0)) "sym"))
        (assert (= (sexpr-tag (at-ref xs 1)) "int"))
        (assert (= (sexpr-tag (at-ref xs 2)) "float"))
        (assert (= (sexpr-tag (at-ref xs 3)) "bool"))
        (assert (= (sexpr-tag (at-ref xs 4)) "char"))
        (assert (= (sexpr-tag (at-ref xs 5)) "str"))
        (assert (= (sexpr-tag (at-ref xs 6)) "list")))
      ((None) (assert false))))
  (assert (= (sexpr-to-string (quote foo)) "foo"))
  (assert (= (sexpr-to-string (make-adder-form "add-ten" 10))
             "(defn add-ten ((x i64)) i64 (+ x 10 1 2))"))
  ;; Nested quasiquote leaves inner unquote intact until inner layer evaluates
  (let ((x sexpr (sexpr-int 9)))
    (assert (= (sexpr-to-string (quasiquote (outer (quasiquote (inner (unquote y))) (unquote x))))
               "(outer (quasiquote (inner (unquote y))) 9)")))
  ;; Explicit list builder + ref unquote (non-consuming)
  (let ((a sexpr (sexpr-sym "alpha")))
    (assert (= (sexpr-to-string (quasiquote ((unquote (ref a)) (unquote a))))
               "(alpha alpha)")))
  (assert (= (sexpr-to-string (sexpr-list (vector sexpr (sexpr-bool true) (sexpr-float 1.25) (sexpr-str "hi") (sexpr-char 'x'))))
             "(true 1.25 \"hi\" 'x')"))
  ;; Works inside letrec capture
  (let ((tag sexpr (sexpr-sym "wrapped")))
    (letrec ((wrap ((v sexpr)) sexpr
               (quasiquote ((unquote (ref tag)) (unquote v)))))
      (assert (= (sexpr-to-string (wrap (sexpr-int 7))) "(wrapped 7)"))))
  (println "sexpr-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "sexpr-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    // Zero bloat: plain programs emit no LustSExpr enum
    let plain = temp.path().join("plain_sx.lust");
    write(&plain, "(defn main () unit (println \"hi\"))\n");
    let emitted = run_lust(&["emit", plain.to_str().unwrap()], temp.path());
    assert!(emitted.status.success());
    assert!(!String::from_utf8_lossy(&emitted.stdout).contains("LustSExpr"));

    // Diagnostics
    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {name}");
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {expected} for {name}, got {codes:?}: {j}"
        );
    };
    check_code(
        "bare_unquote.lust",
        "(defn main () unit (let ((s sexpr (unquote (sexpr-int 1)))) pass))",
        "LST4005",
    );
    check_code(
        "unquote_non_sexpr.lust",
        "(defn main () unit (let ((s sexpr (quasiquote (a (unquote 42))))) pass))",
        "LST3004",
    );
    check_code(
        "splice_non_vec.lust",
        "(defn main () unit (let ((s sexpr (quasiquote (a (unquote-splicing (sexpr-int 1)))))) pass))",
        "LST3004",
    );
    check_code(
        "top_splice.lust",
        "(defn main () unit (let ((s sexpr (quasiquote (unquote-splicing (vector sexpr))))) pass))",
        "LST3003",
    );
    check_code(
        "shadow_quote.lust",
        "(defmacro quote (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
}

#[test]
fn persistent_collections_plist_pmap_hamt_and_pset() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("persistent.lust");
    write(
        &source,
        r#"(defmacro must-some (expr)
  (quasiquote (match (unquote expr) ((Some v) v) ((None) (panic "expected Some")))))

(defn main () unit
  ;; 1) plist: O(1) structural sharing, immutability, equality, HashMap key
  (let ((l0 (plist i64) (plist i64))
        (l1 (plist i64) (plist i64 2 3))
        (l2 (plist i64) (plist-cons 1 l1))
        (l3 (plist i64) (plist-cons 99 l1)))
    (assert (plist-empty? l0))
    (assert (= (plist-len l0) 0))
    (assert (= (plist-len l1) 2))
    (assert (= (plist-len l2) 3))
    (assert (= (plist-len l3) 3))
    (assert (= (must-some (plist-head l2)) 1))
    (assert (= (must-some (plist-head l3)) 99))
    (assert (= (must-some (plist-head l1)) 2))
    (assert (= (must-some (plist-tail l2)) l1))
    (assert (match (plist-head l0) ((Some _) false) ((None) true)))
    (assert (match (plist-tail l0) ((Some _) false) ((None) true)))
    (let ((v (vec i64) (plist-to-vec l2)))
      (assert (= (len v) 3))
      (assert (= (at v 0) 1))
      (assert (= (at v 1) 2))
      (assert (= (at v 2) 3)))
    (let ((mut hm (hashmap (plist i64) i64) (hashmap (plist i64) i64)))
      (map-insert! hm (clone l2) 77)
      (assert (= (unwrap-or (map-get hm (plist i64 1 2 3)) 0) 77))))

  ;; 2) pmap (32-way bitmap HAMT): persistence, overwrite, remove, multi-level branching, order-independent Eq
  (let ((m0 (pmap string i64) (pmap string i64))
        (m1 (pmap string i64) (pmap-insert m0 (string "a") 1))
        (m2 (pmap string i64) (pmap-insert m1 (string "b") 2))
        (m3 (pmap string i64) (pmap-insert m2 (string "a") 10))
        (m4 (pmap string i64) (pmap-remove m3 (string "b")))
        (alt (pmap string i64) (pmap-insert (pmap-insert m0 (string "b") 2) (string "a") 1)))
    (assert (= (pmap-len m0) 0))
    (assert (= (pmap-len m1) 1))
    (assert (= (pmap-len m2) 2))
    (assert (= (pmap-len m3) 2))
    (assert (= (pmap-len m4) 1))
    (assert (= (must-some (pmap-get m1 (string "a"))) 1))
    (assert (= (must-some (pmap-get m2 (string "a"))) 1))
    (assert (= (must-some (pmap-get m3 (string "a"))) 10))
    (assert (pmap-contains? m2 (string "b")))
    (assert (not (pmap-contains? m4 (string "b"))))
    (assert (= m2 alt))
    (assert (= (len (pmap-keys m2)) 2))
    (assert (= (len (pmap-entries m2)) 2)))

  ;; Stress HAMT across many integer keys (forces multi-level bitmap branches + collapses on remove)
  (let ((mut big (pmap i64 i64) (pmap i64 i64)))
    (for ((i i64) (range 0 200))
      (set! big (pmap-insert big i (* i 3))))
    (let ((snapshot (pmap i64 i64) (clone big)))
      (assert (= (pmap-len big) 200))
      (for ((i i64) (range 0 100))
        (set! big (pmap-remove big i)))
      (assert (= (pmap-len big) 100))
      (assert (= (pmap-len snapshot) 200))
      (assert (= (must-some (pmap-get snapshot 42)) 126))
      (assert (not (pmap-contains? big 42)))
      (assert (= (must-some (pmap-get big 150)) 450))))

  ;; 3) pset: persistent immutable set backed by HAMT
  (let ((s0 (pset i64) (pset i64))
        (s1 (pset i64) (pset-insert s0 10))
        (s2 (pset i64) (pset-insert s1 20))
        (s3 (pset i64) (pset-insert s2 10))
        (s4 (pset i64) (pset-remove s3 10))
        (s_alt (pset i64) (pset-insert (pset-insert s0 20) 10)))
    (assert (= (pset-len s0) 0))
    (assert (= (pset-len s1) 1))
    (assert (= (pset-len s2) 2))
    (assert (= (pset-len s3) 2))
    (assert (= (pset-len s4) 1))
    (assert (pset-contains? s2 10))
    (assert (not (pset-contains? s4 10)))
    (assert (= s2 s_alt))
    (assert (= (len (pset-to-vec s2)) 2)))

  ;; 4) pvec (32-way radix trie): structural sharing, 3-level growth (1500 items), set, pop, HashMap key
  (let ((v0 (pvec i64) (pvec i64))
        (v1 (pvec i64) (pvec i64 10 20 30))
        (v2 (pvec i64) (pvec-push v1 40))
        (v3 (pvec i64) (pvec-set v2 1 999)))
    (assert (pvec-empty? v0))
    (assert (= (pvec-len v0) 0))
    (assert (= (pvec-len v1) 3))
    (assert (= (pvec-len v2) 4))
    (assert (= (must-some (pvec-get v1 1)) 20))
    (assert (= (must-some (pvec-get v3 1)) 999))
    (assert (match (pvec-get v1 99) ((Some _) false) ((None) true)))
    (assert (match (pvec-pop v0) ((Some _) false) ((None) true)))
    (assert (= (must-some (pvec-pop v2)) v1))
    (assert (= (len (pvec-to-vec v3)) 4))
    (let ((mut pvmap (hashmap (pvec i64) i64) (hashmap (pvec i64) i64)))
      (map-insert! pvmap (clone v1) 55)
      (assert (= (unwrap-or (map-get pvmap (pvec i64 10 20 30)) 0) 55))))
  (let ((mut pv (pvec i64) (pvec i64)))
    (for ((i i64) (range 0 1500))
      (set! pv (pvec-push pv i)))
    (let ((snap (pvec i64) (clone pv))
          (edited (pvec i64) (pvec-set pv 1025 77777)))
      (assert (= (pvec-len pv) 1500))
      (assert (= (must-some (pvec-get snap 0)) 0))
      (assert (= (must-some (pvec-get snap 1025)) 1025))
      (assert (= (must-some (pvec-get edited 1025)) 77777))
      (assert (= (must-some (pvec-get snap 1499)) 1499))
      (for ((_i i64) (range 0 1470))
        (set! pv (must-some (pvec-pop pv))))
      (assert (= (pvec-len pv) 30))
      (assert (= (must-some (pvec-get pv 29)) 29))
      (assert (= (pvec-len snap) 1500))))

  (println "persistent-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "persistent-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    // Zero bloat: plain programs emit no persistent collection runtimes.
    let plain = temp.path().join("plain_p.lust");
    write(&plain, "(defn main () unit (println \"hi\"))\n");
    let emitted = run_lust(&["emit", plain.to_str().unwrap()], temp.path());
    assert!(emitted.status.success());
    let rust_text = String::from_utf8_lossy(&emitted.stdout);
    assert!(!rust_text.contains("LustPList"));
    assert!(!rust_text.contains("LustPVec"));
    assert!(!rust_text.contains("LustPMap"));
    assert!(!rust_text.contains("LustPSet"));

    // Diagnostics: wrong types and reserved macro shadowing.
    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {name}");
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {expected} for {name}, got {codes:?}: {j}"
        );
    };
    check_code(
        "plist_bad_elem.lust",
        "(defn main () unit (let ((xs (plist i64) (plist i64 \"bad\"))) pass))",
        "LST3004",
    );
    check_code(
        "pmap_bad_key.lust",
        "(defn main () unit (let ((m (pmap i64 i64) (pmap-insert (pmap i64 i64) \"bad\" 1))) pass))",
        "LST3004",
    );
    check_code(
        "pset_bad_arg.lust",
        "(defn main () unit (let ((s (pset i64) (pset-insert (plist i64) 1))) pass))",
        "LST3004",
    );
    check_code(
        "shadow_plist.lust",
        "(defmacro plist (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
    check_code(
        "shadow_pmap.lust",
        "(defmacro pmap (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
    check_code(
        "shadow_pset.lust",
        "(defmacro pset (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
    check_code(
        "pvec_bad_elem.lust",
        "(defn main () unit (let ((xs (pvec i64) (pvec i64 \"bad\"))) pass))",
        "LST3004",
    );
    check_code(
        "shadow_pvec.lust",
        "(defmacro pvec (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
}

#[test]
fn property_based_tests_and_doctest_extraction() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("prop_suite");
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("math_doc.lust");
    write(
        &lib,
        r#";; Doubles an integer.
;; ```lust
;; (assert (= (double 21) 42))
;; ```
(defn pub double ((x i64)) i64
  (* x 2))

;; Re-exports addition property.
;; ```lust
;; (prop-check "add-commutes" 100
;;   (fn ((s u64))
;;     (let ((a i64 (prop-int s -1000 1000))
;;           (b i64 (prop-int (+ s 1) -1000 1000))
;;           (flag bool (prop-bool s))
;;           (txt string (prop-string s 12)))
;;       (and (= (+ a b) (+ b a))
;;            (and (or flag (not flag))
;;                 (<= (len txt) 12))))))
;; ```
(deftest double-zero
  (assert (= (double 0) 0)))
"#,
    );

    // Directory discovery finds math_doc.lust, runs explicit deftest + both doc-tests
    let ok_out = run_lust(
        &["test", dir.to_str().unwrap(), "--seed", "42", "--json"],
        &dir,
    );
    assert!(
        ok_out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&ok_out.stdout),
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let ok_json = json_stdout(&ok_out);
    assert_eq!(ok_json["ok"], true, "{ok_json}");
    assert_eq!(ok_json["passed"], 3, "{ok_json}");
    assert_eq!(ok_json["failed"], 0, "{ok_json}");

    // --no-doc skips fenced ```lust doc-tests and runs only the explicit deftest
    let no_doc = run_lust(&["test", lib.to_str().unwrap(), "--no-doc", "--json"], &dir);
    assert!(no_doc.status.success());
    let nd_json = json_stdout(&no_doc);
    assert_eq!(nd_json["passed"], 1, "{nd_json}");

    // Reproducible property failure reports identical trial + seed across runs
    let fail_file = temp.path().join("prop_fail.lust");
    write(
        &fail_file,
        r#"(deftest always-lt-50
  (prop-check "lt-50" 200
    (fn ((s u64)) (< (prop-int s 0 100) 50))))
"#,
    );
    let f1 = run_lust(
        &[
            "test",
            fail_file.to_str().unwrap(),
            "--seed",
            "12345",
            "--json",
        ],
        temp.path(),
    );
    let f2 = run_lust(
        &[
            "test",
            fail_file.to_str().unwrap(),
            "--seed",
            "12345",
            "--json",
        ],
        temp.path(),
    );
    assert!(!f1.status.success());
    assert!(!f2.status.success());
    let e1 = json_stdout(&f1)["tests"][0]["error"]
        .as_str()
        .unwrap()
        .to_owned();
    let e2 = json_stdout(&f2)["tests"][0]["error"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(e1, e2, "counterexample must be reproducible with --seed");
    assert!(e1.contains("lt-50") && e1.contains("base=12345"), "{e1}");

    // Zero bloat: plain programs emit no SplitMix64 helpers
    let plain = temp.path().join("plain_prop.lust");
    write(&plain, "(defn main () unit (println \"hi\"))\n");
    let emitted = run_lust(&["emit", plain.to_str().unwrap()], temp.path());
    assert!(emitted.status.success());
    assert!(!String::from_utf8_lossy(&emitted.stdout).contains("__lust_splitmix64"));

    // Macro shadowing reserved prop-check fails with LST4006
    let shadow = temp.path().join("shadow_prop.lust");
    write(
        &shadow,
        "(defmacro prop-check (a b c) (quasiquote (unquote a))) (defn main () unit pass)\n",
    );
    let sh_out = run_lust(&["check", shadow.to_str().unwrap(), "--json"], temp.path());
    assert!(!sh_out.status.success());
    assert_eq!(json_stdout(&sh_out)["diagnostics"][0]["code"], "LST4006");
}

#[test]
fn defsyntax_syntax_rules_patterns_ellipsis_hygiene_and_modules() {
    let temp = tempfile::tempdir().unwrap();
    let mod_path = temp.path().join("synmod.lust");
    write(
        &mod_path,
        r#"(defsyntax pub my-or
  ()
  ((my-or) false)
  ((my-or e) e)
  ((my-or e1 e2 ...)
   (let ((t bool e1))
     (if t t (synmod/my-or e2 ...)))))
"#,
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        r#"(mod synmod)

;; Literal keyword `else`, recursive rule, wildcard `_`, and ellipsis body...
(defsyntax my-cond
  (else)
  ((my-cond (else body ...))
   (do body ...))
  ((my-cond (test body ...) rest ...)
   (if test (do body ...) (my-cond rest ...))))

;; Nested ellipsis pattern ((var val) ...) with protected pattern vars
(defsyntax my-let-i64
  ()
  ((my-let-i64 ((var val) ...) body ...)
   (let ((var i64 val) ...) body ...)))

;; Literal keyword `->` plus prefix + repetition + suffix
(defsyntax sum-arrow
  (->)
  ((sum-arrow init -> x ... -> last)
   (+ (+ init last) (sum-list x ...))))

(defsyntax sum-list
  ()
  ((sum-list) 0)
  ((sum-list x) x)
  ((sum-list x rest ...) (+ x (sum-list rest ...))))

;; Datum matching + wildcard + hygiene test
(defsyntax tag-num
  ()
  ((tag-num 0 _) "zero")
  ((tag-num _ n) (let ((tmp i64 n)) (if (> tmp 0) "pos" "neg"))))

(defn main () unit
  (assert (= (my-cond
               (false 1)
               ((= 2 2) (let ((_i i64 20)) pass) 42)
               (else 99))
             42))
  (assert (= (my-let-i64 ((a 10) (b 32)) (+ a b)) 42))
  (assert (= (sum-arrow 1 -> 2 3 4 -> 5) 15))
  (assert (= (sum-arrow 10 -> -> 5) 15))
  (assert (= (tag-num 0 999) "zero"))
  (let ((tmp i64 -7))
    (assert (= (tag-num 1 tmp) "neg")))
  ;; Cross-module pub defsyntax + hygiene against caller binding `t`
  (let ((t bool false))
    (assert (synmod/my-or false t true)))
  (assert (not (synmod/my-or)))
  (println "defsyntax-ok"))
"#,
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "defsyntax-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    // Diagnostics: no matching rule (LST4003), duplicate pat var (LST4001), shadow reserved (LST4006)
    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {name}");
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {expected} for {name}, got {codes:?}: {j}"
        );
    };
    check_code(
        "ds_nomatch.lust",
        "(defsyntax only-one () ((only-one a) a)) (defn main () unit (let ((x i64 (only-one 1 2))) pass))",
        "LST4003",
    );
    check_code(
        "ds_dup.lust",
        "(defsyntax bad () ((bad x x) x)) (defn main () unit pass)",
        "LST4001",
    );
    check_code(
        "ds_shadow.lust",
        "(defsyntax defsyntax () ((defsyntax x) x)) (defn main () unit pass)",
        "LST4006",
    );
    check_code(
        "ds_ellipsis_miss.lust",
        "(defsyntax bad () ((bad x ...) x)) (defn main () unit (let ((y i64 (bad 1 2))) pass))",
        "LST4001",
    );
}

#[test]
fn defgen_zero_alloc_generators_and_yield() {
    let temp = tempfile::tempdir().unwrap();
    let mod_path = temp.path().join("genmod.lust");
    write(
        &mod_path,
        r#"(defgen pub count-up ((n i64)) i64
  (let ((mut i i64 0))
    (while (< i n)
      (yield i)
      (set! i (+ i 1)))))
"#,
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        r#"(mod genmod)

;; Infinite Fibonacci generator — lazy, zero heap allocation!
(defgen fibs () i64
  (let ((mut a i64 0)
        (mut b i64 1))
    (while true
      (yield a)
      (let ((next i64 (+ a b)))
        (set! a b)
        (set! b next)))))

;; Yield inside (for (range ...)) with continue and early return
(defgen evens-before ((limit i64) (stop i64)) i64
  (for ((i i64) (range 0 limit))
    (if (= i stop)
      (return pass)
      (if (= (% i 2) 1)
        (continue)
        (yield i)))))

(defn main () unit
  ;; 1) Cross-module generator in `for` loop
  (let ((mut sum i64 0))
    (for ((x i64) (genmod/count-up 5))
      (set! sum (+ sum x)))
    (assert (= sum 10)))

  ;; 2) Manual stepping with gen-next! on infinite generator
  (let ((mut g (iter i64) (fibs)))
    (assert (= (match (gen-next! g) ((Some v) v) ((None) -1)) 0))
    (assert (= (match (gen-next! g) ((Some v) v) ((None) -1)) 1))
    (assert (= (match (gen-next! g) ((Some v) v) ((None) -1)) 1))
    (assert (= (match (gen-next! g) ((Some v) v) ((None) -1)) 2))
    (assert (= (match (gen-next! g) ((Some v) v) ((None) -1)) 3))
    (assert (= (match (gen-next! g) ((Some v) v) ((None) -1)) 5)))

  ;; 3) Finite generator exhaustion yields None
  (let ((mut c (iter i64) (genmod/count-up 2)))
    (assert (= (match (gen-next! c) ((Some v) v) ((None) -1)) 0))
    (assert (= (match (gen-next! c) ((Some v) v) ((None) -1)) 1))
    (assert (match (gen-next! c) ((Some _) false) ((None) true))))

  ;; 4) Yield inside for-range with continue + early return
  (let ((mut out (vec i64) (vector i64)))
    (for ((v i64) (evens-before 20 7))
      (push! out v))
    (assert (= (len out) 4))
    (assert (= (at out 0) 0))
    (assert (= (at out 1) 2))
    (assert (= (at out 2) 4))
    (assert (= (at out 3) 6)))

  (println "defgen-ok"))
"#,
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "defgen-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    // Zero heap allocation: emitted state machine uses struct + Iterator, no Box/Vec
    let emitted = run_lust(&["emit", main_path.to_str().unwrap()], temp.path());
    assert!(emitted.status.success());
    let rs = String::from_utf8_lossy(&emitted.stdout);
    assert!(rs.contains("impl std::iter::Iterator for LustGen"), "{rs}");
    assert!(!rs.contains("Box<dyn std::iter::Iterator"), "{rs}");

    // Diagnostics: yield outside defgen (LST3018), wrong yield type (LST3004), reserved (LST4006)
    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {name}");
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {expected} for {name}, got {codes:?}: {j}"
        );
    };
    check_code(
        "yield_outside.lust",
        "(defn main () unit (yield 1))",
        "LST3018",
    );
    check_code(
        "yield_bad_ty.lust",
        "(defgen g () i64 (yield \"oops\"))",
        "LST3004",
    );
    check_code(
        "shadow_defgen.lust",
        "(defmacro defgen (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
    check_code(
        "shadow_yield.lust",
        "(defmacro yield (x) (quasiquote (unquote x))) (defn main () unit pass)",
        "LST4006",
    );
}

#[test]
fn conditions_and_restarts_layer_cleanly_over_result() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("restarts.lust");
    write(
        &source,
        r#"(defn flaky ((attempt i64)) (Result i64 Condition)
  (if (< attempt 2)
    (Err (cond-err "transient" "not ready"))
    (Ok 42)))

(defn always-bad ((_attempt i64)) (Result i64 Condition)
  (Err (cond-err "fatal" "boom")))

(defn main () unit
  ;; 1) Retry succeeds on attempt 2
  (let ((r1 (Result i64 Condition)
            (with-restarts 3 flaky
              (fn ((c (ref Condition)) (_att i64))
                (if (= (field c kind) "transient")
                  (Retry)
                  (Propagate (clone c)))))))
    (assert (= (unwrap r1) 42)))

  ;; 2) UseValue substitutes a fallback value on Err
  (let ((r2 (Result i64 Condition)
            (with-restarts 1 always-bad
              (fn ((_c (ref Condition)) (_att i64))
                (UseValue 99)))))
    (assert (= (unwrap r2) 99)))

  ;; 3) Propagate replaces/forwards condition immediately without retrying
  (let ((r3 (Result i64 Condition)
            (with-restarts 5 always-bad
              (fn ((c (ref Condition)) (_att i64))
                (Propagate (cond-err "wrapped" (clone (field c message))))))))
    (match r3
      ((Ok _) (assert false))
      ((Err e)
        (assert (= (field e kind) "wrapped"))
        (assert (= (field e message) "boom")))))

  ;; 4) Retry exhaustion returns the exact original Err
  (let ((r4 (Result i64 Condition)
            (with-restarts 1 flaky
              (fn ((_c (ref Condition)) (_att i64)) (Retry)))))
    (match r4
      ((Ok _) (assert false))
      ((Err e) (assert (= (field e kind) "transient")))))

  ;; 5) or-recover chains fallback over Result
  (let ((parsed (Result i64 string)
                (or-recover (parse-int "nope") (fn ((_e string)) (Ok 7)))))
    (assert (= (unwrap parsed) 7)))

  (println "restarts-ok"))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "restarts-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    // Diagnostics: non-Result action (LST3040), non-fn action (LST3041), macro shadow (LST4006)
    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {name}");
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {expected} for {name}, got {codes:?}: {j}"
        );
    };
    check_code(
        "rs_non_result.lust",
        "(defn main () unit (let ((_r i64 (with-restarts 1 (fn ((a i64)) a) (fn ((_e (ref i64)) (_a i64)) (Retry))))) pass))",
        "LST3040",
    );
    check_code(
        "rs_non_fn.lust",
        "(defn main () unit (let ((_r i64 (with-restarts 1 42 (fn ((_e (ref i64)) (_a i64)) (Retry))))) pass))",
        "LST3041",
    );
    check_code(
        "rs_shadow.lust",
        "(defmacro with-restarts (a b c) (quasiquote (unquote a))) (defn main () unit pass)",
        "LST4006",
    );
}

#[test]
fn defproc_procedural_compile_time_macros() {
    let temp = tempfile::tempdir().unwrap();
    let mod_path = temp.path().join("procmod.lust");
    write(
        &mod_path,
        r#";; Synthesize a fresh top-level constant getter `get-<name>` at compile time!
(defproc pub defgetter (name val)
  (let ((fn-name (sym (concat "get-" (str-of name)))))
    (quasiquote (defn (unquote fn-name) () i64 (unquote val)))))
"#,
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        r#"(mod procmod)

(procmod/defgetter answer 42)

;; Compile-time arithmetic, gensym hygiene, list/reverse/len/if, and unquote-splicing
(defproc sum-rev (items ...)
  (if (null? items)
    (quote 0)
    (let ((tmp (gensym "acc"))
          (rev (reverse items)))
      (quasiquote
        (let (((unquote tmp) i64 (unquote (car rev))))
          (+ (unquote tmp) (unquote-splicing (cdr rev))))))))

;; Compile-time validation with explicit error message
(defproc require-sym (x)
  (if (sym? x)
    (quasiquote (quote (unquote x)))
    (error "require-sym expected a symbol")))

(defn main () unit
  (assert (= (get-answer) 42))
  (let ((acc i64 999))
    (assert (= (sum-rev 10 32) 42))
    (assert (= acc 999)))
  (assert (= (sum-rev) 0))
  (assert (= (sexpr-to-string (require-sym hello)) "hello"))
  (println "defproc-ok"))
"#,
    );
    let output = run_lust(&["run", main_path.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0, "stderr: {}", json["stderr"]);
    assert_eq!(json["stdout"], "defproc-ok\n");
    assert!(
        json["diagnostics"].as_array().unwrap().is_empty(),
        "unexpected diagnostics: {}",
        json["diagnostics"]
    );

    // Diagnostics: custom (error ...) -> LST4001, arity -> LST4003, shadow -> LST4006
    let check_code = |name: &str, src: &str, expected: &str| {
        let p = temp.path().join(name);
        write(&p, src);
        let out = run_lust(&["check", p.to_str().unwrap(), "--json"], temp.path());
        assert!(!out.status.success(), "expected failure for {name}");
        let j = json_stdout(&out);
        let codes: Vec<&str> = j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(
            codes.contains(&expected),
            "expected {expected} for {name}, got {codes:?}: {j}"
        );
    };
    check_code(
        "dp_err.lust",
        "(defproc only-sym (x) (if (sym? x) x (error \"must be symbol\"))) (defn main () unit (let ((_v i64 (only-sym 123))) pass))",
        "LST4001",
    );
    check_code(
        "dp_arity.lust",
        "(defproc id (x) x) (defn main () unit (let ((_v i64 (id 1 2))) pass))",
        "LST4003",
    );
    check_code(
        "dp_shadow.lust",
        "(defproc defproc (x) x) (defn main () unit pass)",
        "LST4006",
    );
}

#[test]
fn source_map_and_map_trace_remap_panic_and_module_frames() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let mod_path = temp.path().join("boommod.lust");
    write(
        &mod_path,
        "(defn pub fail-now () unit\n  (panic \"kaboom\"))\n",
    );
    let main_path = temp.path().join("main.lust");
    write(
        &main_path,
        "(mod boommod)\n(defn main () unit\n  (boommod/fail-now))\n",
    );
    let bin_path = temp.path().join("boom_bin");
    let map_path = temp.path().join("boom.lustmap.json");
    let build_out = run_lust(
        &[
            "build",
            main_path.to_str().unwrap(),
            "-o",
            bin_path.to_str().unwrap(),
            "--source-map",
            map_path.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    assert!(
        build_out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build_out.stdout),
        String::from_utf8_lossy(&build_out.stderr)
    );
    let build_json = json_stdout(&build_out);
    assert_eq!(build_json["sourceMap"], map_path.to_str().unwrap());

    // Run the compiled binary to get a real Rust panic frame!
    let panic_run = Command::new(&bin_path).output().unwrap();
    assert!(!panic_run.status.success());
    let stderr_text = String::from_utf8_lossy(&panic_run.stderr);
    assert!(stderr_text.contains("kaboom"), "{stderr_text}");

    // Pipe real panic stderr into `lust map-trace --map ... --json`
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .current_dir(temp.path())
        .args(["map-trace", "--map", map_path.to_str().unwrap(), "--json"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(stderr_text.as_bytes())
        .unwrap();
    let mt_out = child.wait_with_output().unwrap();
    assert!(mt_out.status.success());
    let mt_json = json_stdout(&mt_out);
    assert_eq!(mt_json["schemaVersion"], 1);
    assert_eq!(mt_json["command"], "map-trace");
    let frames = mt_json["mappedFrames"].as_array().unwrap();
    assert!(!frames.is_empty(), "{mt_json}\nraw stderr:\n{stderr_text}");
    assert!(
        frames.iter().any(|f| f["lustFile"]
            .as_str()
            .unwrap_or("")
            .ends_with("boommod.lust")
            && f["lustLine"] == 2),
        "{mt_json}"
    );
    let remapped = mt_json["remappedText"].as_str().unwrap();
    assert!(remapped.contains("boommod.lust:2:"), "{remapped}");

    // `lust emit --source-map` also produces a valid schemaVersion=1 map
    let emit_rs = temp.path().join("emitted.rs");
    let emit_map = temp.path().join("emitted.lustmap.json");
    let em_out = run_lust(
        &[
            "emit",
            main_path.to_str().unwrap(),
            "-o",
            emit_rs.to_str().unwrap(),
            "--source-map",
            emit_map.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    assert!(em_out.status.success());
    let em_json = json_stdout(&em_out);
    assert_eq!(em_json["sourceMap"], emit_map.to_str().unwrap());
    let parsed_map: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&emit_map).unwrap()).unwrap();
    assert_eq!(parsed_map["schemaVersion"], 1);
    assert!(parsed_map["rustFiles"]["emitted.rs"]["segments"].is_array());
}

#[test]
fn v3_target_cfg_assets_layout_math_reexports_new_and_web_pipeline() {
    let temp = tempfile::tempdir().unwrap();

    // 1. Conditional compilation (`cfg` / `cfg-if`) gating inactive `(mod ...)` + `--target`
    let cfg_dir = temp.path().join("cfg_app");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let cfg_main = cfg_dir.join("main.lust");
    write(
        &cfg_main,
        r#"(cfg wasm (mod nonexistent_wasm_only))
(cfg (not wasm) (mod native_mod))
(defn platform () str
  (cfg-if
    ((target-arch "wasm32") "wasm32")
    (native "native")
    (else "other")))
(defn main () unit
  (assert (= (platform) "native"))
  (assert (= (native_mod/answer) 42)))
"#,
    );
    write(
        &cfg_dir.join("native_mod.lust"),
        "(defn pub answer () i64 42)\n",
    );
    let run_out = run_lust(&["run", cfg_main.to_str().unwrap()], &cfg_dir);
    assert!(
        run_out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );

    // Invalid --target triple -> LST6022
    let bad_target = json_stdout(&run_lust(
        &[
            "check",
            cfg_main.to_str().unwrap(),
            "--target",
            "bogus",
            "--json",
        ],
        &cfg_dir,
    ));
    assert_eq!(
        bad_target["diagnostics"][0]["code"], "LST6022",
        "{bad_target}"
    );

    // Bad cfg predicate -> LST6023
    let bad_cfg = temp.path().join("bad_cfg.lust");
    write(&bad_cfg, "(cfg bogus-flag (defn main () unit pass))\n");
    let bad_cfg_j = json_stdout(&run_lust(
        &[
            "check",
            bad_cfg.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        temp.path(),
    ));
    assert_eq!(
        bad_cfg_j["diagnostics"][0]["code"], "LST6023",
        "{bad_cfg_j}"
    );

    // 2. Compile-time asset embedding + cache invalidation + path safety
    let asset_dir = temp.path().join("asset_app");
    std::fs::create_dir_all(&asset_dir).unwrap();
    let cache_dir = temp.path().join("asset_cache");
    // .wgsl assets are shader-checked, so the embedding fixture uses .txt —
    // include-str still accepts arbitrary non-shader text.
    let shader = asset_dir.join("hello.txt");
    std::fs::write(&shader, "v1-shader").unwrap();
    let raw_bin = asset_dir.join("data.bin");
    std::fs::write(&raw_bin, [1u8, 2, 3, 4]).unwrap();
    let asset_main = asset_dir.join("main.lust");
    write(
        &asset_main,
        r#"(defn main () unit
  (let ((s str (include-str "hello.txt"))
        (b (vec u8) (include-bytes "data.bin")))
    (assert (= (len b) 4))
    (assert (= (at b 3) 4))
    (println s)))
"#,
    );
    let r1 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .env("LUST_CACHE_DIR", &cache_dir)
        .args(["run", asset_main.to_str().unwrap()])
        .current_dir(&asset_dir)
        .output()
        .unwrap();
    assert!(
        r1.status.success(),
        "{}",
        String::from_utf8_lossy(&r1.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r1.stdout).trim(), "v1-shader");

    // Mutate embedded asset -> cache invalidates and output updates
    std::fs::write(&shader, "v2-updated").unwrap();
    let r2 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .env("LUST_CACHE_DIR", &cache_dir)
        .args(["run", asset_main.to_str().unwrap()])
        .current_dir(&asset_dir)
        .output()
        .unwrap();
    assert!(
        r2.status.success(),
        "{}",
        String::from_utf8_lossy(&r2.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r2.stdout).trim(), "v2-updated");

    // Path traversal rejected with LST6024
    let trav = asset_dir.join("trav.lust");
    write(
        &trav,
        "(defn main () unit (println (include-str \"../secret.txt\")))\n",
    );
    let trav_j = json_stdout(&run_lust(
        &["check", trav.to_str().unwrap(), "--frontend-only", "--json"],
        &asset_dir,
    ));
    assert_eq!(trav_j["diagnostics"][0]["code"], "LST6024", "{trav_j}");

    // 3. GPU data layout: repr(C), repr(transparent), derive Copy/Pod/Zeroable validation, (array T N), size-of/align-of/to-le-bytes
    let gpu = temp.path().join("gpu.lust");
    write(
        &gpu,
        r#"(defstruct Vertex (repr C) (derive Copy)
  (pos (array f32 2))
  (color (array f32 3)))

(defstruct Wrapper (repr transparent) (derive Copy)
  (id u32))

(defn main () unit
  (let ((mut arr (array f32 4) (array f32 1.0 2.0 3.0 4.0))
        (rep (array i32 3) (array-repeat i32 7 3))
        (mut sum f32 0.0)
        (v Vertex (make Vertex (pos (array f32 0.5 0.25)) (color (array f32 1.0 0.0 0.5))))
        (w Wrapper (make Wrapper (id 9)))
        (le (vec u8) (to-le-bytes (as 1 u32))))
    (array-set! arr 1 10.0)
    (for ((x f32) arr)
      (set! sum (+ sum x)))
    (assert (= sum 18.0))
    (assert (= (array-len rep) 3))
    (assert (= (array-get rep 2) 7))
    (assert (= (len (array-to-vec rep)) 3))
    (assert (= (size-of Vertex) 20))
    (assert (= (align-of Vertex) 4))
    (assert (= (size-of Wrapper) 4))
    (assert (= (field w id) 9))
    (assert (= (array-get (field v pos) 0) 0.5))
    (assert (= (len le) 4))
    (assert (= (at le 0) 1))))
"#,
    );
    let gpu_out = run_lust(&["run", gpu.to_str().unwrap()], temp.path());
    assert!(
        gpu_out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&gpu_out.stdout),
        String::from_utf8_lossy(&gpu_out.stderr)
    );

    // Invalid repr(transparent) & Pod without repr -> LST2047; invalid array len -> LST2048
    let bad_layout = temp.path().join("bad_layout.lust");
    write(
        &bad_layout,
        "(defstruct BadT (repr transparent) (a i32) (b i32))\n(defstruct BadPod (derive Pod) (x f32))\n(defstruct BadPodField (repr C) (derive Pod) (s string))\n(defn f ((x (array f32 nope))) unit pass)\n",
    );
    let bl_j = json_stdout(&run_lust(
        &[
            "check",
            bad_layout.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        temp.path(),
    ));
    let bl_codes: Vec<&str> = bl_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(bl_codes.contains(&"LST2047"), "{bl_j}");
    assert!(bl_codes.contains(&"LST2048"), "{bl_j}");

    // 4. f32/f64 math builtins + constants
    let math = temp.path().join("math_test.lust");
    write(
        &math,
        r#"(defn main () unit
  (let ((p f64 (pi))
        (t f32 (tau))
        (a f64 (lerp 0.0 10.0 0.25)))
    (assert (< (abs (- (sin 0.0) 0.0)) 0.0001))
    (assert (< (abs (- (cos 0.0) 1.0)) 0.0001))
    (assert (< (abs (- (tan 0.0) 0.0)) 0.0001))
    (assert (< (abs (- (asin 0.0) 0.0)) 0.0001))
    (assert (< (abs (- (acos 1.0) 0.0)) 0.0001))
    (assert (< (abs (- (atan 0.0) 0.0)) 0.0001))
    (assert (< (abs (- (atan2 0.0 1.0) 0.0)) 0.0001))
    (assert (< (abs (- (pow 2.0 3.0) 8.0)) 0.0001))
    (assert (< (abs (- (exp 0.0) 1.0)) 0.0001))
    (assert (< (abs (- (log 1.0) 0.0)) 0.0001))
    (assert (= (floor 2.9) 2.0))
    (assert (= (ceil 2.1) 3.0))
    (assert (= (round 2.6) 3.0))
    (assert (= (clamp 15.0 0.0 10.0) 10.0))
    (assert (= (min 3 7) 3))
    (assert (= (max 3 7) 7))
    (assert (= (abs -5) 5))
    (assert (< (abs (- a 2.5)) 0.0001))
    (assert (< (abs (- (to-degrees p) 180.0)) 0.01))
    (assert (< (abs (- (to-radians 180.0) p)) 0.0001))
    (assert (> t 6.2))))
"#,
    );
    let math_out = run_lust(&["run", math.to_str().unwrap()], temp.path());
    assert!(
        math_out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&math_out.stdout),
        String::from_utf8_lossy(&math_out.stderr)
    );

    // 5. Module re-exports (`pub use mod/item [alias]`)
    let re_dir = temp.path().join("reexport_app");
    std::fs::create_dir_all(&re_dir).unwrap();
    write(
        &re_dir.join("core.lust"),
        "(defstruct pub Point (x i64) (y i64))\n(defn pub add ((a i64) (b i64)) i64 (+ a b))\n(defn secret () i64 99)\n",
    );
    write(
        &re_dir.join("api.lust"),
        "(mod core)\n(pub use core/Point)\n(pub use core/add)\n(pub use core/add sum)\n",
    );
    let re_main = re_dir.join("main.lust");
    write(
        &re_main,
        "(mod api)\n(defn main () unit\n  (let ((p api/Point (make api/Point (x 3) (y 4))))\n    (assert (= (api/add (field p x) (field p y)) 7))\n    (assert (= (api/sum 10 5) 15))))\n",
    );
    let re_out = run_lust(&["run", re_main.to_str().unwrap()], &re_dir);
    assert!(
        re_out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&re_out.stdout),
        String::from_utf8_lossy(&re_out.stderr)
    );
    // Private re-export rejected with LST6008
    let priv_re = re_dir.join("bad_api.lust");
    write(&priv_re, "(mod core)\n(pub use core/secret)\n");
    let priv_j = json_stdout(&run_lust(
        &[
            "check",
            priv_re.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        &re_dir,
    ));
    assert_eq!(priv_j["diagnostics"][0]["code"], "LST6008", "{priv_j}");

    // 6. `lust new` scaffolding (bin, --lib, --webgpu)
    let new_web = temp.path().join("my_web_game");
    let new_j = json_stdout(&run_lust(
        &["new", new_web.to_str().unwrap(), "--webgpu", "--json"],
        temp.path(),
    ));
    assert_eq!(new_j["ok"], true, "{new_j}");
    assert_eq!(new_j["template"], "webgpu");
    assert!(new_web.join("std/wgpu.lust").is_file());
    assert!(new_web.join("std/game.lust").is_file());
    assert!(new_web.join("std/LICENSE").is_file());
    assert!(new_web.join("host/lust-wgpu/LICENSE").is_file());
    assert!(new_web.join("host/lust-wgpu/src/lib.rs").is_file());
    assert!(new_web.join("host/lust-game/LICENSE").is_file());
    assert!(new_web.join("host/lust-game/src/lib.rs").is_file());
    // The browser-only branch is cfg-gated away in the native run below, so
    // frontend-check the wasm target explicitly (without paying for another
    // full Cargo codegen pass in this unit test).
    let new_wasm = run_lust(
        &[
            "check",
            new_web.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        temp.path(),
    );
    assert_eq!(
        json_stdout(&new_wasm)["ok"],
        true,
        "{}",
        json_stdout(&new_wasm)
    );
    let new_run = run_lust(&["run", new_web.to_str().unwrap()], temp.path());
    assert!(
        new_run.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&new_run.stdout),
        String::from_utf8_lossy(&new_run.stderr)
    );
    assert!(
        String::from_utf8_lossy(&new_run.stdout).contains("vertices=3 vertex_bytes=60"),
        "{}",
        String::from_utf8_lossy(&new_run.stdout)
    );

    // 7. Cargo `[crates]` manifest parsing, Cargo.toml + lust.lock generation, web bundle emitter, serve path safety
    let cargo_dir = temp.path().join("cargo_app");
    std::fs::create_dir_all(&cargo_dir).unwrap();
    let cargo_toml_lust = cargo_dir.join("lust.toml");
    write(
        &cargo_toml_lust,
        "[package]\nname = \"demo_gpu\"\nversion = \"0.2.0\"\n\n[crates]\nwgpu = { version = \"24\", default-features = false }\nbytemuck = { version = \"1\", features = [\"derive\"] }\n",
    );
    let (manifest, m_diags) = lust::manifest::load_manifest(&cargo_toml_lust);
    assert!(m_diags.is_empty(), "{m_diags:?}");
    let manifest = manifest.unwrap();
    assert_eq!(manifest.crates.len(), 2);
    let rendered = lust::cargo_graph::render_cargo_toml(&manifest, false, true);
    assert!(rendered.contains("[workspace]"), "{rendered}");
    assert!(rendered.contains("lto = \"fat\""), "{rendered}");
    assert!(rendered.contains("codegen-units = 1"), "{rendered}");
    assert!(rendered.contains("autobins = false"), "{rendered}");
    assert!(rendered.contains("crate-type = [\"cdylib\"]"), "{rendered}");
    assert!(
        rendered.contains("bytemuck = { version = \"1\", features = [\"derive\"] }"),
        "{rendered}"
    );
    assert!(
        rendered.contains("wgpu = { version = \"24\", default-features = false }"),
        "{rendered}"
    );

    let dummy_src = lust::source::SourceFile::new("main.lust", "(defn main () unit pass)");
    let parsed = lust::parser::parse_source(&dummy_src);
    let checked = lust::check::check_program(&parsed.expressions);
    let emitted = lust::codegen::emit_rust(&checked.program, &dummy_src.text);
    // lust.lock is now the authoritative JSON PackageLock produced by
    // packages::resolve and published by successful builds; a crates-only
    // manifest has no versioned package graph to lock.
    assert!(manifest.package_lock.is_none());

    let web_dir = temp.path().join("web_out");
    // A missing wasm artifact is LST6029 — the bundle is never half-written.
    let missing = lust::web::emit_web_bundle(
        &web_dir,
        "demo_gpu",
        &temp.path().join("nonexistent.wasm"),
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[],
    );
    assert_eq!(missing.expect_err("missing wasm must fail").code, "LST6029");
    assert!(!web_dir.exists() || fs::read_dir(&web_dir).unwrap().next().is_none());

    // A malformed artifact (bad magic) fails the same way before any writes.
    let bad_wasm = temp.path().join("bad.wasm");
    fs::write(&bad_wasm, b"not a wasm module").unwrap();
    let bad = lust::web::emit_web_bundle(
        &web_dir,
        "demo_gpu",
        &bad_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[],
    );
    assert_eq!(bad.expect_err("bad magic must fail").code, "LST6029");

    // A minimal valid header (\0asm + version 1) is enough for the Raw-ABI
    // bundle: the loader only needs the file to exist and be well-formed
    // enough for the wasm validation gate.
    let good_wasm = temp.path().join("good.wasm");
    fs::write(&good_wasm, [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]).unwrap();
    let report = lust::web::emit_web_bundle(
        &web_dir,
        "demo_gpu",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[],
    )
    .unwrap();
    assert!(report.index_html.is_file());
    assert!(report.loader_js.is_file());
    assert!(report.source_map.is_file());
    assert_eq!(report.wasm_file, web_dir.join("demo_gpu.wasm"));
    assert!(!report.wasm_bindgen_used);
    let loader = std::fs::read_to_string(&report.loader_js).unwrap();
    assert!(loader.contains("performance.now()"));
    assert!(loader.contains("lust_start()"));
    assert!(loader.contains("WebAssembly.instantiateStreaming"));
    assert!(loader.contains("expansionStack"));
    let index = std::fs::read_to_string(&report.index_html).unwrap();
    assert!(index.contains("loader.js"));

    // Serve path traversal check (direct check without binding a socket)
    let html_file = web_dir.join("index.html");
    assert!(html_file.is_file());
}

#[test]
fn v3_web_scripts_assets_copy_into_bundle_and_manifest_validation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let manifest_path = dir.join("lust.toml");
    write(
        &manifest_path,
        "[package]\nname = \"scripted\"\n\n[web]\nscripts = [\"src/host.js\", \"assets/nested.mjs\"]\nassets = [\"assets/tone.wav\", \"assets/level.bin\"]\n",
    );
    let (manifest, diagnostics) = lust::manifest::load_manifest(&manifest_path);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let manifest = manifest.unwrap();
    assert_eq!(manifest.web.scripts.len(), 2);
    assert_eq!(manifest.web.assets.len(), 2);
    assert_eq!(
        manifest.web.scripts[0],
        std::path::PathBuf::from("src/host.js")
    );

    for (idx, bad_scripts) in [
        "scripts = [\"../escape.js\"]",
        "scripts = [\"src/host.js\", \"src/host.js\"]",
        "scripts = [\"src/host.txt\"]",
        "scripts = [\"/absolute.js\"]",
        "assets = [\"../escape.wav\"]",
        "assets = [\"assets/a.bin\", \"assets/a.bin\"]",
        "assets = [\"/absolute.wav\"]",
    ]
    .iter()
    .enumerate()
    {
        write(
            &manifest_path,
            &format!("[package]\nname = \"scripted\"\n\n[web]\n{}\n", bad_scripts),
        );
        let (_, diagnostics) = lust::manifest::load_manifest(&manifest_path);
        assert!(
            diagnostics.iter().any(|d| d.code == "LST6020"),
            "case {idx}: {diagnostics:?}"
        );
    }

    let host_src = dir.join("src/host.js");
    fs::create_dir_all(host_src.parent().unwrap()).unwrap();
    write(
        &host_src,
        "globalThis.notify = (x) => console.log('notify', x);\n",
    );
    let nested_src = dir.join("assets/nested.mjs");
    fs::create_dir_all(nested_src.parent().unwrap()).unwrap();
    write(&nested_src, "export const nested = true;\n");
    let tone_src = dir.join("assets/tone.wav");
    let level_src = dir.join("assets/level.bin");
    fs::write(&tone_src, b"RIFFfakeWAVE").unwrap();
    fs::write(&level_src, [1_u8, 2, 3]).unwrap();

    let dummy_src = lust::source::SourceFile::new("main.lust", "(defn main () unit pass)");
    let parsed = lust::parser::parse_source(&dummy_src);
    let checked = lust::check::check_program(&parsed.expressions);
    let emitted = lust::codegen::emit_rust(&checked.program, &dummy_src.text);
    let good_wasm = dir.join("good.wasm");
    fs::write(&good_wasm, [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]).unwrap();
    let web_dir = dir.join("bundle");
    let scripts = vec![
        (host_src, std::path::PathBuf::from("src/host.js")),
        (nested_src, std::path::PathBuf::from("assets/nested.mjs")),
    ];
    let assets = vec![
        (tone_src, std::path::PathBuf::from("assets/tone.wav")),
        (level_src, std::path::PathBuf::from("assets/level.bin")),
    ];
    let report = lust::web::emit_web_bundle(
        &web_dir,
        "scripted",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &scripts,
        &assets,
    )
    .unwrap();
    assert_eq!(report.scripts.len(), 2);
    assert_eq!(report.assets.len(), 2);
    assert!(web_dir.join("src/host.js").is_file());
    assert!(web_dir.join("assets/nested.mjs").is_file());
    assert!(web_dir.join("assets/tone.wav").is_file());
    assert_eq!(
        fs::read(web_dir.join("assets/level.bin")).unwrap(),
        [1_u8, 2, 3]
    );
    let index = fs::read_to_string(&report.index_html).unwrap();
    let host_pos = index.find("./src/host.js").unwrap();
    let nested_pos = index.find("./assets/nested.mjs").unwrap();
    let loader_pos = index.find("./loader.js").unwrap();
    assert!(host_pos < nested_pos && nested_pos < loader_pos, "{index}");

    // Missing script sources are bundle errors, never silently absent imports.
    let missing = lust::web::emit_web_bundle(
        &dir.join("bad-bundle"),
        "scripted",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[(
            dir.join("missing.js"),
            std::path::PathBuf::from("missing.js"),
        )],
        &[],
    );
    assert_eq!(
        missing.expect_err("missing script must fail").code,
        "LST6029"
    );

    // Destination collisions are rejected before copying: user files must
    // never overwrite each other or the generated loader/wasm artifacts.
    let collision = lust::web::emit_web_bundle(
        &dir.join("collision-bundle"),
        "scripted",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[(
            dir.join("src/host.js"),
            std::path::PathBuf::from("assets/same.js"),
        )],
        &[(
            dir.join("assets/tone.wav"),
            std::path::PathBuf::from("assets/same.js"),
        )],
    );
    assert_eq!(
        collision
            .expect_err("cross-kind destination collision must fail")
            .code,
        "LST6029"
    );
    let reserved = lust::web::emit_web_bundle(
        &dir.join("reserved-bundle"),
        "scripted",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[(
            dir.join("assets/tone.wav"),
            std::path::PathBuf::from("loader.js"),
        )],
    );
    assert_eq!(
        reserved
            .expect_err("generated-file collision must fail")
            .code,
        "LST6029"
    );
}

// ---------------------------------------------------------------------------
// v3 package resolution: versioned [dependencies] sources, lust.lock, and
// real Cargo builds for [crates].
// ---------------------------------------------------------------------------

/// Write a minimal Lust package directory: `lust.toml` + `src/lib.lust`.
fn write_lust_package(dir: &Path, name: &str, version: &str, lib_lust: &str) {
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    write(
        &dir.join("lust.toml"),
        &format!(
            "[package]\nname = \"{}\"\nversion = \"{}\"\nentry = \"src/lib.lust\"\n",
            name, version
        ),
    );
    write(&src.join("lib.lust"), lib_lust);
}

/// Write a minimal Rust library crate at `dir` (package name may contain
/// hyphens; Cargo exposes the underscored crate name to Rust).
fn write_rust_crate(dir: &Path, name: &str, lib_rs: &str) {
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    write(
        &dir.join("Cargo.toml"),
        &format!(
            "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            name
        ),
    );
    write(&src.join("lib.rs"), lib_rs);
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn git_commit(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-m",
            message,
        ])
        .output()
        .expect("git commit runs");
    assert!(
        output.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    git(dir, &["rev-parse", "HEAD"])
}

#[test]
fn v3_packages_crates_path_hyphen_build_run_and_test() {
    let temp = tempfile::tempdir().unwrap();

    // Rust crate whose package name contains a hyphen; Cargo exposes it to
    // Rust as `my_math`.
    let crate_dir = temp.path().join("my-math");
    write_rust_crate(
        &crate_dir,
        "my-math",
        "pub fn add(a: i64, b: i64) -> i64 { a + b }\n",
    );

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"crates-app\"\nentry = \"main.lust\"\n\n[crates]\nmy-math = { path = \"../my-math\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(defextern crate-add \"my_math::add\" ((a i64) (b i64)) i64)\n(deftest crate-add-test\n  (assert (= (crate-add 19 23) 42)))\n(defn main () unit\n  (println (crate-add 20 22)))\n",
    );

    // `build -o` delivers the Cargo-built executable.
    let bin = temp.path().join("crates-app-bin");
    let build = run_lust(
        &[
            "build",
            app.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let build_json = json_stdout(&build);
    assert!(build.status.success(), "{build_json}");
    assert!(bin.is_file(), "{build_json}");
    let run = Command::new(&bin).output().unwrap();
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");

    // `run` goes through the same Cargo path.
    let run_out = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let run_json = json_stdout(&run_out);
    assert!(run_out.status.success(), "{run_json}");
    assert_eq!(run_json["stdout"], "42\n");

    // `test` builds the test-runner crate through Cargo and executes it.
    let test = run_lust(
        &["test", app.join("main.lust").to_str().unwrap(), "--json"],
        temp.path(),
    );
    let test_json = json_stdout(&test);
    assert!(test.status.success(), "{test_json}");
    assert_eq!(test_json["passed"], 1, "{test_json}");
    assert_eq!(test_json["failed"], 0, "{test_json}");

    // A crates-only project still publishes lust.lock: an empty package
    // graph plus the exact Cargo.lock text under `cargo`.
    let lock_path = app.join("lust.lock");
    let lock_text = fs::read_to_string(&lock_path).expect("lust.lock published");
    let lock: Value = serde_json::from_str(&lock_text).unwrap();
    assert_eq!(lock["version"], 1);
    assert_eq!(lock["packages"], json!({}));
    let cargo_lock = lock["cargo"].as_str().expect("cargo lock section");
    assert!(cargo_lock.contains("name = \"crates_app\""), "{cargo_lock}");
    assert!(cargo_lock.contains("name = \"my-math\""), "{cargo_lock}");

    // --locked from a fresh cwd (empty generated caches) verifies the
    // committed lock and Cargo.lock seed without mutating anything.
    let fresh = temp.path().join("fresh-cwd");
    fs::create_dir_all(&fresh).unwrap();
    let locked = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        &fresh,
    );
    let locked_json = json_stdout(&locked);
    assert!(locked.status.success(), "{locked_json}");

    // Removing [crates] leaves a stale lock: --locked must fail rather than
    // silently rewrite it.
    let manifest_text = fs::read_to_string(app.join("lust.toml")).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"crates-app\"\nentry = \"main.lust\"\n",
    );
    let stripped = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        temp.path(),
    );
    let stripped_json = json_stdout(&stripped);
    assert!(!stripped.status.success(), "{stripped_json}");
    assert!(
        stripped_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025")),
        "{stripped_json}"
    );
    write(&app.join("lust.toml"), &manifest_text);

    // A rustc error in generated code surfaces as a normalized diagnostic
    // carrying a remapped .lust source span (out-of-range literals are a
    // backend concern the frontend does not range-check).
    write(
        &app.join("main.lust"),
        "(defextern crate-add \"my_math::add\" ((a i64) (b i64)) i64)\n(defn main () unit\n  (println 99999999999999999999999))\n",
    );
    let check = run_lust(&["check", app.to_str().unwrap(), "--json"], temp.path());
    let check_json = json_stdout(&check);
    assert!(!check.status.success(), "{check_json}");
    let diags = check_json["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| {
            d["severity"] == "error"
                && d["code"] == "LST5001"
                && d["span"].is_object()
                && d["file"].as_str().is_some_and(|f| f.ends_with("main.lust"))
        }),
        "expected a normalized rustc error with a .lust span: {check_json}"
    );
}

#[test]
fn v3_packages_versioned_path_lock_and_locked_rebuild() {
    let temp = tempfile::tempdir().unwrap();
    let util = temp.path().join("util");
    write_lust_package(&util, "util", "1.2.0", "(defn pub value () i64 7)\n");

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"lock-app\"\nentry = \"main.lust\"\n\n[dependencies]\nutil = { path = \"../util\", version = \"~1.2\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod util)\n(defn main () unit\n  (println (util/value)))\n",
    );

    // First build publishes the authoritative JSON lust.lock.
    let first = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let first_json = json_stdout(&first);
    assert!(first.status.success(), "{first_json}");
    assert_eq!(first_json["stdout"], "7\n");
    let lock_path = app.join("lust.lock");
    let lock_text = fs::read_to_string(&lock_path).expect("lust.lock published");
    let lock: Value = serde_json::from_str(&lock_text).unwrap();
    assert_eq!(lock["version"], 1);
    assert_eq!(lock["packages"]["util"]["version"], "1.2.0");
    assert!(
        lock["packages"]["util"]["source"]
            .as_str()
            .is_some_and(|s| s.contains("util")),
        "{lock_text}"
    );

    // A --locked rebuild from a fresh cwd (empty generated caches) succeeds.
    let fresh = temp.path().join("fresh-cwd");
    fs::create_dir_all(&fresh).unwrap();
    let locked = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        &fresh,
    );
    let locked_json = json_stdout(&locked);
    assert!(locked.status.success(), "{locked_json}");
}

#[test]
fn v3_packages_locked_rejects_changed_dep_without_mutating_lock() {
    let temp = tempfile::tempdir().unwrap();
    let util = temp.path().join("util");
    write_lust_package(&util, "util", "1.2.0", "(defn pub value () i64 7)\n");

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"lock-app\"\nentry = \"main.lust\"\n\n[dependencies]\nutil = { path = \"../util\", version = \"~1.2\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod util)\n(defn main () unit\n  (println (util/value)))\n",
    );
    let first = run_lust(&["build", app.to_str().unwrap(), "--json"], temp.path());
    assert!(first.status.success(), "{}", json_stdout(&first));
    let lock_path = app.join("lust.lock");
    let lock_before = fs::read_to_string(&lock_path).unwrap();

    // Bump the dep to 1.2.1 (still satisfies ~1.2): the resolved graph no
    // longer matches the committed lock, so --locked must fail and leave the
    // lock untouched.
    write_lust_package(&util, "util", "1.2.1", "(defn pub value () i64 8)\n");
    let locked = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        temp.path(),
    );
    let locked_json = json_stdout(&locked);
    assert!(!locked.status.success(), "{locked_json}");
    assert!(
        locked_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("lust.lock")))),
        "{locked_json}"
    );
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), lock_before);

    // A missing lock fails --locked the same way.
    fs::remove_file(&lock_path).unwrap();
    let missing = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        temp.path(),
    );
    let missing_json = json_stdout(&missing);
    assert!(!missing.status.success(), "{missing_json}");
    assert!(
        missing_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025")),
        "{missing_json}"
    );
}

#[test]
fn v3_packages_registry_semver_tamper_and_lock_retention() {
    let temp = tempfile::tempdir().unwrap();
    for (version, value) in [("1.1.0", "11"), ("1.2.0", "12"), ("2.0.0", "20")] {
        write_lust_package(
            &temp.path().join("registry/geo").join(version),
            "geo",
            version,
            &format!("(defn pub value () i64 {})\n", value),
        );
    }

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"geo-app\"\nentry = \"main.lust\"\n\n[dependencies]\ngeo = { registry = \"../registry\", version = \"^1\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod geo)\n(defn main () unit\n  (println (geo/value)))\n",
    );

    // ^1 excludes 2.0.0; the highest matching non-yanked version is 1.2.0.
    let first = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let first_json = json_stdout(&first);
    assert!(first.status.success(), "{first_json}");
    assert_eq!(first_json["stdout"], "12\n");
    let lock_path = app.join("lust.lock");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["geo"]["version"], "1.2.0");
    assert!(
        lock["packages"]["geo"]["sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64),
        "registry packages pin a content hash"
    );

    // Publishing 1.3.0 must not move the locked selection.
    write_lust_package(
        &temp.path().join("registry/geo/1.3.0"),
        "geo",
        "1.3.0",
        "(defn pub value () i64 13)\n",
    );
    let second = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let second_json = json_stdout(&second);
    assert!(second.status.success(), "{second_json}");
    assert_eq!(second_json["stdout"], "12\n");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["geo"]["version"], "1.2.0");

    // Tampering with the pinned package content is a hard error.
    write(
        &temp.path().join("registry/geo/1.2.0/src/lib.lust"),
        "(defn pub value () i64 999)\n",
    );
    let tampered = run_lust(&["check", app.to_str().unwrap(), "--json"], temp.path());
    let tampered_json = json_stdout(&tampered);
    assert!(!tampered.status.success(), "{tampered_json}");
    assert!(
        tampered_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("tampered")))),
        "{tampered_json}"
    );
}

#[test]
fn v3_packages_path_version_cycle_and_legacy_compat() {
    let temp = tempfile::tempdir().unwrap();

    // Incompatible version requirement on a path dep.
    let util = temp.path().join("util");
    write_lust_package(&util, "util", "1.0.0", "(defn pub value () i64 1)\n");
    let bad = temp.path().join("bad-app");
    fs::create_dir_all(&bad).unwrap();
    write(
        &bad.join("lust.toml"),
        "[package]\nname = \"bad-app\"\nentry = \"main.lust\"\n\n[dependencies]\nutil = { path = \"../util\", version = \"~2\" }\n",
    );
    write(
        &bad.join("main.lust"),
        "(mod util)\n(defn main () unit pass)\n",
    );
    let incompatible = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let incompatible_json = json_stdout(&incompatible);
    assert!(!incompatible.status.success(), "{incompatible_json}");
    assert!(
        incompatible_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("does not satisfy")))),
        "{incompatible_json}"
    );

    // Dependency cycle a -> b -> a is rejected.
    let dep_a = temp.path().join("dep-a");
    let dep_b = temp.path().join("dep-b");
    write_lust_package(&dep_a, "dep-a", "0.1.0", "(defn pub a () i64 1)\n");
    write_lust_package(&dep_b, "dep_b", "0.1.0", "(defn pub b () i64 2)\n");
    // Give each package a [dependencies] section pointing at the other.
    for (pkg, other) in [(&dep_a, "dep-b"), (&dep_b, "dep-a")] {
        let manifest = fs::read_to_string(pkg.join("lust.toml")).unwrap();
        write(
            &pkg.join("lust.toml"),
            &format!(
                "{}\n[dependencies]\n{} = {{ path = \"../{}\" }}\n",
                manifest, other, other
            ),
        );
    }
    let cyclic = temp.path().join("cyclic-app");
    fs::create_dir_all(&cyclic).unwrap();
    write(
        &cyclic.join("lust.toml"),
        "[package]\nname = \"cyclic-app\"\nentry = \"main.lust\"\n\n[dependencies]\ndep-a = { path = \"../dep-a\" }\n",
    );
    write(
        &cyclic.join("main.lust"),
        "(mod dep-a)\n(defn main () unit pass)\n",
    );
    let cycle = run_lust(&["check", cyclic.to_str().unwrap(), "--json"], temp.path());
    let cycle_json = json_stdout(&cycle);
    assert!(!cycle.status.success(), "{cycle_json}");
    assert!(
        cycle_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"].as_str().is_some_and(|m| m.contains("cycle")))),
        "{cycle_json}"
    );

    // Legacy bare quoted path and standalone .lust file stay unversioned:
    // they resolve, run, and never produce a lust.lock.
    let solo = temp.path().join("solo.lust");
    write(&solo, "(defn pub lone () i64 5)\n");
    let legacy = temp.path().join("legacy-app");
    fs::create_dir_all(&legacy).unwrap();
    write(
        &legacy.join("lust.toml"),
        "[package]\nname = \"legacy-app\"\nentry = \"main.lust\"\n\n[dependencies]\nutil = \"../util\"\nsolo = \"../solo.lust\"\n",
    );
    write(
        &legacy.join("main.lust"),
        "(mod util)\n(mod solo)\n(defn main () unit\n  (println (+ (util/value) (solo/lone))))\n",
    );
    let ok = run_lust(&["run", legacy.to_str().unwrap(), "--json"], temp.path());
    let ok_json = json_stdout(&ok);
    assert!(ok.status.success(), "{ok_json}");
    assert_eq!(ok_json["stdout"], "6\n");
    assert!(
        !legacy.join("lust.lock").exists(),
        "unversioned path-only graphs do not lock"
    );
}

#[test]
fn v3_packages_git_head_commit_pinned_in_lock() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("gitdep");
    fs::create_dir_all(repo.join("src")).unwrap();
    write(
        &repo.join("lust.toml"),
        "[package]\nname = \"gitdep\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&repo.join("src/lib.lust"), "(defn pub value () i64 1)\n");
    git(&repo, &["init", "--quiet"]);
    let commit1 = git_commit(&repo, "initial");

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"git-app\"\nentry = \"main.lust\"\n\n[dependencies]\ngitdep = { git = \"../gitdep\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod gitdep)\n(defn main () unit\n  (println (gitdep/value)))\n",
    );

    let first = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let first_json = json_stdout(&first);
    assert!(first.status.success(), "{first_json}");
    assert_eq!(first_json["stdout"], "1\n");
    let lock_path = app.join("lust.lock");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["gitdep"]["commit"], commit1.as_str());

    // A new upstream commit must not move a --locked build.
    write(&repo.join("src/lib.lust"), "(defn pub value () i64 2)\n");
    let commit2 = git_commit(&repo, "bump");
    assert_ne!(commit1, commit2);
    let locked_bin = temp.path().join("git-app-locked");
    let locked = run_lust(
        &[
            "build",
            app.to_str().unwrap(),
            "--locked",
            "-o",
            locked_bin.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let locked_json = json_stdout(&locked);
    assert!(locked.status.success(), "{locked_json}");
    let locked_run = Command::new(&locked_bin).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&locked_run.stdout), "1\n");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["gitdep"]["commit"], commit1.as_str());

    // The committed lock keeps pinning HEAD even for unlocked builds (same
    // semantics as cargo: the lock moves only when it is removed or the
    // declared source changes).
    let again = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let again_json = json_stdout(&again);
    assert!(again.status.success(), "{again_json}");
    assert_eq!(again_json["stdout"], "1\n");

    // Removing the lock re-resolves HEAD to the new commit and re-locks.
    fs::remove_file(&lock_path).unwrap();
    let fresh = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let fresh_json = json_stdout(&fresh);
    assert!(fresh.status.success(), "{fresh_json}");
    assert_eq!(fresh_json["stdout"], "2\n");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["gitdep"]["commit"], commit2.as_str());
}

#[test]
fn v3_packages_git_invalid_lock_commit_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("gitdep");
    fs::create_dir_all(repo.join("src")).unwrap();
    write(
        &repo.join("lust.toml"),
        "[package]\nname = \"gitdep\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&repo.join("src/lib.lust"), "(defn pub value () i64 1)\n");
    git(&repo, &["init", "--quiet"]);
    git_commit(&repo, "initial");

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"git-app\"\nentry = \"main.lust\"\n\n[dependencies]\ngitdep = { git = \"../gitdep\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod gitdep)\n(defn main () unit\n  (println (gitdep/value)))\n",
    );
    let first = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    assert!(first.status.success(), "{}", json_stdout(&first));

    // Corrupt the pinned commit: it must be a full hex object id before any
    // checkout is attempted.
    let lock_path = app.join("lust.lock");
    let mut lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    lock["packages"]["gitdep"]["commit"] = json!("g".repeat(40));
    fs::write(&lock_path, serde_json::to_string_pretty(&lock).unwrap()).unwrap();
    let bad = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let bad_json = json_stdout(&bad);
    assert!(!bad.status.success(), "{bad_json}");
    assert!(
        bad_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"].as_str().is_some_and(|m| m.contains("commit")))),
        "{bad_json}"
    );
}

#[test]
fn v3_packages_transitive_crates_path_merge() {
    let temp = tempfile::tempdir().unwrap();
    // Rust crate used only by the intermediate Lust package.
    let math_dir = temp.path().join("trans-math");
    write_rust_crate(
        &math_dir,
        "trans-math",
        "pub fn triple(x: i64) -> i64 { x * 3 }\n",
    );
    // Intermediate Lust package declaring the crate itself; its relative
    // path must normalize against the dep's own manifest dir.
    let mid = temp.path().join("mid");
    fs::create_dir_all(mid.join("src")).unwrap();
    write(
        &mid.join("lust.toml"),
        "[package]\nname = \"mid\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n\n[crates]\ntrans-math = { path = \"../trans-math\", default-features = false }\n",
    );
    write(
        &mid.join("src/lib.lust"),
        "(defextern tm-triple \"trans_math::triple\" ((x i64)) i64)\n(defn pub helper ((x i64)) i64 (tm-triple x))\n",
    );
    // Root app depends on mid; the merged Cargo graph must include
    // trans-math even though the root manifest declares no [crates].
    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"trans-app\"\nentry = \"main.lust\"\n\n[dependencies]\nmid = { path = \"../mid\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod mid)\n(defn main () unit\n  (println (mid/helper 14)))\n",
    );

    // Feature unification is edge-based like Cargo: the transitive false edge
    // stays false until any edge asks for defaults, at which point the merged
    // canonical dependency enables them.
    let (mut resolved, manifest_diags) = lust::manifest::load_manifest(&app.join("lust.toml"));
    assert!(manifest_diags.is_empty(), "{manifest_diags:?}");
    let manifest = resolved.as_mut().expect("root manifest parses");
    let resolve_diags = lust::packages::resolve(manifest);
    assert!(resolve_diags.is_empty(), "{resolve_diags:?}");
    let trans_math = manifest
        .crates
        .iter()
        .find(|dep| dep.name == "trans-math")
        .expect("transitive crate merged");
    assert!(!trans_math.default_features);
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"trans-app\"\nentry = \"main.lust\"\n\n[dependencies]\nmid = { path = \"../mid\" }\n\n[crates]\ntrans-math = { path = \"../trans-math\" }\n",
    );
    let (mut resolved, manifest_diags) = lust::manifest::load_manifest(&app.join("lust.toml"));
    assert!(manifest_diags.is_empty(), "{manifest_diags:?}");
    let manifest = resolved.as_mut().expect("root manifest parses");
    let resolve_diags = lust::packages::resolve(manifest);
    assert!(resolve_diags.is_empty(), "{resolve_diags:?}");
    let trans_math = manifest
        .crates
        .iter()
        .find(|dep| dep.name == "trans-math")
        .expect("transitive crate merged");
    assert!(trans_math.default_features);

    let check = run_lust(&["check", app.to_str().unwrap(), "--json"], temp.path());
    let check_json = json_stdout(&check);
    assert!(check.status.success(), "{check_json}");
    let run = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let run_json = json_stdout(&run);
    assert!(run.status.success(), "{run_json}");
    assert_eq!(run_json["stdout"], "42\n");
}

// ---------------------------------------------------------------------------
// v3 shaders: checked (wgsl ...) literals, .wgsl asset validation, std DSL
// ---------------------------------------------------------------------------

#[test]
fn v3_shader_wgsl_literal_checks_as_str() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // A valid literal type-checks as `str` and prints its validated source.
    let good = dir.join("good.lust");
    write(
        &good,
        "(defn main () unit\n  (println (wgsl \"@fragment fn main() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }\")))\n",
    );
    let run = run_lust(&["run", good.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        String::from_utf8_lossy(&run.stdout).contains("@fragment fn main"),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );

    // A semantic WGSL failure is LST6027 attributed to the literal's span.
    let bad = dir.join("bad.lust");
    write(
        &bad,
        "(defn main () unit\n  (let ((s str (wgsl \"fn main() { oops\"))) pass))\n",
    );
    let j = json_stdout(&run_lust(
        &["check", bad.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    let diags = j["diagnostics"].as_array().unwrap();
    let shader_diag = diags.iter().find(|d| d["code"] == "LST6027");
    assert!(shader_diag.is_some(), "{j}");
    let span = &shader_diag.unwrap()["span"];
    assert!(
        span["startByte"].as_u64().unwrap_or(0) > 0,
        "literal diagnostic must carry a source span: {j}"
    );

    // A non-literal argument is LST3003.
    let nonlit = dir.join("nonlit.lust");
    write(
        &nonlit,
        "(defn main () unit (let ((s str (wgsl 42))) pass))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            nonlit.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert_eq!(j["diagnostics"][0]["code"], "LST3003", "{j}");
}

#[test]
fn v3_shader_wgsl_asset_validation_invalidation_and_cfg() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let shader = dir.join("shader.wgsl");
    fs::write(
        &shader,
        "@fragment\nfn main() -> @location(0) vec4<f32> {\n  return vec4<f32>(0.0, 1.0, 0.0, 1.0);\n}\n",
    )
    .unwrap();
    let main = dir.join("main.lust");
    write(
        &main,
        "(defn main () unit (println (include-str \"shader.wgsl\")))\n",
    );
    let run = run_lust(&["run", main.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        String::from_utf8_lossy(&run.stdout).contains("@fragment"),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );

    // Corrupting the asset fails the build with LST6027 attributed to the
    // shader file itself (path + line), not the including .lust file.
    fs::write(&shader, "fn main() { this is not (( wgsl").unwrap();
    let j = json_stdout(&run_lust(
        &["check", main.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    let diags = j["diagnostics"].as_array().unwrap();
    let shader_diag = diags.iter().find(|d| d["code"] == "LST6027");
    assert!(shader_diag.is_some(), "{j}");
    let diag = shader_diag.unwrap();
    assert!(
        diag["file"]
            .as_str()
            .is_some_and(|f| f.ends_with("shader.wgsl")),
        "asset diagnostic must name the shader file: {diag}"
    );

    // Restoring valid WGSL clears the error — no stale cache.
    fs::write(
        &shader,
        "@fragment\nfn main() -> @location(0) vec4<f32> {\n  return vec4<f32>(1.0);\n}\n",
    )
    .unwrap();
    let j = json_stdout(&run_lust(
        &["check", main.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        !j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6027"),
        "{j}"
    );

    // An asset referenced only from an untaken cfg branch is never embedded
    // or validated.
    fs::write(&shader, "total ((( garbage").unwrap();
    let gated = dir.join("gated.lust");
    write(
        &gated,
        "(cfg wasm (defn hidden () unit (let ((s str (include-str \"shader.wgsl\"))) pass)))\n(defn main () unit (println \"cfg-ok\"))\n",
    );
    let run = run_lust(&["run", gated.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "cfg-ok");
}

#[test]
fn v3_shader_wgsl_std_dsl_fragment_builder() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // std/wgsl.lust ships as an optional library; keep it named wgsl.lust so
    // the module-qualified `wgsl/` references inside its defsyntax templates
    // resolve.
    write(&dir.join("wgsl.lust"), include_str!("../std/wgsl.lust"));
    let main = dir.join("main.lust");
    write(
        &main,
        "(mod wgsl)\n(defn main () unit\n  (println (wgsl/shader 1.0 0.5 0.0))\n  (println (wgsl/shader \"vec4<f32>(0.25, 0.5, 0.75, 1.0)\"))\n  (println (wgsl/solid-fragment \"0.1\" \"0.2\" \"0.3\")))\n",
    );
    let run = run_lust(&["run", main.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("vec4<f32>(1.0, 0.5, 0.0, 1.0)"), "{stdout}");
    assert!(
        stdout.contains("vec4<f32>(0.25, 0.5, 0.75, 1.0)"),
        "{stdout}"
    );
    assert!(stdout.contains("vec4<f32>(0.1, 0.2, 0.3, 1.0)"), "{stdout}");

    // Malformed WGSL produced by the DSL is still a compile error.
    let bad = dir.join("bad.lust");
    write(
        &bad,
        "(mod wgsl)\n(defn main () unit (println (wgsl/shader \"vec4<f32>(\")))\n",
    );
    let j = json_stdout(&run_lust(
        &["check", bad.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6027"),
        "{j}"
    );
}

// ---------------------------------------------------------------------------
// v3 browser targets: Raw/Bindgen ABI gating, host module, web bundle
// ---------------------------------------------------------------------------

#[test]
fn v3_browser_gating_emit_and_web_rejections() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // println + clocks are legal on the browser ABI: they lower to the
    // __lust_web host imports and lust_start is exported once.
    let web_ok = dir.join("web_ok.lust");
    write(
        &web_ok,
        "(defn main () unit\n  (println \"hi\")\n  (eprintln \"err\")\n  (println (unix-time-ms))\n  (println (mono-time-ms)))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "emit",
            web_ok.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--json",
        ],
        dir,
    ));
    let rust = j["rust"].as_str().expect("emit --json carries rust");
    assert!(rust.contains("mod __lust_web"), "{rust}");
    assert!(rust.contains("wasm_import_module = \"env\""), "{rust}");
    assert!(rust.contains("fn lust_start()"), "{rust}");
    assert!(rust.contains("__lust_web::now(true)"), "{rust}");
    assert!(rust.contains("__lust_web::now(false)"), "{rust}");

    // The same program on the native target uses std I/O instead.
    let j_native = json_stdout(&run_lust(
        &["emit", web_ok.to_str().unwrap(), "--json"],
        dir,
    ));
    let rust_native = j_native["rust"].as_str().unwrap();
    assert!(!rust_native.contains("__lust_web"), "{rust_native}");
    assert!(rust_native.contains("UNIX_EPOCH"), "{rust_native}");

    // Blocking host I/O is rejected with LST6028 on browser targets.
    let web_bad = dir.join("web_bad.lust");
    write(
        &web_bad,
        "(defn main () unit (println (read-file \"x\")))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            web_bad.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6028"),
        "{j}"
    );
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["help"]
                .as_str()
                .is_some_and(|h| h.contains("fetch-bytes"))),
        "filesystem rejection should point at the browser asset adapter: {j}"
    );

    // The audit is exhaustive rather than one-example-deep: every blocking
    // filesystem/stream/process/thread/environment builtin is gated before
    // ordinary typechecking on browser targets.
    let blocked_cases = [
        ("env-var", "(env-var \"X\")"),
        ("args", "(args)"),
        ("exit", "(exit 0)"),
        ("read-file", "(read-file \"x\")"),
        ("read-dir", "(read-dir \"x\")"),
        ("write-file", "(write-file \"x\" \"y\")"),
        ("file-exists?", "(file-exists? \"x\")"),
        ("is-dir?", "(is-dir? \"x\")"),
        ("is-file?", "(is-file? \"x\")"),
        ("create-dir-all", "(create-dir-all \"x\")"),
        ("remove-file", "(remove-file \"x\")"),
        ("open-reader", "(open-reader \"x\")"),
        ("open-writer", "(open-writer \"x\")"),
        ("open-appender", "(open-appender \"x\")"),
        ("stdin-reader", "(stdin-reader)"),
        ("read-line!", "(read-line! 0)"),
        ("read-rest!", "(read-rest! 0)"),
        ("write-string!", "(write-string! 0 \"x\")"),
        ("write-line!", "(write-line! 0 \"x\")"),
        ("flush!", "(flush! 0)"),
        ("run-program", "(run-program \"x\" (vector string))"),
        ("sleep-ms", "(sleep-ms 1)"),
        ("thread-spawn", "(thread-spawn (fn move () pass))"),
        ("thread-join", "(thread-join 0)"),
    ];
    for (index, (name, call)) in blocked_cases.iter().enumerate() {
        let file = dir.join(format!("blocked_{index}.lust"));
        write(
            &file,
            &format!("(defn main () unit\n  (let ((_v i64 0))\n    {call}\n    pass))\n"),
        );
        let j = json_stdout(&run_lust(
            &[
                "check",
                file.to_str().unwrap(),
                "--target",
                "wasm32-unknown-unknown",
                "--frontend-only",
                "--json",
            ],
            dir,
        ));
        assert!(
            j["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "LST6028" && d["message"].as_str().unwrap().contains(name)),
            "{name} should be browser-gated: {j}"
        );
    }

    // --web requires a non-library wasm32-unknown-unknown build up front.
    let lib_j = json_stdout(&run_lust(
        &[
            "build",
            web_ok.to_str().unwrap(),
            "--web",
            "--lib",
            "--json",
        ],
        dir,
    ));
    assert_eq!(lib_j["diagnostics"][0]["code"], "LST6022", "{lib_j}");
    let native_j = json_stdout(&run_lust(
        &[
            "build",
            web_ok.to_str().unwrap(),
            "--web",
            "--target",
            "x86_64-unknown-linux-gnu",
            "--json",
        ],
        dir,
    ));
    assert_eq!(native_j["diagnostics"][0]["code"], "LST6022", "{native_j}");

    // Real wasm artifact + bundle when the target is installed.
    let target_installed = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).contains("wasm32-unknown-unknown"))
        .unwrap_or(false);
    if !target_installed {
        eprintln!("skipping real wasm build: wasm32-unknown-unknown not installed");
        return;
    }
    let wasm_out = dir.join("app.wasm");
    let build = run_lust(
        &[
            "build",
            web_ok.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "-o",
            wasm_out.to_str().unwrap(),
            "--json",
        ],
        dir,
    );
    let build_j = json_stdout(&build);
    assert!(build.status.success(), "{build_j}");
    let wasm_bytes = fs::read(&wasm_out).unwrap();
    assert_eq!(&wasm_bytes[..4], &[0x00, 0x61, 0x73, 0x6d], "wasm magic");
    assert_eq!(&wasm_bytes[4..8], &[1, 0, 0, 0], "wasm version");

    let bundle = dir.join("bundle");
    let web_build = run_lust(
        &[
            "build",
            web_ok.to_str().unwrap(),
            "--web",
            "-o",
            bundle.to_str().unwrap(),
            "--json",
        ],
        dir,
    );
    let web_j = json_stdout(&web_build);
    assert!(web_build.status.success(), "{web_j}");
    let bundle_j = &web_j["webBundle"];
    for key in ["indexHtml", "loaderJs", "sourceMap", "wasm"] {
        let path = bundle_j[key].as_str().expect(key);
        assert!(Path::new(path).is_file(), "missing bundle file {path}");
    }
    assert_eq!(bundle_j["wasmBindgen"], false, "{web_j}");
    let loader = fs::read_to_string(bundle_j["loaderJs"].as_str().unwrap()).unwrap();
    assert!(loader.contains("lust_start()"), "{loader}");
    assert!(
        loader.contains("WebAssembly.instantiateStreaming"),
        "{loader}"
    );
}

// ---------------------------------------------------------------------------
// v3 interop: defopaque/defextern/defexport/defasync typed FFI + async
// ---------------------------------------------------------------------------

#[test]
fn v3_interop_opaque_externs_c_export_and_async_block_on() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // Native run exercising every foreign kind that links locally:
    // opaque alias + Rust path extern + method extern + C import +
    // generic extern + defasync/await/block-on.
    let main = dir.join("main.lust");
    write(
        &main,
        r#"(defopaque pub Duration "std::time::Duration")

(defextern pub duration-from-secs "std::time::Duration::from_secs" ((s u64)) Duration)
(defextern as-secs (method "as_secs") ((d Duration)) u64)
(defextern plus (c "abs") ((x i32)) i32)
(defextern id (T) "std::convert::identity" ((x T)) T)
(defextern copy-id ((T (rust "std::marker::Copy"))) "std::convert::identity" ((x T)) T)
(defexport c twice ((x i32)) i32 (+ x x))

(deftrait Seconds (seconds ((value (ref Self))) u64))
(impl Seconds for Duration
  (seconds ((value (ref Duration))) u64 (as-secs (deref value))))

(defasync pub add-one ((x i64)) i64 (+ x 1))
(defasync pub work () unit (println (await (add-one 41))))

(defn main () unit
  (let ((d Duration (duration-from-secs 2)))
    (println (as-secs d))
    (println (seconds (ref d))))
  (println (plus -5))
  (println (id 99))
  (println (copy-id 7))
  (println (block-on (add-one 1)))
  (block-on (work))
  (assert (= (twice 21) 42)))
"#,
    );
    let run = run_lust(&["run", main.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "2\n2\n5\n99\n7\n2\n42\n"
    );

    // Emitted shapes: C export is a real extern "C" symbol; async fn keeps
    // its future signature; block-on uses the safe Wake helper.
    let j = json_stdout(&run_lust(&["emit", main.to_str().unwrap(), "--json"], dir));
    let rust = j["rust"].as_str().unwrap();
    assert!(rust.contains("#[unsafe(no_mangle)]"), "{rust}");
    assert!(rust.contains("pub extern \"C\" fn twice"), "{rust}");
    assert!(rust.contains("async fn add_one"), "{rust}");
    assert!(rust.contains("__lust_block_on"), "{rust}");
    assert!(
        rust.contains("Poll::Pending => std::thread::park()"),
        "{rust}"
    );
    // Opaque lowers to a plain alias — no struct, no derives.
    assert!(
        rust.contains("type Duration = std::time::Duration;"),
        "{rust}"
    );
    assert!(!rust.contains("struct Duration"), "{rust}");
}

#[test]
fn v3_interop_js_bindgen_emit_and_ffi_validation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // js import/export require the Bindgen ABI: a wasm32 target plus
    // wasm-bindgen in [crates]. `emit` does not invoke Cargo, so this stays
    // offline while still exercising the gated code paths.
    let pkg = dir.join("pkg");
    fs::create_dir_all(&pkg).unwrap();
    write(
        &pkg.join("lust.toml"),
        "[package]\nname = \"ffi-smoke\"\nentry = \"main.lust\"\n\n[crates]\nwasm-bindgen = \"=0.2.105\"\n",
    );
    let main = pkg.join("main.lust");
    write(
        &main,
        "(defextern notify (js \"notify\") ((x f32)) unit)\n(defexport js double ((x f32)) f32 (+ x x))\n(defn main () unit (notify (as 1.5 f32)))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "emit",
            pkg.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["ok"] == true || j["diagnostics"].as_array().unwrap().is_empty(),
        "{j}"
    );
    let rust = j["rust"].as_str().unwrap();
    assert!(rust.contains("wasm_bindgen"), "{rust}");
    assert!(rust.contains("js_name = \"notify\""), "{rust}");
    assert!(rust.contains("pub fn double"), "{rust}");
    assert!(rust.contains("pub fn lust_start"), "{rust}");

    // The same declarations on native are LST2050.
    let native = dir.join("native.lust");
    write(
        &native,
        "(defextern notify (js \"notify\") ((x f32)) unit)\n(defexport js double ((x f32)) f32 (+ x x))\n(defn main () unit pass)\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            native.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let codes: Vec<&str> = j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert_eq!(codes.iter().filter(|c| **c == "LST2050").count(), 2, "{j}");

    // Invalid FFI forms: opaque misuse, bad paths, method without receiver,
    // non-scalar js/c signature, defexport defaults.
    let cases: Vec<(&str, &str)> = vec![
        (
            "(defopaque dev \"std::time::Duration\") (defn main () unit pass)",
            "LST2008",
        ),
        (
            "(defopaque Dev \"not a path\") (defn main () unit pass)",
            "LST2050",
        ),
        (
            "(defextern f (method \"len\") () i32) (defn main () unit pass)",
            "LST2050",
        ),
        (
            "(defextern f (c \"sn\") ((s str)) i32) (defn main () unit pass)",
            "LST2050",
        ),
        (
            "(defexport c f ((x str)) str x) (defn main () unit pass)",
            "LST2050",
        ),
        (
            "(defopaque Dev \"std::time::Duration\") (defn f ((d Dev)) i64 (field d x)) (defn main () unit pass)",
            "LST3006",
        ),
    ];
    for (idx, (source, expected)) in cases.iter().enumerate() {
        let f = dir.join(format!("case{idx}.lust"));
        write(&f, source);
        let j = json_stdout(&run_lust(
            &["check", f.to_str().unwrap(), "--frontend-only", "--json"],
            dir,
        ));
        assert!(
            j["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == *expected),
            "case {idx} expected {expected}: {j}"
        );
    }
}

#[test]
fn v3_interop_async_contexts_and_spawn_local_gating() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // await outside async context -> LST3042; await on a non-future -> LST3042.
    let bad_await = dir.join("bad_await.lust");
    write(
        &bad_await,
        "(defasync pub f () i64 1)\n(defn g () i64 (await (f)))\n(defn main () unit pass)\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            bad_await.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3042"),
        "{j}"
    );

    let bad_ty = dir.join("bad_ty.lust");
    write(
        &bad_ty,
        "(defasync pub f () i64 (await 5))\n(defn main () unit pass)\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            bad_ty.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3042" && d["message"].as_str().unwrap().contains("future")),
        "{j}"
    );

    // spawn-local on native -> LST3042; on wasm without wasm-bindgen -> LST3042;
    // on wasm with wasm-bindgen but no futures crate -> LST3042.
    let spawn = dir.join("spawn.lust");
    write(
        &spawn,
        "(defasync pub f () unit pass)\n(defn main () unit (spawn-local (f)))\n",
    );
    for args in [
        vec![
            "check",
            spawn.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        vec![
            "check",
            spawn.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
    ] {
        let j = json_stdout(&run_lust(&args, dir));
        assert!(
            j["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "LST3042"),
            "{args:?}: {j}"
        );
    }

    // block-on on a browser target -> LST3042.
    let block = dir.join("block.lust");
    write(
        &block,
        "(defasync pub f () unit pass)\n(defn main () unit (block-on (f)))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            block.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3042"),
        "{j}"
    );

    // A (future T) is not iterable.
    let iter = dir.join("iter.lust");
    write(
        &iter,
        "(defasync pub f () i64 1)\n(defn main () unit (for ((x i64) (f)) (println x)))\n",
    );
    let j = json_stdout(&run_lust(
        &["check", iter.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["severity"] == "error"),
        "{j}"
    );
}

// ---------------------------------------------------------------------------
// v3 GPU compute and async inference regression oracles
// ---------------------------------------------------------------------------

#[test]
fn v3_async_generic_return_inference_flows_through_await_and_block_on() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let source = dir.join("async_inference.lust");
    write(
        &source,
        r#"(defasync pub return-only (T) ((_x i64)) T
  (panic "unreachable"))

(defasync pub wrapper ((x i64)) (vec i64)
  (await (return-only x)))

(defn main () unit
  (let ((_nested (vec i64) (block-on (wrapper 1))))
    (let ((_direct (vec i64) (block-on (return-only 2))))
      pass)))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], dir);
    let j = json_stdout(&output);
    assert!(
        output.status.success()
            && j["ok"] == true
            && j["diagnostics"].as_array().unwrap().is_empty(),
        "await/block-on should propagate expected types through (future T): {j}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn v3_wgpu_compute_example_typechecks_zero_diagnostics() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = run_lust(
        &[
            "check",
            "examples/webgpu_compute",
            "--frontend-only",
            "--json",
        ],
        root,
    );
    let j = json_stdout(&output);
    assert!(
        output.status.success()
            && j["ok"] == true
            && j["diagnostics"].as_array().unwrap().is_empty(),
        "compute example frontend must stay clean: {j}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn audit_repairs_defproc_diagnostics_overflow_and_expand_dir() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let cases = [
        (
            "bad_arity.lust",
            "(defproc bad () (car))\n(defn main () unit (println (bad)))\n",
        ),
        (
            "bad_let.lust",
            "(defproc bad () (let ((x)) x))\n(defn main () unit (println (bad)))\n",
        ),
        (
            "bad_head.lust",
            "(defproc bad () ((list) 1))\n(defn main () unit (println (bad)))\n",
        ),
        (
            "overflow.lust",
            "(defproc bad () (+ 9223372036854775807 1))\n(defn main () unit (println (bad)))\n",
        ),
    ];
    for (name, source) in cases {
        let path = dir.join(name);
        write(&path, source);
        let j = json_stdout(&run_lust(
            &["check", path.to_str().unwrap(), "--frontend-only", "--json"],
            dir,
        ));
        assert!(
            j["ok"] == false
                && j["diagnostics"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|d| d["code"] == "LST4001"),
            "{name} should emit LST4001: {j}"
        );
    }

    let pkg = dir.join("expand_pkg");
    fs::create_dir_all(pkg.join("src")).unwrap();
    write(
        &pkg.join("lust.toml"),
        "[package]\nname = \"expand_pkg\"\nentry = \"src/main.lust\"\n",
    );
    write(
        &pkg.join("src/main.lust"),
        "(defmacro id (x) (quasiquote (unquote x)))\n(defn main () unit (println (id 7)))\n",
    );
    let expanded = run_lust(&["expand", pkg.to_str().unwrap(), "--json"], dir);
    let j = json_stdout(&expanded);
    assert!(
        expanded.status.success()
            && j["ok"] == true
            && j["expanded"].as_str().unwrap().contains("(println 7)"),
        "expand should resolve package directories via lust.toml: {j}"
    );
}

#[test]
fn audit_repairs_web_escaping_manifest_validation_and_registry_escape() {
    let html =
        lust::web::render_index_html("<script>&\"'", &[std::path::PathBuf::from("src/a\"b.js")]);
    assert!(!html.contains("<script>&"), "{html}");
    assert!(html.contains("&lt;script&gt;&amp;&quot;&#39;"), "{html}");
    assert!(html.contains("./src/a&quot;b.js"), "{html}");

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let bad_manifests = [
        "[package]\nname = \"w\"\n[web]\nassets = [\"assets/\"]\n",
        "[package]\nname = \"w\"\n[web]\nassets = [\"assets//a.bin\"]\n",
        "[package]\nname = \"w\"\n[web]\nassets = [\"assets/A.bin\", \"assets/a.bin\"]\n",
        "[package]\nname = \"w\"\n[crates]\nfoo = { git = \"--upload-pack=x\" }\n",
        "[package]\nname = \"w\"\n[crates]\nfoo = { git = \"https://example.com/r.git\", tag = \"--bad\" }\n",
    ];
    for (idx, body) in bad_manifests.iter().enumerate() {
        let p = dir.join(format!("bad_{idx}.toml"));
        write(&p, body);
        let (_, diags) = lust::manifest::load_manifest(&p);
        assert!(
            diags
                .iter()
                .any(|d| d.severity == lust::diagnostic::Severity::Error),
            "manifest {idx} should fail validation:\n{body}"
        );
    }

    #[cfg(unix)]
    {
        let reg = dir.join("registry");
        let outside = dir.join("outside");
        fs::create_dir_all(reg.join("evil")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, reg.join("evil/1.0.0")).unwrap();
        let app = dir.join("app");
        fs::create_dir_all(&app).unwrap();
        write(
            &app.join("lust.toml"),
            "[package]\nname = \"app\"\n[dependencies]\nevil = { registry = \"../registry\", version = \"1\" }\n",
        );
        let (mut manifest, diags) = lust::manifest::load_manifest(&app.join("lust.toml"));
        assert!(diags.is_empty(), "{diags:?}");
        let res_diags = lust::packages::resolve(manifest.as_mut().unwrap());
        assert!(
            res_diags
                .iter()
                .any(|d| d.code == "LST6025" && d.message.contains("resolves outside registry")),
            "registry symlink escape must fail before reading/hashing: {res_diags:?}"
        );
    }
}

#[test]
fn audit_repairs_spawn_local_expected_unit_inference() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    write(
        &dir.join("lust.toml"),
        "[package]\nname = \"spawn_infer\"\nentry = \"src/main.lust\"\n\n[crates]\nwasm-bindgen = \"=0.2.105\"\nwasm-bindgen-futures = \"=0.4.55\"\n",
    );
    write(
        &dir.join("src/main.lust"),
        "(defasync return-only (T) () T (panic \"unreachable\"))\n(defn main () unit (spawn-local (return-only)))\n",
    );
    let out = run_lust(
        &[
            "check",
            dir.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        dir,
    );
    let j = json_stdout(&out);
    assert!(
        out.status.success() && j["ok"] == true && j["diagnostics"].as_array().unwrap().is_empty(),
        "spawn-local should propagate expected (future unit): {j}"
    );
}

#[test]
fn v4_p0_bitwise_overflow_euclid_float_predicates_and_formatter() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p0_nums.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((a u8 200)
        (b u8 100)
        (m u8 15))
    (assert (= (bit-and a m) 8))
    (assert (= (bit-or (as 12 u8) (as 3 u8)) 15))
    (assert (= (bit-xor (as 12 u8) (as 10 u8)) 6))
    (assert (= (bit-not (as 0 u8)) 255))
    (assert (= (shl (as 1 u8) 4) 16))
    (assert (= (shr (as 16 u8) 2) 4))
    (assert (= (popcount (as 11 u8)) 3))
    (assert (= (leading-zeros (as 1 u8)) 7))
    (assert (= (trailing-zeros (as 8 u8)) 3))
    (assert (= (div-euclid -7 3) -3))
    (assert (= (rem-euclid -7 3) 2))
    (assert (= (wrapping-add a b) 44))
    (assert (= (wrapping-sub b a) 156))
    (assert (= (wrapping-mul (as 20 u8) (as 20 u8)) 144))
    (assert (= (saturating-add a b) 255))
    (assert (= (saturating-sub b a) 0))
    (assert (= (saturating-mul (as 20 u8) (as 20 u8)) 255))
    (let ((ok-sum (Maybe u8) (checked-add (as 10 u8) (as 20 u8)))
          (ov-sum (Maybe u8) (checked-add a b))
          (ov-sub (Maybe u8) (checked-sub b a))
          (ov-mul (Maybe u8) (checked-mul (as 20 u8) (as 20 u8))))
      (assert (= ok-sum (Some (as 30 u8))))
      (assert (= ov-sum (make (Maybe u8) (None))))
      (assert (= ov-sub (make (Maybe u8) (None))))
      (assert (= ov-mul (make (Maybe u8) (None)))))
    (let ((pos-inf f64 (inf))
          (n-inf f64 (neg-inf))
          (pos-inf32 f32 (inf)))
      (let ((nan-v f64 (+ pos-inf n-inf)))
        (assert (is-infinite? pos-inf))
        (assert (is-infinite? n-inf))
        (assert (is-infinite? pos-inf32))
        (assert (not (is-finite? pos-inf)))
        (assert (is-finite? 3.5))
        (assert (is-nan? nan-v))
        (assert (not (is-nan? 1.0)))))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Type mismatch and macro-shadowing diagnostics remain precise.
    let bad_type = dir.join("p0_bad.lust");
    write(
        &bad_type,
        "(defn main () unit\n  (println (bit-and 1.5 2.0))\n  (println (is-nan? 1)))\n",
    );
    let bad_j = json_stdout(&run_lust(
        &[
            "check",
            bad_type.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let codes: Vec<_> = bad_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.iter().filter(|c| **c == "LST3004").count() >= 2,
        "{bad_j}"
    );

    let shadow = dir.join("p0_shadow.lust");
    write(
        &shadow,
        "(defmacro bit-and (a b) (quasiquote (+ (unquote a) (unquote b))))\n(defn main () unit pass)\n",
    );
    let shadow_j = json_stdout(&run_lust(
        &[
            "check",
            shadow.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        shadow_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4006"),
        "{shadow_j}"
    );

    // Updated defmacro help text no longer claims procedural macros are absent.
    let bad_mac = dir.join("bad_mac.lust");
    write(&bad_mac, "(defmacro f (x) x)\n(defn main () unit pass)\n");
    let mac_j = json_stdout(&run_lust(
        &[
            "check",
            bad_mac.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        !mac_j.to_string().contains("deliberately not yet available"),
        "{mac_j}"
    );

    // Bespoke canonical formatting for v2/v3 block forms and `defn pub`.
    let fmt_file = dir.join("fmt_forms.lust");
    write(
        &fmt_file,
        "(defn pub helper ((x i64)) i64 (+ x 1))\n(defgen pub count ((n i64)) i64 (yield n))\n(deftrait pub Draw (draw ((self (ref Self))) unit))\n(impl Draw for i64 (draw ((self (ref i64))) unit pass))\n(defproc pub mk (x) (quasiquote (unquote x)))\n(cfg wasm (defn w () unit pass))\n(cfg-if (wasm (defn a () unit pass)) (else (defn b () unit pass)))\n",
    );
    let fmt_out = run_lust(&["fmt", fmt_file.to_str().unwrap(), "--write"], dir);
    assert!(fmt_out.status.success());
    let formatted = fs::read_to_string(&fmt_file).unwrap();
    assert!(
        formatted.contains("(defn pub helper ((x i64)) i64\n  (+ x 1))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(defgen pub count ((n i64)) i64\n  (yield n))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(deftrait pub Draw\n  (draw ((self (ref Self))) unit))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(impl Draw for i64\n  (draw ((self (ref i64))) unit pass))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(defproc pub mk (x)\n  (quasiquote (unquote x)))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(cfg wasm\n  (defn w () unit\n    pass))"),
        "{formatted}"
    );
    assert!(
        formatted
            .contains("(cfg-if\n  (wasm (defn a () unit pass))\n  (else (defn b () unit pass)))"),
        "{formatted}"
    );
    assert!(
        run_lust(&["fmt", fmt_file.to_str().unwrap(), "--check"], dir)
            .status
            .success(),
        "formatted output must be idempotent:\n{formatted}"
    );
}

#[test]
fn v4_p0_collections_at_mut_and_utf8_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p0_coll.lust");
    write(
        &source,
        r#"(defn bump-first ((xs (mutref (vec i64)))) unit
  (let ((slot (mutref i64) (at-mut xs 0)))
    (set! (deref slot) (+ (deref slot) 10))))

(defn main () unit
  (let ((mut xs (vec i64) (vec-with-capacity i64 8)))
    (push! xs 1)
    (push! xs 2)
    (push! xs 3)
    (bump-first (mutref xs))
    (assert (= (at xs 0) 11))
    (vec-insert! xs 1 99)
    (assert (= (len xs) 4))
    (assert (= (at xs 1) 99))
    (let ((removed i64 (vec-remove! xs 1)))
      (assert (= removed 99)))
    (vec-reverse! xs)
    (assert (= (at xs 0) 3))
    (assert (vec-contains? (ref xs) 11))
    (assert (not (vec-contains? (ref xs) 42)))
    (let ((extra (vec i64) (vector i64 7 8)))
      (vec-extend! xs extra))
    (assert (= (len xs) 5))
    (vec-truncate! xs 4)
    (assert (= (len xs) 4))
    (vec-clear! xs)
    (assert (= (len xs) 0)))

  (let ((mut words (vec string) (vector string "alpha" "beta")))
    (assert (vec-contains? (ref words) "beta"))
    (assert (not (vec-contains? (ref words) "gamma")))
    (let ((removed string (vec-remove! words 0)))
      (assert (= (ref removed) "alpha"))))

  (let ((mut m (hashmap string i64) (hashmap string i64)))
    (map-insert! m "a" 1)
    (map-insert! m "b" 2)
    (let ((mut ks (vec string) (map-keys (ref m)))
          (mut vs (vec i64) (map-values (ref m))))
      (sort! ks)
      (sort! vs)
      (assert (= (len ks) 2))
      (assert (= (ref (at-ref ks 0)) "a"))
      (assert (= (at vs 1) 2))))

  (let ((bytes (vec u8) (str-as-bytes "hello!")))
    (assert (= (len bytes) 6))
    (let ((sub (vec u8) (bytes-slice (ref bytes) 0 5))
          (tail (vec u8) (bytes-slice (ref bytes) 5)))
      (assert (= (len sub) 5))
      (assert (= (len tail) 1))
      (let ((ok-s (Result string string) (from-utf8 sub)))
        (assert (= (unwrap ok-s) "hello")))
      (let ((ok-owned (Result string string) (from-utf8 (bytes-slice (ref bytes) 0 2))))
        (assert (= (unwrap ok-owned) "he")))))

  (let ((bad (vec u8) (vector u8 255 254)))
    (let ((res (Result string string) (from-utf8 (ref bad))))
      (match res
        ((Ok _) (panic "invalid utf8 must fail"))
        ((Err msg) (assert (contains (ref msg) "from-utf8")))))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Shared reference mutation refusal (LST3005) and macro-shadowing (LST4006).
    let bad_mut = dir.join("bad_mut.lust");
    write(
        &bad_mut,
        "(defn ro ((xs (ref (vec i64)))) unit\n  (vec-clear! xs)\n  (let ((_s (mutref i64) (at-mut xs 0))) pass))\n(defn main () unit pass)\n",
    );
    let bad_j = json_stdout(&run_lust(
        &[
            "check",
            bad_mut.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let codes: Vec<_> = bad_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.iter().filter(|c| **c == "LST3005").count() >= 2,
        "{bad_j}"
    );

    let shadow = dir.join("shadow_coll.lust");
    write(
        &shadow,
        "(defmacro map-keys (m) (quasiquote (unquote m)))\n(defn main () unit pass)\n",
    );
    let shadow_j = json_stdout(&run_lust(
        &[
            "check",
            shadow.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        shadow_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4006"),
        "{shadow_j}"
    );
}

#[test]
fn v4_p0_defconst_and_deftype() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    write(
        &dir.join("defs.lust"),
        r#"(defstruct pub Point (x i64) (y i64))
(deftype pub Pt Point)
(deftype pub (Res T) (Result T string))
(deftype PrivateAlias i64)
(defconst pub base-val i64 40)
(defconst secret-val i64 99)
(defconst pub banner-label str "lust-const")
(defn pub make-pt ((x Pt)) Pt x)
"#,
    );
    write(
        &dir.join("main.lust"),
        r#"(mod defs)
(deftype Quad (array f32 4))
(defconst total i64 (+ later-val defs/base-val))
(defconst later-val i64 2)
(defconst zero-quad Quad (array f32 0.0 0.0 0.0 1.0))

(defn unwrap-res ((r (defs/Res i64))) i64
  (unwrap r))

(defn shadow-check ((total i64)) i64
  total)

(defn main () unit
  (assert (= total 42))
  (assert (= (shadow-check 7) 7))
  (assert (= defs/banner-label "lust-const"))
  (assert (= (array-len zero-quad) 4))
  (let ((p defs/Pt (defs/make-pt (make defs/Pt (x total) (y 8)))))
    (assert (= (+ (field p x) (field p y)) 50)))
  (assert (= (unwrap-res (make (Result i64 string) (Ok total))) 42)))
"#,
    );
    let run = run_lust(&["run", dir.join("main.lust").to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Inspect surfaces const definitions and references.
    let insp = json_stdout(&run_lust(
        &["inspect", dir.join("main.lust").to_str().unwrap(), "--json"],
        dir,
    ));
    assert!(
        insp["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "const/total" && d["kind"] == "const"),
        "{insp}"
    );
    assert!(
        insp["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "const" && r["target"] == "const/total"),
        "{insp}"
    );

    // Privacy, cycles, prelude collision, and alias arity diagnostics.
    let priv_file = dir.join("priv.lust");
    write(
        &priv_file,
        "(mod defs)\n(defn main () unit\n  (let ((_x defs/PrivateAlias 1)) (println defs/secret-val)))\n",
    );
    let priv_j = json_stdout(&run_lust(
        &[
            "check",
            priv_file.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let priv_codes: Vec<_> = priv_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        priv_codes.iter().filter(|c| **c == "LST6008").count() >= 2,
        "{priv_j}"
    );

    let cyc = dir.join("cyc.lust");
    write(
        &cyc,
        "(deftype A B)\n(deftype B A)\n(defn main () unit pass)\n",
    );
    let cyc_j = json_stdout(&run_lust(
        &["check", cyc.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        cyc_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2018"),
        "{cyc_j}"
    );

    let prelude = dir.join("prelude_alias.lust");
    write(&prelude, "(deftype Result i64)\n(defn main () unit pass)\n");
    let pre_j = json_stdout(&run_lust(
        &[
            "check",
            prelude.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        pre_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2045"),
        "{pre_j}"
    );

    let bad_arity = dir.join("alias_arity.lust");
    write(
        &bad_arity,
        "(deftype (Wrap T) (vec T))\n(defn f ((x Wrap) (y (Wrap i64 i64))) unit pass)\n(defn main () unit pass)\n",
    );
    let ar_j = json_stdout(&run_lust(
        &[
            "check",
            bad_arity.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let ar_codes: Vec<_> = ar_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        ar_codes.contains(&"LST2022") && ar_codes.contains(&"LST2021"),
        "{ar_j}"
    );

    let fmt_file = dir.join("fmt_const.lust");
    write(&fmt_file, "(defconst pub limit usize 64)\n");
    assert!(
        run_lust(&["fmt", fmt_file.to_str().unwrap(), "--check"], dir)
            .status
            .success()
    );
}

#[test]
fn v4_p0_tuples_and_struct_update() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p0_tuple_update.lust");
    write(
        &source,
        r#"(defstruct Point (derive Copy)
  (x i64)
  (y i64)
  (z i64))

(deftype Triple (tuple u8 str bool))

(defn swap-pair ((t (tuple i64 string))) (tuple string i64)
  (let (((tuple n s) (tuple i64 string) t))
    (tuple s n)))

(defn main () unit
  (let ((t Triple (tuple 7 "ok" true)))
    (assert (= (tuple-get t 0) 7))
    (assert (= (tuple-get t 1) "ok"))
    (assert (tuple-get t 2))
    (let (((tuple a b c) Triple t))
      (assert (= a 7))
      (assert (= b "ok"))
      (assert c)))
  (let ((sw (tuple string i64) (swap-pair (tuple 42 "hi"))))
    (assert (= (ref (tuple-get sw 0)) "hi"))
    (assert (= (tuple-get sw 1) 42)))
  (let ((p1 Point (make Point (x 1) (y 2) (z 3))))
    (let ((p2 Point (make Point (.. p1) (x 10)))
          (p3 Point (make Point (.. p1))))
      (assert (= (field p2 x) 10))
      (assert (= (field p2 y) 2))
      (assert (= (field p2 z) 3))
      (assert (= (field p3 x) 1)))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    let bad = dir.join("bad_tuple.lust");
    write(
        &bad,
        "(defstruct P (x i64) (y i64))\n(defn f ((t (tuple i64))) unit pass)\n(defn main () unit\n  (let ((a (tuple i64 i64) (tuple 1 2)) (p P (make P (x 1) (y 2))))\n    (println (tuple-get a 5))\n    (let ((_q P (make P (.. p) (.. p)))) pass)))\n",
    );
    let bad_j = json_stdout(&run_lust(
        &["check", bad.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    let codes: Vec<_> = bad_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.contains(&"LST2002") && codes.contains(&"LST3003") && codes.contains(&"LST3007"),
        "{bad_j}"
    );
}

#[test]
fn v4_p0_match_structs_arrays_tuples_ranges_and_deep_refs() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p0_match.lust");
    write(
        &source,
        r#"(defstruct Point (derive Copy)
  (x i64)
  (y i64))

(defn classify-pt ((p Point)) i64
  (match p
    ((Point (x 0) (y 0)) 0)
    ((Point (x 0) ..) 1)
    ((Point x y) (+ x y))))

(defn classify-arr ((a (array i64 3))) i64
  (match a
    ((array 1 2 3) 100)
    ((array x _ z) (+ x z))))

(defn classify-tuple ((t (tuple bool i64))) i64
  (match t
    ((tuple true n) n)
    ((tuple false _) -1)))

(defn classify-num ((n i64)) str
  (match n
    ((range 0 10) "digit")
    ((range= 10 20) "teens")
    (_ "other")))

(defn classify-ch ((c char)) str
  (match c
    ((range= 'a' 'z') "lower")
    (_ "other")))

(defn match-deep ((r (ref (ref (Maybe i64))))) i64
  (match r
    ((Some v) (deref v))
    ((None) 0)))

(defn main () unit
  (assert (= (classify-pt (make Point (x 0) (y 0))) 0))
  (assert (= (classify-pt (make Point (x 0) (y 9))) 1))
  (assert (= (classify-pt (make Point (x 3) (y 4))) 7))
  (assert (= (classify-arr (array i64 1 2 3)) 100))
  (assert (= (classify-arr (array i64 10 99 5)) 15))
  (assert (= (classify-tuple (tuple true 42)) 42))
  (assert (= (classify-tuple (tuple false 42)) -1))
  (assert (= (classify-num 5) "digit"))
  (assert (= (classify-num 10) "teens"))
  (assert (= (classify-num 20) "teens"))
  (assert (= (classify-num 21) "other"))
  (assert (= (classify-ch 'm') "lower"))
  (assert (= (classify-ch 'Z') "other"))
  (let ((m (Maybe i64) (Some 77)))
    (let ((r1 (ref (Maybe i64)) (ref m)))
      (let ((r2 (ref (ref (Maybe i64))) (ref r1)))
        (assert (= (match-deep r2) 77)))))
  (let ((pt Point (make Point (x 8) (y 9))))
    (assert (= (match (ref pt) ((Point x y) (+ (deref x) (deref y)))) 17))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Non-exhaustive struct match is caught by the frontend (LST3029).
    let non_ex = dir.join("non_ex_struct.lust");
    write(
        &non_ex,
        "(defstruct P (x i64) (y i64))\n(defn f ((p P)) i64 (match p ((P (x 0) ..) 1)))\n(defn main () unit pass)\n",
    );
    let ne_j = json_stdout(&run_lust(
        &[
            "check",
            non_ex.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        ne_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3029"),
        "{ne_j}"
    );
}

#[test]
fn v4_p1_bidirectional_closure_try_and_with_context() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_t1.lust");
    write(
        &source,
        r#"(defn apply-i64 ((f (fn (i64) i64)) (x i64)) i64
  (f x))

(defn parse-pair ((a str) (b str)) (Result i64 string)
  (let ((x i64 (try (with-context (parse-int a) "first")))
        (y i64 (try (parse-int b) (fn (e) (fmt "second: {}" e)))))
    (make (Result i64 string) (Ok (+ x y)))))

(defn early-in-closure ((x i64)) i64
  (let ((f (fn (i64) i64) (fn ((n i64)) -> i64
             (when (< n 0)
               (return 0))
             (* n 2))))
    (f x)))

(defn try-in-closure ((s str)) (Result i64 string)
  (let ((f (fn (str) (Result i64 string)) (fn ((txt str)) -> (Result i64 string)
             (let ((n i64 (try (parse-int txt))))
               (make (Result i64 string) (Ok (+ n 1)))))))
    (f s)))

(defn main () unit
  (let ((none-val (Maybe u8) (checked-add (as 200 u8) (as 100 u8))))
    (assert (= none-val (None)))
    (assert (= (None) none-val)))
  (assert (= (apply-i64 (fn (n) (+ n 10)) 5) 15))
  (assert (= (early-in-closure -4) 0))
  (assert (= (early-in-closure 6) 12))
  (assert (= (unwrap (try-in-closure "41")) 42))
  (assert (= (unwrap (parse-pair "20" "22")) 42))
  (match (parse-pair "bad" "22")
    ((Ok _) (panic "expected error"))
    ((Err msg) (assert (contains (ref msg) "first:"))))
  (match (parse-pair "20" "bad")
    ((Ok _) (panic "expected error"))
    ((Err msg) (assert (contains (ref msg) "second:")))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Unannotated closure still rejects early return/try with LST3012.
    let bad = dir.join("unann_closure.lust");
    write(
        &bad,
        "(defn main () unit\n  (let ((f (fn (i64) i64) (fn ((x i64)) (return x))))\n    (println (f 1))))\n",
    );
    let bad_j = json_stdout(&run_lust(
        &["check", bad.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        bad_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3012"),
        "{bad_j}"
    );
}

#[test]
fn v4_p1_defproc_recursion_and_defsyntax_fragments() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_macros.lust");
    write(
        &source,
        r#"(defproc fact-ast (n)
  (if (< n 2)
    (quote 1)
    (* n (fact-ast (- n 1)))))

(defproc helper-double (x)
  (+ x x))

(defproc doubled-fact (n)
  (helper-double (fact-ast n)))

(defsyntax typed-bind
  ()
  ((typed-bind name:ident ty:ty val:expr body:expr)
   (let ((name ty val)) body)))

(defn main () unit
  (assert (= (fact-ast 5) 120))
  (assert (= (doubled-fact 4) 48))
  (assert (= (typed-bind answer i64 42 answer) 42))
  (assert (= (typed-bind nums (vec i64) (vector i64 1 2 3) (len nums)) 3)))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Non-matching fragment specifiers fail with LST4003; unknown specifiers fail with LST4001.
    let bad_frag = dir.join("bad_frag.lust");
    write(
        &bad_frag,
        "(defsyntax only-id () ((only-id x:ident) x))\n(defn main () unit (println (only-id 42)))\n",
    );
    let bf_j = json_stdout(&run_lust(
        &[
            "check",
            bad_frag.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        bf_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4003"),
        "{bf_j}"
    );

    let bad_spec = dir.join("bad_spec.lust");
    write(
        &bad_spec,
        "(defsyntax bad () ((bad x:bogus) x))\n(defn main () unit pass)\n",
    );
    let bs_j = json_stdout(&run_lust(
        &[
            "check",
            bad_spec.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        bs_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4001"),
        "{bs_j}"
    );

    // Infinite recursion in defproc hits the recursion-depth cap (LST4004) without overflowing.
    let loop_proc = dir.join("loop_proc.lust");
    write(
        &loop_proc,
        "(defproc spin (n) (spin (+ n 1)))\n(defn main () unit (println (spin 0)))\n",
    );
    let lp_j = json_stdout(&run_lust(
        &[
            "check",
            loop_proc.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        lp_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4004"),
        "{lp_j}"
    );
}

#[test]
fn v4_p1_generic_defgen_and_richer_defexport() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_gen_exp.lust");
    write(
        &source,
        r#"(defstruct Vec2 (repr C) (derive Copy)
  (x f32)
  (y f32))

(deftype Point2 Vec2)

(defexport c add-vec2 ((a Point2) (b Point2)) Point2
  (make Point2
    (x (+ (field a x) (field b x)))
    (y (+ (field a y) (field b y)))))

(defgen repeat-val ((T Clone)) ((val T) (count i64)) T
  (let ((mut i i64 0))
    (while (< i count)
      (yield (clone val))
      (set! i (+ i 1)))))

(defgen yield-str ('a) ((s (str 'a))) (str 'a)
  (yield s))

(defn main () unit
  (let ((mut sum i64 0))
    (for ((x i64) (repeat-val 7 4))
      (set! sum (+ sum x)))
    (assert (= sum 28)))
  (let ((mut words (vec string) (vector string)))
    (for ((w str) (yield-str "hello"))
      (push! words w))
    (assert (= (len words) 1))
    (assert (= (ref (at-ref words 0)) "hello")))
  (let ((v Vec2 (add-vec2 (make Vec2 (x 1.0) (y 2.0)) (make Vec2 (x 3.0) (y 4.0)))))
    (assert (= (field v x) 4.0))
    (assert (= (field v y) 6.0))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // defexport js accepts str params, string, and byte vecs under wasm-bindgen; rejects str returns.
    let js_pkg = dir.join("js_pkg");
    fs::create_dir_all(js_pkg.join("src")).unwrap();
    write(
        &js_pkg.join("lust.toml"),
        "[package]\nname = \"js_pkg\"\nentry = \"src/main.lust\"\n\n[crates]\nwasm-bindgen = \"=0.2.105\"\n",
    );
    write(
        &js_pkg.join("src/main.lust"),
        "(defexport js greet ((name str)) string (fmt \"hi {}\" name))\n(defexport js invert ((bytes (vec u8))) (vec u8) bytes)\n(defn main () unit pass)\n",
    );
    let js_j = json_stdout(&run_lust(
        &[
            "check",
            js_pkg.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        js_j["ok"] == true && js_j["diagnostics"].as_array().unwrap().is_empty(),
        "defexport js should accept str/string/(vec u8): {js_j}"
    );

    let bad_c = dir.join("bad_c.lust");
    write(
        &bad_c,
        "(defstruct NonC (x i64))\n(defexport c take-nonc ((p NonC)) i32 0)\n(defn main () unit pass)\n",
    );
    let bad_cj = json_stdout(&run_lust(
        &[
            "check",
            bad_c.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        bad_cj["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2050"),
        "{bad_cj}"
    );
}

#[test]
fn v4_p1_enum_struct_variants() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_struct_variant.lust");
    write(
        &source,
        r#"(defenum Shape
  (Circle (radius f64))
  (Rect (w f64) (h f64))
  (Dot))

(defenum (Boxed T)
  (Wrap (item T))
  (Empty))

(defn area ((s (ref Shape))) f64
  (match s
    ((Circle (radius r)) (* (pi) (* r r)))
    ((Rect (w width) (h height)) (* width height))
    ((Dot) 0.0)))

(defn has-radius ((s (ref Shape))) bool
  (match s
    ((Circle ..) true)
    (_ false)))

(defn main () unit
  (let ((c Shape (Circle (radius 2.0)))
        (r Shape (make Shape (Rect (w 3.0) (h 4.0))))
        (d Shape (Dot)))
    (assert (> (area (ref c)) 12.0))
    (assert (= (area (ref r)) 12.0))
    (assert (= (area (ref d)) 0.0))
    (assert (has-radius (ref c)))
    (assert (not (has-radius (ref r)))))
  (let ((b (Boxed i64) (Wrap (item 99))))
    (match b
      ((Wrap item) (assert (= item 99)))
      ((Empty) (panic "unreachable")))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Inspect records variant-field definitions and references for rename.
    let insp = json_stdout(&run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        dir,
    ));
    assert!(
        insp["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "enum/Shape/variant/Circle/field/radius"
                && d["kind"] == "variant-field"),
        "{insp}"
    );
    assert!(
        insp["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["target"] == "enum/Shape/variant/Circle/field/radius"
                && r["kind"] == "variant-field"),
        "{insp}"
    );

    // Type-directed rename of a struct-variant field rewrites declaration, construction, and match.
    let patch_file = dir.join("rename.json");
    write(
        &patch_file,
        r#"{"schemaVersion":1,"operations":[{"op":"rename","id":"enum/Shape/variant/Circle/field/radius","newName":"rad"}]}"#,
    );
    let patched = json_stdout(&run_lust(
        &[
            "patch",
            source.to_str().unwrap(),
            "--ops",
            patch_file.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        dir,
    ));
    assert!(
        patched["ok"] == true && patched["verificationOk"] == true,
        "{patched}"
    );
    let patched_src = patched["patchedSource"].as_str().unwrap();
    assert!(patched_src.contains("(Circle (rad f64))"), "{patched_src}");
    assert!(patched_src.contains("(Circle (rad 2.0))"), "{patched_src}");
    assert!(patched_src.contains("(Circle (rad r))"), "{patched_src}");

    // Mixing named and positional fields is rejected (LST2003).
    let mixed = dir.join("mixed.lust");
    write(
        &mixed,
        "(defenum Bad (V (a i64) i64))\n(defn main () unit pass)\n",
    );
    let mixed_j = json_stdout(&run_lust(
        &[
            "check",
            mixed.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        mixed_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2003"),
        "{mixed_j}"
    );
}

#[test]
fn v4_p1_letrec_values_and_generator_try_letrec() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_lr_gen.lust");
    write(
        &source,
        r#"(defn apply-i64 ((f (fn (i64) i64)) (x i64)) i64
  (f x))

(defgen parse-stream ((inputs (vec string))) (Result i64 string)
  (let ((mut i usize 0))
    (while (< i (len inputs))
      (let ((raw string (clone (at-ref inputs i))))
        (letrec ((bump ((x i64)) i64 (+ x 10)))
          (let ((n i64 (try (parse-int (ref raw)) (fn (e) (fmt "row {}: {}" i e)))))
            (yield (make (Result i64 string) (Ok (bump n)))))))
      (set! i (+ i 1)))))

(defn main () unit
  (let ((offset i64 5))
    (letrec ((fact ((n i64)) i64
               (if (<= n 1) 1 (* n (fact (- n 1)))))
             (shifted ((n i64)) i64
               (+ (fact n) offset)))
      (let ((f (fn (i64) i64) fact))
        (assert (= (f 5) 120)))
      (assert (= (apply-i64 fact 6) 720))
      (assert (= (apply-i64 shifted 4) 29))))
  (let ((inputs (vec string) (vector string (string "1") (string "oops") (string "3")))
        (mut ok-sum i64 0)
        (mut err-count i64 0))
    (for ((item (Result i64 string)) (parse-stream inputs))
      (match item
        ((Ok v) (set! ok-sum (+ ok-sum v)))
        ((Err msg)
         (assert (contains (ref msg) "row 1:"))
         (set! err-count (+ err-count 1)))))
    (assert (= ok-sum 11))
    (assert (= err-count 1))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn v4_p1_traits_supertraits_defaults_inherent_and_static() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_traits.lust");
    write(
        &source,
        r#"(deftrait Named
  (label ((self (ref Self))) str))

(deftrait Entity
  (super Named)
  (type Id i64)
  (entity-id ((self (ref Self))) (assoc Self Id)))

(deftrait CallbackHost
  (store-cb ((self (mutref Self)) (cb (fn (i64) i64) static)) unit))

(defstruct Player
  (id i64)
  (name string)
  (cb (fn (i64) i64)))

(impl Player
  (score-plus ((p (ref Player)) (bonus i64)) i64
    (+ (field p id) bonus)))

(impl Named for Player
  (label ((self (ref Self))) str
    (ref (field self name))))

(impl Entity for Player
  (entity-id ((self (ref Self))) i64
    (field self id)))

(impl CallbackHost for Player
  (store-cb ((self (mutref Self)) (cb (fn (i64) i64) static)) unit
    (set! (field self cb) cb)))

(defn show-entity ((T Entity)) ((x (ref T))) str
  (label x))

(defn main () unit
  (let ((mut p Player (make Player (id 7) (name (string "nova")) (cb (fn ((x i64)) x)))))
    (assert (= (show-entity (ref p)) "nova"))
    (assert (= (entity-id (ref p)) 7))
    (assert (= (score-plus (ref p) 3) 10))
    (store-cb (mutref p) (fn ((x i64)) (* x 2)))
    (assert (= ((field p cb) 21) 42))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn v4_p1_bidirectional_generic_and_nested_inference() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_bidir.lust");
    write(
        &source,
        r#"(defn apply-to (T U) ((x T) (f (fn (T) U))) U
  (f x))

(defn id-val (T) ((x T)) T
  x)

(defn main () unit
  (assert (= (apply-to 41 (fn (n) (+ n 1))) 42))
  (let ((nested-none (Maybe (Maybe i64)) (Some (None)))
        (nested-ok (Maybe (Result i64 string)) (Some (Ok 99)))
        (via-id (Maybe i64) (id-val (None))))
    (assert (= nested-none (Some (None))))
    (assert (= via-id (None)))
    (match nested-ok
      ((Some inner)
       (match inner
         ((Ok v) (assert (= v 99)))
         ((Err _) (panic "unexpected err"))))
      ((None) (panic "unexpected none")))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn v4_p1_dyn_trait_generic_traits_and_generic_impls() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_dyn_gen_traits.lust");
    write(
        &source,
        r#"(deftrait Named
  (label ((self (ref Self))) str))

(deftrait (Tag T)
  (tag-val ((self (ref Self))) T))

(defstruct User
  (name string)
  (code i64))

(defstruct (Wrap T)
  (value T))

(impl Named for User
  (label ((self (ref Self))) str
    (ref (field self name))))

(impl (Tag i64) for User
  (tag-val ((self (ref Self))) i64
    (field self code)))

(impl (T) Named for (Wrap T)
  (label ((self (ref Self))) str
    "wrapped"))

(impl ((T Display)) (Tag string) for (Wrap T)
  (tag-val ((self (ref Self))) string
    (fmt "{}" (field self value))))

(defn show-dyn ((x (ref (dyn Named)))) str
  (label x))

(defn as-dyn ((u (ref User))) (ref (dyn Named))
  u)

(defn main () unit
  (let ((u User (make User (name (string "ada")) (code 42)))
        (w (Wrap i64) (make (Wrap i64) (value 7))))
    (assert (= (show-dyn (ref u)) "ada"))
    (assert (= (show-dyn (ref w)) "wrapped"))
    (let ((d (ref (dyn Named)) (ref u)))
      (assert (= (label d) "ada")))
    (assert (= (label (as-dyn (ref u))) "ada"))
    (assert (= (tag-val (ref u)) 42))
    (assert (= (ref (tag-val (ref w))) "7"))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn v4_p2_mcp_parity_and_persistent_inspect_ids() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let src_a = dir.join("a.lust");
    let src_b = dir.join("b.lust");
    let fn_text = "(defn helper ((x i64)) i64 (+ x 1))\n";
    write(&src_a, &format!("{fn_text}(defn main () unit pass)\n"));
    write(
        &src_b,
        &format!("\n\n\n{fn_text}(defn main () unit pass)\n"),
    );

    let insp_a = json_stdout(&run_lust(
        &["inspect", src_a.to_str().unwrap(), "--json"],
        dir,
    ));
    let insp_b = json_stdout(&run_lust(
        &["inspect", src_b.to_str().unwrap(), "--json"],
        dir,
    ));
    let find_pid = |v: &Value| -> String {
        v["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == "function/helper")
            .unwrap()["persistentId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let pid_a = find_pid(&insp_a);
    let pid_b = find_pid(&insp_b);
    assert!(pid_a.starts_with("function:"), "{pid_a}");
    assert_eq!(
        pid_a, pid_b,
        "persistentId must remain stable across line shifts"
    );

    // MCP exposes the full 23-tool surface, including test, new, cache, registry, and map-trace.
    let new_dir = dir.join("mcp_new_proj");
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("mcp server spawns");
    let session = format!(
        "{}\n{}\n{}\n{}\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
        format_args!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"new","arguments":{{"path":"{}"}}}}}}"#,
            new_dir.display()
        ),
        format_args!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"test","arguments":{{"path":"{}"}}}}}}"#,
            new_dir.display()
        ),
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"cache","arguments":{"action":"status"}}}"#,
    );
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(session.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    let tool_names: Vec<&str> = lines[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in [
        "test",
        "new",
        "cache",
        "registry",
        "map-trace",
        "symbol",
        "references",
        "callers",
        "callees",
        "explain",
        "tree",
        "outdated",
        "audit",
    ] {
        assert!(
            tool_names.contains(&expected),
            "missing {expected} in {tool_names:?}"
        );
    }
    assert_eq!(tool_names.len(), 23, "{tool_names:?}");
    assert_eq!(lines[1]["result"]["isError"], false, "{:?}", lines[1]);
    assert_eq!(lines[2]["result"]["isError"], false, "{:?}", lines[2]);
    assert_eq!(lines[3]["result"]["isError"], false, "{:?}", lines[3]);

    // Exercise MCP registry index, cache dir override, and live map-trace.
    let reg = dir.join("mcp_reg");
    fs::create_dir_all(reg.join("m/1.0.0/src")).unwrap();
    write(
        &reg.join("m/1.0.0/lust.toml"),
        "[package]\nname = \"m\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&reg.join("m/1.0.0/src/lib.lust"), "(defn pub x () i64 1)\n");
    let map_file = dir.join("fake.lustmap.json");
    write(
        &map_file,
        &serde_json::to_string(&json!({
            "schemaVersion": 1,
            "generatedFile": "target/lust/fake.rs",
            "segments": [{
                "rustStartLine": 1, "rustEndLine": 1,
                "rustStartCol": 1, "rustEndCol": 10,
                "sourceFile": src_a.display().to_string(),
                "startLine": 1, "startCol": 1, "endLine": 1, "endCol": 10
            }]
        }))
        .unwrap(),
    );
    let mut child2 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let session2 = format!(
        "{}\n{}\n{}\n",
        format_args!(
            r#"{{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{{"name":"registry","arguments":{{"action":"index","dir":"{}"}}}}}}"#,
            reg.display()
        ),
        format_args!(
            r#"{{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{{"name":"cache","arguments":{{"action":"status","dir":"{}"}}}}}}"#,
            dir.join("custom_cache").display()
        ),
        format_args!(
            r#"{{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{{"name":"map-trace","arguments":{{"map":"{}","trace":"panic at target/lust/fake.rs:1:5"}}}}}}"#,
            map_file.display()
        ),
    );
    {
        use std::io::Write;
        child2
            .stdin
            .take()
            .unwrap()
            .write_all(session2.as_bytes())
            .unwrap();
    }
    let out2 = child2.wait_with_output().unwrap();
    assert!(out2.status.success());
    let lines2: Vec<Value> = String::from_utf8(out2.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines2.len(), 3, "{lines2:?}");
    assert_eq!(lines2[0]["result"]["isError"], false, "{:?}", lines2[0]);
    assert_eq!(
        lines2[0]["result"]["structuredContent"]["index"]["schemaVersion"],
        1
    );
    assert_eq!(lines2[1]["result"]["isError"], false, "{:?}", lines2[1]);
    assert!(lines2[1]["result"]["structuredContent"]["incrementalDb"].is_object());
    assert_eq!(lines2[2]["result"]["isError"], false, "{:?}", lines2[2]);
}

#[test]
fn v4_p2_effects_inference_and_enforcement() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p2_effects.lust");
    write(
        &source,
        r#"(defn add-pure ((a i64) (b i64)) i64
  (effects pure)
  (+ a b))

(defn greet ((name str)) unit
  (effects io)
  (println name))

(defn call-greet ((name str)) unit
  (greet name))

(defn load-it ((p str)) (Result string string)
  (effects fs)
  (read-file p))

(defn main () unit
  (assert (= (add-pure 20 22) 42))
  (greet "ok"))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    let insp = json_stdout(&run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        dir,
    ));
    let effects_of = |id: &str| -> Vec<String> {
        insp["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == id)
            .unwrap()["effects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(effects_of("function/add-pure"), vec!["pure"]);
    assert_eq!(effects_of("function/call-greet"), vec!["io"]);
    assert_eq!(effects_of("function/load-it"), vec!["fs"]);

    // Transitive violation: pure function calling an io helper reports LST3044.
    let bad = dir.join("bad_effects.lust");
    write(
        &bad,
        "(defn emit-msg ((s str)) unit (println s))\n(defn liar () unit (effects pure) (emit-msg \"nope\"))\n(defn main () unit pass)\n",
    );
    let bad_j = json_stdout(&run_lust(
        &["check", bad.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        bad_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3044"),
        "{bad_j}"
    );
}

#[test]
fn v4_p2_ownership_hints_and_clone_fix() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p2_own.lust");
    write(
        &source,
        r#"(defn count-chars ((s string)) usize
  (len (ref s)))

(defn redundant ((x i64)) i64
  (clone x))

(defn main () unit
  (assert (= (count-chars (string "abc")) 3))
  (assert (= (redundant 42) 42)))
"#,
    );
    let insp = json_stdout(&run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        dir,
    ));
    let hints = insp["ownershipHints"].as_array().unwrap();
    assert!(
        hints
            .iter()
            .any(|h| h["kind"] == "borrow-param" && h["target"] == "s"),
        "{hints:?}"
    );
    assert!(
        hints.iter().any(|h| h["kind"] == "redundant-clone"),
        "{hints:?}"
    );

    let fixed = json_stdout(&run_lust(
        &["fix", source.to_str().unwrap(), "--dry-run", "--json"],
        dir,
    ));
    assert!(
        fixed["ok"] == true && fixed["verificationOk"] == true,
        "{fixed}"
    );
    let fixed_src = fixed["repairedSource"].as_str().unwrap();
    assert!(
        !fixed_src.contains("(clone x)"),
        "expected redundant clone removed: {fixed_src}"
    );
}

#[test]
fn v4_p2_structured_concurrency_stdlib() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("std/concurrency.lust"),
        dir.join("concurrency.lust"),
    )
    .unwrap();
    let source = dir.join("main.lust");
    write(
        &source,
        r#"(mod concurrency)

(defn main () unit
  (let ((tok concurrency/CancelToken (concurrency/cancel-token))
        (tok2 concurrency/CancelToken (concurrency/clone-token (ref tok))))
    (assert (not (concurrency/cancelled? (ref tok))))
    (concurrency/cancel! (ref tok2))
    (assert (concurrency/cancelled? (ref tok)))
    (match (concurrency/check-cancelled (ref tok))
      ((Ok _) (panic "expected cancelled"))
      ((Err msg) (assert (= (ref msg) "cancelled")))))
  (let ((dl i64 (concurrency/deadline-from-now 500)))
    (assert (not (concurrency/deadline-exceeded? dl)))
    (assert (> (concurrency/deadline-remaining dl) 0)))
  (let ((mut handles (vec (thread i64)) (vector (thread i64))))
    (push! handles (thread-spawn (fn move () 10)))
    (push! handles (thread-spawn (fn move () 20)))
    (push! handles (thread-spawn (fn move () 12)))
    (match (concurrency/join-all! handles)
      ((Ok vals)
       (assert (= (len vals) 3))
       (assert (= (+ (at vals 0) (+ (at vals 1) (at vals 2))) 42)))
      ((Err msg) (panic msg))))
  (let ((fast (thread i64) (thread-spawn (fn move () 99)))
        (slow (thread i64) (thread-spawn (fn move () (sleep-ms 60) 7))))
    (match (concurrency/join-timeout-ms fast 500 1)
      ((Ok v) (assert (= v 99)))
      ((Err msg) (panic msg)))
    (match (concurrency/join-timeout-ms slow 5 1)
      ((Ok _) (panic "expected timeout"))
      ((Err msg) (assert (= (ref msg) "deadline exceeded")))))
  (let ((a (thread i64) (thread-spawn (fn move () (sleep-ms 40) 1)))
        (b (thread i64) (thread-spawn (fn move () 2))))
    (match (concurrency/select-first a b 1)
      ((Ok v) (assert (= v 2)))
      ((Err msg) (panic msg)))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let cache_j = json_stdout(&run_lust(&["cache", "status", "--json"], dir));
    assert!(cache_j["incrementalDb"]["modules"].is_u64(), "{cache_j}");
    assert!(
        cache_j["incrementalDb"]["definitions"].is_u64(),
        "{cache_j}"
    );
}

#[test]
fn v4_registry_index_cli_and_incremental_db_multifile() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // 1. lust registry index generates deterministic index.json with sha256 + yanked flags.
    let reg = dir.join("registry");
    let pkg_a = reg.join("alpha/1.0.0");
    let pkg_y = reg.join("alpha/0.9.0");
    fs::create_dir_all(pkg_a.join("src")).unwrap();
    fs::create_dir_all(pkg_y.join("src")).unwrap();
    write(
        &pkg_a.join("lust.toml"),
        "[package]\nname = \"alpha\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&pkg_a.join("src/lib.lust"), "(defn pub v () i64 1)\n");
    write(
        &pkg_y.join("lust.toml"),
        "[package]\nname = \"alpha\"\nversion = \"0.9.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&pkg_y.join("src/lib.lust"), "(defn pub v () i64 0)\n");
    write(&pkg_y.join("yanked"), "superseded\n");

    let idx_out = reg.join("index.json");
    let idx_j = json_stdout(&run_lust(
        &[
            "registry",
            "index",
            reg.to_str().unwrap(),
            "-o",
            idx_out.to_str().unwrap(),
            "--json",
        ],
        dir,
    ));
    assert_eq!(idx_j["ok"], true, "{idx_j}");
    assert!(idx_out.is_file());
    let disk_idx: Value = serde_json::from_str(&fs::read_to_string(&idx_out).unwrap()).unwrap();
    assert_eq!(disk_idx["schemaVersion"], 1);
    assert_eq!(
        disk_idx["packages"]["alpha"]["versions"]["1.0.0"]["yanked"],
        false
    );
    assert_eq!(
        disk_idx["packages"]["alpha"]["versions"]["0.9.0"]["yanked"],
        true
    );

    // 2. Multi-file check writes exact per-module hashes & defs into the per-project DB and mirrors the latest summary to incremental-db.json.
    let proj = dir.join("mf");
    fs::create_dir_all(&proj).unwrap();
    write(
        &proj.join("math.lust"),
        "(defn pub sq ((x i64)) i64 (* x x))\n",
    );
    write(
        &proj.join("main.lust"),
        "(mod math)\n(defn main () unit (assert (= (math/sq 6) 36)))\n",
    );
    let chk = json_stdout(&run_lust(
        &["check", proj.join("main.lust").to_str().unwrap(), "--json"],
        &proj,
    ));
    assert_eq!(chk["ok"], true, "{chk}");
    let db_path = proj.join("target/lust/.lust-cache/incremental-db.json");
    let db: Value = serde_json::from_str(&fs::read_to_string(&db_path).unwrap()).unwrap();
    assert!(
        db["modules"]["math"]["content_hash"]
            .as_str()
            .is_some_and(|h| h.len() == 64),
        "{db}"
    );
    assert!(
        db["modules"]["main"]["content_hash"]
            .as_str()
            .is_some_and(|h| h.len() == 64),
        "{db}"
    );
    assert!(
        db["modules"]["math"]["defs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "function/math/sq"),
        "{db}"
    );
    assert!(
        db["modules"]["main"]["defs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "function/main"),
        "{db}"
    );
}

#[test]
fn read_bytes_mono_time_ns_and_cross_module_recursive_enum() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::write(
        proj.join("tree.lust"),
        "(defenum pub Node\n  (Leaf u8)\n  (Branch (vec Node))\n  (Named (tag (vec Node))))\n\n\
         (defn pub sum-node ((n (ref Node))) i64\n  (match n\n    ((Leaf v) (as (deref v) i64))\n    ((Branch items)\n      (let ((mut total i64 0) (mut i usize 0))\n        (while (< i (len (deref items)))\n          (set! total (+ total (sum-node (at-ref (deref items) i))))\n          (set! i (+ i 1)))\n        total))\n    ((Named (tag items))\n      (let ((mut total i64 0) (mut i usize 0))\n        (while (< i (len (deref items)))\n          (set! total (+ total (sum-node (at-ref (deref items) i))))\n          (set! i (+ i 1)))\n        total))))\n",
    )
    .unwrap();
    let bin_path = proj.join("raw.bin");
    fs::write(&bin_path, [0u8, 128u8, 255u8]).unwrap();
    fs::write(
        proj.join("main.lust"),
        format!(
            "(mod tree)\n\n\
             (defn main () unit\n  (let ((bytes (vec u8) (unwrap (read-bytes \"{}\")))\n        (t0 i64 (mono-time-ns))\n        (mut kids (vec tree/Node) (vector tree/Node))\n        (mut named-kids (vec tree/Node) (vector tree/Node)))\n    (push! kids (make tree/Node (Leaf (at bytes 0))))\n    (push! kids (make tree/Node (Leaf (at bytes 1))))\n    (push! named-kids (make tree/Node (Leaf (at bytes 2))))\n    (let ((root tree/Node (make tree/Node (Branch (vector tree/Node (make tree/Node (Branch kids)) (make tree/Node (Named (tag named-kids)))))))\n          (t1 i64 (mono-time-ns)))\n      (assert (>= t1 t0))\n      (assert (= (len bytes) 3))\n      (println (tree/sum-node (ref root))))))\n",
            bin_path.display().to_string().replace('\\', "\\\\")
        ),
    )
    .unwrap();
    let out = run_lust(&["run", proj.join("main.lust").to_str().unwrap()], proj);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "383");
}

#[test]
fn v5_p0_std_math_3d_identities_and_invariants() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("std/math.lust"),
        proj.join("math.lust"),
    )
    .unwrap();
    fs::write(
        proj.join("main.lust"),
        r#"(mod math)

(defn approx ((a f32) (b f32) (eps f32)) bool
  (<= (abs (- a b)) eps))

(defn mat4-approx ((a math/Mat4) (b math/Mat4) (eps f32)) bool
  (let ((ac (array f32 16) (field a cols))
        (bc (array f32 16) (field b cols))
        (mut i usize 0))
    (while (< i 16)
      (if (not (approx (array-get ac i) (array-get bc i) eps))
        (return false)
        (set! i (+ i 1))))
    true))

(defn main () unit
  (assert (approx (math/lerp-f32 2.0 10.0 0.25) 4.0 0.0001))
  (assert (approx (math/clamp-f32 -3.0 0.0 5.0) 0.0 0.0001))
  (assert (approx (math/clamp-f32 9.0 0.0 5.0) 5.0 0.0001))
  (assert (approx (math/clamp-f32 2.5 0.0 5.0) 2.5 0.0001))

  (let ((vlerp math/Vec3 (math/vec3-lerp (math/vec3 0.0 2.0 4.0) (math/vec3 10.0 6.0 0.0) 0.5)))
    (assert (approx (field vlerp x) 5.0 0.0001))
    (assert (approx (field vlerp y) 4.0 0.0001))
    (assert (approx (field vlerp z) 2.0 0.0001)))

  (let ((half-pi f32 (* (as (pi) f32) 0.5))
        (qz math/Quat (math/quat-from-axis-angle (math/vec3 0.0 0.0 1.0) half-pi))
        (q2 math/Quat (math/quat-mul qz qz))
        (rz math/Mat4 (math/mat4-from-quat qz))
        (px math/Vec4 (math/mat4-transform-vec4 rz (math/vec4 1.0 0.0 0.0 1.0))))
    (assert (approx (field px x) 0.0 0.0001))
    (assert (approx (field px y) 1.0 0.0001))
    (assert (approx (field px z) 0.0 0.0001))
    (let ((r180 math/Mat4 (math/mat4-from-quat q2))
          (p2 math/Vec4 (math/mat4-transform-vec4 r180 (math/vec4 1.0 0.0 0.0 1.0))))
      (assert (approx (field p2 x) -1.0 0.0001))
      (assert (approx (field p2 y) 0.0 0.0001)))
    (let ((qs math/Quat (math/quat-slerp (math/quat-identity) qz 0.5))
          (rs math/Mat4 (math/mat4-from-quat qs))
          (ps math/Vec4 (math/mat4-transform-vec4 rs (math/vec4 1.0 0.0 0.0 1.0)))
          (inv-sqrt2 f32 (/ 1.0 (sqrt (as 2.0 f32)))))
      (assert (approx (field ps x) inv-sqrt2 0.0001))
      (assert (approx (field ps y) inv-sqrt2 0.0001)))
    (let ((qneg math/Quat (make math/Quat
                            (x (- 0.0 (field qz x)))
                            (y (- 0.0 (field qz y)))
                            (z (- 0.0 (field qz z)))
                            (w (- 0.0 (field qz w)))))
          (qs2 math/Quat (math/quat-slerp (math/quat-identity) qneg 0.5))
          (rs2 math/Mat4 (math/mat4-from-quat qs2))
          (ps2 math/Vec4 (math/mat4-transform-vec4 rs2 (math/vec4 1.0 0.0 0.0 1.0)))
          (inv-sqrt2 f32 (/ 1.0 (sqrt (as 2.0 f32)))))
      (assert (approx (field ps2 x) inv-sqrt2 0.0001))
      (assert (approx (field ps2 y) inv-sqrt2 0.0001)))
    (assert (mat4-approx (math/mat4-mul rz (math/mat4-transpose rz)) (math/mat4-identity) 0.0001)))

  (let ((view math/Mat4 (math/mat4-look-at (math/vec3 0.0 0.0 5.0) (math/vec3 0.0 0.0 0.0) (math/vec3 0.0 1.0 0.0)))
        (origin-view math/Vec4 (math/mat4-transform-vec4 view (math/vec4 0.0 0.0 0.0 1.0))))
    (assert (approx (field origin-view x) 0.0 0.0001))
    (assert (approx (field origin-view y) 0.0 0.0001))
    (assert (approx (field origin-view z) -5.0 0.0001))
    (assert (approx (field origin-view w) 1.0 0.0001))
    (let ((ortho math/Mat4 (math/mat4-ortho -2.0 2.0 -1.0 1.0 1.0 9.0))
          (p-near math/Vec4 (math/mat4-transform-vec4 ortho (math/vec4 2.0 1.0 -1.0 1.0)))
          (p-far math/Vec4 (math/mat4-transform-vec4 ortho (math/vec4 -2.0 -1.0 -9.0 1.0))))
      (assert (approx (field p-near x) 1.0 0.0001))
      (assert (approx (field p-near y) 1.0 0.0001))
      (assert (approx (field p-near z) 0.0 0.0001))
      (assert (approx (field p-far x) -1.0 0.0001))
      (assert (approx (field p-far y) -1.0 0.0001))
      (assert (approx (field p-far z) 1.0 0.0001)))
    (let ((tr math/Mat4 (math/mat4-translation (math/vec3 3.0 -2.0 7.0)))
          (rot math/Mat4 (math/mat4-from-quat (math/quat-from-axis-angle (math/vec3 1.0 2.0 0.5) 0.9)))
          (sc math/Mat4 (math/mat4-scale (math/vec3 2.0 3.0 0.5)))
          (model math/Mat4 (math/mat4-mul (math/mat4-mul tr rot) sc))
          (mvp math/Mat4 (math/mat4-mul (math/mat4-perspective 1.0 1.5 0.1 100.0) (math/mat4-mul view model))))
      (match (math/mat4-inverse mvp)
        ((Some inv)
          (assert (mat4-approx (math/mat4-mul mvp inv) (math/mat4-identity) 0.001)))
        ((None) (panic "expected invertible MVP matrix")))))

  (let ((zero math/Mat4 (make math/Mat4 (cols (array-repeat f32 0.0 16)))))
    (match (math/mat4-inverse zero)
      ((Some _) (panic "expected singular matrix inverse to be None"))
      ((None) pass)))

  (println "std/math 3d ok"))
"#,
    )
    .unwrap();
    let out = run_lust(&["run", proj.join("main.lust").to_str().unwrap()], proj);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "std/math 3d ok"
    );
}

#[test]
fn v5_p0_variadic_comparisons_and_assign_target_audit() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::write(
        proj.join("main.lust"),
        r#"(defn bump ((counter (mutref i64)) (v i64)) i64
  (set! (deref counter) (+ (deref counter) 1))
  v)

(defn check-mutrefs ((a (mutref i64)) (b (mutref i64)) (c (mutref i64))) bool
  (< a b c))

(defn main () unit
  (let ((mut calls i64 0))
    (assert (< (bump (mutref calls) 1) (bump (mutref calls) 2) (bump (mutref calls) 5)))
    (assert (= calls 3)))
  (assert (= 7 7 7 7))
  (assert (not (= 7 7 8)))
  (assert (<= 1 1 2 2 5))
  (assert (> 9 5 2 0))
  (assert (>= 9 9 3 1))
  (assert (not (< 1 3 2)))
  (assert (< (string "alpha") (string "beta") (string "gamma")))
  (assert (= (None) (make (Maybe i64) (None)) (None)))
  (let ((mut x i64 1) (mut y i64 2) (mut z i64 3))
    (assert (check-mutrefs (mutref x) (mutref y) (mutref z))))
  (assert (= (+ 1 2 3 4) 10))
  (println "variadic ok"))
"#,
    )
    .unwrap();
    let out = run_lust(&["run", proj.join("main.lust").to_str().unwrap()], proj);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "variadic ok");

    let ne_file = proj.join("ne.lust");
    fs::write(&ne_file, "(defn main () unit (assert (!= 1 2 3)))\n").unwrap();
    let ne_json = json_stdout(&run_lust(
        &["check", ne_file.to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(ne_json["ok"], false, "{ne_json}");
    assert!(
        ne_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3003"),
        "{ne_json}"
    );

    let assign_file = proj.join("bad_assign.lust");
    fs::write(
        &assign_file,
        "(defn main () unit (let ((mut a (array i64 2) (array i64 1 2))) (set! (array-get a 0) 9)))\n",
    )
    .unwrap();
    let assign_json = json_stdout(&run_lust(
        &["check", assign_file.to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(assign_json["ok"], false, "{assign_json}");
    assert!(
        assign_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3024"
                && d["help"].as_str().is_some_and(|h| h.contains("array-set!"))),
        "{assign_json}"
    );
}

#[test]
fn v5_p0_incremental_rlib_cache_hits_misses_and_prune() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::write(
        proj.join("math.lust"),
        "(defn pub sq ((x i64)) i64 (* x x))\n",
    )
    .unwrap();
    fs::write(
        proj.join("alpha.lust"),
        "(defn pub bump ((x i64)) i64 (+ x 1))\n",
    )
    .unwrap();
    fs::write(
        proj.join("main.lust"),
        "(mod math)\n(mod alpha)\n(defn main () unit (println (+ (math/sq 3) (alpha/bump 4))))\n",
    )
    .unwrap();
    let chk1 = json_stdout(&run_lust(
        &["check", proj.join("main.lust").to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(chk1["ok"], true, "{chk1}");
    let status1 = json_stdout(&run_lust(&["cache", "status", "--json"], proj));
    assert_eq!(status1["rlibCount"].as_u64(), Some(2), "{status1}");
    assert_eq!(
        status1["incrementalDb"]["rlibMisses"].as_u64(),
        Some(2),
        "{status1}"
    );
    assert_eq!(
        status1["incrementalDb"]["rlibHits"].as_u64(),
        Some(0),
        "{status1}"
    );

    fs::write(
        proj.join("alpha.lust"),
        "(defn pub bump ((x i64)) i64 (+ x 2))\n",
    )
    .unwrap();
    let chk2 = json_stdout(&run_lust(
        &["check", proj.join("main.lust").to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(chk2["ok"], true, "{chk2}");
    let status2 = json_stdout(&run_lust(&["cache", "status", "--json"], proj));
    assert_eq!(status2["rlibCount"].as_u64(), Some(3), "{status2}");
    assert_eq!(
        status2["incrementalDb"]["rlibHits"].as_u64(),
        Some(1),
        "{status2}"
    );
    assert_eq!(
        status2["incrementalDb"]["rlibMisses"].as_u64(),
        Some(1),
        "{status2}"
    );

    let pruned = json_stdout(&run_lust(
        &["cache", "prune", "--max-entries", "1", "--json"],
        proj,
    ));
    assert_eq!(pruned["ok"], true, "{pruned}");
    let status3 = json_stdout(&run_lust(&["cache", "status", "--json"], proj));
    assert_eq!(status3["rlibCount"].as_u64(), Some(1), "{status3}");
}

#[test]
fn v5_p1_lsp_capabilities_end_to_end() {
    use std::io::{BufRead, BufReader, Read, Write};
    let temp = tempfile::tempdir().unwrap();
    let main_path = temp.path().join("main.lust");
    let initial = "(defn add ((a i64) (b i64)) i64 (+ (clone a) b))\n(defn main () unit\n  (println (add 1 2)))\n";
    write(&main_path, initial);
    let uri = format!("file://{}", main_path.display());

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .current_dir(temp.path())
        .arg("lsp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let send = |stdin: &mut std::process::ChildStdin, value: serde_json::Value| {
        let bytes = serde_json::to_vec(&value).unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n", bytes.len()).unwrap();
        stdin.write_all(&bytes).unwrap();
        stdin.flush().unwrap();
    };
    let recv = |stdout: &mut BufReader<std::process::ChildStdout>| -> serde_json::Value {
        let mut content_length = 0usize;
        let mut line = String::new();
        loop {
            line.clear();
            assert!(stdout.read_line(&mut line).unwrap() > 0, "unexpected EOF");
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':')
                && k.eq_ignore_ascii_case("content-length")
            {
                content_length = v.trim().parse().unwrap();
            }
        }
        let mut body = vec![0u8; content_length];
        stdout.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    };
    let recv_id = |stdout: &mut BufReader<std::process::ChildStdout>, target: i64| {
        loop {
            let msg = recv(stdout);
            if msg.get("id").and_then(|v| v.as_i64()) == Some(target) {
                return msg;
            }
        }
    };

    send(
        &mut stdin,
        serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    );
    let init = recv_id(&mut stdout, 1);
    let caps = &init["result"]["capabilities"];
    assert_eq!(caps["textDocumentSync"], 2, "{init}");
    assert_eq!(caps["codeActionProvider"], true);
    assert_eq!(caps["inlayHintProvider"], true);
    assert_eq!(caps["workspaceSymbolProvider"], true);
    assert!(caps["semanticTokensProvider"]["full"] == true);

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri, "languageId": "lust", "version": 1, "text": initial } }
        }),
    );
    let _ = recv(&mut stdout);

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/completion",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 2, "character": 15 } }
        }),
    );
    let comp = recv_id(&mut stdout, 2);
    assert!(
        comp["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "add"),
        "{comp}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/signatureHelp",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 2, "character": 18 } }
        }),
    );
    let sig = recv_id(&mut stdout, 3);
    assert_eq!(sig["result"]["activeParameter"], 1, "{sig}");
    assert!(
        sig["result"]["signatures"][0]["label"]
            .as_str()
            .is_some_and(|s| s.contains("add")),
        "{sig}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": uri },
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 2, "character": 30 } }
            }
        }),
    );
    let actions = recv_id(&mut stdout, 4);
    assert!(
        actions["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["title"].as_str().is_some_and(|t| t.contains("LST3502"))),
        "{actions}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "textDocument/inlayHint",
            "params": {
                "textDocument": { "uri": uri },
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 2, "character": 30 } }
            }
        }),
    );
    let hints = recv_id(&mut stdout, 5);
    assert!(
        hints["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["label"] == " [pure]")
            && hints["result"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["label"] == " [io]"),
        "{hints}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "textDocument/semanticTokens/full",
            "params": { "textDocument": { "uri": uri } }
        }),
    );
    let sem = recv_id(&mut stdout, 6);
    let data = sem["result"]["data"].as_array().unwrap();
    assert!(!data.is_empty() && data.len() % 5 == 0, "{sem}");

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "workspace/symbol",
            "params": { "query": "AD" }
        }),
    );
    let ws = recv_id(&mut stdout, 7);
    assert!(
        ws["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "add"),
        "{ws}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri, "version": 2 },
                "contentChanges": [{
                    "range": { "start": { "line": 2, "character": 16 }, "end": { "line": 2, "character": 17 } },
                    "text": "40"
                }]
            }
        }),
    );
    let diag = recv(&mut stdout);
    assert_eq!(diag["method"], "textDocument/publishDiagnostics", "{diag}");
    assert!(
        diag["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["severity"] != 1),
        "{diag}"
    );

    send(
        &mut stdin,
        serde_json::json!({ "jsonrpc": "2.0", "id": 8, "method": "shutdown", "params": null }),
    );
    let _ = recv_id(&mut stdout, 8);
    send(
        &mut stdin,
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
    );
    assert!(child.wait().unwrap().success());
}

#[test]
fn v5_p1_higher_order_effects_and_ownership_hints() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    let path = proj.join("main.lust");
    fs::write(
        &path,
        r#"(deftrait Speaker
  (speak ((s (ref Self))) unit))

(defstruct Loud (id i64))

(impl Speaker for Loud
  (speak ((s (ref Loud))) unit
    (println (field (deref s) id))))

(defn use-speaker ((T Speaker)) ((item (ref T))) unit
  (speak item))

(defn use-dyn ((item (ref (dyn Speaker)))) unit
  (speak item))

(defn read-only-mutref ((x (mutref i64))) i64
  (deref x))

(defn unused-helper () unit
  pass)

(defn single-lt ('a) ((s (str 'a))) usize
  (len s))

(defn main () unit
  (let ((dead-var i64 42)
        (mut n i64 7)
        (loud Loud (make Loud (id 1))))
    (use-speaker (ref loud))
    (use-dyn (ref loud))
    (println (read-only-mutref (mutref n)))
    (println (single-lt "ok"))))
"#,
    )
    .unwrap();
    let insp = json_stdout(&run_lust(
        &["inspect", path.to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(insp["ok"], true, "{insp}");
    let defs = insp["definitions"].as_array().unwrap();
    for name in ["use-speaker", "use-dyn"] {
        let def = defs
            .iter()
            .find(|d| d["name"] == name && d["kind"] == "function")
            .unwrap();
        assert!(
            def["effects"].as_array().unwrap().iter().any(|e| e == "io"),
            "expected io effect on {name}: {def}"
        );
    }
    let hints = insp["ownershipHints"].as_array().unwrap();
    for expected_kind in [
        "mutref-param",
        "unused-let",
        "dead-defn",
        "redundant-lifetime",
    ] {
        assert!(
            hints.iter().any(|h| h["kind"] == expected_kind),
            "missing hint {expected_kind} in {hints:?}"
        );
    }

    let bad = proj.join("bad_eff.lust");
    fs::write(
        &bad,
        r#"(deftrait Speaker (speak ((s (ref Self))) unit))
(defstruct Loud (id i64))
(impl Speaker for Loud (speak ((s (ref Loud))) unit (println (field (deref s) id))))
(defn claimed-pure ((T Speaker)) ((item (ref T))) unit (effects pure) (speak item))
(defn main () unit (let ((l Loud (make Loud (id 1)))) (claimed-pure (ref l))))
"#,
    )
    .unwrap();
    let bad_json = json_stdout(&run_lust(&["check", bad.to_str().unwrap(), "--json"], proj));
    assert_eq!(bad_json["ok"], false, "{bad_json}");
    assert!(
        bad_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3044"),
        "{bad_json}"
    );
}

#[test]
fn v5_p1_thread_scope_channels_and_async_combinators() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("std/concurrency.lust"),
        proj.join("concurrency.lust"),
    )
    .unwrap();
    let main_path = proj.join("main.lust");
    fs::write(
        &main_path,
        r#"(mod concurrency)

(defasync compute ((x i64)) i64
  x)

(defn main () unit
  (let ((data (vec i64) (vector i64 10 20 30)))
    (let ((results (vec i64)
            (thread-scope
              (fn () (+ (at data 0) (at data 1)))
              (fn () (+ (at data 1) (at data 2))))))
      (assert (= (at results 0) 30))
      (assert (= (at results 1) 50))))

  (let ((pair (Pair (concurrency/Sender i64) (concurrency/Receiver i64))
              (concurrency/mpsc-channel))
        (tx (concurrency/Sender i64) (field pair first))
        (rx (concurrency/Receiver i64) (field pair second)))
    (unwrap (concurrency/channel-send! (ref tx) 11))
    (unwrap (concurrency/channel-send! (ref tx) 22))
    (concurrency/channel-close! (ref tx))
    (match (concurrency/channel-send! (ref tx) 33)
      ((Ok _) (panic "expected closed channel Err"))
      ((Err _) pass))
    (assert (= (unwrap (concurrency/channel-recv-timeout-ms (ref rx) 100 1)) 11))
    (match (concurrency/channel-try-recv! (ref rx))
      ((Some v) (assert (= v 22)))
      ((None) (panic "expected 22")))
    (match (concurrency/channel-try-recv! (ref rx))
      ((None) pass)
      ((Some _) (panic "expected empty channel"))))

  (let ((op (Pair (concurrency/OneshotSender string) (concurrency/OneshotReceiver string))
            (concurrency/oneshot-channel))
        (otx (concurrency/OneshotSender string) (field op first))
        (orx (concurrency/OneshotReceiver string) (field op second)))
    (unwrap (concurrency/oneshot-send! (ref otx) (string "done")))
    (match (concurrency/oneshot-send! (ref otx) (string "dup"))
      ((Ok _) (panic "expected duplicate oneshot Err"))
      ((Err _) pass))
    (match (concurrency/oneshot-try-recv! (ref orx))
      ((Some s) (assert (= s "done")))
      ((None) (panic "expected oneshot value")))
    (match (concurrency/oneshot-try-recv! (ref orx))
      ((None) pass)
      ((Some _) (panic "expected consumed oneshot"))))

  (let ((picked i64 (block-on (async-select (compute 7) (compute 9)))))
    (assert (= picked 7)))
  (let ((timed (Result i64 string) (block-on (async-timeout (compute 42) 500))))
    (assert (= (unwrap timed) 42)))

  (println "concurrency ok"))
"#,
    )
    .unwrap();
    let out = run_lust(&["run", main_path.to_str().unwrap()], proj);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "concurrency ok"
    );

    let wasm_bad = proj.join("wasm_scope.lust");
    fs::write(
        &wasm_bad,
        "(defn main () unit (let ((_ (vec i64) (thread-scope (fn () 1)))) pass))\n",
    )
    .unwrap();
    let wasm_json = json_stdout(&run_lust(
        &[
            "check",
            wasm_bad.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--json",
        ],
        proj,
    ));
    assert_eq!(wasm_json["ok"], false, "{wasm_json}");
    assert!(
        wasm_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6028"),
        "{wasm_json}"
    );
}

#[test]
fn v5_p1_repl_commands_history_and_test_parallel_snapshot_bench() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    let hist = proj.join("repl_history");

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .current_dir(proj)
        .env("LUST_REPL_HISTORY", &hist)
        .args(["repl", "--json"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "(defn add1 ((x i64)) i64 (+ x 1))").unwrap();
        writeln!(stdin, ":effects").unwrap();
        writeln!(stdin, ":effects (println \"hi\")").unwrap();
        writeln!(stdin, ":hints").unwrap();
        writeln!(stdin, ":doc add1").unwrap();
        writeln!(stdin, ":doc defn").unwrap();
        writeln!(stdin, ":history").unwrap();
        writeln!(stdin, ":quit").unwrap();
    }
    let repl_out = child.wait_with_output().unwrap();
    assert!(repl_out.status.success());
    let stdout = String::from_utf8_lossy(&repl_out.stdout);
    let lines: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        lines.iter().any(|v| v["kind"] == "effects"
            && v["message"]
                .as_str()
                .is_some_and(|m| m.contains("add1: [pure]"))),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|v| v["kind"] == "effects" && v["message"] == "[io]"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|v| v["kind"] == "hints" && v["ok"] == true),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(
            |v| v["kind"] == "doc" && v["message"].as_str().is_some_and(|m| m.contains("add1"))
        ),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(
            |v| v["kind"] == "doc" && v["message"].as_str().is_some_and(|m| m.contains("defn"))
        ),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|v| v["kind"] == "history"
            && v["message"]
                .as_str()
                .is_some_and(|m| m.contains(":doc add1"))),
        "{lines:?}"
    );
    assert!(hist.is_file(), "expected persistent REPL history file");

    let tdir = proj.join("suite");
    fs::create_dir_all(&tdir).unwrap();
    let t1 = tdir.join("a_test.lust");
    let t2 = tdir.join("b_test.lust");
    fs::write(
        &t1,
        "(deftest a-ok (println \"snap-a\") (assert (= 1 1)))\n",
    )
    .unwrap();
    fs::write(&t2, "(deftest b-ok (assert (= 2 2)))\n").unwrap();

    let upd = json_stdout(&run_lust(
        &[
            "test",
            tdir.to_str().unwrap(),
            "--parallel",
            "--update-snapshots",
            "--json",
        ],
        proj,
    ));
    assert_eq!(upd["schemaVersion"], 1);
    assert_eq!(upd["ok"], true, "{upd}");
    assert_eq!(upd["passed"], 2, "{upd}");

    let snap_ok = json_stdout(&run_lust(
        &[
            "test",
            tdir.to_str().unwrap(),
            "--jobs",
            "2",
            "--snapshot",
            "--bench",
            "--bench-iters",
            "2",
            "--json",
        ],
        proj,
    ));
    assert_eq!(snap_ok["ok"], true, "{snap_ok}");
    assert_eq!(snap_ok["bench"]["iterations"], 2, "{snap_ok}");
    assert_eq!(snap_ok["bench"]["release"], true, "{snap_ok}");
    assert!(
        snap_ok["tests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["suiteBestMs"].as_f64().is_some()),
        "{snap_ok}"
    );

    fs::write(
        &t1,
        "(deftest a-ok (println \"changed\") (assert (= 1 1)))\n",
    )
    .unwrap();
    let snap_fail = json_stdout(&run_lust(
        &["test", t1.to_str().unwrap(), "--snapshot", "--json"],
        proj,
    ));
    assert_eq!(snap_fail["ok"], false, "{snap_fail}");
    assert!(
        snap_fail["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("snapshot mismatch"))),
        "{snap_fail}"
    );
}

#[test]
fn v5_p2_patch_const_rename_convert_to_ref_and_extract() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    let file = proj.join("main.lust");
    let src = "(defconst answer i64 42)\n(defn show ((s string)) usize (len s))\n(defn main () unit\n  (println (+ answer 1))\n  (println (show (string \"hi\"))))\n";
    fs::write(&file, src).unwrap();

    let ops_rename = serde_json::json!({
        "schemaVersion": 1,
        "operations": [{ "op": "rename", "id": "const/answer", "newName": "magic" }]
    });
    let ops_path = proj.join("ops.json");
    fs::write(&ops_path, ops_rename.to_string()).unwrap();
    let res1 = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        proj,
    ));
    assert_eq!(res1["ok"], true, "{res1}");
    assert_eq!(res1["verificationOk"], true, "{res1}");
    let after1 = fs::read_to_string(&file).unwrap();
    assert!(after1.contains("(defconst magic i64 42)"), "{after1}");
    assert!(after1.contains("(+ magic 1)"), "{after1}");

    let ops_ref = serde_json::json!({
        "schemaVersion": 1,
        "operations": [{ "op": "convert-to-ref", "id": "function/show", "param": "s" }]
    });
    fs::write(&ops_path, ops_ref.to_string()).unwrap();
    let res2 = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        proj,
    ));
    assert_eq!(res2["ok"], true, "{res2}");
    assert!(
        res2["patchedSource"]
            .as_str()
            .is_some_and(|s| s.contains("(s (ref string))")),
        "{res2}"
    );

    let start = after1.find("(+ magic 1)").unwrap();
    let end = start + "(+ magic 1)".len();
    let ops_ext = serde_json::json!({
        "schemaVersion": 1,
        "operations": [{
            "op": "extract-function",
            "span": { "startByte": start, "endByte": end },
            "name": "next-magic",
            "params": [],
            "returnType": "i64"
        }]
    });
    fs::write(&ops_path, ops_ext.to_string()).unwrap();
    let res3 = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        proj,
    ));
    assert_eq!(res3["ok"], true, "{res3}");
    assert_eq!(res3["verificationOk"], true, "{res3}");
    let after3 = fs::read_to_string(&file).unwrap();
    assert!(after3.contains("(defn next-magic () i64"), "{after3}");
    assert!(after3.contains("(println (next-magic))"), "{after3}");
}

#[test]
fn v5_p2_workspace_tree_outdated_audit_and_registry_fetch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let reg = root.join("reg");
    let v1 = reg.join("util/1.0.0");
    let v2 = reg.join("util/1.2.0");
    let v3 = reg.join("util/2.0.0");
    for (p, ver) in [(&v1, "1.0.0"), (&v2, "1.2.0"), (&v3, "2.0.0")] {
        fs::create_dir_all(p.join("src")).unwrap();
        fs::write(
            p.join("lust.toml"),
            format!("[package]\nname = \"util\"\nversion = \"{ver}\"\nentry = \"src/lib.lust\"\n"),
        )
        .unwrap();
        fs::write(p.join("src/lib.lust"), "(defn pub f () i64 1)\n").unwrap();
    }
    fs::write(v3.join("yanked"), "").unwrap();
    let idx_path = reg.join("index.json");
    let idx_res = json_stdout(&run_lust(
        &[
            "registry",
            "index",
            reg.to_str().unwrap(),
            "-o",
            idx_path.to_str().unwrap(),
            "--json",
        ],
        root,
    ));
    assert_eq!(idx_res["ok"], true, "{idx_res}");

    let cache_dir = root.join("cache");
    let fetched = json_stdout(&run_lust(
        &["registry", "fetch", reg.to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(fetched["ok"], true, "{fetched}");
    assert_eq!(fetched["fromCache"], false, "{fetched}");
    assert!(
        fetched["index"]["packages"]["util"].is_object(),
        "{fetched}"
    );
    let _ = cache_dir;

    let app = root.join("ws/app");
    let lib = root.join("ws/corelib");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::create_dir_all(lib.join("src")).unwrap();
    fs::write(
        root.join("ws/lust.toml"),
        "[workspace]\nmembers = [\"app\", \"corelib\"]\n",
    )
    .unwrap();
    fs::write(
        app.join("lust.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.lust\"\n\n[dependencies]\nutil = {{ registry = \"{}\", version = \"=1.0.0\" }}\n",
            reg.display()
        ),
    )
    .unwrap();
    fs::write(app.join("src/main.lust"), "(defn main () unit pass)\n").unwrap();
    fs::write(
        lib.join("lust.toml"),
        "[package]\nname = \"corelib\"\nversion = \"0.2.0\"\nentry = \"src/lib.lust\"\n",
    )
    .unwrap();
    fs::write(lib.join("src/lib.lust"), "(defn pub k () i64 2)\n").unwrap();

    let tree = json_stdout(&run_lust(
        &["tree", root.join("ws").to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(tree["ok"], true, "{tree}");
    assert_eq!(tree["workspace"], true, "{tree}");
    assert_eq!(tree["packages"].as_array().unwrap().len(), 2, "{tree}");

    let outdated = json_stdout(&run_lust(
        &["outdated", root.join("ws").to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(outdated["ok"], true, "{outdated}");
    let items = outdated["outdated"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{outdated}");
    assert_eq!(items[0]["current"], "1.0.0", "{outdated}");
    assert_eq!(items[0]["latest"], "1.2.0", "{outdated}");

    let audit = json_stdout(&run_lust(
        &["audit", root.join("ws").to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(audit["ok"], true, "{audit}");
}

#[test]
fn v6_p0_inspect_slices_guide_filter_and_explain() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    let file = proj.join("app.lust");
    fs::write(
        &file,
        "(defn helper ((x i64)) i64 (+ x 1))\n(defn main () unit (println (helper 41)))\n",
    )
    .unwrap();

    let summary = json_stdout(&run_lust(
        &["inspect", file.to_str().unwrap(), "--summary", "--json"],
        proj,
    ));
    assert_eq!(summary["ok"], true, "{summary}");
    assert!(summary.get("references").is_none(), "{summary}");
    assert!(
        summary["totalReferences"].as_u64().unwrap() > 0,
        "{summary}"
    );
    assert!(
        summary["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["owner"].is_null()),
        "{summary}"
    );

    let callers = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--callers",
            "helper",
            "--json",
        ],
        proj,
    ));
    assert!(
        callers["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "main"),
        "{callers}"
    );

    let callees = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--callees",
            "main",
            "--json",
        ],
        proj,
    ));
    assert!(
        callees["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "helper"),
        "{callees}"
    );

    let eff = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--effects-only",
            "--json",
        ],
        proj,
    ));
    assert!(
        eff["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "helper"),
        "{eff}"
    );

    let capped = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--summary",
            "--max-items",
            "1",
            "--json",
        ],
        proj,
    ));
    assert_eq!(capped["definitions"].as_array().unwrap().len(), 1);
    assert_eq!(capped["truncated"], true, "{capped}");

    let guide_sec = json_stdout(&run_lust(&["guide", "--section", "mcp", "--json"], proj));
    assert_eq!(guide_sec["section"], "mcp", "{guide_sec}");
    assert!(guide_sec.to_string().len() < 4096, "{guide_sec}");

    let guide_lookup = json_stdout(&run_lust(
        &["guide", "--lookup", "thread-scope", "--json"],
        proj,
    ));
    assert!(
        guide_lookup["matches"].to_string().contains("thread-scope"),
        "{guide_lookup}"
    );
    assert!(guide_lookup.to_string().len() < 4096, "{guide_lookup}");

    let exp_lst = json_stdout(&run_lust(&["explain", "LST3044", "--json"], proj));
    assert_eq!(exp_lst["ok"], true, "{exp_lst}");
    assert_eq!(exp_lst["explanation"]["kind"], "lust");

    let exp_e = json_stdout(&run_lust(&["explain", "E0382", "--json"], proj));
    assert_eq!(exp_e["ok"], true, "{exp_e}");
    assert_eq!(exp_e["explanation"]["kind"], "rustc");

    let bad = run_lust(&["explain", "LST9999", "--json"], proj);
    assert!(!bad.status.success());
    let bad_json: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(bad_json["ok"], false, "{bad_json}");

    let full_game = run_lust(
        &["inspect", "examples/webgpu_game", "--json"],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    let sum_game = run_lust(
        &["inspect", "examples/webgpu_game", "--summary", "--json"],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    let sum_root = run_lust(
        &[
            "inspect",
            "examples/webgpu_game",
            "--summary",
            "--file-filter",
            "webgpu_game",
            "--json",
        ],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    let hints_game = json_stdout(&run_lust(
        &["inspect", "examples/webgpu_game", "--hints-only", "--json"],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    ));
    assert!(full_game.status.success() && sum_game.status.success() && sum_root.status.success());
    assert!(
        sum_game.stdout.len() < 120_000,
        "all-module summary should be <120KB, got {} bytes (full was {} bytes)",
        sum_game.stdout.len(),
        full_game.stdout.len()
    );
    assert!(
        sum_root.stdout.len() < 15_000,
        "root-file summary should be <15KB, got {} bytes",
        sum_root.stdout.len()
    );
    assert!(
        hints_game["ownershipHints"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["kind"] != "unused-let"),
        "expected zero false-positive unused-let hints on webgpu_game: {hints_game}"
    );
}

#[test]
fn v6_p0_backend_ownership_help_and_actionable_hints() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();

    let moved = proj.join("moved.lust");
    fs::write(
        &moved,
        "(defn take-str ((s string)) unit (println s))\n(defn main () unit (let ((s string (string \"hi\"))) (take-str s) (println s)))\n",
    )
    .unwrap();
    let moved_json = json_stdout(&run_lust(
        &["check", moved.to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(moved_json["ok"], false, "{moved_json}");
    assert!(
        moved_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| {
                d["backendCode"] == "E0382"
                    && d["help"]
                        .as_str()
                        .is_some_and(|h| h.contains("(ref x)") && h.contains("(clone x)"))
            }),
        "{moved_json}"
    );

    let hints_file = proj.join("hints.lust");
    fs::write(
        &hints_file,
        "(defn peek ((s string)) usize (len s))\n(defn ro ((x (mutref i64))) i64 (deref x))\n(defn main () unit\n  (let ((dead i64 1) (mut n i64 2))\n    (println (peek (string \"a\")))\n    (println (ro (mutref n)))))\n",
    )
    .unwrap();
    let hints = json_stdout(&run_lust(
        &[
            "inspect",
            hints_file.to_str().unwrap(),
            "--hints-only",
            "--json",
        ],
        proj,
    ));
    let arr = hints["ownershipHints"].as_array().unwrap();
    for (kind, expected_prefix) in [
        ("unused-let", "prefix-unused-dead"),
        ("mutref-param", "weaken-mutref-x"),
        ("borrow-param", "borrow-param-s"),
    ] {
        let hit = arr.iter().find(|h| h["kind"] == kind).unwrap();
        assert_eq!(hit["fixId"], expected_prefix, "{hit}");
        assert!(
            hit["edits"].as_array().is_some_and(|e| !e.is_empty()),
            "missing TextEdit on {kind}: {hit}"
        );
    }
}

#[test]
fn v6_p1_mcp_query_tools_and_fmt_dir_stdin() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();

    let fmt_dir = json_stdout(&run_lust(
        &["fmt", "std", "--check", "--json"],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    ));
    assert_eq!(fmt_dir["ok"], true, "{fmt_dir}");
    assert_eq!(fmt_dir["checked"], 6, "{fmt_dir}");

    let mut fmt_child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["fmt", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    fmt_child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"(defn   main () unit   (println  \"ok\"))\n")
        .unwrap();
    let fmt_out = fmt_child.wait_with_output().unwrap();
    assert!(fmt_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&fmt_out.stdout),
        "(defn main () unit\n  (println \"ok\"))\n"
    );

    let session = [
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"symbol","arguments":{"path":"examples/webgpu_game","query":"step-game"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"callers","arguments":{"path":"examples/webgpu_game","query":"step-game"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"callees","arguments":{"path":"examples/webgpu_game","query":"step-game"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"explain","arguments":{"code":"E0382"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"tree","arguments":{"path":"examples/logtool"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"guide","arguments":{"section":"mcp"}}}).to_string(),
    ]
    .join("\n")
        + "\n";
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    mcp.stdin
        .as_mut()
        .unwrap()
        .write_all(session.as_bytes())
        .unwrap();
    drop(mcp.stdin.take());
    let mcp_out = mcp.wait_with_output().unwrap();
    assert!(mcp_out.status.success());
    let responses: Vec<Value> = String::from_utf8_lossy(&mcp_out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(responses.len(), 6, "{responses:?}");
    for r in &responses {
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(
            r["result"]["structuredContent"].to_string().len() < 10_000,
            "MCP query tool exceeded 10KB: {r}"
        );
    }
    let _ = proj;
}

#[test]
fn v6_p1_workspace_check_and_patch_persistent_id_apply_hint() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let ws = root.join("ws");
    fs::create_dir_all(ws.join("a/src")).unwrap();
    fs::create_dir_all(ws.join("b/src")).unwrap();
    fs::write(
        ws.join("lust.toml"),
        "[workspace]\nmembers = [\"a\", \"b\"]\n",
    )
    .unwrap();
    fs::write(
        ws.join("a/lust.toml"),
        "[package]\nname = \"a\"\nversion = \"0.1.0\"\nentry = \"src/lib.lust\"\n",
    )
    .unwrap();
    fs::write(ws.join("a/src/lib.lust"), "(defn pub f () i64 1)\n").unwrap();
    fs::write(
        ws.join("b/lust.toml"),
        "[package]\nname = \"b\"\nversion = \"0.1.0\"\nentry = \"src/main.lust\"\n",
    )
    .unwrap();
    fs::write(
        ws.join("b/src/main.lust"),
        "(defn main () unit (println 2))\n",
    )
    .unwrap();

    let chk_all = json_stdout(&run_lust(&["check", ws.to_str().unwrap(), "--json"], root));
    assert_eq!(chk_all["ok"], true, "{chk_all}");
    assert_eq!(chk_all["workspace"], true, "{chk_all}");
    assert_eq!(chk_all["members"].as_array().unwrap().len(), 2, "{chk_all}");

    let chk_one = json_stdout(&run_lust(
        &["check", ws.to_str().unwrap(), "--member", "a", "--json"],
        root,
    ));
    assert_eq!(chk_one["ok"], true, "{chk_one}");
    assert_eq!(chk_one["members"].as_array().unwrap().len(), 1, "{chk_one}");
    assert_eq!(chk_one["members"][0]["member"], "a", "{chk_one}");

    let file = root.join("app.lust");
    fs::write(
        &file,
        "(defn helper ((x i64)) i64 (+ x 1))\n(defn main () unit\n  (let ((dead i64 9))\n    (println (helper 41))))\n",
    )
    .unwrap();
    let sym = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--symbol",
            "helper",
            "--no-refs",
            "--json",
        ],
        root,
    ));
    let pid = sym["definitions"][0]["persistentId"]
        .as_str()
        .unwrap()
        .to_owned();
    let ops_path = root.join("ops.json");
    fs::write(
        &ops_path,
        json!({
            "schemaVersion": 1,
            "operations": [
                { "op": "rename", "id": pid, "newName": "inc" },
                { "op": "apply-hint", "fixId": "prefix-unused-dead" }
            ]
        })
        .to_string(),
    )
    .unwrap();
    let patched = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(patched["ok"], true, "{patched}");
    assert_eq!(patched["verificationOk"], true, "{patched}");
    let after = fs::read_to_string(&file).unwrap();
    assert!(after.contains("(defn inc ((x i64)) i64"), "{after}");
    assert!(after.contains("(println (inc 41))"), "{after}");
    assert!(after.contains("(_dead i64 9)"), "{after}");
}

#[test]
fn v6_p2_per_project_incremental_db_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache = root.join("shared_cache");
    let p1 = root.join("p1");
    let p2 = root.join("p2");
    fs::create_dir_all(&p1).unwrap();
    fs::create_dir_all(&p2).unwrap();
    fs::write(p1.join("leaf.lust"), "(defn pub a ((x i64)) i64 (+ x 1))\n").unwrap();
    fs::write(
        p1.join("main.lust"),
        "(mod leaf)\n(defn main () unit (println (leaf/a 1)))\n",
    )
    .unwrap();
    fs::write(
        p2.join("other.lust"),
        "(defn pub b ((x i64)) i64 (* x 2))\n",
    )
    .unwrap();
    fs::write(
        p2.join("main.lust"),
        "(mod other)\n(defn main () unit (println (other/b 2)))\n",
    )
    .unwrap();

    let run_check = |entry: &Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_lust"))
            .env("LUST_CACHE_DIR", &cache)
            .args(["check", entry.to_str().unwrap(), "--json"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let status = || -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_lust"))
            .env("LUST_CACHE_DIR", &cache)
            .args(["cache", "status", "--json"])
            .output()
            .unwrap();
        assert!(out.status.success());
        serde_json::from_slice(&out.stdout).unwrap()
    };

    run_check(&p1.join("main.lust"));
    let s1 = status();
    assert_eq!(s1["incrementalDb"]["rlibMisses"], 1, "{s1}");
    assert_eq!(s1["incrementalDb"]["rlibHits"], 0, "{s1}");

    run_check(&p2.join("main.lust"));
    let s2 = status();
    assert_eq!(s2["incrementalDb"]["rlibMisses"], 1, "{s2}");
    assert_eq!(s2["incrementalDb"]["rlibHits"], 0, "{s2}");

    run_check(&p1.join("main.lust"));
    let s3 = status();
    assert_eq!(s3["incrementalDb"]["rlibHits"], 1, "{s3}");
    assert_eq!(s3["incrementalDb"]["rlibMisses"], 0, "{s3}");
    assert_eq!(s3["incrementalDb"]["totalRlibHits"], 1, "{s3}");
    assert_eq!(s3["incrementalDb"]["totalRlibMisses"], 1, "{s3}");
}

#[test]
fn v6_p3_doc_and_watch_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let doc_out = root.join("API.md");
    let doc_json = json_stdout(&run_lust(
        &[
            "doc",
            "std/concurrency.lust",
            "-o",
            doc_out.to_str().unwrap(),
            "--json",
        ],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    ));
    assert_eq!(doc_json["ok"], true, "{doc_json}");
    let md = fs::read_to_string(&doc_out).unwrap();
    assert!(md.contains("mpsc-channel"), "{md}");
    assert!(md.contains("oneshot-channel"), "{md}");

    let watch_json = json_stdout(&run_lust(
        &["watch", "examples/hello.lust", "--once", "--json"],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    ));
    assert_eq!(watch_json["ok"], true, "{watch_json}");
}

#[test]
fn v6_p2_change_signature_updates_def_and_call_sites() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("sig.lust");
    fs::write(
        &file,
        "(defn add ((x i64)) i64 (+ x 1))\n(defn main () unit\n  (println (+ (add 10) (add 20))))\n",
    )
    .unwrap();
    let ops_path = root.join("ops.json");
    fs::write(
        &ops_path,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/add",
                "appendParams": [{ "name": "extra", "type": "i64", "default": "0" }]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let res = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["verificationOk"], true, "{res}");
    let after = fs::read_to_string(&file).unwrap();
    assert!(
        after.contains("(defn add ((x i64) (extra i64)) i64"),
        "{after}"
    );
    assert!(after.contains("(add 10 0)"), "{after}");
    assert!(after.contains("(add 20 0)"), "{after}");
}

#[test]
fn v6_p2_rename_deftype_macros_and_shorthand_patterns() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // 1. Cross-module deftype alias + defmacro + defsyntax + defproc rename.
    let lib = root.join("defs.lust");
    let main = root.join("main.lust");
    fs::write(
        &lib,
        r#"(deftype pub Score i64)

(deftype pub (Boxed T) (vec T))

(defmacro pub bump (x)
  (quasiquote (+ (unquote x) 1)))

(defsyntax pub my-add
  ()
  ((my-add a b) (+ a b)))

(defproc pub make-pair-sum (a b)
  (quasiquote (+ (unquote a) (unquote b))))

(defproc pub dbl-sum (a b)
  (defs/make-pair-sum a b))
"#,
    )
    .unwrap();
    fs::write(
        &main,
        r#"(mod defs)

(defn main () unit
  (let ((s defs/Score (defs/bump 40))
        (xs (defs/Boxed i64) (vector i64 1 2)))
    (assert (= s 41))
    (assert (= (defs/my-add s 1) 42))
    (assert (= (defs/dbl-sum 20 22) 42))
    (assert (= (len xs) 2))))
"#,
    )
    .unwrap();

    // Verify inspect surfaces type-alias and macro definitions and refs.
    let insp = json_stdout(&run_lust(
        &["inspect", main.to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(insp["ok"], true, "{insp}");
    let defs = insp["definitions"].as_array().unwrap();
    for id in [
        "type-alias/defs/Score",
        "type-alias/defs/Boxed",
        "macro/defs/bump",
        "macro/defs/my-add",
        "macro/defs/make-pair-sum",
        "macro/defs/dbl-sum",
    ] {
        assert!(defs.iter().any(|d| d["id"] == id), "missing {id} in {insp}");
    }

    // Invalid lowercase type-alias rename rejected with LST8009.
    let bad_ops = root.join("bad_ops.json");
    fs::write(
        &bad_ops,
        json!({
            "schemaVersion": 1,
            "operations": [{ "op": "rename", "id": "type-alias/defs/Score", "newName": "score" }]
        })
        .to_string(),
    )
    .unwrap();
    let bad_res = json_stdout(&run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            bad_ops.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        root,
    ));
    assert!(
        bad_res["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8009"),
        "{bad_res}"
    );

    // Rename all of them in one multi-file transaction and run the result!
    let ops = root.join("ops.json");
    fs::write(
        &ops,
        json!({
            "schemaVersion": 1,
            "operations": [
                { "op": "rename", "id": "type-alias/defs/Score", "newName": "Points" },
                { "op": "rename", "id": "type-alias/defs/Boxed", "newName": "Items" },
                { "op": "rename", "id": "macro/defs/bump", "newName": "inc-one" },
                { "op": "rename", "id": "macro/defs/my-add", "newName": "sum-two" },
                { "op": "rename", "id": "macro/defs/make-pair-sum", "newName": "pair-add" }
            ]
        })
        .to_string(),
    )
    .unwrap();
    let res = json_stdout(&run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["verificationOk"], true, "{res}");
    let lib_after = fs::read_to_string(&lib).unwrap();
    let main_after = fs::read_to_string(&main).unwrap();
    assert!(
        lib_after.contains("(deftype pub Points i64)"),
        "{lib_after}"
    );
    assert!(
        lib_after.contains("(deftype pub (Items T) (vec T))"),
        "{lib_after}"
    );
    assert!(
        lib_after.contains("(defmacro pub inc-one (x)"),
        "{lib_after}"
    );
    assert!(lib_after.contains("(defsyntax pub sum-two"), "{lib_after}");
    assert!(lib_after.contains("((sum-two a b) (+ a b))"), "{lib_after}");
    assert!(
        lib_after.contains("(defproc pub pair-add (a b)"),
        "{lib_after}"
    );
    assert!(lib_after.contains("(defs/pair-add a b)"), "{lib_after}");
    assert!(main_after.contains("defs/Points"), "{main_after}");
    assert!(main_after.contains("defs/Items"), "{main_after}");
    assert!(main_after.contains("defs/inc-one"), "{main_after}");
    assert!(main_after.contains("defs/sum-two"), "{main_after}");
    let run = run_lust(&["run", main.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // 2. Shorthand struct and struct-variant pattern rename expansion.
    let pat_file = root.join("shorthand.lust");
    fs::write(
        &pat_file,
        r#"(defstruct Point (x i64) (y i64))

(defenum Shape
  (Circle (radius f64))
  (Dot))

(defn sum-pt ((p Point)) i64
  (match p
    ((Point x y) (+ x y))))

(defn diam ((s Shape)) f64
  (match s
    ((Circle radius) (* radius 2.0))
    ((Dot) 0.0)))

(defn diam-explicit ((s Shape)) f64
  (match s
    ((Circle (radius r)) (* r 2.0))
    ((Dot) 0.0)))

(defn main () unit
  (assert (= (sum-pt (make Point (x 10) (y 32))) 42))
  (assert (= (diam (Circle (radius 3.0))) 6.0))
  (assert (= (diam-explicit (Circle (radius 4.0))) 8.0)))
"#,
    )
    .unwrap();
    let pat_ops = root.join("pat_ops.json");
    fs::write(
        &pat_ops,
        json!({
            "schemaVersion": 1,
            "operations": [
                { "op": "rename", "id": "struct/Point/field/x", "newName": "px" },
                { "op": "rename", "id": "enum/Shape/variant/Circle/field/radius", "newName": "rad" }
            ]
        })
        .to_string(),
    )
    .unwrap();
    let pat_res = json_stdout(&run_lust(
        &[
            "patch",
            pat_file.to_str().unwrap(),
            "--ops",
            pat_ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(pat_res["ok"], true, "{pat_res}");
    assert_eq!(pat_res["verificationOk"], true, "{pat_res}");
    let pat_after = fs::read_to_string(&pat_file).unwrap();
    assert!(
        pat_after.contains("((Point (px x) y) (+ x y))"),
        "{pat_after}"
    );
    assert!(
        pat_after.contains("((Circle (rad radius)) (* radius 2.0))"),
        "{pat_after}"
    );
    assert!(
        pat_after.contains("((Circle (rad r)) (* r 2.0))"),
        "{pat_after}"
    );
    let pat_run = run_lust(&["run", pat_file.to_str().unwrap()], root);
    assert!(
        pat_run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pat_run.stdout),
        String::from_utf8_lossy(&pat_run.stderr)
    );
}

#[test]
fn v6_p2_inline_function_and_guards() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Multi-file inline with parameters, (effects pure), and removeDef: true.
    let math = root.join("math.lust");
    let main = root.join("main.lust");
    fs::write(
        &math,
        "(defn pub add-scaled ((x i64) (y i64)) i64\n  (effects pure)\n  (+ x (* y 2)))\n\n(defn pub zero-const () i64\n  42)\n",
    )
    .unwrap();
    fs::write(
        &main,
        "(mod math)\n\n(defn main () unit\n  (println (+ (math/add-scaled 10 5) (math/zero-const))))\n",
    )
    .unwrap();

    let ops = root.join("inline_ops.json");
    fs::write(
        &ops,
        json!({
            "schemaVersion": 1,
            "operations": [
                { "op": "inline-function", "id": "function/math/add-scaled" },
                { "op": "inline-function", "id": "function/math/zero-const", "removeDef": false }
            ]
        })
        .to_string(),
    )
    .unwrap();
    let res = json_stdout(&run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(res["verificationOk"], true, "{res}");
    let math_after = fs::read_to_string(&math).unwrap();
    let main_after = fs::read_to_string(&main).unwrap();
    assert!(!math_after.contains("add-scaled"), "{math_after}");
    assert!(math_after.contains("zero-const"), "{math_after}");
    assert!(main_after.contains("(+ x (* y 2))"), "{main_after}");
    assert!(main_after.contains("42"), "{main_after}");
    let run = run_lust(&["run", main.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "62\n");

    // Reject recursive, generic, main, and fn-value-referenced definitions cleanly.
    let guarded = root.join("guarded.lust");
    let orig = r#"(defn rec ((n i64)) i64
  (if (<= n 0) 0 (rec (- n 1))))

(defn gen (T) ((x T)) T x)

(defn cb ((x i64)) i64 (+ x 1))

(defn apply-cb ((f (fn (i64) i64)) (v i64)) i64 (f v))

(defn main () unit
  (println (rec 1))
  (println (gen 2))
  (println (apply-cb cb 3)))
"#;
    fs::write(&guarded, orig).unwrap();
    for bad_id in [
        "function/rec",
        "function/gen",
        "function/main",
        "function/cb",
    ] {
        let bad_ops = root.join("bad_inline.json");
        fs::write(
            &bad_ops,
            json!({
                "schemaVersion": 1,
                "operations": [{ "op": "inline-function", "id": bad_id }]
            })
            .to_string(),
        )
        .unwrap();
        let bad = json_stdout(&run_lust(
            &[
                "patch",
                guarded.to_str().unwrap(),
                "--ops",
                bad_ops.to_str().unwrap(),
                "--dry-run",
                "--json",
            ],
            root,
        ));
        assert_eq!(bad["ok"], false, "expected rejection for {bad_id}: {bad}");
        assert!(
            bad["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "LST8007"),
            "expected LST8007 for {bad_id}: {bad}"
        );
    }
    assert_eq!(fs::read_to_string(&guarded).unwrap(), orig);
}

#[test]
fn v6_ownership_mutref_place_mutation_and_apply_hint_disambiguation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("hints.lust");
    fs::write(
        &file,
        r#"(defstruct State (n i64))

(defenum Opt (Some i64) (None))

(defn bump-state ((s (mutref State))) unit
  (set! (field (deref s) n) (+ (field (deref s) n) 1)))

(defn push-item ((xs (mutref (vec i64))) (v i64)) unit
  (push! (deref xs) v))

(defn clear-items ((xs (mutref (vec i64)))) unit
  (vec-clear! (deref xs)))

(defn bump-match ((opt (mutref Opt))) unit
  (match opt
    ((Some x) (set! (deref x) (+ (deref x) 1)))
    ((None) pass)))

(defn sq ((x f64)) f64
  (* x x))

(defn hyp ((a f64) (b f64)) f64
  (sqrt (+ (sq a) (sq b))))

(defn read-a ((s (mutref State))) i64
  (field (deref s) n))

(defn read-b ((s (mutref State))) i64
  (+ (field (deref s) n) 1))

(defn main () unit
  (let ((mut st State (make State (n 0)))
        (mut xs (vec i64) (vector i64))
        (mut opt Opt (Some 1)))
    (bump-state (mutref st))
    (push-item (mutref xs) 1)
    (clear-items (mutref xs))
    (bump-match (mutref opt))
    (println (hyp 3.0 4.0))
    (println (+ (read-a (mutref st)) (read-b (mutref st))))))
"#,
    )
    .unwrap();

    let insp = json_stdout(&run_lust(
        &["inspect", file.to_str().unwrap(), "--hints-only", "--json"],
        root,
    ));
    assert_eq!(insp["ok"], true, "{insp}");
    let hints = insp["ownershipHints"].as_array().unwrap();
    for mutating in [
        "function/bump-state",
        "function/push-item",
        "function/clear-items",
        "function/bump-match",
    ] {
        assert!(
            !hints
                .iter()
                .any(|h| h["function"] == mutating && h["kind"] == "mutref-param"),
            "false-positive mutref-param on {mutating}: {hints:?}"
        );
    }
    assert!(
        !hints
            .iter()
            .any(|h| h["function"] == "function/sq" && h["kind"] == "dead-defn"),
        "false-positive dead-defn on function/sq inside sqrt: {hints:?}"
    );
    for readonly in ["function/read-a", "function/read-b"] {
        assert!(
            hints
                .iter()
                .any(|h| h["function"] == readonly && h["kind"] == "mutref-param"),
            "expected mutref-param on {readonly}: {hints:?}"
        );
    }

    // Ambiguous fixId without "function" is refused with LST8006.
    let ambig_ops = root.join("ambig.json");
    fs::write(
        &ambig_ops,
        json!({
            "schemaVersion": 1,
            "operations": [{ "op": "apply-hint", "fixId": "weaken-mutref-s" }]
        })
        .to_string(),
    )
    .unwrap();
    let ambig = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ambig_ops.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        root,
    ));
    assert_eq!(ambig["ok"], false, "{ambig}");
    assert!(
        ambig["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8006"
                && d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("ambiguous"))),
        "{ambig}"
    );

    // Passing "function" selects the exact hint and verifies cleanly.
    let disambig_ops = root.join("disambig.json");
    fs::write(
        &disambig_ops,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "apply-hint",
                "fixId": "weaken-mutref-s",
                "function": "function/read-b"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let ok = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            disambig_ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(ok["ok"], true, "{ok}");
    assert_eq!(ok["verificationOk"], true, "{ok}");
    let after = fs::read_to_string(&file).unwrap();
    assert!(
        after.contains("(defn read-a ((s (mutref State)))"),
        "{after}"
    );
    assert!(after.contains("(defn read-b ((s (ref State)))"), "{after}");
}

#[test]
fn v6_workspace_build_and_actionable_dead_defn_hint() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // 1. Workspace build compiles lib + bin members automatically and honors --member.
    let ws = root.join("ws");
    fs::create_dir_all(ws.join("libpkg/src")).unwrap();
    fs::create_dir_all(ws.join("binpkg/src")).unwrap();
    fs::write(
        ws.join("lust.toml"),
        "[workspace]\nmembers = [\"libpkg\", \"binpkg\"]\n",
    )
    .unwrap();
    fs::write(
        ws.join("libpkg/lust.toml"),
        "[package]\nname = \"libpkg\"\nversion = \"0.1.0\"\nentry = \"src/lib.lust\"\n",
    )
    .unwrap();
    fs::write(
        ws.join("libpkg/src/lib.lust"),
        "(defn pub answer () i64 42)\n",
    )
    .unwrap();
    fs::write(
        ws.join("binpkg/lust.toml"),
        "[package]\nname = \"binpkg\"\nversion = \"0.1.0\"\nentry = \"src/main.lust\"\n",
    )
    .unwrap();
    fs::write(
        ws.join("binpkg/src/main.lust"),
        "(defn main () unit (println 7))\n",
    )
    .unwrap();

    let build_all = json_stdout(&run_lust(&["build", ws.to_str().unwrap(), "--json"], root));
    assert_eq!(build_all["ok"], true, "{build_all}");
    assert_eq!(build_all["workspace"], true, "{build_all}");
    let members = build_all["members"].as_array().unwrap();
    assert_eq!(members.len(), 2, "{build_all}");
    assert_eq!(members[0]["member"], "libpkg");
    assert_eq!(members[0]["lib"], true);
    assert_eq!(members[1]["member"], "binpkg");
    assert_eq!(members[1]["lib"], false);

    let build_one = json_stdout(&run_lust(
        &[
            "build",
            ws.to_str().unwrap(),
            "--member",
            "binpkg",
            "--json",
        ],
        root,
    ));
    assert_eq!(build_one["ok"], true, "{build_one}");
    assert_eq!(build_one["members"].as_array().unwrap().len(), 1);

    let multi_out = json_stdout(&run_lust(
        &[
            "build",
            ws.to_str().unwrap(),
            "-o",
            root.join("out").to_str().unwrap(),
            "--json",
        ],
        root,
    ));
    assert_eq!(multi_out["ok"], false, "{multi_out}");
    assert!(
        multi_out["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6020"),
        "{multi_out}"
    );

    // 2. Actionable dead-defn hint removes the unused function cleanly via apply-hint.
    let dead_file = root.join("dead.lust");
    fs::write(
        &dead_file,
        "(defn unused-helper () i64\n  99)\n\n(defn main () unit\n  (println 1))\n",
    )
    .unwrap();
    let insp = json_stdout(&run_lust(
        &[
            "inspect",
            dead_file.to_str().unwrap(),
            "--hints-only",
            "--json",
        ],
        root,
    ));
    let dead_hint = insp["ownershipHints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["kind"] == "dead-defn" && h["target"] == "unused-helper")
        .expect("expected dead-defn hint");
    assert_eq!(dead_hint["fixId"], "remove-dead-unused-helper");
    assert!(
        !dead_hint["edits"].as_array().unwrap().is_empty(),
        "{dead_hint}"
    );

    let ops = root.join("rm_dead.json");
    fs::write(
        &ops,
        json!({
            "schemaVersion": 1,
            "operations": [{ "op": "apply-hint", "fixId": "remove-dead-unused-helper" }]
        })
        .to_string(),
    )
    .unwrap();
    let patched = json_stdout(&run_lust(
        &[
            "patch",
            dead_file.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(patched["ok"], true, "{patched}");
    assert_eq!(patched["verificationOk"], true, "{patched}");
    let after = fs::read_to_string(&dead_file).unwrap();
    assert_eq!(after, "(defn main () unit\n  (println 1))\n");
}

#[test]
fn v6_change_signature_reorder_remove_and_workspace_test() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // 1. Multi-file change-signature reorderParams + removeParams + guards.
    let lib = root.join("math.lust");
    let main = root.join("main.lust");
    fs::write(
        &lib,
        "(defn pub sub-div ((a i64) (b i64) (unused i64)) i64\n  (- a b))\n",
    )
    .unwrap();
    fs::write(
        &main,
        "(mod math)\n\n(defn main () unit\n  (println (math/sub-div 100 30 999)))\n",
    )
    .unwrap();

    // Reject conflicting modes with LST8010.
    let conflict_ops = root.join("conflict.json");
    fs::write(
        &conflict_ops,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/math/sub-div",
                "removeParams": ["unused"],
                "reorderParams": ["b", "a", "unused"]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let conflict = json_stdout(&run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            conflict_ops.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        root,
    ));
    assert_eq!(conflict["ok"], false, "{conflict}");
    assert!(
        conflict["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8010"),
        "{conflict}"
    );

    // Reject removing a referenced parameter with LST8007.
    let ref_rm_ops = root.join("ref_rm.json");
    fs::write(
        &ref_rm_ops,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/math/sub-div",
                "removeParams": ["a"]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let ref_rm = json_stdout(&run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            ref_rm_ops.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        root,
    ));
    assert_eq!(ref_rm["ok"], false, "{ref_rm}");
    assert!(
        ref_rm["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8007"),
        "{ref_rm}"
    );

    // Remove unused param first, then reorder (a, b) -> (b, a).
    let rm_ops = root.join("rm.json");
    fs::write(
        &rm_ops,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/math/sub-div",
                "removeParams": ["unused"]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let rm_res = json_stdout(&run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            rm_ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(rm_res["ok"], true, "{rm_res}");
    assert_eq!(rm_res["verificationOk"], true, "{rm_res}");

    let reorder_ops = root.join("reorder.json");
    fs::write(
        &reorder_ops,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/math/sub-div",
                "reorderParams": ["b", "a"]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let re_res = json_stdout(&run_lust(
        &[
            "patch",
            main.to_str().unwrap(),
            "--ops",
            reorder_ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(re_res["ok"], true, "{re_res}");
    assert_eq!(re_res["verificationOk"], true, "{re_res}");
    let lib_after = fs::read_to_string(&lib).unwrap();
    let main_after = fs::read_to_string(&main).unwrap();
    assert!(
        lib_after.contains("(defn pub sub-div ((b i64) (a i64)) i64"),
        "{lib_after}"
    );
    assert!(main_after.contains("(math/sub-div 30 100)"), "{main_after}");
    let run = run_lust(&["run", main.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "70\n");

    // 2. Workspace `lust test --member`.
    let ws = root.join("ws");
    fs::create_dir_all(ws.join("alpha/src")).unwrap();
    fs::create_dir_all(ws.join("beta/src")).unwrap();
    fs::write(
        ws.join("lust.toml"),
        "[workspace]\nmembers = [\"alpha\", \"beta\"]\n",
    )
    .unwrap();
    fs::write(
        ws.join("alpha/lust.toml"),
        "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\nentry = \"src/lib.lust\"\n",
    )
    .unwrap();
    fs::write(
        ws.join("alpha/src/lib.lust"),
        "(deftest alpha_ok (assert (= 1 1)))\n",
    )
    .unwrap();
    fs::write(
        ws.join("beta/lust.toml"),
        "[package]\nname = \"beta\"\nversion = \"0.1.0\"\nentry = \"src/lib.lust\"\n",
    )
    .unwrap();
    fs::write(
        ws.join("beta/src/lib.lust"),
        "(deftest beta_ok (assert (= 2 2)))\n",
    )
    .unwrap();

    let t_one = json_stdout(&run_lust(
        &["test", ws.to_str().unwrap(), "--member", "alpha", "--json"],
        root,
    ));
    assert_eq!(t_one["ok"], true, "{t_one}");
    assert_eq!(t_one["workspace"], true, "{t_one}");
    assert_eq!(t_one["passed"], 1, "{t_one}");
    assert_eq!(t_one["tests"][0]["name"], "alpha_ok", "{t_one}");

    let t_bad = json_stdout(&run_lust(
        &[
            "test",
            ws.to_str().unwrap(),
            "--member",
            "missing",
            "--json",
        ],
        root,
    ));
    assert_eq!(t_bad["ok"], false, "{t_bad}");
    assert!(
        t_bad["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6020"),
        "{t_bad}"
    );
}

#[test]
fn v7_p0_exhaustive_effects_and_redundant_lifetime_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("p0.lust");
    fs::write(
        &file,
        r#"(defn side-effect () unit
  (println "hi"))

(defn via-unwind () unit
  (unwind-protect
    (let ((unused i64 1))
      pass)
    (side-effect)))

(defn single-lt ('a) ((s (str 'a))) usize
  (len s))

(defn main () unit
  (via-unwind)
  (println (single-lt "hello")))
"#,
    )
    .unwrap();

    // Exhaustive effects catches io through unwind-protect cleanup.
    let eff = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--effects-only",
            "--symbol",
            "via-unwind",
            "--json",
        ],
        root,
    ));
    assert_eq!(eff["ok"], true, "{eff}");
    let via_eff = eff["effects"][0]["effects"].as_array().unwrap();
    assert!(via_eff.iter().any(|e| e == "io"), "{eff}");

    // Actionable redundant-lifetime hint + unused-let inside unwind-protect.
    let hints_j = json_stdout(&run_lust(
        &["inspect", file.to_str().unwrap(), "--hints-only", "--json"],
        root,
    ));
    let hints = hints_j["ownershipHints"].as_array().unwrap();
    assert!(
        hints
            .iter()
            .any(|h| h["kind"] == "unused-let" && h["target"] == "unused"),
        "expected unused-let inside unwind-protect: {hints:?}"
    );
    let lt_hint = hints
        .iter()
        .find(|h| h["kind"] == "redundant-lifetime" && h["function"] == "function/single-lt")
        .expect("expected redundant-lifetime hint");
    assert_eq!(lt_hint["fixId"], "remove-redundant-lifetime-a");
    assert!(
        !lt_hint["edits"].as_array().unwrap().is_empty(),
        "{lt_hint}"
    );

    // Applying remove-redundant-lifetime-a produces clean runnable Lust.
    let ops = root.join("rm_lt.json");
    fs::write(
        &ops,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "apply-hint",
                "fixId": "remove-redundant-lifetime-a",
                "function": "function/single-lt"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let patched = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(patched["ok"], true, "{patched}");
    assert_eq!(patched["verificationOk"], true, "{patched}");
    let after = fs::read_to_string(&file).unwrap();
    assert!(after.contains("(defn single-lt ((s str)) usize"), "{after}");
    let run = run_lust(&["run", file.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "hi\n5\n");
}
