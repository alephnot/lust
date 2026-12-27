use lust::schema::{SCHEMA_COMMANDS, all_schemas, schema_for, validate_against_schema};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn run_lust(args: &[&str], cwd: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("lust runs")
}

fn json_stdout(out: &std::process::Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid json ({e}): stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn checked_in_schemas_match_generator_and_draft_2020_12() {
    let dir = Path::new("schemas");
    let schemas = all_schemas();
    assert_eq!(schemas.len(), SCHEMA_COMMANDS.len());
    for (cmd, expected) in &schemas {
        let path = dir.join(format!("{cmd}.schema.json"));
        let raw = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("missing schema '{}': {e}", path.display()));
        let actual: Value = serde_json::from_str(&raw).expect("valid schema json");
        assert_eq!(
            &actual,
            expected,
            "checked-in schema '{}' drifted from lust::schema::schema_for",
            path.display()
        );
        assert_eq!(
            actual["$schema"],
            "https://json-schema.org/draft/2020-12/schema"
        );
    }
}

#[test]
fn live_cli_and_mcp_envelopes_conform_and_respect_max_bytes_and_diagnostic_enrichment() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    // Multi-function file with a redundant Copy clone (LST3502 -> tag: unnecessary, fix.cost: zero)
    // and a macro-expanded error (expansionStack -> relatedInformation).
    let ok_file = root.join("sample.lust");
    fs::write(
        &ok_file,
        r#"(defn a ((x i64)) i64 (+ (clone x) 1))
(defn b ((x i64)) i64 (+ (a x) 2))
(defn c ((x i64)) i64 (+ (b x) 3))
(defn d ((x i64)) i64 (+ (c x) 4))
(defn main () unit (println (d 1)))
(deftest sample-ok (assert (= (d 1) 11)))
"#,
    )
    .unwrap();
    let mac_err = root.join("mac_err.lust");
    fs::write(
        &mac_err,
        r#"(defmacro bad () (quasiquote (+ 1 "oops")))
(defn main () unit (println (bad)))
"#,
    )
    .unwrap();

    // 1. Validate live CLI envelopes against published schemas.
    let check_json = json_stdout(&run_lust(
        &["check", ok_file.to_str().unwrap(), "--json"],
        root,
    ));
    validate_against_schema(&check_json, &schema_for("check").unwrap())
        .unwrap_or_else(|e| panic!("check schema errors: {e:?}\n{check_json}"));
    let lst3502 = check_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "LST3502")
        .expect("expected LST3502 warning");
    assert_eq!(lst3502["why"], "lust://diagnostics/LST3502", "{lst3502}");
    assert_eq!(lst3502["tags"], json!(["unnecessary"]), "{lst3502}");
    assert_eq!(lst3502["fixes"][0]["cost"], "zero", "{lst3502}");

    let err_json = json_stdout(&run_lust(
        &["check", mac_err.to_str().unwrap(), "--json"],
        root,
    ));
    validate_against_schema(&err_json, &schema_for("check").unwrap())
        .unwrap_or_else(|e| panic!("check error schema errors: {e:?}\n{err_json}"));
    let mac_diag = &err_json["diagnostics"][0];
    assert!(
        mac_diag["relatedInformation"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "expected relatedInformation from macro expansionStack: {mac_diag}"
    );
    assert!(
        mac_diag["why"]
            .as_str()
            .is_some_and(|s| s.starts_with("lust://diagnostics/LST")),
        "{mac_diag}"
    );

    let inspect_json = json_stdout(&run_lust(
        &["inspect", ok_file.to_str().unwrap(), "--json"],
        root,
    ));
    validate_against_schema(&inspect_json, &schema_for("inspect").unwrap())
        .unwrap_or_else(|e| panic!("inspect schema errors: {e:?}\n{inspect_json}"));

    let fix_json = json_stdout(&run_lust(
        &["fix", ok_file.to_str().unwrap(), "--dry-run", "--json"],
        root,
    ));
    validate_against_schema(&fix_json, &schema_for("fix").unwrap())
        .unwrap_or_else(|e| panic!("fix schema errors: {e:?}\n{fix_json}"));

    let ops = root.join("ops.json");
    fs::write(
        &ops,
        json!({
            "schemaVersion": 1,
            "operations": [{ "op": "rename", "id": "function/a", "newName": "alpha" }]
        })
        .to_string(),
    )
    .unwrap();
    let patch_json = json_stdout(&run_lust(
        &[
            "patch",
            ok_file.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        root,
    ));
    validate_against_schema(&patch_json, &schema_for("patch").unwrap())
        .unwrap_or_else(|e| panic!("patch schema errors: {e:?}\n{patch_json}"));

    let test_json = json_stdout(&run_lust(
        &["test", ok_file.to_str().unwrap(), "--json"],
        root,
    ));
    validate_against_schema(&test_json, &schema_for("test").unwrap())
        .unwrap_or_else(|e| panic!("test schema errors: {e:?}\n{test_json}"));

    let explain_json = json_stdout(&run_lust(&["explain", "LST3502", "--json"], root));
    validate_against_schema(&explain_json, &schema_for("explain").unwrap())
        .unwrap_or_else(|e| panic!("explain schema errors: {e:?}\n{explain_json}"));

    let guide_json = json_stdout(&run_lust(&["guide", "--section", "mcp", "--json"], root));
    validate_against_schema(&guide_json, &schema_for("guide").unwrap())
        .unwrap_or_else(|e| panic!("guide schema errors: {e:?}\n{guide_json}"));

    // 2. Token-budget slicing (--max-bytes + --cursor pagination) on inspect & guide.
    let page1 = json_stdout(&run_lust(
        &[
            "inspect",
            ok_file.to_str().unwrap(),
            "--max-bytes",
            "900",
            "--json",
        ],
        root,
    ));
    validate_against_schema(&page1, &schema_for("inspect").unwrap()).unwrap();
    assert_eq!(page1["truncated"], true, "{page1}");
    assert!(page1["omittedCount"].as_u64().unwrap_or(0) > 0, "{page1}");
    let next_cursor = page1["nextCursor"].as_u64().expect("nextCursor integer");
    let page2 = json_stdout(&run_lust(
        &[
            "inspect",
            ok_file.to_str().unwrap(),
            "--max-bytes",
            "900",
            "--cursor",
            &next_cursor.to_string(),
            "--json",
        ],
        root,
    ));
    validate_against_schema(&page2, &schema_for("inspect").unwrap()).unwrap();
    assert_eq!(page2["maxBytes"], 900, "{page2}");

    let guide_budget = json_stdout(&run_lust(&["guide", "--max-bytes", "600", "--json"], root));
    validate_against_schema(&guide_budget, &schema_for("guide").unwrap()).unwrap();
    assert_eq!(guide_budget["truncated"], true, "{guide_budget}");
    assert!(guide_budget["omittedCount"].as_u64().unwrap_or(0) > 0);

    // 3. Validate live MCP structuredContent outputs against the same schemas.
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut call = |id: i64, method: &str, params: Value| -> Value {
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .unwrap();
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        let mut resp = String::new();
        assert!(reader.read_line(&mut resp).unwrap() > 0);
        serde_json::from_str(&resp).unwrap()
    };
    let _ = call(1, "initialize", json!({ "protocolVersion": "2025-06-18" }));
    let mcp_check = call(
        2,
        "tools/call",
        json!({ "name": "check", "arguments": { "path": ok_file.to_str().unwrap() } }),
    );
    validate_against_schema(
        &mcp_check["result"]["structuredContent"],
        &schema_for("check").unwrap(),
    )
    .unwrap();
    let mcp_inspect = call(
        3,
        "tools/call",
        json!({ "name": "inspect", "arguments": { "path": ok_file.to_str().unwrap(), "maxBytes": 900 } }),
    );
    let sc = &mcp_inspect["result"]["structuredContent"];
    validate_against_schema(sc, &schema_for("inspect").unwrap()).unwrap();
    assert_eq!(sc["truncated"], true, "{sc}");
    let mcp_guide = call(
        4,
        "tools/call",
        json!({ "name": "guide", "arguments": { "maxBytes": 600 } }),
    );
    validate_against_schema(
        &mcp_guide["result"]["structuredContent"]["guide"],
        &schema_for("guide").unwrap(),
    )
    .unwrap();
    assert_eq!(
        mcp_guide["result"]["structuredContent"]["guide"]["truncated"],
        true
    );
    drop(stdin);
    let _ = child.wait();
}
