use super::*;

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
