use super::*;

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
        "batch",
    ] {
        assert!(
            tool_names.contains(&expected),
            "missing {expected} in {tool_names:?}"
        );
    }
    assert_eq!(tool_names.len(), 25, "{tool_names:?}");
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

(defn run-in-terminal ((p str)) (Result i64 string)
  (run-program-inherit p (vector string)))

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
    let inherit_effects = effects_of("function/run-in-terminal");
    assert!(
        inherit_effects.iter().any(|effect| effect == "io")
            && inherit_effects.iter().any(|effect| effect == "fs"),
        "run-program-inherit should infer process effects: {inherit_effects:?}"
    );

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
    assert_eq!(caps["codeActionProvider"]["resolveProvider"], true);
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

    // The hosted-registry leg: the same catalog fetched over real HTTP from
    // `lust serve` hosting the registry tree — the static-hosting contract
    // the SPEC registry strategy documents, verified live.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut server = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["serve", reg.to_str().unwrap(), "--port", &port.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("lust serve spawns");
    let url = format!("http://127.0.0.1:{port}/index.json");
    let mut http_fetched = None;
    for _ in 0..30 {
        let out = run_lust(&["registry", "fetch", &url, "--json"], root);
        if out.status.success() {
            http_fetched = Some(json_stdout(&out));
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let _ = server.kill();
    let _ = server.wait();
    let http_fetched = http_fetched.expect("serve came up within 6s");
    assert_eq!(http_fetched["ok"], true, "{http_fetched}");
    assert_eq!(
        http_fetched["index"]["packages"]["util"]["versions"],
        fetched["index"]["packages"]["util"]["versions"],
        "HTTP catalog is byte-identical to the local one"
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
        sum_game.stdout.len() < 130_000 && sum_game.stdout.len() * 15 < full_game.stdout.len(),
        "all-module summary should be <130KB and >15x smaller than full, got {} bytes (full was {} bytes)",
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
    assert_eq!(fmt_dir["checked"], 15, "{fmt_dir}");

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
fn duplicate_literal_match_arm_warns_and_fixes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let source = dir.join("duparm.lust");
    write(
        &source,
        r#"(defn classify ((x i64)) str
  (match x
    (1 "one")
    (2 "two")
    (1 "uno")
    (_ "other")))

(defn main () unit
  (println (classify 1)))
"#,
    );
    let check = json_stdout(&run_lust(
        &["check", source.to_str().unwrap(), "--json"],
        dir,
    ));
    let warnings: Vec<_> = check["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "LST3503")
        .collect();
    assert_eq!(warnings.len(), 1, "{check}");
    assert_eq!(warnings[0]["severity"], "warning", "{check}");
    assert!(
        warnings[0]["fixes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "remove-duplicate-match-arm"),
        "machine fix advertised: {check}"
    );

    // The machine fix removes the dead arm and the program still verifies.
    let fixed = json_stdout(&run_lust(
        &["fix", source.to_str().unwrap(), "--dry-run", "--json"],
        dir,
    ));
    assert!(
        fixed["ok"] == true && fixed["verificationOk"] == true,
        "{fixed}"
    );
    let repaired = fixed["repairedSource"].as_str().unwrap();
    assert!(
        !repaired.contains("\"uno\""),
        "duplicate arm removed: {repaired}"
    );
    assert!(
        repaired.contains("(1 \"one\")"),
        "live arm kept: {repaired}"
    );
}

#[test]
fn v17_p2_trait_bounds_on_data_types_enforced_end_to_end() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // Valid instantiation compiles and runs: struct + enum + trait impl for
    // the bounded generic.
    let good = dir.join("bounded_good.lust");
    write(
        &good,
        r#"(defstruct (SortedVec (T Ord))
  (items (vec T)))

(defenum (Heap (T Ord))
  (Empty)
  (Items (vec T)))

(deftrait Counted
  (count ((value (ref Self))) i64))

(impl ((T Ord)) Counted for (SortedVec T)
  (count ((value (ref (SortedVec T)))) i64
    (as (len (field (deref value) items)) i64)))

(defn main () unit
  (let ((v (SortedVec i64) (make (SortedVec i64) (items (vector i64 3 1 2))))
        (h (Heap i64) (make (Heap i64) (Items (vector i64 9 4)))))
    (assert (= (count (ref v)) 3))
    (println (count (ref v)))))
"#,
    );
    let run = run_lust(&["run", good.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(String::from_utf8_lossy(&run.stdout).contains('3'));

    // Violating instantiation is rejected: f64-only struct lacks Ord.
    let bad = dir.join("bounded_bad.lust");
    write(
        &bad,
        r#"(defstruct (SortedVec (T Ord))
  (items (vec T)))

(defstruct NoOrd
  (x f64))

(defn main () unit
  (let ((v (SortedVec NoOrd) (make (SortedVec NoOrd) (items (vector NoOrd (make NoOrd (x 1.0)))))))
    (println 1)))
"#,
    );
    let run = run_lust(&["check", bad.to_str().unwrap(), "--json"], dir);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("Ord") && stdout.contains("not satisfied"),
        "violation rejected with the bound named: {stdout}"
    );

    // An impl missing the target type's required bounds is rejected too.
    let bad_impl = dir.join("bounded_bad_impl.lust");
    write(
        &bad_impl,
        r#"(defstruct (SortedVec (T Ord))
  (items (vec T)))

(deftrait Counted
  (count ((value (ref Self))) i64))

(impl (T) Counted for (SortedVec T)
  (count ((value (ref (SortedVec T)))) i64
    0))

(defn main () unit
  (println 1))
"#,
    );
    let run = run_lust(&["check", bad_impl.to_str().unwrap(), "--json"], dir);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("LST3045") || stdout.contains("not satisfied"),
        "unbounded impl rejected: {stdout}"
    );

    // Parametric instantiation is a frontend gate: an unbounded type
    // parameter flowing into (SortedVec T) rejects as LST3045 with the
    // declaration fix in the help, before rustc ever runs.
    let parametric = dir.join("bounded_parametric.lust");
    write(
        &parametric,
        r#"(defstruct (SortedVec (T Ord))
  (items (vec T)))

(defn touch (T) ((v (SortedVec T))) unit
  pass)

(defn main () unit
  (println 1))
"#,
    );
    let run = run_lust(&["check", parametric.to_str().unwrap(), "--json"], dir);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("LST3045"),
        "parametric instantiation is a frontend diagnostic: {stdout}"
    );
    assert!(
        !stdout.contains("LST5001"),
        "frontend gate precludes the backend cascade: {stdout}"
    );

    // Declaring the bound satisfies the gate end to end.
    let satisfied = dir.join("bounded_satisfied.lust");
    write(
        &satisfied,
        r#"(defstruct (SortedVec (T Ord))
  (items (vec T)))

(defn touch ((T Ord)) ((v (SortedVec T))) i64
  (as (len (field v items)) i64))

(defn main () unit
  (let ((v (SortedVec i64) (make (SortedVec i64) (items (vector i64 2 1)))))
    (println (touch v))))
"#,
    );
    let run = run_lust(&["run", satisfied.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "declared bounds compile and run: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(String::from_utf8_lossy(&run.stdout).contains('2'));
}
