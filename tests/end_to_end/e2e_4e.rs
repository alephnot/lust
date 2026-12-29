use super::*;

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
