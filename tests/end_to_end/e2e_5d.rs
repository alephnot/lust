#[cfg(unix)]
use super::*;
#[cfg(unix)]
use std::process::Stdio;

/// Spawn `lust mcp`, feed one newline-delimited JSON-RPC session, and parse
/// responses keyed by id. When `daemon_addr` is set, LUST_DAEMON_ADDR is
/// exported so daemon-backed tools route through the warm daemon.
#[cfg(unix)]
fn mcp_session(
    cwd: &Path,
    session: &str,
    daemon_addr: Option<&str>,
) -> std::collections::HashMap<i64, Value> {
    use std::io::Write;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lust"));
    cmd.arg("mcp")
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(addr) = daemon_addr {
        cmd.env("LUST_DAEMON_ADDR", addr);
    } else {
        cmd.env_remove("LUST_DAEMON_ADDR");
        cmd.env("XDG_RUNTIME_DIR", cwd.join("no-runtime"));
    }
    let mut child = cmd.spawn().expect("mcp server spawns");
    child
        .stdin
        .as_mut()
        .expect("stdin piped")
        .write_all(session.as_bytes())
        .expect("session writes");
    let out = child.wait_with_output().expect("mcp server runs");
    let mut responses = std::collections::HashMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(line).expect("response line is JSON");
        if let Some(id) = v.get("id").and_then(Value::as_i64) {
            let payload: Value = serde_json::from_str(
                v["result"]["content"][0]["text"]
                    .as_str()
                    .expect("tool result text"),
            )
            .expect("tool payload is JSON");
            responses.insert(id, payload);
        }
    }
    responses
}

#[cfg(unix)]
#[test]
fn v16_mcp_query_tools_route_through_daemon_with_shape_parity() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let lib = dir.join("lib.lust");
    write(
        &lib,
        ";; Adds one to x.\n;; Second doc line.\n(defn helper ((x i64)) i64 (+ x 1))\n\n(defn main () unit (println (helper 41)))\n",
    );
    let sock = dir.join("lust.sock");
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("daemon")
        .arg("--unix")
        .arg(&sock)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("daemon spawns");
    for _ in 0..50 {
        if sock.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(sock.exists(), "daemon socket appears");

    let session = format!(
        "{}\n{}\n{}\n",
        format_args!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"doc","arguments":{{"path":"{}"}}}}}}"#,
            lib.display()
        ),
        format_args!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"symbol","arguments":{{"path":"{}","query":"helper"}}}}}}"#,
            lib.display()
        ),
        format_args!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"references","arguments":{{"path":"{}","query":"helper"}}}}}}"#,
            lib.display()
        ),
    );
    let addr = format!("unix:{}", sock.display());
    let routed = mcp_session(dir, &session, Some(&addr));
    let direct = mcp_session(dir, &session, None);
    let _ = daemon.kill();
    let _ = daemon.wait();

    for id in [1, 2, 3] {
        assert!(routed.contains_key(&id), "routed response {id} exists");
        assert!(direct.contains_key(&id), "direct response {id} exists");
    }

    // doc: entries are deep-equal including extracted doc comments.
    let rd = &routed[&1];
    let dd = &direct[&1];
    assert_eq!(rd["entries"], dd["entries"], "doc entries parity");
    assert!(
        rd["entries"].as_array().is_some_and(|a| a
            .iter()
            .any(|e| e["doc"] == "Adds one to x.\nSecond doc line.")),
        "daemon doc extracts doc comments: {rd}"
    );
    assert_eq!(rd["command"], "doc");
    assert_eq!(rd["daemonCache"], "miss");

    // symbol/references: content deep-equal, etag identical, ownershipHints
    // stripped in both, definitions absent from references in both.
    for (id, content_key) in [(2, "definitions"), (3, "references")] {
        let r = &routed[&id];
        let d = &direct[&id];
        assert_eq!(r[content_key], d[content_key], "content parity for id {id}");
        assert_eq!(r["etag"], d["etag"], "etag parity for id {id}");
        assert!(r.get("etag").is_some(), "daemon path emits etag: {r}");
        assert!(
            r.get("ownershipHints").is_none(),
            "ownershipHints stripped: {r}"
        );
        assert_eq!(r["command"], "inspect", "command normalized: {r}");
    }
    assert!(
        routed[&3].get("definitions").is_none(),
        "references strips definitions in daemon path"
    );
    assert_eq!(
        routed[&2]["daemonCache"], "hit",
        "warm cache after doc compile"
    );
}

/// Drive one `lust lsp` session: initialize, didOpen the given file, and
/// capture the first publishDiagnostics notification. Returns the diagnostic
/// set for the root document.
#[cfg(unix)]
fn lsp_publish_diags(file: &Path, daemon_addr: Option<&str>) -> Vec<Value> {
    use std::io::{BufRead, BufReader, Read, Write};
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lust"));
    cmd.arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(addr) = daemon_addr {
        cmd.env("LUST_DAEMON_ADDR", addr);
    } else {
        cmd.env_remove("LUST_DAEMON_ADDR");
        cmd.env("XDG_RUNTIME_DIR", file.parent().unwrap().join("no-runtime"));
    }
    let mut child = cmd.spawn().expect("lsp server spawns");
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let send = |stdin: &mut dyn Write, msg: Value| {
        let body = serde_json::to_vec(&msg).unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        stdin.write_all(&body).unwrap();
        stdin.flush().unwrap();
    };
    let recv = |reader: &mut BufReader<std::process::ChildStdout>| -> Value {
        let mut len = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
            if line.to_lowercase().starts_with("content-length:") {
                len = line.split(':').nth(1).unwrap().trim().parse().unwrap();
            }
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).unwrap();
        serde_json::from_slice(&buf).unwrap()
    };
    let uri = format!("file://{}", file.display());
    let text = fs::read_to_string(file).unwrap();
    send(
        &mut stdin,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    loop {
        let m = recv(&mut reader);
        if m.get("id").and_then(Value::as_i64) == Some(1) {
            break;
        }
    }
    send(
        &mut stdin,
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"lust","version":1,"text":text}}}),
    );
    let diags = loop {
        let m = recv(&mut reader);
        if m.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics") {
            break m["params"]["diagnostics"].as_array().unwrap().clone();
        }
    };
    send(
        &mut stdin,
        json!({"jsonrpc":"2.0","id":9,"method":"shutdown","params":{}}),
    );
    loop {
        let m = recv(&mut reader);
        if m.get("id").and_then(Value::as_i64) == Some(9) {
            break;
        }
    }
    send(
        &mut stdin,
        json!({"jsonrpc":"2.0","method":"exit","params":{}}),
    );
    let _ = child.wait();
    diags
}

#[cfg(unix)]
#[test]
fn v17_lsp_publish_diagnostics_route_through_daemon_with_parity() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let lib = dir.join("broken.lust");
    write(
        &lib,
        "(defn main () unit\n  (println (undefined-thing 1)))\n",
    );
    let sock = dir.join("lust.sock");
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("daemon")
        .arg("--unix")
        .arg(&sock)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("daemon spawns");
    for _ in 0..50 {
        if sock.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(sock.exists(), "daemon socket appears");
    // Warm the daemon so the LSP session hits the shared cache.
    let addr = format!("unix:{}", sock.display());
    for _ in 0..2 {
        let _ = Command::new(env!("CARGO_BIN_EXE_lust"))
            .args(["check"])
            .arg(&lib)
            .env("LUST_DAEMON_ADDR", &addr)
            .output();
    }

    let routed = lsp_publish_diags(&lib, Some(&addr));
    let direct = lsp_publish_diags(&lib, None);
    let _ = daemon.kill();
    let _ = daemon.wait();

    assert_eq!(
        serde_json::to_string(&routed).unwrap(),
        serde_json::to_string(&direct).unwrap(),
        "daemon-routed publishDiagnostics are identical to in-process"
    );
    assert!(
        routed.iter().any(|d| d["code"] == "LST3002"),
        "the unknown-function diagnostic is present: {routed:?}"
    );
}
