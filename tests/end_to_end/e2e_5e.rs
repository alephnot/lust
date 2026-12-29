use super::*;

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
