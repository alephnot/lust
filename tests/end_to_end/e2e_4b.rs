use super::*;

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
