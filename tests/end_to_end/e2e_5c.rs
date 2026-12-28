use super::*;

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

    // Reject recursive, rest-param, main, and fn-value-referenced definitions cleanly.
    let guarded = root.join("guarded.lust");
    let orig = r#"(defn rec ((n i64)) i64
  (if (<= n 0) 0 (rec (- n 1))))

(defn gen ((& xs (vec i64))) i64 0)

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

#[test]
fn v7_p2_smart_extract_cli_dx_and_completions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // 1. Smart extract-function infers params and returnType from the typed AST.
    let src = "(defn calc ((x i64) (y i64)) i64\n  (+ (* x 2) y))\n\n(defn main () unit\n  (println (calc 10 5)))\n";
    let file = root.join("extract.lust");
    fs::write(&file, src).unwrap();
    let start = src.find("(+ (* x 2) y)").unwrap();
    let end = start + "(+ (* x 2) y)".len();
    let ops = root.join("extract.json");
    fs::write(
        &ops,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "extract-function",
                "span": { "startByte": start, "endByte": end },
                "name": "weighted-sum"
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
    assert!(
        after.contains("(defn weighted-sum ((x i64) (y i64)) i64"),
        "{after}"
    );
    assert!(after.contains("(weighted-sum x y)"), "{after}");
    let run = run_lust(&["run", file.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "25\n");

    // 2. lust fix --hint applies an ownership hint without a patch document.
    let hint_file = root.join("hint.lust");
    fs::write(
        &hint_file,
        "(defn main () unit\n  (let ((dead i64 42))\n    (println 1)))\n",
    )
    .unwrap();
    let fix_res = json_stdout(&run_lust(
        &[
            "fix",
            hint_file.to_str().unwrap(),
            "--hint",
            "prefix-unused-dead",
            "--json",
        ],
        root,
    ));
    assert_eq!(fix_res["ok"], true, "{fix_res}");
    assert_eq!(fix_res["written"], true, "{fix_res}");
    assert!(
        fs::read_to_string(&hint_file)
            .unwrap()
            .contains("_dead i64 42")
    );

    // 3. lust check --errors-only omits warnings while preserving ok status.
    let warn_file = root.join("warn.lust");
    fs::write(&warn_file, "(defn main () unit\n  (println (clone 5)))\n").unwrap();
    let full = json_stdout(&run_lust(
        &["check", warn_file.to_str().unwrap(), "--json"],
        root,
    ));
    assert!(
        full["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["severity"] == "warning"),
        "{full}"
    );
    let errs_only = json_stdout(&run_lust(
        &[
            "check",
            warn_file.to_str().unwrap(),
            "--errors-only",
            "--json",
        ],
        root,
    ));
    assert_eq!(errs_only["ok"], true, "{errs_only}");
    assert!(
        errs_only["diagnostics"].as_array().unwrap().is_empty(),
        "{errs_only}"
    );

    // 4. Zero-dep shell completions for bash, zsh, and fish.
    for shell in ["bash", "zsh", "fish"] {
        let out = run_lust(&["completions", shell], root);
        assert!(
            out.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let txt = String::from_utf8_lossy(&out.stdout);
        assert!(
            txt.contains("inspect") && txt.contains("completions"),
            "{shell}: {txt}"
        );
    }
}

#[test]
fn v7_p3_lsp_navigation_and_call_hierarchy() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("nav.lust");
    let src =
        "(defn helper ((x i64)) i64\n  (+ x 1))\n\n(defn main () unit\n  (println (helper 41)))\n";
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
    let recv_id = |reader: &mut BufReader<std::process::ChildStdout>, want_id: i64| -> Value {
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
                return v;
            }
        }
    };

    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    );
    let init = recv_id(&mut reader, 1);
    assert_eq!(
        init["result"]["capabilities"]["documentHighlightProvider"],
        true
    );
    assert_eq!(init["result"]["capabilities"]["foldingRangeProvider"], true);
    assert_eq!(
        init["result"]["capabilities"]["selectionRangeProvider"],
        true
    );
    assert_eq!(
        init["result"]["capabilities"]["callHierarchyProvider"],
        true
    );

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri, "languageId": "lust", "version": 1, "text": src } }
        }),
    );
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/documentHighlight",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 4, "character": 13 } }
        }),
    );
    let hl = recv_id(&mut reader, 2);
    assert_eq!(hl["result"].as_array().unwrap().len(), 2, "{hl}");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 3, "method": "textDocument/foldingRange",
            "params": { "textDocument": { "uri": uri } }
        }),
    );
    let fold = recv_id(&mut reader, 3);
    assert!(fold["result"].as_array().unwrap().len() >= 2, "{fold}");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 4, "method": "textDocument/selectionRange",
            "params": { "textDocument": { "uri": uri }, "positions": [{ "line": 4, "character": 13 }] }
        }),
    );
    let sel = recv_id(&mut reader, 4);
    assert!(sel["result"][0]["parent"].is_object(), "{sel}");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 5, "method": "textDocument/prepareCallHierarchy",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 0, "character": 7 } }
        }),
    );
    let prep = recv_id(&mut reader, 5);
    let item = prep["result"][0].clone();
    assert_eq!(item["name"], "helper", "{prep}");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 6, "method": "callHierarchy/incomingCalls",
            "params": { "item": item }
        }),
    );
    let inc = recv_id(&mut reader, 6);
    assert_eq!(inc["result"][0]["from"]["name"], "main", "{inc}");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 7, "method": "textDocument/prepareCallHierarchy",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 3, "character": 7 } }
        }),
    );
    let main_item = recv_id(&mut reader, 7)["result"][0].clone();
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 8, "method": "callHierarchy/outgoingCalls",
            "params": { "item": main_item }
        }),
    );
    let out = recv_id(&mut reader, 8);
    assert_eq!(out["result"][0]["to"]["name"], "helper", "{out}");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "method": "workspace/didChangeWatchedFiles", "params": { "changes": [] }
        }),
    );
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 9, "method": "shutdown", "params": {} }),
    );
    let _ = recv_id(&mut reader, 9);
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    );
    assert!(child.wait().unwrap().success());
}

#[test]
fn v7_tradeoff_macro_help_and_non_leaf_prelude_rlib_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // 1. All 6 newly added rustc ownership/lifetime explanations work.
    for code in ["E0596", "E0503", "E0384", "E0515", "E0521", "E0621"] {
        let j = json_stdout(&run_lust(&["explain", code, "--json"], root));
        assert_eq!(j["ok"], true, "{code}: {j}");
        assert!(
            !j["explanation"]["advice"].as_str().unwrap_or("").is_empty(),
            "{code}: {j}"
        );
    }

    // 2. Macro-crossing backend ownership error attaches expansion + lust expand help.
    let macro_file = root.join("macro_err.lust");
    fs::write(
        &macro_file,
        "(defn take ((t string)) usize (len t))\n(defmacro use-twice (x)\n  (quasiquote (do (take (unquote x)) (take (unquote x)))))\n(defn main () unit\n  (let ((s string (string \"hi\")))\n    (println (use-twice s))))\n",
    )
    .unwrap();
    let mc = json_stdout(&run_lust(
        &["check", macro_file.to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(mc["ok"], false, "{mc}");
    let err = mc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["backendCode"] == "E0382")
        .unwrap_or_else(|| panic!("expected E0382: {mc}"));
    assert!(err["expansion"].is_object(), "{err}");
    assert!(
        err["help"].as_str().unwrap_or("").contains("lust expand"),
        "{err}"
    );

    // 3. Non-leaf prelude-using module caches lust_prelude + module .rlib in driver.
    let proj = root.join("proj");
    let cache = root.join("cache");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join("helpers.lust"),
        "(defn pub parse-pos ((x i64)) (Result i64 string)\n  (if (> x 0) (Ok x) (Err (string \"neg\"))))\n(defn pub maybe-inc ((m (Maybe i64))) (Maybe i64)\n  (match m ((Some v) (Some (+ v 1))) ((None) (None))))\n",
    )
    .unwrap();
    fs::write(
        proj.join("main.lust"),
        "(mod helpers)\n(defn main () unit\n  (match (helpers/parse-pos 5)\n    ((Ok v) (println v))\n    ((Err e) (println e))))\n",
    )
    .unwrap();
    let run_check = || {
        let out = Command::new(env!("CARGO_BIN_EXE_lust"))
            .args(["check", proj.join("main.lust").to_str().unwrap(), "--json"])
            .env("LUST_CACHE_DIR", &cache)
            .current_dir(&proj)
            .output()
            .expect("lust runs");
        json_stdout(&out)
    };
    let c1 = run_check();
    assert_eq!(c1["ok"], true, "{c1}");
    let rlib_dir = cache.join("rlibs");
    let rlibs: Vec<String> = fs::read_dir(&rlib_dir)
        .expect("rlibs dir created")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    assert!(
        rlibs.iter().any(|n| n.starts_with("liblust_prelude-")),
        "expected cached lust_prelude rlib: {rlibs:?}"
    );
    assert!(
        rlibs.iter().any(|n| n.starts_with("libhelpers-")),
        "expected cached helpers rlib: {rlibs:?}"
    );
    // Editing main.lust preserves helpers.lust .rlib cache hit.
    fs::write(
        proj.join("main.lust"),
        "(mod helpers)\n(defn main () unit\n  (match (helpers/parse-pos 9)\n    ((Ok v) (println v))\n    ((Err e) (println e))))\n",
    )
    .unwrap();
    let c2 = run_check();
    assert_eq!(c2["ok"], true, "{c2}");
    let status = json_stdout(
        &Command::new(env!("CARGO_BIN_EXE_lust"))
            .args(["cache", "status", "--json"])
            .env("LUST_CACHE_DIR", &cache)
            .current_dir(&proj)
            .output()
            .unwrap(),
    );
    assert!(
        status["incrementalDb"]["totalRlibHits"]
            .as_u64()
            .unwrap_or(0)
            >= 1,
        "{status}"
    );

    // 4. Real multi-file package (examples/logtool) caches lust_prelude + report + stats .rlibs.
    let logtool = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/logtool");
    let lt_cache = root.join("lt_cache");
    let lt_check = || {
        json_stdout(
            &Command::new(env!("CARGO_BIN_EXE_lust"))
                .args(["check", logtool.to_str().unwrap(), "--json"])
                .env("LUST_CACHE_DIR", &lt_cache)
                .output()
                .expect("lust runs"),
        )
    };
    let lc1 = lt_check();
    assert_eq!(lc1["ok"], true, "{lc1}");
    let lt_rlibs: Vec<String> = fs::read_dir(lt_cache.join("rlibs"))
        .expect("logtool rlibs dir")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    assert!(
        lt_rlibs.iter().any(|n| n.starts_with("liblust_prelude-"))
            && lt_rlibs.iter().any(|n| n.starts_with("libreport-"))
            && lt_rlibs.iter().any(|n| n.starts_with("libstats-")),
        "expected lust_prelude + report + stats rlibs: {lt_rlibs:?}"
    );
    let lc2 = lt_check();
    assert_eq!(lc2["ok"], true, "{lc2}");
    let lt_status = json_stdout(
        &Command::new(env!("CARGO_BIN_EXE_lust"))
            .args(["cache", "status", "--json"])
            .env("LUST_CACHE_DIR", &lt_cache)
            .output()
            .unwrap(),
    );
    assert!(
        lt_status["incrementalDb"]["totalRlibHits"]
            .as_u64()
            .unwrap_or(0)
            >= 2,
        "{lt_status}"
    );

    // 5. Cross-module sibling DAG (mid imports leaf) caches leaf, mid, and lust_prelude,
    //    and rejects extract-function when inferring a mutated outer binding.
    let dag = root.join("dag");
    let dag_cache = root.join("dag_cache");
    fs::create_dir_all(&dag).unwrap();
    fs::write(
        dag.join("leaf.lust"),
        "(defn pub inc-res ((x i64)) (Result i64 string)\n  (Ok (+ x 1)))\n",
    )
    .unwrap();
    fs::write(
        dag.join("mid.lust"),
        "(mod leaf)\n(defn pub inc-twice ((x i64)) (Result i64 string)\n  (let ((y i64 (try (leaf/inc-res x))))\n    (leaf/inc-res y)))\n",
    )
    .unwrap();
    fs::write(
        dag.join("main.lust"),
        "(mod mid)\n(defn main () unit\n  (match (mid/inc-twice 40)\n    ((Ok v) (println v))\n    ((Err e) (println e))))\n",
    )
    .unwrap();
    let dag_check = json_stdout(
        &Command::new(env!("CARGO_BIN_EXE_lust"))
            .args(["check", dag.join("main.lust").to_str().unwrap(), "--json"])
            .env("LUST_CACHE_DIR", &dag_cache)
            .current_dir(&dag)
            .output()
            .unwrap(),
    );
    assert_eq!(dag_check["ok"], true, "{dag_check}");
    let dag_rlibs: Vec<String> = fs::read_dir(dag_cache.join("rlibs"))
        .expect("dag rlibs dir")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    assert!(
        dag_rlibs.iter().any(|n| n.starts_with("liblust_prelude-"))
            && dag_rlibs.iter().any(|n| n.starts_with("libleaf-"))
            && dag_rlibs.iter().any(|n| n.starts_with("libmid-")),
        "expected DAG rlibs (lust_prelude + leaf + mid): {dag_rlibs:?}"
    );
    // Edit leaf.lust and verify transitive rebuild produces new leaf + mid .rlibs
    // while lust_prelude stays a single cached artifact.
    fs::write(
        dag.join("leaf.lust"),
        "(defn pub inc-res ((x i64)) (Result i64 string)\n  (Ok (+ x 10)))\n",
    )
    .unwrap();
    let dag_check2 = json_stdout(
        &Command::new(env!("CARGO_BIN_EXE_lust"))
            .args(["check", dag.join("main.lust").to_str().unwrap(), "--json"])
            .env("LUST_CACHE_DIR", &dag_cache)
            .current_dir(&dag)
            .output()
            .unwrap(),
    );
    assert_eq!(dag_check2["ok"], true, "{dag_check2}");
    let dag_rlibs2: Vec<String> = fs::read_dir(dag_cache.join("rlibs"))
        .expect("dag rlibs dir")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    assert_eq!(
        dag_rlibs2
            .iter()
            .filter(|n| n.starts_with("liblust_prelude-"))
            .count(),
        1,
        "lust_prelude should stay reused: {dag_rlibs2:?}"
    );
    assert_eq!(
        dag_rlibs2
            .iter()
            .filter(|n| n.starts_with("libleaf-"))
            .count(),
        2,
        "leaf should rebuild: {dag_rlibs2:?}"
    );
    assert_eq!(
        dag_rlibs2
            .iter()
            .filter(|n| n.starts_with("libmid-"))
            .count(),
        2,
        "mid should rebuild against updated leaf: {dag_rlibs2:?}"
    );
    let mut_src =
        "(defn main () unit\n  (let ((mut c i64 0))\n    (set! c (+ c 1))\n    (println c)))\n";
    let mut_file = root.join("mut_extract.lust");
    fs::write(&mut_file, mut_src).unwrap();
    let ms = mut_src.find("(set! c (+ c 1))").unwrap();
    let me = ms + "(set! c (+ c 1))".len();
    let mops = root.join("mut_ops.json");
    fs::write(
        &mops,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "extract-function",
                "span": { "startByte": ms, "endByte": me },
                "name": "bump"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let mut_res = json_stdout(&run_lust(
        &[
            "patch",
            mut_file.to_str().unwrap(),
            "--ops",
            mops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(mut_res["ok"], true, "{mut_res}");
    assert_eq!(mut_res["verificationOk"], true, "{mut_res}");
    let mut_after = fs::read_to_string(&mut_file).unwrap();
    assert!(
        mut_after.contains("(defn bump ((c (mutref i64))) unit"),
        "{mut_after}"
    );
    assert!(mut_after.contains("(bump (mutref c))"), "{mut_after}");
    let mut_run = run_lust(&["run", mut_file.to_str().unwrap()], root);
    assert!(
        mut_run.status.success(),
        "{}",
        String::from_utf8_lossy(&mut_run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&mut_run.stdout), "1\n");
}

#[test]
fn v8_p0_separate_build_and_runtime_rlib_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache = root.join("cache");
    let logtool = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/logtool");
    let bin_single = root.join("logtool_single");
    let bin_sep = root.join("logtool_sep");
    let fixture = root.join("sample.log");
    fs::write(&fixture, "INFO: alpha\nERROR: boom\nINFO: beta\n").unwrap();

    let b1 = json_stdout(
        &Command::new(env!("CARGO_BIN_EXE_lust"))
            .args([
                "build",
                logtool.to_str().unwrap(),
                "-o",
                bin_single.to_str().unwrap(),
                "--json",
            ])
            .env("LUST_CACHE_DIR", &cache)
            .output()
            .unwrap(),
    );
    assert_eq!(b1["ok"], true, "{b1}");
    let b2 = json_stdout(
        &Command::new(env!("CARGO_BIN_EXE_lust"))
            .args([
                "build",
                logtool.to_str().unwrap(),
                "--separate",
                "-o",
                bin_sep.to_str().unwrap(),
                "--json",
            ])
            .env("LUST_CACHE_DIR", &cache)
            .output()
            .unwrap(),
    );
    assert_eq!(b2["ok"], true, "{b2}");
    assert_eq!(b2["separate"], true, "{b2}");
    let out1 = Command::new(&bin_single).arg(&fixture).output().unwrap();
    let out2 = Command::new(&bin_sep).arg(&fixture).output().unwrap();
    assert!(out1.status.success() && out2.status.success());
    assert_eq!(out1.stdout, out2.stdout);

    // Multi-file bigint + pmap package caches lust_prelude + lust_runtime + nummod.rlib
    let rt_proj = root.join("rt_proj");
    let rt_cache = root.join("rt_cache");
    fs::create_dir_all(&rt_proj).unwrap();
    fs::write(
        rt_proj.join("nummod.lust"),
        "(defn pub big-double ((n i64)) bigint\n  (let ((b bigint (bigint n)))\n    (big-add b b)))\n(defn pub map-len () usize\n  (let ((m (pmap string i64) (pmap-insert (pmap string i64) (string \"k\") 1)))\n    (pmap-len m)))\n",
    )
    .unwrap();
    fs::write(
        rt_proj.join("main.lust"),
        "(mod nummod)\n(defn main () unit\n  (println (big-to-string (nummod/big-double 21)))\n  (println (nummod/map-len)))\n",
    )
    .unwrap();
    let rt_bin = root.join("rt_bin");
    let rb = json_stdout(
        &Command::new(env!("CARGO_BIN_EXE_lust"))
            .args([
                "build",
                rt_proj.join("main.lust").to_str().unwrap(),
                "--separate",
                "-o",
                rt_bin.to_str().unwrap(),
                "--json",
            ])
            .env("LUST_CACHE_DIR", &rt_cache)
            .current_dir(&rt_proj)
            .output()
            .unwrap(),
    );
    assert_eq!(rb["ok"], true, "{rb}");
    assert_eq!(rb["separate"], true, "{rb}");
    let rt_rlibs: Vec<String> = fs::read_dir(rt_cache.join("rlibs"))
        .expect("rt rlibs dir")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    assert!(
        rt_rlibs.iter().any(|n| n.starts_with("liblust_prelude-"))
            && rt_rlibs.iter().any(|n| n.starts_with("liblust_runtime-"))
            && rt_rlibs.iter().any(|n| n.starts_with("libnummod-")),
        "expected prelude + runtime + nummod rlibs: {rt_rlibs:?}"
    );
    let r_out = Command::new(&rt_bin).output().unwrap();
    assert!(r_out.status.success());
    assert_eq!(String::from_utf8_lossy(&r_out.stdout), "42\n1\n");

    // Zero bloat: checking hello.lust creates no lust_runtime rlib.
    let hello_cache = root.join("hello_cache");
    let hello = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/hello.lust");
    let hc = json_stdout(
        &Command::new(env!("CARGO_BIN_EXE_lust"))
            .args(["check", hello.to_str().unwrap(), "--json"])
            .env("LUST_CACHE_DIR", &hello_cache)
            .output()
            .unwrap(),
    );
    assert_eq!(hc["ok"], true, "{hc}");
    assert!(!hello_cache.join("rlibs").exists());
}

#[test]
fn v8_p1_lsp_parsed_cache_and_deep_navigation() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("deep.lust");
    let src = r#"(defstruct Widget
  (val i64))

(deftrait Show
  (show ((w (ref Self))) i64))

(impl Show for Widget
  (show ((w (ref Widget))) i64
    (field (deref w) val)))

(defn read-widget ((w (ref Widget))) i64
  (show w))

(defn main () unit
  (let ((w Widget (make Widget (val 7))))
    (println (read-widget (ref w)))))
"#;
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
    let recv_id = |reader: &mut BufReader<std::process::ChildStdout>, want_id: i64| -> Value {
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
                return v;
            }
        }
    };

    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    );
    let caps = recv_id(&mut reader, 1)["result"]["capabilities"].clone();
    assert_eq!(caps["typeDefinitionProvider"], true);
    assert_eq!(caps["implementationProvider"], true);
    assert_eq!(caps["linkedEditingRangeProvider"], true);
    assert_eq!(caps["codeLensProvider"]["resolveProvider"], false);

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri, "languageId": "lust", "version": 1, "text": src } }
        }),
    );

    // typeDefinition on param `w` inside `read-widget` resolves to `Widget`.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/typeDefinition",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 10, "character": 20 } }
        }),
    );
    let td = recv_id(&mut reader, 2);
    assert_eq!(td["result"]["range"]["start"]["line"], 0, "{td}");

    // implementation on trait `Show` finds impl-method `show`.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 3, "method": "textDocument/implementation",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 3, "character": 11 } }
        }),
    );
    let imp = recv_id(&mut reader, 3);
    assert!(
        !imp["result"].as_array().unwrap().is_empty(),
        "expected impl match: {imp}"
    );

    // linkedEditingRange on `read-widget` highlights both def and call site.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 4, "method": "textDocument/linkedEditingRange",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 10, "character": 7 } }
        }),
    );
    let linked = recv_id(&mut reader, 4);
    assert_eq!(
        linked["result"]["ranges"].as_array().unwrap().len(),
        2,
        "{linked}"
    );

    // codeLens returns effects + caller count for top-level defns.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 5, "method": "textDocument/codeLens",
            "params": { "textDocument": { "uri": uri } }
        }),
    );
    let lenses = recv_id(&mut reader, 5)["result"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        lenses.iter().any(|l| {
            l["command"]["title"]
                .as_str()
                .is_some_and(|t| t.contains("effects: pure") && t.contains("1 call(s)"))
        }),
        "{lenses:?}"
    );

    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 6, "method": "shutdown", "params": {} }),
    );
    let _ = recv_id(&mut reader, 6);
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    );
    assert!(child.wait().unwrap().success());
}

#[test]
fn v8_p2_fix_all_hints_and_std_modules() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("batch.lust");
    fs::write(
        &file,
        "(defn dead-fn () i64 99)\n\n(defn single-lt ('a) ((s (str 'a))) usize\n  (len s))\n\n(defn main () unit\n  (let ((unused i64 1))\n    (println (single-lt \"ok\"))))\n",
    )
    .unwrap();
    let fixed = json_stdout(&run_lust(
        &["fix", file.to_str().unwrap(), "--all-hints", "--json"],
        root,
    ));
    assert_eq!(fixed["ok"], true, "{fixed}");
    assert_eq!(fixed["written"], true, "{fixed}");
    assert!(fixed["appliedHints"].as_u64().unwrap_or(0) >= 3, "{fixed}");
    let after = fs::read_to_string(&file).unwrap();
    assert!(!after.contains("dead-fn"), "{after}");
    assert!(after.contains("(defn single-lt ((s str)) usize"), "{after}");
    assert!(after.contains("_unused i64 1"), "{after}");
    let run = run_lust(&["run", file.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "2\n");

    let std_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    for name in ["json.lust", "path.lust", "args.lust"] {
        let out = run_lust(&["test", std_dir.join(name).to_str().unwrap()], root);
        assert!(
            out.status.success(),
            "{name}: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn v9_p0_separate_lib_wasm_and_mcp_parity() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache = root.join("cache");

    // 1. --separate --lib on a multi-file library crate.
    let lib_proj = root.join("lib_proj");
    fs::create_dir_all(&lib_proj).unwrap();
    fs::write(
        lib_proj.join("math_sub.lust"),
        "(defn pub triple ((x i64)) (Result i64 string)\n  (Ok (* x 3)))\n",
    )
    .unwrap();
    fs::write(
        lib_proj.join("lib.lust"),
        "(mod math_sub)\n(defn pub nine ((x i64)) (Result i64 string)\n  (let ((t i64 (try (math_sub/triple x))))\n    (math_sub/triple t)))\n",
    )
    .unwrap();
    let out_lib = root.join("libnine.rlib");
    let bl = json_stdout(
        &Command::new(env!("CARGO_BIN_EXE_lust"))
            .args([
                "build",
                lib_proj.join("lib.lust").to_str().unwrap(),
                "--lib",
                "--separate",
                "-o",
                out_lib.to_str().unwrap(),
                "--json",
            ])
            .env("LUST_CACHE_DIR", &cache)
            .current_dir(&lib_proj)
            .output()
            .unwrap(),
    );
    assert_eq!(bl["ok"], true, "{bl}");
    assert_eq!(bl["separate"], true, "{bl}");
    assert!(out_lib.is_file());

    // 2. MCP parity: errorsOnly on check, separate on build, allHints on fix, and new doc tool.
    let warn_file = root.join("w.lust");
    fs::write(
        &warn_file,
        "(defn dead-helper () i64 7)\n(defn main () unit\n  (println (clone 5)))\n",
    )
    .unwrap();
    let reqs = [
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"check","arguments":{"path":warn_file,"errorsOnly":true}}}).to_string(),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"doc","arguments":{"path":lib_proj.join("lib.lust")}}}).to_string(),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"fix","arguments":{"path":warn_file,"allHints":true,"dryRun":true}}}).to_string(),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"build","arguments":{"path":lib_proj.join("lib.lust"),"lib":true,"separate":true,"output":root.join("libmcp.rlib")}}}).to_string(),
    ]
    .join("\n")
        + "\n";
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .env("LUST_CACHE_DIR", &cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(reqs.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).expect("json line"))
        .collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    let sc0 = &lines[0]["result"]["structuredContent"];
    assert_eq!(sc0["ok"], true, "{sc0}");
    assert!(sc0["diagnostics"].as_array().unwrap().is_empty(), "{sc0}");
    let sc1 = &lines[1]["result"]["structuredContent"];
    assert_eq!(sc1["ok"], true, "{sc1}");
    assert_eq!(sc1["command"], "doc", "{sc1}");
    let sc2 = &lines[2]["result"]["structuredContent"];
    assert_eq!(sc2["ok"], true, "{sc2}");
    assert!(sc2["appliedHints"].as_u64().unwrap_or(0) >= 1, "{sc2}");
    let sc3 = &lines[3]["result"]["structuredContent"];
    assert_eq!(sc3["ok"], true, "{sc3}");
    assert_eq!(sc3["separate"], true, "{sc3}");
}

#[test]
fn v9_p1_lsp_range_link_command_and_generic_inline() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("helper.lust"), "(defn pub h () i64 1)\n").unwrap();
    let file = root.join("main.lust");
    let src =
        "(mod helper)\n\n(defn dead-fn () i64 9)\n\n(defn main () unit\n  (println (helper/h)))\n";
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
    let recv_id = |reader: &mut BufReader<std::process::ChildStdout>, want_id: i64| -> Value {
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
                return v;
            }
        }
    };

    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    );
    let caps = recv_id(&mut reader, 1)["result"]["capabilities"].clone();
    assert_eq!(caps["semanticTokensProvider"]["range"], true);
    assert_eq!(caps["documentLinkProvider"]["resolveProvider"], false);
    assert!(
        caps["executeCommandProvider"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "lust.applyAllHints")
    );

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri, "languageId": "lust", "version": 1, "text": src } }
        }),
    );
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/semanticTokens/range",
            "params": { "textDocument": { "uri": uri }, "range": { "start": { "line": 4, "character": 0 }, "end": { "line": 5, "character": 22 } } }
        }),
    );
    let st = recv_id(&mut reader, 2);
    assert!(!st["result"]["data"].as_array().unwrap().is_empty(), "{st}");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 3, "method": "textDocument/documentLink",
            "params": { "textDocument": { "uri": uri } }
        }),
    );
    let links = recv_id(&mut reader, 3);
    assert!(
        links["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["target"]
                .as_str()
                .is_some_and(|t| t.ends_with("helper.lust"))),
        "{links}"
    );

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0", "id": 4, "method": "workspace/executeCommand",
            "params": { "command": "lust.applyAllHints", "arguments": [uri] }
        }),
    );
    let exec = recv_id(&mut reader, 4);
    assert_eq!(exec["result"]["ok"], true, "{exec}");
    assert!(!fs::read_to_string(&file).unwrap().contains("dead-fn"));

    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 5, "method": "shutdown", "params": {} }),
    );
    let _ = recv_id(&mut reader, 5);
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    );
    assert!(child.wait().unwrap().success());

    // Generic single-type-parameter inline-function.
    let gf = root.join("gen_inline.lust");
    fs::write(
        &gf,
        "(defn id (T) ((x T)) T x)\n(defn main () unit\n  (println (id 42)))\n",
    )
    .unwrap();
    let ops = root.join("inline_ops.json");
    fs::write(
        &ops,
        json!({
            "schemaVersion": 1,
            "operations": [{ "op": "inline-function", "id": "function/id", "removeDef": true }]
        })
        .to_string(),
    )
    .unwrap();
    let patched = json_stdout(&run_lust(
        &[
            "patch",
            gf.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(patched["ok"], true, "{patched}");
    assert_eq!(patched["verificationOk"], true, "{patched}");
    let run = run_lust(&["run", gf.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");
}

#[test]
fn v10_persistent_for_and_cross_module_macro_auto_qualify() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();

    // (for ...) iterates persistent collections directly (plist, pvec, pmap, pset).
    let pfor = root.join("pfor.lust");
    fs::write(
        &pfor,
        r#"(defn main () unit
  (let ((pl (plist i64) (plist i64 1 2))
        (pv (pvec i64) (pvec i64 10 20))
        (pm (pmap string i64) (pmap-insert (pmap string i64) (string "k") 7))
        (ps (pset i64) (pset-insert (pset i64) 100))
        (mut sum i64 0))
    (for ((x i64) pl) (set! sum (+ sum x)))
    (for ((x i64) (ref pv)) (set! sum (+ sum x)))
    (for ((entry (Pair string i64)) pm) (set! sum (+ sum (field entry second))))
    (for ((x i64) ps) (set! sum (+ sum x)))
    (println sum)))
"#,
    )
    .unwrap();
    let run = run_lust(&["run", pfor.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "140\n");

    // Cross-module pub defmacro and defsyntax auto-qualify bare pub sibling refs.
    let mod_dir = root.join("macro_pkg");
    fs::create_dir_all(&mod_dir).unwrap();
    fs::write(
        mod_dir.join("helper.lust"),
        r#"(defn pub add-ten ((x i64)) i64 (+ x 10))
(defmacro pub bump (v) (quasiquote (add-ten (unquote v))))
(defsyntax pub double-bump ()
  ((double-bump v) (add-ten (add-ten v))))
"#,
    )
    .unwrap();
    let entry = mod_dir.join("main.lust");
    fs::write(
        &entry,
        r#"(mod helper)
(defn main () unit
  (println (helper/bump 5))
  (println (helper/double-bump 5)))
"#,
    )
    .unwrap();
    let run2 = run_lust(&["run", entry.to_str().unwrap()], root);
    assert!(
        run2.status.success(),
        "{}",
        String::from_utf8_lossy(&run2.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run2.stdout), "15\n25\n");
}

#[test]
fn v10_trait_method_values_and_multiparam_inline() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();

    // First-class trait method values via Trait/method and bare method name.
    let tv = root.join("trait_val.lust");
    fs::write(
        &tv,
        r#"(defstruct Boxed (v i64))

(deftrait Score
  (score ((self (ref Self))) i64))

(impl Score for Boxed
  (score ((self (ref Boxed))) i64
    (+ (field (deref self) v) 1)))

(defn apply-score ((b (ref Boxed)) (f (fn ((ref Boxed)) i64))) i64
  (f b))

(defn main () unit
  (let ((b Boxed (make Boxed (v 41)))
        (f1 (fn ((ref Boxed)) i64) Score/score))
    (println (f1 (ref b)))
    (println (apply-score (ref b) Score/score))
    (println (apply-score (ref b) score))))
"#,
    )
    .unwrap();
    let run = run_lust(&["run", tv.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n42\n42\n");

    // Multi-type-parameter generic inline-function.
    let mi = root.join("multi_inline.lust");
    fs::write(
        &mi,
        "(defn pick-first (T U) ((x T) (y U)) T x)\n(defn main () unit\n  (println (pick-first 99 \"ok\")))\n",
    )
    .unwrap();
    let ops = root.join("multi_ops.json");
    fs::write(
        &ops,
        json!({
            "schemaVersion": 1,
            "operations": [{ "op": "inline-function", "id": "function/pick-first", "removeDef": true }]
        })
        .to_string(),
    )
    .unwrap();
    let patched = json_stdout(&run_lust(
        &[
            "patch",
            mi.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(patched["ok"], true, "{patched}");
    assert_eq!(patched["verificationOk"], true, "{patched}");
    let run2 = run_lust(&["run", mi.to_str().unwrap()], root);
    assert!(
        run2.status.success(),
        "{}",
        String::from_utf8_lossy(&run2.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run2.stdout), "99\n");
}

#[test]
fn v10_user_trait_iterable_for() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let src = root.join("iterable_for.lust");
    fs::write(
        &src,
        r#"(deftrait Iterable
  (type Item)
  (iter ((self (ref Self))) (vec (assoc Self Item))))

(defstruct Triple
  (a i64)
  (b i64)
  (c i64))

(impl Iterable for Triple
  (type Item i64)
  (iter ((self (ref Triple))) (vec i64)
    (vector i64 (field (deref self) a) (field (deref self) b) (field (deref self) c))))

(defn main () unit
  (let ((t Triple (make Triple (a 10) (b 20) (c 12)))
        (mut sum i64 0))
    (for ((x i64) (ref t))
      (set! sum (+ sum x)))
    (println sum)))
"#,
    )
    .unwrap();
    let run = run_lust(&["run", src.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");
}

#[test]
fn v11_p1_deep_refactors_and_tower_literals() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();

    // 1. Bounded-generic inline-function.
    let bg = root.join("bounded_inline.lust");
    fs::write(
        &bg,
        "(defn dup ((T Clone)) ((x (ref T))) T (clone (deref x)))\n(defn main () unit\n  (let ((n i64 42))\n    (println (dup (ref n)))))\n",
    )
    .unwrap();
    let ops = root.join("bounded_ops.json");
    fs::write(
        &ops,
        json!({
            "schemaVersion": 1,
            "operations": [{ "op": "inline-function", "id": "function/dup", "removeDef": true }]
        })
        .to_string(),
    )
    .unwrap();
    let p1 = json_stdout(&run_lust(
        &[
            "patch",
            bg.to_str().unwrap(),
            "--ops",
            ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(p1["ok"], true, "{p1}");
    assert_eq!(p1["verificationOk"], true, "{p1}");
    let r1 = run_lust(&["run", bg.to_str().unwrap()], root);
    assert!(
        r1.status.success(),
        "{}",
        String::from_utf8_lossy(&r1.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r1.stdout), "42\n");

    // 2. Explicit-lifetime inline-function strips callee lifetime cleanly.
    let lt = root.join("lt_inline.lust");
    fs::write(
        &lt,
        "(defn first-str ('a) ((a (str 'a)) (b (str 'a))) (str 'a) a)\n(defn main () unit\n  (println (first-str \"hi\" \"bye\")))\n",
    )
    .unwrap();
    let lt_ops = root.join("lt_ops.json");
    fs::write(
        &lt_ops,
        json!({
            "schemaVersion": 1,
            "operations": [{ "op": "inline-function", "id": "function/first-str", "removeDef": true }]
        })
        .to_string(),
    )
    .unwrap();
    let p2 = json_stdout(&run_lust(
        &[
            "patch",
            lt.to_str().unwrap(),
            "--ops",
            lt_ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(p2["ok"], true, "{p2}");
    assert_eq!(p2["verificationOk"], true, "{p2}");
    let r2 = run_lust(&["run", lt.to_str().unwrap()], root);
    assert!(
        r2.status.success(),
        "{}",
        String::from_utf8_lossy(&r2.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r2.stdout), "hi\n");

    // 3. Lifetime + generic change-signature reorderParams.
    let cs = root.join("cs_gen_lt.lust");
    fs::write(
        &cs,
        "(defn pick ('a T) ((a (ref 'a T)) (b i64)) i64 b)\n(defn main () unit\n  (let ((x i64 7))\n    (println (pick (ref x) 99))))\n",
    )
    .unwrap();
    let cs_ops = root.join("cs_ops.json");
    fs::write(
        &cs_ops,
        json!({
            "schemaVersion": 1,
            "operations": [{ "op": "change-signature", "id": "function/pick", "reorderParams": ["b", "a"] }]
        })
        .to_string(),
    )
    .unwrap();
    let p3 = json_stdout(&run_lust(
        &[
            "patch",
            cs.to_str().unwrap(),
            "--ops",
            cs_ops.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(p3["ok"], true, "{p3}");
    assert_eq!(p3["verificationOk"], true, "{p3}");
    let r3 = run_lust(&["run", cs.to_str().unwrap()], root);
    assert!(
        r3.status.success(),
        "{}",
        String::from_utf8_lossy(&r3.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r3.stdout), "99\n");

    // 4. Type-directed numeric literals for bigint/rational/complex (variables still refuse implicit promotion).
    let tl = root.join("tower_lits.lust");
    fs::write(
        &tl,
        r#"(defn main () unit
  (let ((b bigint 42)
        (r rational 5)
        (z complex 2.5)
        (zi complex 3))
    (println (big-to-string (ref b)))
    (println (rat-to-string (ref r)))
    (println (cx-re z))
    (println (cx-re zi))))
"#,
    )
    .unwrap();
    let r4 = run_lust(&["run", tl.to_str().unwrap()], root);
    assert!(
        r4.status.success(),
        "{}",
        String::from_utf8_lossy(&r4.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r4.stdout), "42\n5\n2.5\n3\n");

    let bad_var = root.join("no_var_promo.lust");
    fs::write(
        &bad_var,
        "(defn main () unit\n  (let ((n i64 42) (b bigint n))\n    (println (big-to-string (ref b)))))\n",
    )
    .unwrap();
    let r5 = run_lust(&["check", bad_var.to_str().unwrap(), "--json"], root);
    assert!(
        !r5.status.success(),
        "i64 variable must not implicitly promote to bigint"
    );
}

#[test]
fn v13_p2_default_param_and_multi_arity_refactors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let patch_file = |file: &std::path::Path, ops: Value| -> Value {
        let ops_path = root.join(format!(
            "ops_{}.json",
            file.file_stem().unwrap().to_string_lossy()
        ));
        fs::write(&ops_path, ops.to_string()).unwrap();
        json_stdout(&run_lust(
            &[
                "patch",
                file.to_str().unwrap(),
                "--ops",
                ops_path.to_str().unwrap(),
                "--require-clean",
                "--json",
            ],
            root,
        ))
    };

    // 1. change-signature appendParams normalizes omitted trailing defaults.
    let def_append = root.join("def_append.lust");
    fs::write(
        &def_append,
        "(defn add ((a i64) (b i64 10)) i64 (+ a b))\n(defn main () unit\n  (println (add 1))\n  (println (add 1 2)))\n",
    )
    .unwrap();
    let p1 = patch_file(
        &def_append,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/add",
                "appendParams": [{ "name": "c", "type": "i64", "default": "100" }]
            }]
        }),
    );
    assert_eq!(p1["ok"], true, "{p1}");
    assert_eq!(p1["verificationOk"], true, "{p1}");
    let updated = fs::read_to_string(&def_append).unwrap();
    assert!(updated.contains("(add 1 10 100)"), "{updated}");
    assert!(updated.contains("(add 1 2 100)"), "{updated}");
    assert!(updated.contains("(c i64 100)"), "{updated}");

    // 2. change-signature removeParams handles an unused default param with omitted call args.
    let def_remove = root.join("def_remove.lust");
    fs::write(
        &def_remove,
        "(defn keep ((a i64) (unused i64 9)) i64 (+ a 1))\n(defn main () unit\n  (println (keep 4))\n  (println (keep 4 5)))\n",
    )
    .unwrap();
    let p2 = patch_file(
        &def_remove,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/keep",
                "removeParams": ["unused"]
            }]
        }),
    );
    assert_eq!(p2["ok"], true, "{p2}");
    let r2 = run_lust(&["run", def_remove.to_str().unwrap()], root);
    assert!(
        r2.status.success(),
        "{}",
        String::from_utf8_lossy(&r2.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r2.stdout), "5\n5\n");

    // 3. inline-function supports default params (incl. default referencing an earlier param).
    let def_inline = root.join("def_inline.lust");
    fs::write(
        &def_inline,
        "(defn scale ((x i64) (y i64 x)) i64 (+ x y))\n(defn main () unit\n  (println (scale 6))\n  (println (scale 6 4)))\n",
    )
    .unwrap();
    let p3 = patch_file(
        &def_inline,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "inline-function",
                "id": "function/scale",
                "removeDef": true
            }]
        }),
    );
    assert_eq!(p3["ok"], true, "{p3}");
    let r3 = run_lust(&["run", def_inline.to_str().unwrap()], root);
    assert!(
        r3.status.success(),
        "{}",
        String::from_utf8_lossy(&r3.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r3.stdout), "12\n10\n");

    // 4. inline-function handles unambiguous multi-arity definitions (0, 1, 2).
    let multi = root.join("multi_inline.lust");
    fs::write(
        &multi,
        "(defn calc\n  (() i64 42)\n  (((x i64)) i64 (+ x 1))\n  (((x i64) (y i64)) i64 (+ x y)))\n(defn main () unit\n  (println (calc))\n  (println (calc 10))\n  (println (calc 10 20)))\n",
    )
    .unwrap();
    let p4 = patch_file(
        &multi,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "inline-function",
                "id": "function/calc",
                "removeDef": true
            }]
        }),
    );
    assert_eq!(p4["ok"], true, "{p4}");
    let r4 = run_lust(&["run", multi.to_str().unwrap()], root);
    assert!(
        r4.status.success(),
        "{}",
        String::from_utf8_lossy(&r4.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r4.stdout), "42\n11\n30\n");

    // 5. change-signature appendParams refuses multi-arity cleanly with LST8007.
    let multi_cs = root.join("multi_cs.lust");
    fs::write(
        &multi_cs,
        "(defn m\n  (((x i64)) i64 (+ x 1))\n  (((x i64) (y i64)) i64 (+ x y)))\n(defn main () unit\n  (println (m 1)))\n",
    )
    .unwrap();
    let p5 = patch_file(
        &multi_cs,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/m",
                "appendParams": [{ "name": "z", "type": "i64", "default": "0" }]
            }]
        }),
    );
    assert_eq!(p5["ok"], false, "{p5}");
    assert!(
        p5["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8007"),
        "{p5}"
    );

    // 6. inline-function still guards rest parameters with LST8007.
    let rest_fn = root.join("rest_fn.lust");
    fs::write(
        &rest_fn,
        "(defn sum ((& xs (vec i64))) i64 0)\n(defn main () unit\n  (println (sum 1 2)))\n",
    )
    .unwrap();
    let p6 = patch_file(
        &rest_fn,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "inline-function",
                "id": "function/sum",
                "removeDef": true
            }]
        }),
    );
    assert_eq!(p6["ok"], false, "{p6}");
    assert!(
        p6["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8007"),
        "{p6}"
    );
}

#[test]
fn v14_p2_change_signature_arity_extract_constant_and_cache_stats() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let patch_file = |file: &std::path::Path, ops: Value| -> Value {
        let ops_path = root.join(format!(
            "ops_{}.json",
            file.file_stem().unwrap().to_string_lossy()
        ));
        fs::write(&ops_path, ops.to_string()).unwrap();
        json_stdout(&run_lust(
            &[
                "patch",
                file.to_str().unwrap(),
                "--ops",
                ops_path.to_str().unwrap(),
                "--require-clean",
                "--json",
            ],
            root,
        ))
    };

    // 1. Multi-arity change-signature reorderParams targets only arity 2.
    let ma = root.join("ma_reorder.lust");
    fs::write(
        &ma,
        "(defn fmt-num\n  (((x i64)) i64 (+ x 1))\n  (((a i64) (b i64)) i64 (- a b)))\n(defn main () unit\n  (println (fmt-num 5))\n  (println (fmt-num 10 3)))\n",
    )
    .unwrap();
    let p1 = patch_file(
        &ma,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/fmt-num",
                "arity": 2,
                "reorderParams": ["b", "a"]
            }]
        }),
    );
    assert_eq!(p1["ok"], true, "{p1}");
    let r1 = run_lust(&["run", ma.to_str().unwrap()], root);
    assert!(
        r1.status.success(),
        "{}",
        String::from_utf8_lossy(&r1.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r1.stdout), "6\n7\n");

    // 2. Arity collision on appendParams rejected with LST8007.
    let collide = patch_file(
        &ma,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/fmt-num",
                "arity": 1,
                "appendParams": [{ "name": "extra", "type": "i64", "default": "0" }]
            }]
        }),
    );
    assert_eq!(collide["ok"], false, "{collide}");
    assert!(
        collide["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8007"),
        "{collide}"
    );

    // 3. Non-colliding appendParams on arity 1 -> arity 3 leaves arity 2 untouched.
    let p3 = patch_file(
        &ma,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "change-signature",
                "id": "function/fmt-num",
                "arity": 1,
                "appendParams": [
                    { "name": "y", "type": "i64", "default": "2" },
                    { "name": "z", "type": "i64", "default": "3" }
                ]
            }]
        }),
    );
    assert_eq!(p3["ok"], true, "{p3}");
    let r3 = run_lust(&["run", ma.to_str().unwrap()], root);
    assert!(
        r3.status.success(),
        "{}",
        String::from_utf8_lossy(&r3.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r3.stdout), "6\n7\n");

    // 4. extract-constant infers type and supports explicit type override.
    let ec = root.join("ec.lust");
    let ec_src = "(defn main () unit\n  (println (+ 42 1))\n  (println 3.5))\n";
    fs::write(&ec, ec_src).unwrap();
    let s42 = ec_src.find("42").unwrap();
    let p4 = patch_file(
        &ec,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "extract-constant",
                "span": { "startByte": s42, "endByte": s42 + 2 },
                "name": "answer"
            }]
        }),
    );
    assert_eq!(p4["ok"], true, "{p4}");
    let ec_after = fs::read_to_string(&ec).unwrap();
    assert!(ec_after.contains("(defconst answer i64 42)"), "{ec_after}");
    let s35 = ec_after.find("3.5").unwrap();
    let p5 = patch_file(
        &ec,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "extract-constant",
                "span": { "startByte": s35, "endByte": s35 + 3 },
                "name": "scale",
                "type": "f64"
            }]
        }),
    );
    assert_eq!(p5["ok"], true, "{p5}");
    let r5 = run_lust(&["run", ec.to_str().unwrap()], root);
    assert!(
        r5.status.success(),
        "{}",
        String::from_utf8_lossy(&r5.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r5.stdout), "43\n3.5\n");

    // 5. extract-constant rejects invalid identifier name with LST8009.
    let bad = patch_file(
        &ec,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "extract-constant",
                "span": { "startByte": 0, "endByte": 1 },
                "name": "123bad"
            }]
        }),
    );
    assert_eq!(bad["ok"], false, "{bad}");
    assert!(
        bad["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8009"),
        "{bad}"
    );

    // 6. `lust cache stats --json` reports action and hit-rate fields.
    let cache_dir = root.join("empty-cache");
    let stats = json_stdout(&run_lust(
        &[
            "cache",
            "stats",
            "--dir",
            cache_dir.to_str().unwrap(),
            "--json",
        ],
        root,
    ));
    assert_eq!(stats["ok"], true, "{stats}");
    assert_eq!(stats["action"], "stats");
    assert!(stats["incrementalDb"].get("hitRate").is_some(), "{stats}");
    assert!(
        stats["incrementalDb"].get("totalHitRate").is_some(),
        "{stats}"
    );
}

#[test]
fn v14_p2_convert_to_typed_error_patch_op() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let patch_file = |file: &std::path::Path, ops: Value| -> Value {
        let ops_path = root.join(format!(
            "ops_{}.json",
            file.file_stem().unwrap().to_string_lossy()
        ));
        fs::write(&ops_path, ops.to_string()).unwrap();
        json_stdout(&run_lust(
            &[
                "patch",
                file.to_str().unwrap(),
                "--ops",
                ops_path.to_str().unwrap(),
                "--require-clean",
                "--json",
            ],
            root,
        ))
    };

    // 1. Convert using `"variant"` shorthand: rewrites try, Err, if-branch tail, and bare call.
    let vfile = root.join("cte_variant.lust");
    let vsrc = "(defenum AppError (Failed string))\n\
(defn load ((p str) (ok bool)) (Result string string)\n\
  (if ok\n\
    (let ((t string (try (read-file p))))\n\
      (Ok t))\n\
    (if (= p \"bad\")\n\
      (Err (string \"bad path\"))\n\
      (read-file p))))\n\
(defn main () unit\n\
  (match (load \"bad\" false)\n\
    ((Ok _) (println \"ok\"))\n\
    ((Err m) (println m))))\n";
    fs::write(&vfile, vsrc).unwrap();
    // Single convert-to-typed-error op rewrites both `load` and caller's `(Err m)` arm.
    let p1 = patch_file(
        &vfile,
        json!({
            "schemaVersion": 1,
            "operations": [
                {
                    "op": "convert-to-typed-error",
                    "id": "function/load",
                    "errorType": "AppError",
                    "variant": "Failed"
                }
            ]
        }),
    );
    assert_eq!(p1["ok"], true, "{p1}");
    assert_eq!(p1["verificationOk"], true, "{p1}");
    let r1 = run_lust(&["run", vfile.to_str().unwrap()], root);
    assert!(
        r1.status.success(),
        "{}",
        String::from_utf8_lossy(&r1.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r1.stdout), "bad path\n");

    // 2. Convert using explicit `"mapper"` function + `return`.
    let mfile = root.join("cte_mapper.lust");
    let msrc = "(defenum IoErr (Missing string) (Other string))\n\
(defn classify ((msg string)) IoErr\n\
  (if (contains (ref msg) \"no-such\") (Missing msg) (Other msg)))\n\
(defn open-it ((p str)) (Result string string)\n\
  (if (= p \"stop\")\n\
    (return (Err (string \"no-such\")))\n\
    pass)\n\
  (read-file p))\n\
(defn main () unit\n\
  (match (open-it \"stop\")\n\
    ((Ok _) (println \"ok\"))\n\
    ((Err m) (println m))))\n";
    fs::write(&mfile, msrc).unwrap();
    let m_arm = msrc.find("((Err m) (println m))").unwrap();
    let p2 = patch_file(
        &mfile,
        json!({
            "schemaVersion": 1,
            "operations": [
                {
                    "op": "convert-to-typed-error",
                    "id": "function/open-it",
                    "errorType": "IoErr",
                    "mapper": "classify"
                },
                {
                    "op": "replace",
                    "span": { "startByte": m_arm, "endByte": m_arm + "((Err m) (println m))".len() },
                    "text": "((Err (Missing m)) (println m))\n    ((Err (Other m)) (println m))"
                }
            ]
        }),
    );
    assert_eq!(p2["ok"], true, "{p2}");
    let r2 = run_lust(&["run", mfile.to_str().unwrap()], root);
    assert!(
        r2.status.success(),
        "{}",
        String::from_utf8_lossy(&r2.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r2.stdout), "no-such\n");

    // 3. Guard non-(Result T string) return types with LST8007.
    let bad = root.join("cte_bad.lust");
    fs::write(
        &bad,
        "(defn plain () i64 1)\n(defn main () unit (println (plain)))\n",
    )
    .unwrap();
    let p3 = patch_file(
        &bad,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "convert-to-typed-error",
                "id": "function/plain",
                "errorType": "IoErr",
                "mapper": "classify"
            }]
        }),
    );
    assert_eq!(p3["ok"], false, "{p3}");
    assert!(
        p3["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8007"),
        "{p3}"
    );
}

#[test]
fn v16_p2_convert_to_typed_error_generic_multi_arity_and_if_let() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("gma_err.lust");
    let src = "(defenum AppErr (Bad string))\n\
(defn pick (T)\n\
  (((x (Maybe T))) (Result T string)\n\
    (if-let (Some v) x (Ok v) (Err (string \"empty\"))))\n\
  (((x (Maybe T)) (fallback (Maybe T))) (Result T string)\n\
    (if-let (Some v) x (Ok v) (pick fallback))))\n\
(defn helper () (Result i64 string)\n\
  (Err (string \"boom\")))\n\
(defn wrap () (Result i64 string)\n\
  (let ((v i64 (try (helper) (fn ((e string)) e))))\n\
    (Ok v)))\n\
(defn main () unit\n\
  (let ((a (Maybe i64) (None)) (b (Maybe i64) (None)))\n\
    (match (pick (clone a))\n\
      ((Ok _) (println \"ok1\"))\n\
      ((Err m) (println m)))\n\
    (match (pick a b)\n\
      ((Ok _) (println \"ok2\"))\n\
      ((Err m) (println m)))\n\
    (match (wrap)\n\
      ((Ok v) (println v))\n\
      ((Err m) (println m)))))\n";
    fs::write(&file, src).unwrap();
    let ops_path = root.join("ops_gma_err.json");
    let ops = json!({
        "schemaVersion": 1,
        "operations": [
            {
                "op": "convert-to-typed-error",
                "id": "function/pick",
                "errorType": "AppErr",
                "variant": "Bad"
            },
            {
                "op": "convert-to-typed-error",
                "id": "function/wrap",
                "errorType": "AppErr",
                "variant": "Bad"
            }
        ]
    });
    fs::write(&ops_path, ops.to_string()).unwrap();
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
    let run = run_lust(&["run", file.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "empty\nempty\nboom\n");
}

#[test]
fn v16_p2_extract_generic_multi_arity_and_verified_features() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // 1. extract-function inside a generic multi-arity defn forwards used (T).
    let ext = root.join("ext_gma.lust");
    let ext_src = "(defn pick (T)\n\
  (((x T)) T x)\n\
  (((x T) (y T)) T\n\
    (let ((keep T y)) keep)))\n\
(defn main () unit\n\
  (println (pick 1 2)))\n";
    fs::write(&ext, ext_src).unwrap();
    let target = "(let ((keep T y)) keep)";
    let start_b = ext_src.find(target).unwrap();
    let end_b = start_b + target.len();
    let ops_path = root.join("ops_ext_gma.json");
    fs::write(
        &ops_path,
        json!({
            "schemaVersion": 1,
            "operations": [{
                "op": "extract-function",
                "span": { "startByte": start_b, "endByte": end_b },
                "name": "take-second"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let patched = json_stdout(&run_lust(
        &[
            "patch",
            ext.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        root,
    ));
    assert_eq!(patched["ok"], true, "{patched}");
    assert_eq!(patched["verificationOk"], true, "{patched}");
    assert!(
        patched["resolvedEdits"][0]["replacement"]
            .as_str()
            .is_some_and(|s| s.starts_with("(defn take-second (T) ((y T)) T")),
        "{patched}"
    );
    let r_ext = run_lust(&["run", ext.to_str().unwrap()], root);
    assert!(
        r_ext.status.success(),
        "{}",
        String::from_utf8_lossy(&r_ext.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r_ext.stdout), "2\n");

    // 2. Cross-module nested macros report a multi-frame expansionStack.
    let xmod = root.join("xmod");
    fs::create_dir_all(&xmod).unwrap();
    fs::write(
        xmod.join("m.lust"),
        "(defmacro pub inner (x) (quasiquote (println (unquote x))))\n\
(defmacro pub outer (x) (quasiquote (inner (unquote x))))\n",
    )
    .unwrap();
    fs::write(
        xmod.join("main.lust"),
        "(mod m)\n(defn main () unit\n  (m/outer (+ 1 \"bad\")))\n",
    )
    .unwrap();
    let xchk = json_stdout(&run_lust(
        &["check", xmod.join("main.lust").to_str().unwrap(), "--json"],
        &xmod,
    ));
    assert_eq!(xchk["ok"], false, "{xchk}");
    let stack = xchk["diagnostics"][0]["expansionStack"]
        .as_array()
        .expect("expansionStack");
    assert!(stack.len() >= 2, "{xchk}");
    assert_eq!(stack[0]["macro"], "m/inner");
    assert_eq!(stack[1]["macro"], "m/outer");

    // 3. Concrete & generic trait impls targeting generic struct instantiations.
    let gi = root.join("gen_impl.lust");
    fs::write(
        &gi,
        "(defstruct (Box2 T) (v T))\n\
(deftrait Label (label ((s (ref Self))) string))\n\
(impl Label for (Box2 i64)\n\
  (label ((s (ref (Box2 i64)))) string\n\
    (fmt \"i64:{}\" (field (deref s) v))))\n\
(defstruct (Wrap 'a) (val (ref 'a string)))\n\
(defn main () unit\n\
  (let ((b (Box2 i64) (make (Box2 i64) (v 7)))\n\
        (s string \"hi\"))\n\
    (let ((w (Wrap '_) (make (Wrap '_) (val (ref s)))))\n\
      (println (fmt \"{} {}\" (label (ref b)) (deref (field w val)))))))\n",
    )
    .unwrap();
    let r_gi = run_lust(&["run", gi.to_str().unwrap()], root);
    assert!(
        r_gi.status.success(),
        "{}",
        String::from_utf8_lossy(&r_gi.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r_gi.stdout), "i64:7 hi\n");

    // 4. Cross-module defsyntax + hygiene: template-introduced binders never
    // capture caller variables, even across module boundaries.
    let hmod = root.join("hmod");
    fs::create_dir_all(&hmod).unwrap();
    fs::write(
        hmod.join("m.lust"),
        "(defsyntax pub swap-add ()\n  ((swap-add a b) (+ b a)))\n\
(defmacro pub capture-test (body)\n  (quasiquote (let ((tmp i64 1)) (unquote body))))\n",
    )
    .unwrap();
    fs::write(
        hmod.join("main.lust"),
        "(mod m)\n(defn main () unit\n  (println (m/swap-add 1 2))\n  (let ((tmp i64 42))\n    (m/capture-test (println tmp))))\n",
    )
    .unwrap();
    let r_h = run_lust(&["run", hmod.join("main.lust").to_str().unwrap()], &hmod);
    assert!(
        r_h.status.success(),
        "{}",
        String::from_utf8_lossy(&r_h.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r_h.stdout), "3\n42\n");
}

#[test]
fn v15_p0_if_let_when_let_and_case_string() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("ergonomics.lust");
    fs::write(
        &file,
        "(defn pick-opt ((x (Maybe i64))) i64\n\
  (if-let (Some v) x (+ v 10) -1))\n\
(defn fmt-kind ((k string)) str\n\
  (case k\n\
    ((\"json\" \"js\") \"structured\")\n\
    ((\"csv\") \"tabular\")\n\
    (else \"plain\")))\n\
(defn fmt-kind-ref ((k (ref string))) str\n\
  (case k\n\
    ((\"ok\") \"yes\")\n\
    (else \"no\")))\n\
(defn main () unit\n\
  (println (pick-opt (Some 5)))\n\
  (println (pick-opt (None)))\n\
  (when-let (Some v) (Some 99)\n\
    (println v))\n\
  (let ((none-val (Maybe i64) (None)))\n\
    (when-let (Some v) none-val\n\
      (println v)))\n\
  (println (fmt-kind (string \"js\")))\n\
  (println (fmt-kind (string \"csv\")))\n\
  (println (fmt-kind (string \"txt\")))\n\
  (let ((s string (string \"ok\")))\n\
    (println (fmt-kind-ref (ref s)))))\n",
    )
    .unwrap();
    let run = run_lust(&["run", file.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "15\n-1\n99\nstructured\ntabular\nplain\nyes\n"
    );
}

#[test]
fn v15_p1_run_map_trace_remaps_panic_frame() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("boom.lust");
    fs::write(
        &file,
        "(defn boom () unit\n  (panic \"kaboom\"))\n(defn main () unit\n  (boom))\n",
    )
    .unwrap();
    let out = json_stdout(&run_lust(
        &["run", file.to_str().unwrap(), "--map-trace", "--json"],
        root,
    ));
    assert_eq!(out["exitCode"], 101, "{out}");
    assert!(out["sourceMap"].as_str().is_some(), "{out}");
    let frames = out["mappedFrames"].as_array().expect("mappedFrames array");
    assert_eq!(frames.len(), 1, "{out}");
    assert_eq!(frames[0]["lustLine"], 2, "{out}");
    assert_eq!(frames[0]["lustColumn"], 3, "{out}");
    assert!(
        out["stderr"]
            .as_str()
            .is_some_and(|s| s.contains("boom.lust:2:3")),
        "{out}"
    );
}

#[test]
fn v15_p2_generic_multi_arity_defn() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("gen_ma.lust");
    fs::write(
        &file,
        "(defn pick (T)\n\
  (((x T)) T x)\n\
  (((x T) (y T)) T y))\n\
(defn main () unit\n\
  (println (pick 42))\n\
  (println (pick 1 99))\n\
  (println (pick \"a\" \"b\")))\n",
    )
    .unwrap();
    let run = run_lust(&["run", file.to_str().unwrap()], root);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n99\nb\n");
}
