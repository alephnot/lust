use super::*;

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
