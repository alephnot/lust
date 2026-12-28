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

#[test]
fn v12_p1_mcp_resources_prompts_logging_progress_cancel_and_batch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let sample = root.join("hello.lust");
    fs::write(&sample, "(defn main () unit (println \"hi\"))\n").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let send = |stdin: &mut std::process::ChildStdin, msg: &Value| {
        writeln!(stdin, "{}", serde_json::to_string(msg).unwrap()).unwrap();
        stdin.flush().unwrap();
    };
    let recv_id =
        |reader: &mut BufReader<std::process::ChildStdout>, want_id: i64| -> (Vec<Value>, Value) {
            let mut notifications = Vec::new();
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                let msg: Value = serde_json::from_str(&line).unwrap();
                if msg.get("id").and_then(Value::as_i64) == Some(want_id) {
                    return (notifications, msg);
                }
                notifications.push(msg);
            }
        };

    // 1. Capabilities advertise resources, prompts, logging, and tools.
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
    );
    let (_, init) = recv_id(&mut reader, 1);
    assert!(init["result"]["capabilities"]["resources"].is_object());
    assert!(init["result"]["capabilities"]["prompts"].is_object());
    assert!(init["result"]["capabilities"]["logging"].is_object());

    // 2. Every tool carries Draft 2020-12 outputSchema and all 4 safety annotations.
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    );
    let (_, list) = recv_id(&mut reader, 2);
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 25);
    for t in tools {
        assert!(t["outputSchema"].is_object(), "missing outputSchema: {t}");
        for k in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(t["annotations"][k].is_boolean(), "missing {k}: {t}");
        }
    }

    // 3. Resources: list, templates, read guide/diagnostic/file, reject traversal.
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":3,"method":"resources/list","params":{}}),
    );
    let (_, rlist) = recv_id(&mut reader, 3);
    assert!(
        rlist["result"]["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["uri"] == "lust://guide/all")
    );
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":4,"method":"resources/templates/list","params":{}}),
    );
    let (_, tlist) = recv_id(&mut reader, 4);
    assert_eq!(
        tlist["result"]["resourceTemplates"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"lust://diagnostics/LST3502"}}),
    );
    let (_, diag_res) = recv_id(&mut reader, 5);
    let diag_text = diag_res["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(diag_text.contains("LST3502"), "{diag_res}");

    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"lust://file/hello.lust"}}),
    );
    let (_, file_res) = recv_id(&mut reader, 6);
    assert!(
        file_res["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("println")
    );

    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":7,"method":"resources/read","params":{"uri":"lust://file/../escape.lust"}}),
    );
    let (_, trav_err) = recv_id(&mut reader, 7);
    assert_eq!(trav_err["error"]["code"], -32602, "{trav_err}");

    // 4. Prompts: list + get.
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":8,"method":"prompts/list","params":{}}),
    );
    let (_, plist) = recv_id(&mut reader, 8);
    assert_eq!(plist["result"]["prompts"].as_array().unwrap().len(), 4);
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":9,"method":"prompts/get","params":{"name":"fix-diagnostic","arguments":{"path":"hello.lust","code":"LST3502"}}}),
    );
    let (_, pget) = recv_id(&mut reader, 9);
    assert!(
        pget["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("lust://diagnostics/LST3502")
    );

    // 5. Logging setLevel emits info notification when lowered to debug.
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":10,"method":"logging/setLevel","params":{"level":"debug"}}),
    );
    let (log_notes, log_ok) = recv_id(&mut reader, 10);
    assert_eq!(log_ok["result"], json!({}));
    assert!(
        log_notes
            .iter()
            .any(|n| n["method"] == "notifications/message"),
        "{log_notes:?}"
    );
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":11,"method":"logging/setLevel","params":{"level":"bogus"}}),
    );
    let (_, log_bad) = recv_id(&mut reader, 11);
    assert_eq!(log_bad["error"]["code"], -32602);

    // 6. Batch tool with progress notifications + stopOnError.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "batch",
                "_meta": { "progressToken": "tok-1" },
                "arguments": {
                    "stopOnError": true,
                    "calls": [
                        { "name": "explain", "arguments": { "code": "LST3502" } },
                        { "name": "check", "arguments": { "path": sample.to_str().unwrap(), "frontendOnly": true } },
                    ]
                }
            }
        }),
    );
    let (prog_notes, batch_ok) = recv_id(&mut reader, 12);
    assert_eq!(
        batch_ok["result"]["structuredContent"]["ok"], true,
        "{batch_ok}"
    );
    assert_eq!(batch_ok["result"]["structuredContent"]["completed"], 2);
    assert_eq!(
        prog_notes
            .iter()
            .filter(|n| n["method"] == "notifications/progress")
            .count(),
        2,
        "{prog_notes:?}"
    );

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "batch",
                "arguments": {
                    "stopOnError": true,
                    "calls": [
                        { "name": "explain", "arguments": { "code": "LST9999" } },
                        { "name": "explain", "arguments": { "code": "LST3502" } },
                    ]
                }
            }
        }),
    );
    let (_, batch_stop) = recv_id(&mut reader, 13);
    assert_eq!(batch_stop["result"]["isError"], true);
    assert_eq!(batch_stop["result"]["structuredContent"]["completed"], 1);
    assert_eq!(batch_stop["result"]["structuredContent"]["total"], 2);

    // 7. Cancellation notification skips queued request id with -32800.
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":14}}),
    );
    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"explain","arguments":{"code":"LST3502"}}}),
    );
    let (_, cancelled) = recv_id(&mut reader, 14);
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");

    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn v12_p2_lsp_pull_diagnostics_cancel_range_format_and_agent_actions() {
    use std::io::Read;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = root.join("p2.lust");
    let src =
        "(defn   a ((x i64)) i64 (+ (clone x) 1))\n\n(defn  main () unit   (println (a 1)))\n";
    fs::write(&file, src).unwrap();
    let uri = format!("file://{}", file.display());

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let send = |stdin: &mut std::process::ChildStdin, msg: &Value| {
        let body = serde_json::to_vec(msg).unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        stdin.write_all(&body).unwrap();
        stdin.flush().unwrap();
    };
    let recv_id =
        |reader: &mut BufReader<std::process::ChildStdout>, want_id: i64| -> (Vec<Value>, Value) {
            let mut notes = Vec::new();
            loop {
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    let t = line.trim();
                    if t.is_empty() {
                        break;
                    }
                    if let Some(v) = t.strip_prefix("Content-Length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut buf = vec![0u8; len];
                reader.read_exact(&mut buf).unwrap();
                let v: Value = serde_json::from_slice(&buf).unwrap();
                if v.get("id").and_then(Value::as_i64) == Some(want_id) {
                    return (notes, v);
                }
                notes.push(v);
            }
        };

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "capabilities": {
                    "workspace": {
                        "codeLens": { "refreshSupport": true },
                        "inlayHint": { "refreshSupport": true }
                    }
                }
            }
        }),
    );
    let (_, init) = recv_id(&mut reader, 1);
    assert!(init["result"]["capabilities"]["diagnosticProvider"].is_object());
    assert_eq!(
        init["result"]["capabilities"]["documentRangeFormattingProvider"],
        true
    );
    let cmds = init["result"]["capabilities"]["executeCommandProvider"]["commands"]
        .as_array()
        .unwrap();
    assert!(cmds.iter().any(|c| c == "lust.explainDiagnostic"));
    assert!(cmds.iter().any(|c| c == "lust.previewPatch"));

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri, "languageId": "lust", "version": 1, "text": src } }
        }),
    );

    // 1. Pull diagnostics: full -> unchanged on matching previousResultId.
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/diagnostic", "params": { "textDocument": { "uri": uri } } }),
    );
    let (_, d1) = recv_id(&mut reader, 2);
    assert_eq!(d1["result"]["kind"], "full", "{d1}");
    let rid = d1["result"]["resultId"].as_str().unwrap().to_owned();
    let lst3502 = d1["result"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "LST3502")
        .expect("LST3502 diagnostic");
    assert_eq!(lst3502["tags"], json!([1]), "{lst3502}");
    assert_eq!(
        lst3502["codeDescription"]["href"],
        "lust://diagnostics/LST3502"
    );

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 3, "method": "textDocument/diagnostic",
            "params": { "textDocument": { "uri": uri }, "previousResultId": rid }
        }),
    );
    let (_, d2) = recv_id(&mut reader, 3);
    assert_eq!(d2["result"]["kind"], "unchanged", "{d2}");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 4, "method": "workspace/diagnostic",
            "params": { "previousResultIds": [{ "uri": uri, "value": rid }] }
        }),
    );
    let (_, wd) = recv_id(&mut reader, 4);
    assert_eq!(wd["result"]["items"][0]["kind"], "unchanged", "{wd}");

    // 2. Range formatting touches only the first defn.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 5, "method": "textDocument/rangeFormatting",
            "params": {
                "textDocument": { "uri": uri },
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 12 } }
            }
        }),
    );
    let (_, rf) = recv_id(&mut reader, 5);
    let formatted = rf["result"][0]["newText"].as_str().unwrap();
    assert!(
        formatted.starts_with("(defn a ((x i64)) i64"),
        "{formatted}"
    );
    assert!(formatted.contains("(defn  main () unit   "), "{formatted}");

    // 3. Enriched codeAction.data + lust.explainDiagnostic + lust.previewPatch.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 6, "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": uri },
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 45 } },
                "context": { "diagnostics": [] }
            }
        }),
    );
    let (_, ca) = recv_id(&mut reader, 6);
    let qf = ca["result"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["data"]["code"] == "LST3502")
        .expect("LST3502 codeAction with data");
    assert_eq!(qf["data"]["cost"], "zero", "{qf}");
    assert_eq!(qf["data"]["explainUri"], "lust://diagnostics/LST3502");
    assert!(
        qf.get("edit").is_none(),
        "textDocument/codeAction should omit edit lazily: {qf}"
    );
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 60, "method": "codeAction/resolve", "params": qf }),
    );
    let (_, resolved) = recv_id(&mut reader, 60);
    assert!(
        resolved["result"]["edit"]["changes"][&uri]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "codeAction/resolve must populate edit: {resolved}"
    );
    assert!(
        resolved["result"]["data"]["patchOps"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "codeAction/resolve must populate patchOps: {resolved}"
    );

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 7, "method": "workspace/executeCommand",
            "params": { "command": "lust.explainDiagnostic", "arguments": ["LST3502"] }
        }),
    );
    let (_, exp) = recv_id(&mut reader, 7);
    assert_eq!(exp["result"]["ok"], true, "{exp}");
    assert_eq!(exp["result"]["explanation"]["code"], "LST3502");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 8, "method": "workspace/executeCommand",
            "params": {
                "command": "lust.previewPatch",
                "arguments": [uri, [{ "op": "rename", "id": "function/a", "newName": "alpha" }]]
            }
        }),
    );
    let (_, prev) = recv_id(&mut reader, 8);
    assert_eq!(prev["result"]["ok"], true, "{prev}");
    assert!(
        prev["result"]["patchedSource"]
            .as_str()
            .unwrap()
            .contains("alpha")
    );

    // 4. $/cancelRequest returns -32800.
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": 9 } }),
    );
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 9, "method": "textDocument/hover", "params": { "textDocument": { "uri": uri }, "position": { "line": 0, "character": 6 } } }),
    );
    let (_, canc) = recv_id(&mut reader, 9);
    assert_eq!(canc["error"]["code"], -32800, "{canc}");

    // 5. Watched-file invalidation emits codeLens + inlayHint refresh notifications.
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "workspace/didChangeWatchedFiles", "params": { "changes": [] } }),
    );
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": {} }),
    );
    let (notes, _) = recv_id(&mut reader, 99);
    assert!(
        notes
            .iter()
            .any(|n| n["method"] == "workspace/codeLens/refresh")
    );
    assert!(
        notes
            .iter()
            .any(|n| n["method"] == "workspace/inlayHint/refresh")
    );
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    );
    assert!(child.wait().unwrap().success());
}

#[test]
fn v14_mcp_test_streams_per_file_progress_notifications() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.lust"), "(deftest ta (assert (= 1 1)))\n").unwrap();
    fs::write(dir.path().join("b.lust"), "(deftest tb (assert (= 2 2)))\n").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let send = |stdin: &mut std::process::ChildStdin, msg: &Value| {
        writeln!(stdin, "{}", serde_json::to_string(msg).unwrap()).unwrap();
        stdin.flush().unwrap();
    };
    let recv_id =
        |reader: &mut BufReader<std::process::ChildStdout>, want_id: i64| -> (Vec<Value>, Value) {
            let mut notifications = Vec::new();
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                let msg: Value = serde_json::from_str(&line).unwrap();
                if msg.get("id").and_then(Value::as_i64) == Some(want_id) {
                    return (notifications, msg);
                }
                notifications.push(msg);
            }
        };

    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
    );
    let _ = recv_id(&mut reader, 1);

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "test",
                "arguments": { "path": dir.path().to_str().unwrap(), "parallel": true },
                "_meta": { "progressToken": "par-test-1" }
            }
        }),
    );
    let (notes, resp) = recv_id(&mut reader, 2);
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    assert_eq!(resp["result"]["structuredContent"]["passed"], 2, "{resp}");
    let per_file: Vec<&Value> = notes
        .iter()
        .filter(|n| {
            n["method"] == "notifications/progress"
                && n["params"]["progressToken"] == "par-test-1"
                && n["params"]["total"] == 2
        })
        .collect();
    assert_eq!(per_file.len(), 2, "{notes:?}");
    assert!(
        per_file.iter().any(|n| n["params"]["progress"] == 2),
        "{per_file:?}"
    );

    drop(stdin);
    assert!(child.wait().unwrap().success());
}
