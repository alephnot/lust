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

#[test]
fn patch_cli_renames_and_verifies() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("patch.pth");
    write(
        &source,
        "(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (println (helper 2)))\n",
    );
    let patch = r#"{"schemaVersion": 1, "operations": [
        {"op": "rename", "id": "function/helper", "newName": "assist"}
    ]}"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_parenthium"))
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
    let source = temp.path().join("dry.pth");
    let original = "(defn main () unit\n  (println 1))\n";
    write(&source, original);
    let patch = r#"{"schemaVersion": 1, "operations": [
        {"op": "insert-definition", "text": "(defn extra () unit pass)"}
    ]}"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_parenthium"))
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
    let source = temp.path().join("stale.pth");
    write(&source, "(defn main () unit pass)\n");
    let patch = r#"{"schemaVersion": 1, "baseSha256": "0000", "operations": [
        {"op": "delete", "span": {"startByte": 0, "endByte": 1}}
    ]}"#;
    let mut child = Command::new(env!("CARGO_BIN_EXE_parenthium"))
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
            .any(|diagnostic| diagnostic["code"] == "PTH8002")
    );
}

/// Drive a full MCP session over newline-delimited JSON-RPC: initialize,
/// list tools, check, patch, and verify the transactional response.
#[test]
fn mcp_session_serves_compiler_tools() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("mcp.pth");
    write(
        &source,
        "(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit\n  (println (helper 2)))\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_parenthium"))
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
    assert_eq!(initialize["result"]["serverInfo"]["name"], "parenthium");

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
    let source = temp.path().join("broken.pth");
    write(&source, "(defn main () unit\n  (undefined-fn))\n");
    let mut child = Command::new(env!("CARGO_BIN_EXE_parenthium"))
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
            .any(|diagnostic| diagnostic["code"] == "PTH3002")
    );
}

#[test]
fn expansion_provenance_appears_in_diagnostics_json() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("prov.pth");
    write(
        &source,
        "(defmacro twice (body)\n  (quasiquote (do (unquote body) (unquote body))))\n\n(defn main () unit\n  (twice (println (undefined-fn 1))))\n",
    );
    let output = run_pth(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    // Duplicated substitution produces exactly one diagnostic.
    let type_errors: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic["code"] == "PTH3002")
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
    let source = temp.path().join("template-err.pth");
    write(
        &source,
        "(defmacro bad (body)\n  (quasiquote (+ (unquote body) \"text\")))\n\n(defn main () unit\n  (println (bad 3)))\n",
    );
    let output = run_pth(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostic = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["code"] == "PTH3004")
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
    let source = temp.path().join("prelude.pth");
    write(&source, "(defn main () unit\n  (when true 1))\n");
    let output = run_pth(&["check", source.to_str().unwrap(), "--json"], temp.path());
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
