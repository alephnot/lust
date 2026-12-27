use super::*;

#[test]
fn closure_return_annotations_break_the_constructor_inference_wall() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("annotated.lust");
    write(
        &source,
        "(defn main () unit\n  ;; the wall: (Ok x) cannot infer E from the body alone; the annotation\n  ;; seeds the expected type so constructor shorthand solves it\n  (let ((f (fn (i64) (Result i64 string)) (fn ((x i64)) -> (Result i64 string) (Ok x))))\n    (match (f 41)\n      ((Ok v) (println v))\n      ((Err e) (println e))))\n  ;; nested generic payloads infer through the annotation\n  (let ((g (fn (i64) (Result (vec i64) string))\n           (fn ((x i64)) -> (Result (vec i64) string) (Ok (vector i64 x 1 2)))))\n    (match (g 9)\n      ((Ok v) (println (len v)))\n      ((Err e) (println e))))\n  ;; currying: annotation is itself a closure type\n  (let ((adder (fn (i64) (fn (i64) i64)) (fn ((x i64)) -> (fn (i64) i64) (fn move ((y i64)) (+ x y)))))\n    (println ((adder 10) 5)))\n  ;; move combines with the annotation\n  (let ((k i64 7))\n    (let ((h (fn (i64) i64) (fn move ((x i64)) -> i64 (+ x k))))\n      (println (h 1))))\n  ;; str literals coerce into an owned string annotation\n  (let ((s (fn (i64) string) (fn ((x i64)) -> string \"hello\")))\n    (println (s 1)))\n  ;; integer literals default in the annotation's direction\n  (let ((u (fn (i64) usize) (fn ((x i64)) -> usize 42)))\n    (println (u 1))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "41\n3\n15\n8\nhello\n42\n");
}

#[test]
fn closure_return_annotation_errors_are_frontend_diagnostics() {
    let temp = tempfile::tempdir().unwrap();

    // body/annotation mismatch is a frontend LST3004, not a rustc error
    let source = temp.path().join("mismatch.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((f (fn (i64) string) (fn ((x i64)) -> string (+ x 1))))\n    (println 1)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3004"
                && diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains("closure result")
                && diagnostic["expected"] == "string"
                && diagnostic["actual"] == "i64"),
        "{diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST5001"),
        "{diagnostics:?}"
    );

    // annotation without a body is a shape error
    let source = temp.path().join("missing.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((f (fn (i64) i64) (fn ((x i64)) -> i64)))\n    (println 1)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3003"
                && diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains("return annotation requires")),
        "{diagnostics:?}"
    );

    // malformed annotation types name the closure context
    let source = temp.path().join("badtype.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((f (fn (i64) i64) (fn ((x i64)) -> (vec) (+ x 1))))\n    (println 1)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("invalid closure return annotation")),
        "{diagnostics:?}"
    );

    // an annotation conflicting with the outer expectation unifies structurally
    let source = temp.path().join("conflict.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((f (fn (i64) i64) (fn ((x i64)) -> string \"hi\")))\n    (println 1)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3004"
                && diagnostic["expected"] == "(fn (i64) i64)"
                && diagnostic["actual"] == "(fn (i64) string)"),
        "{diagnostics:?}"
    );
}

#[test]
fn user_defined_generic_map_and_fold() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("higher.lust");
    write(
        &source,
        "(defn map (T U) ((f (fn (T) U)) (xs (vec T))) (vec U)\n  (let ((mut out (vec U) (vector U)))\n    (for ((x T) xs)\n      (push! out (f x)))\n    out))\n\n(defn fold (T U) ((f (fn (U T) U)) (init U) (xs (vec T))) U\n  (let ((mut acc U init))\n    (for ((x T) xs)\n      (set! acc (f acc x)))\n    acc))\n\n(defn main () unit\n  (println (fold (fn ((acc i64) (x i64)) (+ acc x)) 0 (map (fn ((n i64)) (* n n)) (vector i64 1 2 3)))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "14\n");
}

#[test]
fn closure_capture_lifetime_escape_suggests_move() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("escape.lust");
    write(
        &source,
        "(defn make-adder ((k i64)) (fn (i64) i64)\n  (fn ((n i64)) (+ n k)))\n\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let escape = diagnostics
        .iter()
        .find(|diagnostic| matches!(diagnostic["backendCode"].as_str(), Some("E0597" | "E0373")))
        .expect("E0597 or E0373 diagnostic");
    assert!(
        escape["help"].as_str().unwrap().contains("(fn move ...)"),
        "{}",
        escape["help"]
    );
}

#[test]
fn closure_parameters_store_with_static_bound() {
    let temp = tempfile::tempdir().unwrap();
    let helper = temp.path().join("store.lust");
    let source = temp.path().join("positions.lust");
    write(
        &helper,
        r#"(defstruct pub Handler
  (callback (fn (i64) i64)))

(defn pub wrap ((f (fn (i64) i64))) Handler
  (make Handler (callback f)))

(defn pub wrap-aliased ((f (fn (i64) i64))) Handler
  (let ((g (fn (i64) i64) f))
    (make Handler (callback g))))

(defn pub wrap-vec ((f (fn (i64) i64))) (vec (fn (i64) i64))
  (vector (fn (i64) i64) f))

(defn pub wrap-str ((f (fn (str) str))) (vec (fn (str) str))
  (vector (fn (str) str) f))
"#,
    );
    write(
        &source,
        r#"(mod store)

(defstruct (GenBox T)
  (mapper (fn (T) T)))

(defn forward ((g (fn (i64) i64))) store/Handler
  (store/wrap g))

(defn make-gen-box (T) ((f (fn (T) T))) (GenBox T)
  (make (GenBox T) (mapper f)))

(defn apply-only ((f (fn (i64) i64)) (x i64)) i64
  (f x))

(defn main () unit
  (let ((offset i64 10))
    ;; Non-storing defn parameters still accept borrow-capturing closures.
    (println (apply-only (fn ((x i64)) (+ x offset)) 5))
    ;; Storing defn parameters accept move closures directly and through
    ;; aliases, forwarding calls, vectors, generics, and HRTB signatures.
    (let ((h1 store/Handler (store/wrap (fn move ((x i64)) (+ x offset))))
          (h2 store/Handler (store/wrap-aliased (fn move ((x i64)) (* x offset))))
          (h3 store/Handler (forward (fn move ((x i64)) (- x offset))))
          (vs (vec (fn (i64) i64)) (store/wrap-vec (fn move ((x i64)) (+ x offset))))
          (gb (GenBox i64) (make-gen-box (fn move ((x i64)) (+ x offset))))
          (ss (vec (fn (str) str)) (store/wrap-str (fn ((s str)) s))))
      (println ((field h1 callback) 2))
      (println ((field h2 callback) 3))
      (println ((field h3 callback) 25))
      (println ((at-ref vs 0) 7))
      (println ((field gb mapper) 4))
      (println ((at-ref ss 0) "ok")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "15\n12\n30\n15\n17\n14\nok\n");

    // Passing a borrow-capturing closure into a storing parameter is still
    // caught by rustc with a move suggestion.
    let escape = temp.path().join("escape.lust");
    write(
        &escape,
        r#"(defstruct Handler (callback (fn (i64) i64)))
(defn wrap ((f (fn (i64) i64))) Handler
  (make Handler (callback f)))
(defn main () unit
  (let ((offset i64 10))
    (let ((h Handler (wrap (fn ((x i64)) (+ x offset)))))
      (println ((field h callback) 1)))))
"#,
    );
    let output = run_lust(&["check", escape.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"].as_array().unwrap().iter().any(|d| {
            d["code"].as_str().is_some_and(|c| c.starts_with("LST5"))
                || d["help"].as_str().unwrap_or("").contains("move")
        }),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );

    // Trait impl methods still refuse storing function parameters (LST2031).
    let impl_err = temp.path().join("impl_store.lust");
    write(
        &impl_err,
        r#"(defstruct Handler (callback (fn (i64) i64)))
(deftrait Builder
  (build ((self (ref Self)) (f (fn (i64) i64))) Handler))
(defstruct Factory (id i64))
(impl Builder for Factory
  (build ((self (ref Factory)) (f (fn (i64) i64))) Handler
    (make Handler (callback f))))
"#,
    );
    let output = run_lust(
        &["check", impl_err.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2031"),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn closure_parameters_rename_through_the_graph() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rename.lust");
    write(
        &source,
        "(defn main () unit\n  (let ((double (fn (i64) i64) (fn ((n i64)) (* n 2))))\n    (println (double 21))))\n",
    );
    let inspect = run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let graph = json_stdout(&inspect);
    let param = graph["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|definition| definition["kind"] == "parameter" && definition["name"] == "n")
        .expect("closure parameter definition");
    let patch = format!(
        r#"{{"schemaVersion": 1, "operations": [{{"op": "rename", "id": "{}", "newName": "num"}}]}}"#,
        param["id"].as_str().unwrap()
    );
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["patch", source.to_str().unwrap(), "--json"])
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(patch.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let json = json_stdout(&output);
    assert_eq!(json["ok"], true, "{json}");
    assert_eq!(json["verificationOk"], true, "{json}");
    let rewritten = fs::read_to_string(&source).unwrap();
    assert!(rewritten.contains("(* num 2)"), "{rewritten}");
    assert!(rewritten.contains("((num i64))"), "{rewritten}");
}

#[test]
fn higher_order_functions_work_across_modules() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("ops.lust"),
        "(defn pub apply-twice ((f (fn (i64) i64)) (x i64)) i64\n  (f (f x)))\n",
    );
    let main = temp.path().join("main.lust");
    write(
        &main,
        "(mod ops)\n\n(defn main () unit\n  (println (ops/apply-twice (fn ((n i64)) (+ n 3)) 10)))\n",
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "16\n");
}

#[test]
fn closures_store_in_structs_enums_and_vectors() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("storage.lust");
    write(
        &source,
        "(defstruct Handler\n  (name str)\n  (callback (fn (i64) i64)))\n\n(defenum Action\n  (Noop)\n  (Transform (fn (i64) i64)))\n\n(defn apply-action ((a Action) (x i64)) i64\n  (match a\n    ((Noop) x)\n    ((Transform f) (f x))))\n\n(defn main () unit\n  (let ((h Handler (make Handler (name \"double\") (callback (fn ((x i64)) (* x 2))))))\n    (println ((field h callback) 21)))\n  (println (apply-action (make Action (Transform (fn ((n i64)) (+ n 100)))) 5))\n  (let ((ops (vec (fn (i64) i64)) (vector (fn (i64) i64)\n             (fn ((x i64)) (+ x 1))\n             (fn ((x i64)) (* x 10)))))\n    (println ((at-ref ops 0) 1))\n    (println ((at-ref ops 1) 1))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "42\n105\n2\n10\n");
}

#[test]
fn currying_and_closure_taking_closures_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("higher.lust");
    write(
        &source,
        "(defn adder () (fn (i64) (fn (i64) i64))\n  (fn ((x i64)) (fn move ((y i64)) (+ x y))))\n\n(defn main () unit\n  (println (((adder) 1) 2))\n  (println ((fn ((f (fn (i64) i64)) (x i64)) (f (f x)))\n    (fn ((n i64)) (+ n 1))\n    5)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "3\n7\n");
}

#[test]
fn reboxed_values_move_without_double_boxing() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rebox.lust");
    write(
        &source,
        "(defstruct Handler\n  (callback (fn (i64) i64)))\n\n(defn main () unit\n  (let ((h1 Handler (make Handler (callback (fn ((x i64)) (* x 2))))))\n    (let ((h2 Handler (make Handler (callback (field h1 callback)))))\n      (println ((field h2 callback) 21)))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "42\n");
}

#[test]
fn borrow_capture_into_storage_is_lifetime_checked() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("escape.lust");
    write(
        &source,
        "(defstruct Handler\n  (callback (fn (i64) i64)))\n\n(defn main () unit\n  (let ((offset i64 10))\n    (let ((h Handler (make Handler (callback (fn ((x i64)) (+ x offset))))))\n      pass)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["backendCode"].is_string()),
        "{diagnostics:?}"
    );
    // and the move form compiles and runs correctly
    write(
        &source,
        "(defstruct Handler\n  (callback (fn (i64) i64)))\n\n(defn main () unit\n  (let ((offset i64 10))\n    (let ((h Handler (make Handler (callback (fn move ((x i64)) (+ x offset))))))\n      (println ((field h callback) 5)))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "15\n");
}

#[test]
fn fmt_preserves_comments_inside_forms() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("commented.lust");
    write(
        &source,
        "(defn main () unit\n  ;; explain the first step\n  (println \"one\")\n  (println \"two\")  ;; trailing note\n  )\n",
    );
    let output = run_lust(
        &["fmt", source.to_str().unwrap(), "--write", "--json"],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let written = std::fs::read_to_string(&source).unwrap();
    assert!(written.contains(";; explain the first step"), "{written}");
    assert!(written.contains(";; trailing note"), "{written}");
    // and the result is canonical and stable
    let output = run_lust(&["fmt", source.to_str().unwrap(), "--json"], temp.path());
    assert!(
        output.status.success(),
        "formatted output should be canonical: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the file still compiles and runs identically
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "one\ntwo\n");
}

#[test]
fn fmt_commented_closures_example_stays_canonical() {
    let output = run_lust(
        &["fmt", "examples/closures.lust", "--json"],
        std::path::Path::new("."),
    );
    assert!(
        output.status.success(),
        "closures example with inside-form comments must be canonical: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn literal_or_and_guard_patterns_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("patterns.lust");
    write(
        &source,
        "(defn classify ((x i64)) str\n  (match x\n    (n when (< n 0) \"negative\")\n    (0 \"zero\")\n    ((or 1 2 3) \"small\")\n    (42 \"answer\")\n    (_ \"other\")))\n\n(defn greet ((name str)) str\n  (match name\n    (\"world\" \"classic\")\n    (_ \"hello\")))\n\n(defn bool-check ((flag bool)) str\n  (match flag\n    (true \"yes\")\n    (false \"no\")))\n\n(defn main () unit\n  (println (classify -5))\n  (println (classify 0))\n  (println (classify 2))\n  (println (classify 42))\n  (println (classify 99))\n  (println (greet \"world\"))\n  (println (bool-check false)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "negative\nzero\nsmall\nanswer\nother\nclassic\nno\n"
    );
}

#[test]
fn nested_or_patterns_in_variants_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("nested.lust");
    write(
        &source,
        "(defenum (Opt T)\n  (None)\n  (Some T)\n  (Other T))\n\n(defn f ((m (Opt i64))) i64\n  (match m\n    ((or (Some x) (Other x)) x)\n    ((Some 0) 100)\n    ((None) 0)))\n\n(defn main () unit\n  (println (f (make (Opt i64) (Some 5))))\n  (println (f (make (Opt i64) (Other 7))))\n  (println (f (make (Opt i64) (None)))))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "5\n7\n0\n");
}

#[test]
fn user_traits_dispatch_statically() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(deftrait Show (show ((value (ref Self))) str))
(defstruct Point (x i64))
(defenum Shape (Circle i64) (Square i64))
(impl Show for Point
  (show ((value (ref Point))) str \"point\"))
(impl Show for Shape
  (show ((value (ref Shape))) str \"shape\"))
(defn print-two ((T Show)) ((a T) (b T)) unit
  (println (show (ref a)))
  (println (show (ref b))))
(defn main () unit
  (print-two (make Point (x 1)) (make Point (x 2)))
  (print-two (make Shape (Circle 1)) (make Shape (Square 2))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "point\npoint\nshape\nshape\n", "stdout: {}", stdout);
}

#[test]
fn user_traits_mutable_receivers_mutate() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(deftrait Counter
  (increment ((value (mutref Self))) unit)
  (current ((value (ref Self))) i64))
(defstruct Tally (count i64))
(impl Counter for Tally
  (increment ((value (mutref Tally))) unit
    (set! (field (deref value) count) (+ (field (deref value) count) 1)))
  (current ((value (ref Tally))) i64
    (field (deref value) count)))
(defn main () unit
  (let ((mut t Tally (make Tally (count 0))))
    (increment (mutref t))
    (increment (mutref t))
    (println (current (ref t)))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2\n");
}

#[test]
fn user_traits_cross_module_dispatch() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("measure.lust"),
        "(deftrait pub Measurable (measure ((value (ref Self))) i64))
(defstruct pub Stick (len i64))
(impl Measurable for Stick
  (measure ((value (ref Stick))) i64 (field (deref value) len)))
",
    );
    let main = temp.path().join("main.lust");
    write(
        &main,
        "(mod measure)
(defstruct Rope (length i64))
(impl measure/Measurable for Rope
  (measure ((value (ref Rope))) i64 (field (deref value) length)))
(defn main () unit
  (println (measure (ref (make measure/Stick (len 5)))))
  (println (measure (ref (make Rope (length 7))))))
",
    );
    let output = run_lust(&["run", main.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "5\n7\n");
}

#[test]
fn mcp_parity_covers_lib_check_cross_module_expand_run_io_and_annotations() {
    let temp = tempfile::tempdir().unwrap();
    let lib_file = temp.path().join("libmod.lust");
    write(&lib_file, "(defn pub add1 ((x i64)) i64 (+ x 1))\n");
    let macros_mod = temp.path().join("macs.lust");
    write(
        &macros_mod,
        "(defmacro pub twice (e) (quasiquote (+ (unquote e) (unquote e))))\n",
    );
    let main_file = temp.path().join("use_macs.lust");
    write(
        &main_file,
        "(mod macs)\n(defn main () unit (println (macs/twice 21)))\n",
    );
    let missing = temp.path().join("does_not_exist.lust");
    let logtool = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/logtool");

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let session = format!(
        concat!(
            "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"check\",\"arguments\":{{\"path\":\"{}\"}}}}}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"expand\",\"arguments\":{{\"path\":\"{}\"}}}}}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{{\"name\":\"run\",\"arguments\":{{\"path\":\"{}\",\"stdin\":\"INFO: a\\nERROR: b\\nINFO: c\\n\"}}}}}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{{\"name\":\"expand\",\"arguments\":{{\"path\":\"{}\"}}}}}}\n",
            "{{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{{\"name\":\"check\",\"arguments\":{{}}}}}}\n",
        ),
        lib_file.display(),
        main_file.display(),
        logtool.display(),
        missing.display(),
    );
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(session.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let responses: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(responses.len(), 6, "{responses:?}");

    // Every tool advertises annotations.readOnlyHint and annotations.destructiveHint.
    for tool in responses[0]["result"]["tools"].as_array().unwrap() {
        assert!(tool["annotations"]["readOnlyHint"].is_boolean(), "{tool}");
        assert!(
            tool["annotations"]["destructiveHint"].is_boolean(),
            "{tool}"
        );
    }
    // check on a library file without main succeeds (matches CLI).
    assert_eq!(responses[1]["result"]["isError"], false, "{}", responses[1]);
    assert_eq!(responses[1]["result"]["structuredContent"]["ok"], true);
    // expand resolves cross-module pub macros.
    let expanded = responses[2]["result"]["structuredContent"]["expanded"]
        .as_str()
        .unwrap();
    assert!(expanded.contains("(+ 21 21)"), "{expanded}");
    // run forwards stdin cleanly without touching the MCP transport.
    assert_eq!(responses[3]["result"]["isError"], false, "{}", responses[3]);
    assert_eq!(
        responses[3]["result"]["structuredContent"]["stdout"],
        "total: 3\nINFO: 2\nERROR: 1\n"
    );
    // missing file on expand reports LST0001 instead of silently succeeding.
    assert_eq!(responses[4]["result"]["isError"], true, "{}", responses[4]);
    assert_eq!(
        responses[4]["result"]["structuredContent"]["diagnostics"][0]["code"],
        "LST0001"
    );
    // missing path argument returns JSON-RPC Invalid params (-32602).
    assert_eq!(responses[5]["error"]["code"], -32602, "{}", responses[5]);
}

#[test]
fn audit_fixes_cover_lifetimes_macros_fix_assoc_and_mcp() {
    let temp = tempfile::tempdir().unwrap();

    // 1. match on explicitly-lifetime-annotated (str 'a) and (ref 'a Borrowed).
    let match_lt = temp.path().join("match_lt.lust");
    write(
        &match_lt,
        r#"(defenum (Borrowed 'a)
  (Text (str 'a))
  (Num (ref 'a i64)))

(defn classify ('a) ((s (str 'a)) (b (ref 'a (Borrowed 'a)))) i64
  (let ((a i64 (match s ("hi" 10) (_ 0)))
        (c i64 (match b ((Text t) (as (len (deref t)) i64)) ((Num n) (deref (deref n))))))
    (+ a c)))

(defn main () unit
  (let ((n i64 32)
        (b (Borrowed '_) (make (Borrowed '_) (Num (ref n)))))
    (println (classify "hi" (ref b)))))
"#,
    );
    let out = run_lust(&["run", match_lt.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["stdout"], "42\n");

    // 2. Ambiguous associated-type diagnostic argument order is corrected.
    let ambig = temp.path().join("ambig.lust");
    write(
        &ambig,
        r#"(deftrait A (type Item) (ga ((x (ref Self))) (assoc Self Item)))
(deftrait B (type Item) (gb ((x (ref Self))) (assoc Self Item)))
(defn f ((T A B)) ((x (ref T))) (assoc T Item) (ga x))
(defn main () unit pass)
"#,
    );
    let out = run_lust(&["check", ambig.to_str().unwrap(), "--json"], temp.path());
    assert!(!out.status.success());
    let json = json_stdout(&out);
    let diags = json["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["code"] == "LST2043"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("ambiguous associated type 'Item' on type parameter 'T'")),
        "{diags:?}"
    );

    // 3. Invalid impl associated type is caught in the frontend (LST2011).
    let bad_assoc_impl = temp.path().join("bad_assoc_impl.lust");
    write(
        &bad_assoc_impl,
        r#"(deftrait Holder (type Item) (get-item ((x (ref Self))) (assoc Self Item)))
(defstruct Boxed (v i64))
(impl Holder for Boxed
  (type Item NonExistent)
  (get-item ((x (ref Boxed))) NonExistent (field (deref x) v)))
(defn main () unit pass)
"#,
    );
    let out = run_lust(
        &[
            "check",
            bad_assoc_impl.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        temp.path(),
    );
    assert!(!out.status.success());
    let json = json_stdout(&out);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2011"),
        "{json}"
    );

    // 4. is_reserved_form blocks shadowing newer core/language forms.
    let shadow = temp.path().join("shadow.lust");
    write(
        &shadow,
        r#"(defmacro deftrait (x) (quasiquote (unquote x)))
(defmacro try (x) (quasiquote (unquote x)))
(defmacro thread-spawn (x) (quasiquote (unquote x)))
(defn main () unit pass)
"#,
    );
    let out = run_lust(&["check", shadow.to_str().unwrap(), "--json"], temp.path());
    assert!(!out.status.success());
    let json = json_stdout(&out);
    let lst4006_count = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "LST4006")
        .count();
    assert_eq!(lst4006_count, 3, "{json}");

    // 5. lust fix works on multi-file projects (resolves imports during verification).
    let proj = temp.path().join("fixproj");
    std::fs::create_dir_all(&proj).unwrap();
    write(
        &proj.join("helper.lust"),
        "(defn pub inc ((n i64)) i64 (+ n 1))\n",
    );
    let main_path = proj.join("main.lust");
    write(
        &main_path,
        "(mod helper)\n(defn main () unit\n  (let ((x i64 (helper/inc 1)))\n    (set! x 5)\n    (println x)))\n",
    );
    let fix_out = run_lust(&["fix", main_path.to_str().unwrap(), "--json"], temp.path());
    let fix_json = json_stdout(&fix_out);
    assert!(fix_out.status.success(), "{fix_json}");
    assert_eq!(fix_json["verificationOk"], true);
    assert!(
        std::fs::read_to_string(&main_path)
            .unwrap()
            .contains("(mut x i64 (helper/inc 1))")
    );

    // 6. inspect records impl-assoc-type reference targeting trait assoc type.
    let assoc_ref = temp.path().join("assoc_ref.lust");
    write(
        &assoc_ref,
        r#"(deftrait Container (type Item) (item ((x (ref Self))) (assoc Self Item)))
(defstruct IntBox (v i64))
(impl Container for IntBox (type Item i64) (item ((x (ref IntBox))) i64 (field (deref x) v)))
(defn main () unit pass)
"#,
    );
    let inspect_out = run_lust(
        &["inspect", assoc_ref.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let inspect_json = json_stdout(&inspect_out);
    assert!(inspect_out.status.success(), "{inspect_json}");
    assert!(
        inspect_json["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "impl-assoc-type" && r["target"] == "trait/Container/type/Item"),
        "{inspect_json}"
    );

    // 7. MCP exposes emit, build, and fix tools.
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let emit_target = temp.path().join("mcp_fix.lust");
    write(&emit_target, "(defn main () unit\n  ())\n");
    let session = format!(
        "{}\n{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"fix\",\"arguments\":{{\"path\":\"{}\",\"dryRun\":true}}}}}}\n{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"emit\",\"arguments\":{{\"path\":\"{}\"}}}}}}\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        emit_target.display(),
        match_lt.display(),
    );
    use std::io::Write as _;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(session.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let responses: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let names: Vec<&str> = responses[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in ["emit", "build", "fix"] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }
    assert_eq!(responses[1]["result"]["structuredContent"]["ok"], true);
    assert_eq!(
        responses[1]["result"]["structuredContent"]["repairedSource"],
        "(defn main () unit\n  pass)\n"
    );
    assert_eq!(responses[2]["result"]["structuredContent"]["ok"], true);
}

#[test]
fn frozen_protocol_contract_and_diagnostic_registry_hold() {
    let temp = tempfile::tempdir().unwrap();
    let guide_out = run_lust(&["guide", "--json"], temp.path());
    let guide = json_stdout(&guide_out);
    assert!(guide_out.status.success());
    assert_eq!(guide["schemaVersion"], 1);
    assert_eq!(guide["language"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(guide["agentContract"]["jsonEnvelope"]["frozen"], true);
    assert_eq!(guide["mcp"]["protocolVersion"], "2025-06-18");
    assert_eq!(guide["mcp"]["frozen"], true);
    let registry = guide["diagnosticRegistry"].as_object().unwrap();
    assert!(
        registry.len() >= 119,
        "unexpected registry size: {}",
        registry.len()
    );
    for code in [
        "LST0001", "LST1001", "LST2017", "LST2046", "LST3004", "LST4001", "LST5001", "LST6020",
        "LST7001", "LST8013",
    ] {
        assert!(
            registry.contains_key(code),
            "missing {code} in guide registry"
        );
    }

    // Verify logtool dogfood CLI in both stdin and parallel multi-file modes.
    let logtool = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/logtool");
    let check = run_lust(&["check", logtool.to_str().unwrap(), "--json"], temp.path());
    let check_json = json_stdout(&check);
    assert!(check.status.success(), "{check_json}");
    assert_eq!(check_json["schemaVersion"], 1);
    assert!(
        check_json["diagnostics"].as_array().unwrap().is_empty(),
        "{check_json}"
    );

    let stdin_run = run_lust_with_stdin(
        &["run", logtool.to_str().unwrap(), "--json"],
        temp.path(),
        "INFO: start\nWARN: slow\nINFO: ok\nERROR: fail\n",
    );
    let stdin_json = json_stdout(&stdin_run);
    assert!(stdin_run.status.success(), "{stdin_json}");
    assert_eq!(
        stdin_json["stdout"],
        "total: 4\nINFO: 2\nERROR: 1\nWARN: 1\n"
    );

    let log_a = temp.path().join("a.log");
    let log_b = temp.path().join("b.log");
    write(&log_a, "INFO: one\nERROR: two\n");
    write(&log_b, "INFO: three\nWARN: four\nERROR: five\n");
    let files_run = run_lust(
        &[
            "run",
            logtool.to_str().unwrap(),
            "--json",
            "--",
            log_a.to_str().unwrap(),
            log_b.to_str().unwrap(),
        ],
        temp.path(),
    );
    let files_json = json_stdout(&files_run);
    assert!(files_run.status.success(), "{files_json}");
    assert_eq!(
        files_json["stdout"],
        "total: 5\nERROR: 2\nINFO: 2\nWARN: 1\n"
    );
}

#[test]
fn run_program_handles_large_stdin_and_broken_pipe() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("big_pipe.lust");
    write(
        &source,
        r#"(defn main () unit
  ;; Build a >200KB payload to prove stdin writing does not deadlock against stdout.
  (let ((mut buf string (string "")))
    (for ((i i64) (range 0 20000))
      (push! buf 'a')
      (push! buf 'b')
      (push! buf 'c')
      (push! buf 'd')
      (push! buf 'e')
      (push! buf 'f')
      (push! buf 'g')
      (push! buf 'h')
      (push! buf 'i')
      (push! buf 'j')
      (push! buf '\n'))
    (match (run-program "cat" (vector string) buf)
      ((Ok out)
        (do
          (println (field out status))
          (println (len (field out stdout)))))
      ((Err e) (println e)))
    ;; Child exiting early closes stdin; BrokenPipe must not turn into an Err.
    (match (run-program "head" (vector string "-n" "1") buf)
      ((Ok out)
        (do
          (println (field out status))
          (println (trim (field out stdout)))))
      ((Err e) (println e)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["stdout"], "0\n220000\n0\nabcdefghij\n");
}

#[test]
fn manifest_hardening_and_reproducible_cache_invalidation() {
    let temp = tempfile::tempdir().unwrap();

    // Unsafe package name and escaping entry path are rejected with LST6020.
    let bad_dir = temp.path().join("bad");
    std::fs::create_dir_all(&bad_dir).unwrap();
    write(
        &bad_dir.join("lust.toml"),
        "[package]\nname = \"../escape\"\nentry = \"../outside.lust\"\n",
    );
    let out = run_lust(&["check", bad_dir.to_str().unwrap(), "--json"], temp.path());
    assert!(!out.status.success());
    let json = json_stdout(&out);
    let diags = json["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["code"] == "LST6020"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("invalid package name")),
        "{diags:?}"
    );
    assert!(
        diags.iter().any(|d| d["code"] == "LST6020"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("must be a relative path")),
        "{diags:?}"
    );

    // Deterministic emission across repeated runs with multiple traits.
    let multi_trait = temp.path().join("traits_det.lust");
    write(
        &multi_trait,
        r#"(deftrait Alpha (alpha ((x (ref Self))) i64))
(deftrait Beta (beta ((x (ref Self))) i64))
(deftrait Gamma (gamma ((x (ref Self))) i64))
(defstruct Num (v i64))
(impl Alpha for Num (alpha ((x (ref Num))) i64 (field (deref x) v)))
(impl Beta for Num (beta ((x (ref Num))) i64 (field (deref x) v)))
(impl Gamma for Num (gamma ((x (ref Num))) i64 (field (deref x) v)))
(defn main () unit
  (let ((n Num (make Num (v 1))))
    (println (+ (alpha (ref n)) (+ (beta (ref n)) (gamma (ref n)))))))
"#,
    );
    let first = run_lust(&["emit", multi_trait.to_str().unwrap()], temp.path());
    let second = run_lust(&["emit", multi_trait.to_str().unwrap()], temp.path());
    assert!(first.status.success() && second.status.success());
    assert_eq!(
        first.stdout, second.stdout,
        "emitted Rust must be byte-identical"
    );

    // Tampered cached binary triggers a clean rebuild instead of a false cache hit.
    let cache_dir = temp.path().join("cache");
    let bin = temp.path().join("det_bin");
    let build1 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .env("LUST_CACHE_DIR", &cache_dir)
        .args([
            "build",
            multi_trait.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
            "--json",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        build1.status.success(),
        "{}",
        String::from_utf8_lossy(&build1.stderr)
    );
    std::fs::write(&bin, b"corrupted").unwrap();
    let build2 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .env("LUST_CACHE_DIR", &cache_dir)
        .args([
            "build",
            multi_trait.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
            "--json",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        build2.status.success(),
        "{}",
        String::from_utf8_lossy(&build2.stderr)
    );
    let run = Command::new(&bin).output().unwrap();
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "3\n");
}

#[test]
fn rust_interop_calls_extern_crates_and_exports_libraries() {
    let temp = tempfile::tempdir().unwrap();

    // 1. Call an external Rust crate from Lust via [extern] + defextern.
    let rs_crate = temp.path().join("mymath.rs");
    let rlib = temp.path().join("libmymath.rlib");
    write(&rs_crate, "pub fn add(a: i64, b: i64) -> i64 { a + b }\n");
    let rc = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--crate-name=mymath",
            rs_crate.to_str().unwrap(),
            "-o",
            rlib.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rc.status.success(),
        "{}",
        String::from_utf8_lossy(&rc.stderr)
    );

    let app = temp.path().join("app");
    std::fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        &format!(
            "[package]\nname = \"interop-app\"\nentry = \"main.lust\"\n\n[extern]\nmymath = {{ rlib = \"{}\" }}\n",
            rlib.display()
        ),
    );
    write(
        &app.join("main.lust"),
        "(defextern my-add \"mymath::add\" ((a i64) (b i64)) i64)\n(defn main () unit\n  (println (my-add 20 22)))\n",
    );
    let out = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["stdout"], "42\n");

    // Rebuilding the extern crate invalidates the build cache via SHA-256.
    write(
        &rs_crate,
        "pub fn add(a: i64, b: i64) -> i64 { a + b + 100 }\n",
    );
    let rc2 = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--crate-name=mymath",
            rs_crate.to_str().unwrap(),
            "-o",
            rlib.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rc2.status.success(),
        "{}",
        String::from_utf8_lossy(&rc2.stderr)
    );
    let out2 = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let json2 = json_stdout(&out2);
    assert!(out2.status.success(), "{json2}");
    assert_eq!(json2["stdout"], "142\n");

    // 2. Export a Lust library with `lust build --lib` and call it from Rust.
    let lust_lib = temp.path().join("lustmath.lust");
    let lust_rlib = temp.path().join("liblustmath.rlib");
    write(
        &lust_lib,
        "(defstruct pub Point (x i64) (y i64))\n(defn pub double ((n i64)) i64 (* n 2))\n(defn pub sum-point ((p Point)) i64 (+ (field p x) (field p y)))\n",
    );
    let build = run_lust(
        &[
            "build",
            lust_lib.to_str().unwrap(),
            "--lib",
            "-o",
            lust_rlib.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let build_json = json_stdout(&build);
    assert!(build.status.success(), "{build_json}");
    assert_eq!(build_json["library"], true);

    let consumer_rs = temp.path().join("consumer.rs");
    let consumer_bin = temp.path().join("consumer");
    write(
        &consumer_rs,
        "fn main() {\n    let p = lustmath::Point { x: 10, y: 11 };\n    println!(\"{}\", lustmath::double(lustmath::sum_point(p)));\n}\n",
    );
    let link = Command::new("rustc")
        .args([
            "--edition=2024",
            consumer_rs.to_str().unwrap(),
            "--extern",
            &format!("lustmath={}", lust_rlib.display()),
            "-o",
            consumer_bin.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let exec = Command::new(&consumer_bin).output().unwrap();
    assert!(exec.status.success());
    assert_eq!(String::from_utf8_lossy(&exec.stdout), "42\n");
}

#[test]
fn macro_hygiene_prevents_capture_across_nested_and_cross_module_expansions() {
    let temp = tempfile::tempdir().unwrap();
    let helpers = temp.path().join("helpers.lust");
    let main = temp.path().join("main.lust");
    write(
        &helpers,
        r#"(defmacro pub swap-tmp (a b)
  (quasiquote
    (let ((tmp i64 (unquote a)))
      (set! (unquote a) (unquote b))
      (set! (unquote b) tmp))))
"#,
    );
    write(
        &main,
        r#"(mod helpers)

(defmacro with-local-sum (expr)
  (quasiquote
    (let ((acc i64 100))
      (+ acc (unquote expr)))))

(defn main () unit
  ;; Caller variable `tmp` must not be captured by helpers/swap-tmp.
  (let ((mut tmp i64 1)
        (mut other i64 2))
    (helpers/swap-tmp tmp other)
    (println tmp)
    (println other))
  ;; Nested macro with same binder name `acc` must not capture caller's `acc`.
  (let ((acc i64 7))
    (println (with-local-sum (with-local-sum acc))))
  ;; Prelude `expect` must not capture caller variable `err`.
  (let ((err string "context")
        (r (Result i64 string) (Ok 9)))
    (println (expect r err))))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(output.status.success(), "{json}");
    assert_eq!(json["stdout"], "2\n1\n207\n9\n");
}

#[test]
fn macro_provenance_stack_reports_full_nested_chain() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("stack.lust");
    write(
        &source,
        r#"(defmacro inner (x)
  (quasiquote (+ (unquote x) "oops")))

(defmacro outer (y)
  (quasiquote (inner (unquote y))))

(defn main () unit
  (println (outer 1)))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diag = &json["diagnostics"][0];
    assert_eq!(diag["expansion"]["macro"], "inner");
    let stack = diag["expansionStack"].as_array().unwrap();
    assert_eq!(stack.len(), 2, "{diag}");
    assert_eq!(stack[0]["macro"], "inner");
    assert_eq!(stack[1]["macro"], "outer");

    let human = run_lust(&["check", source.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(
        stderr.contains("in expansion of macro 'inner'")
            && stderr.contains("in expansion of macro 'outer'"),
        "{stderr}"
    );
}

#[test]
fn lust_fix_applies_verified_behavior_preserving_repairs() {
    let temp = tempfile::tempdir().unwrap();

    // 1. Empty list () -> pass (mechanical).
    let empty = temp.path().join("empty.lust");
    write(&empty, "(defn main () unit\n  ())\n");
    let out = run_lust(&["fix", empty.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["verificationOk"], true);
    assert_eq!(
        std::fs::read_to_string(&empty).unwrap(),
        "(defn main () unit\n  pass)\n"
    );

    // 2. Missing mut on immutable let binding (behavior-preserving).
    let missing_mut = temp.path().join("missing_mut.lust");
    write(
        &missing_mut,
        "(defn main () unit\n  (let ((x i64 1))\n    (set! x 2)\n    (println x)))\n",
    );
    let out = run_lust(
        &["fix", missing_mut.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["verificationOk"], true);
    assert_eq!(
        std::fs::read_to_string(&missing_mut).unwrap(),
        "(defn main () unit\n  (let ((mut x i64 1))\n    (set! x 2)\n    (println x)))\n"
    );

    // 3. Unused variable prefix with `_` (behavior-preserving).
    let unused_var = temp.path().join("unused_var.lust");
    write(
        &unused_var,
        "(defn main () unit\n  (let ((unused-x i64 1))\n    pass))\n",
    );
    let out = run_lust(
        &["fix", unused_var.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["verificationOk"], true);
    assert!(json["diagnostics"].as_array().unwrap().is_empty(), "{json}");
    assert!(
        std::fs::read_to_string(&unused_var)
            .unwrap()
            .contains("_unused-x")
    );

    // 4. Redundant `mut` removal preserving opening paren (behavior-preserving).
    let unused_mut = temp.path().join("unused_mut.lust");
    write(
        &unused_mut,
        "(defn main () unit\n  (let ((mut x i64 1))\n    (println x)))\n",
    );
    let out = run_lust(
        &["fix", unused_mut.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&out);
    assert!(out.status.success(), "{json}");
    assert_eq!(json["verificationOk"], true);
    assert!(json["diagnostics"].as_array().unwrap().is_empty(), "{json}");
    assert_eq!(
        std::fs::read_to_string(&unused_mut).unwrap(),
        "(defn main () unit\n  (let ((x i64 1))\n    (println x)))\n"
    );
}

#[test]
fn explicit_lifetimes_unblock_borrowed_structs_enums_and_validate_scopes() {
    let temp = tempfile::tempdir().unwrap();
    let views_mod = temp.path().join("views.lust");
    let main = temp.path().join("main.lust");
    write(
        &views_mod,
        r#"(defstruct pub (View 'a)
  (text (str 'a))
  (count (ref 'a i64)))

(defn pub make-view ('a) ((s (str 'a)) (n (ref 'a i64))) (View 'a)
  (make (View 'a) (text s) (count n)))
"#,
    );
    write(
        &main,
        r#"(mod views)

(defstruct (PairView 'a 'b)
  (left (str 'a))
  (right (str 'b)))

(defstruct (Slice 'a T)
  (item (ref 'a T))
  (tag (str 'a)))

(defstruct (MutSlot 'a)
  (slot (mutref 'a i64)))

(defenum (Borrowed 'a)
  (Text (str 'a))
  (Num (ref 'a i64))
  (Empty))

(defn pick ('a) ((a (str 'a)) (b (str 'a)) (left bool)) (str 'a)
  (if left a b))

(defn first-only ('a 'b) ((p (PairView 'a 'b))) (str 'a)
  (field p left))

(defn read-borrowed ('a) ((b (Borrowed 'a))) i64
  (match b
    ((Text s) (as (len s) i64))
    ((Num n) (deref n))
    ((Empty) 0)))

(defn bump-slot ('a) ((m (MutSlot 'a))) unit
  (set! (deref (field m slot)) (+ (deref (field m slot)) 10)))

(defn main () unit
  (let ((n i64 32)
        (owned string (string "hello"))
        (ch char 'a'))
    (println ch)
    (let ((v (views/View '_) (views/make-view (ref owned) (ref n))))
      (println (field v text))
      (println (+ (deref (field v count)) 10)))
    (let ((sl (Slice '_ i64) (make (Slice '_ i64) (item (ref n)) (tag (ref owned)))))
      (println (deref (field sl item)))
      (println (field sl tag)))
    (let ((b (Borrowed '_) (make (Borrowed '_) (Text (ref owned)))))
      (println (read-borrowed b)))
    (let ((p (PairView '_ 'static) (make (PairView '_ 'static) (left (ref owned)) (right "const"))))
      (println (first-only (clone p)))
      (println (field p right)))
    (let ((mut mval i64 5))
      (let ((ms (MutSlot '_) (make (MutSlot '_) (slot (mutref mval)))))
        (bump-slot ms))
      (println mval))
    (println (pick (ref owned) "fallback" true))))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(output.status.success(), "{json}");
    assert_eq!(
        json["stdout"],
        "a\nhello\n42\n32\nhello\n5\nhello\nconst\n15\nhello\n"
    );

    // MutSlot holds &'a mut i64, which is not Clone, so derives must drop.
    let emitted = run_lust(&["emit", main.to_str().unwrap()], temp.path());
    let code = String::from_utf8_lossy(&emitted.stdout);
    let pos = code.find("pub(crate) struct MutSlot").unwrap();
    assert!(!code[..pos].trim_end().ends_with(']'), "{code}");

    // Dangling borrowed struct return is caught by rustc E0515.
    let dangling = temp.path().join("dangling.lust");
    write(
        &dangling,
        r#"(defstruct (View 'a) (text (str 'a)))
(defn bad ('a) () (View 'a)
  (let ((local string (string "temp")))
    (make (View 'a) (text (ref local)))))
(defn main () unit pass)
"#,
    );
    let output = run_lust(
        &["check", dangling.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["backendCode"] == "E0515"),
        "{json}"
    );

    // Frontend validation for unannotated refs, undeclared/unused/ordered/
    // invalid/duplicate lifetimes, and missing lifetime args on use.
    let bad = temp.path().join("bad_lt.lust");
    write(
        &bad,
        r#"(defstruct Unannotated (r (ref i64)))
(defstruct (Undeclared 'a) (r (ref 'b i64)))
(defstruct (Unused 'a) (x i64))
(defstruct (WrongOrder T 'a) (r (ref 'a T)))
(defstruct (BadName 'static) (x i64))
(defstruct (Dup 'a 'a) (r (ref 'a i64)))
(defstruct (NeedsLt 'a) (s (str 'a)))
(defn use-bare ((v NeedsLt)) unit pass)
(defn main () unit pass)
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diags = json["diagnostics"].as_array().unwrap();
    let has = |code: &str, needle: &str| {
        diags
            .iter()
            .any(|d| d["code"] == code && d["message"].as_str().unwrap_or("").contains(needle))
    };
    assert!(has("LST2017", "unannotated references"), "{diags:?}");
    assert!(has("LST2046", "undeclared lifetime"), "{diags:?}");
    assert!(
        has("LST2023", "lifetime parameter ''a' is not used"),
        "{diags:?}"
    );
    assert!(has("LST2046", "must precede type parameters"), "{diags:?}");
    assert!(
        has("LST2046", "invalid lifetime parameter name"),
        "{diags:?}"
    );
    assert!(has("LST2020", "duplicate lifetime parameter"), "{diags:?}");
    assert!(has("LST2046", "requires 1 lifetime argument"), "{diags:?}");

    let bad_char = temp.path().join("bad_char.lust");
    write(
        &bad_char,
        "(defn main () unit\n  (let ((c char 'ab')) pass))\n",
    );
    let output = run_lust(
        &["check", bad_char.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST1009"),
        "{json}"
    );
}

#[test]
fn user_traits_associated_types_project_disambiguate_and_diagnose() {
    let temp = tempfile::tempdir().unwrap();
    let traits_mod = temp.path().join("containers.lust");
    let main = temp.path().join("main.lust");
    write(
        &traits_mod,
        r#"(deftrait pub Container
  (type Item)
  (get-item ((c (ref Self))) (assoc Self Item))
  (pair-with ((c (ref Self)) (x (assoc Self Item))) (Pair (assoc Self Item) (assoc Self Item))
    (make (Pair (assoc Self Item) (assoc Self Item)) (first (get-item c)) (second x))))
"#,
    );
    write(
        &main,
        r#"(mod containers)

(deftrait Labelled
  (type Output)
  (label ((x (ref Self))) (assoc Self Output)))

(deftrait Tagged
  (type Output)
  (tag ((x (ref Self))) (assoc Self Output)))

(deftrait RefHolder
  (type Target)
  (borrow ((x (ref Self))) (ref (assoc Self Target))))

(defstruct IntBox
  (value i64))

(defstruct WordBox
  (word string))

(impl containers/Container for IntBox
  (type Item i64)
  (get-item ((c (ref IntBox))) i64
    (field (deref c) value)))

(impl containers/Container for WordBox
  (type Item string)
  (get-item ((c (ref WordBox))) (assoc Self Item)
    (clone (field (deref c) word))))

(impl Labelled for IntBox
  (type Output str)
  (label ((_x (ref IntBox))) str "labelled"))

(impl Tagged for IntBox
  (type Output i64)
  (tag ((x (ref IntBox))) i64 (field (deref x) value)))

(impl RefHolder for IntBox
  (type Target i64)
  (borrow ((x (ref IntBox))) (ref i64) (ref (field (deref x) value))))

(defn extract ((T containers/Container)) ((c (ref T))) (assoc T Item)
  (containers/get-item c))

(defn extract-or ((T containers/Container)) ((c (ref T)) (fallback (assoc T Item))) (assoc T Item)
  (let ((x (assoc T Item) (containers/get-item c)))
    (if true x fallback)))

(defn both ((T Labelled Tagged)) ((x (ref T))) (Pair (assoc T Labelled Output) (assoc T Tagged Output))
  (make (Pair (assoc T Labelled Output) (assoc T Tagged Output))
    (first (label x))
    (second (tag x))))

(defn main () unit
  (let ((ib IntBox (make IntBox (value 41)))
        (wb WordBox (make WordBox (word "hello"))))
    (println (+ (containers/get-item (ref ib)) 1))
    (println (extract (ref ib)))
    (println (extract (ref wb)))
    (println (extract-or (ref ib) 99))
    (let ((p (Pair i64 i64) (containers/pair-with (ref ib) 7)))
      (println (field p first))
      (println (field p second)))
    (let ((b (Pair str i64) (both (ref ib))))
      (println (field b first))
      (println (field b second)))
    (println (deref (borrow (ref ib))))))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(output.status.success(), "{json}");
    assert_eq!(
        json["stdout"],
        "42\n41\nhello\n41\n41\n7\nlabelled\n41\n41\n"
    );

    let inspect = run_lust(
        &["inspect", traits_mod.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let inspect_json = json_stdout(&inspect);
    assert!(inspect.status.success(), "{inspect_json}");
    assert!(
        inspect_json["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|def| def["kind"] == "trait-assoc-type" && def["name"] == "Item"),
        "{inspect_json}"
    );

    let bad = temp.path().join("bad_assoc.lust");
    write(
        &bad,
        r#"(deftrait A
  (type Item)
  (get-a ((x (ref Self))) (assoc Self Item)))

(deftrait B
  (type Item)
  (get-b ((x (ref Self))) (assoc Self Item)))

(defstruct S (n i64))

(impl A for S
  (get-a ((x (ref S))) i64 (field (deref x) n)))

(impl B for S
  (type Item i64)
  (type Extra i64)
  (type Item i64)
  (get-b ((x (ref S))) i64 (field (deref x) n)))

(defn missing-bound (T) ((x (ref T))) (assoc T Item)
  (get-a x))

(defn ambiguous ((T A B)) ((x (ref T))) (assoc T Item)
  (get-a x))

(defn main () unit pass)
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diags = json["diagnostics"].as_array().unwrap();
    let has = |code: &str, needle: &str| {
        diags
            .iter()
            .any(|d| d["code"] == code && d["message"].as_str().unwrap_or("").contains(needle))
    };
    assert!(
        has("LST2039", "missing associated type 'Item'"),
        "{diags:?}"
    );
    assert!(has("LST2040", "not declared in trait 'B'"), "{diags:?}");
    assert!(
        has("LST2040", "duplicate associated type 'Item'"),
        "{diags:?}"
    );
    assert!(
        has("LST2043", "no trait bound declaring associated type"),
        "{diags:?}"
    );
    assert!(has("LST2043", "ambiguous associated type"), "{diags:?}");
}

#[test]
fn user_traits_default_methods_inherit_override_and_diagnose() {
    let temp = tempfile::tempdir().unwrap();
    let shapes = temp.path().join("shapes.lust");
    let main = temp.path().join("main.lust");
    write(
        &shapes,
        r#"(deftrait pub Measurable
  (area ((value (ref Self))) i64)
  (is-large ((value (ref Self))) bool
    (> (area value) 10))
  (label ((value (ref Self))) string
    (if (is-large value)
      "large"
      "small")))
"#,
    );
    write(
        &main,
        r#"(mod shapes)

(defstruct Tile (a i64))
(defstruct Plaza (a i64))

(impl shapes/Measurable for Tile
  (area ((value (ref Tile))) i64
    (field (deref value) a)))

(impl shapes/Measurable for Plaza
  (area ((value (ref Plaza))) i64
    (field (deref value) a))
  (label ((value (ref Plaza))) string
    "plaza"))

(deftrait AllDefault
  (tag ((value (ref Self))) string "default-tag"))

(defstruct Plain (v i64))
(impl AllDefault for Plain)

(defn describe ((T shapes/Measurable)) ((item (ref T))) string
  (label item))

(defn main () unit
  (let ((t Tile (make Tile (a 4)))
        (b Tile (make Tile (a 20)))
        (p Plaza (make Plaza (a 25)))
        (pl Plain (make Plain (v 0))))
    (println (is-large (ref t)))
    (println (is-large (ref b)))
    (println (describe (ref t)))
    (println (describe (ref b)))
    (println (describe (ref p)))
    (println (tag (ref pl)))))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "false\ntrue\nsmall\nlarge\nplaza\ndefault-tag\n"
    );

    // Default body type mismatch is a frontend LST3004; omitting a required
    // method still reports LST2039.
    let bad = temp.path().join("bad_default.lust");
    write(
        &bad,
        r#"(deftrait Bad
  (size ((value (ref Self))) i64)
  (broken ((value (ref Self))) bool
    (size value)))
(defstruct Boxed (n i64))
(impl Bad for Boxed)
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["code"] == "LST3004"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("default trait method")),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d["code"] == "LST2039"
                && d["message"].as_str().unwrap_or("").contains("size")),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
}

#[test]
fn trait_method_rename_rewrites_trait_impl_and_calls() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(deftrait Show (show ((value (ref Self))) str))
(defstruct Point (x i64))
(impl Show for Point
  (show ((value (ref Point))) str \"pt\"))
(defn main () unit
  (println (show (ref (make Point (x 1))))))
",
    );
    let format = run_lust(&["fmt", source.to_str().unwrap(), "--write"], temp.path());
    assert!(format.status.success());
    let patch = run_lust(&["patch", source.to_str().unwrap(), "--json"], temp.path());
    // patch reads the transaction on stdin — use a shell-free spawn with input
    use std::io::Write as _;
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["patch", source.to_str().unwrap(), "--json"])
        .current_dir(temp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("patch spawns");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(br#"{"schemaVersion": 1, "operations": [{"op": "rename", "id": "trait/Show/method/show", "newName": "render"}]}"#)
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let json = json_stdout(&output);
    assert!(json["ok"].as_bool().unwrap(), "json: {}", json);
    let text = fs::read_to_string(&source).unwrap();
    assert!(text.contains("(render ((value (ref Self)))"), "{}", text);
    assert!(text.contains("(render ((value (ref Point)))"), "{}", text);
    assert!(text.contains("(render (ref (make Point"), "{}", text);
    assert!(!text.contains("show"), "{}", text);
    drop(patch);
    let run = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        run.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn missing_impl_is_a_frontend_error() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(deftrait Show (show ((value (ref Self))) str))
(defstruct Point (x i64))
(defn main () unit
  (println (show (ref (make Point (x 1))))))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST2042"),
        "json: {}",
        json
    );
}

#[test]
fn pop_removes_and_returns_last_elements() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(defn main () unit
  (let ((mut xs (vec i64) (vector i64 1 2 3)))
    (println (pop! xs))
    (println (len xs))
    (push! xs 9)
    (println (pop! xs))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "3\n2\n9\n");
}

#[test]
fn pop_through_shared_reference_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(defn main () unit
  (let ((mut xs (vec i64) (vector i64 1)))
    (let ((r (ref (vec i64)) (ref xs)))
      (println (pop! (deref r))))))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        !json["ok"].as_bool().unwrap(),
        "shared-reference pop should be rejected: {}",
        json
    );
}

#[test]
fn integer_indices_coerce_to_usize() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(defn main () unit
  (let ((xs (vec i64) (vector i64 10 20 30))
        (i i64 1))
    (println (at xs i))
    (println (at xs (+ i 1)))
    (println (at xs 0))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "20\n30\n10\n");
}

#[test]
fn str_coerces_into_string_positions() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("t.lust");
    write(
        &source,
        "(defn takes-string ((s string)) unit (println s))
(defn main () unit
  (takes-string \"coerced\")
  (println (if true (fmt \"a{}b\" 1) \"plain\"))
  (let ((owned string \"literal\"))
    (println owned))
  (println (= (fmt \"x{}\" 1) \"x1\")))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "coerced\na1b\nliteral\ntrue\n"
    );
}

#[test]
fn borrowed_str_accepts_literals_and_explicit_string_borrows() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("borrow.lust");
    write(
        &source,
        r#"(defn length-of ((s str)) usize
  (len s))

(defn echo ((s str)) str
  s)

(defn main () unit
  (let ((owned string (string "abc"))
        (mut mutable string (string "xy")))
    (println (length-of "lit"))
    (println (length-of (ref owned)))
    (println (echo (ref owned)))
    (println (length-of (mutref mutable)))
    ;; the borrows end at the call boundary; both owners remain usable
    (println owned)
    (println mutable)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "3\n3\nabc\n2\nabc\nxy\n");
}

#[test]
fn borrowed_str_flows_through_returns_branches_vectors_and_fields() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("flow.lust");
    write(
        &source,
        r#"(defstruct Handler
  (name string))

(defn describe ((h (ref Handler))) str
  (ref (field h name)))

(defn choose ((a str) (b str) (flag bool)) str
  (if flag a b))

(defn choose-match ((owned (mutref string)) (flag bool)) str
  (match flag
    (true owned)
    (false "fallback")))

(defn main () unit
  (let ((mut owned string (string "abc"))
        (h Handler (make Handler (name (string "handler")))))
    (let ((x str (ref owned)))
      (println x))
    (println (describe (ref h)))
    (println (choose (ref owned) "lit" true))
    (println (choose (ref owned) "lit" false))
    (println (len (vector str (ref owned) "lit")))
    (println (choose-match (mutref owned) true))
    (println (choose-match (mutref owned) false))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "abc\nhandler\nabc\nlit\n2\nabc\nfallback\n");
}

#[test]
fn owned_string_does_not_coerce_into_str_directly() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badborrow.lust");
    write(
        &source,
        r#"(defn length-of ((s str)) usize
  (len s))

(defn main () unit
  (let ((owned string (string "abc")))
    (println (length-of owned))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let mismatch = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3004")
        .expect("frontend mismatch diagnostic");
    assert_eq!(mismatch["expected"], "str");
    assert_eq!(mismatch["actual"], "string");
}

#[test]
fn borrowed_str_works_through_closures_and_generic_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("higher.lust");
    write(
        &source,
        r#"(defstruct (Pair2 A B)
  (first A)
  (second B))

(defn apply ((f (fn (str) usize)) (s str)) usize
  (f s))

(defn make-len () (fn (str) usize)
  (fn ((s str)) (len s)))

(defn second-of ((pair (Pair2 i64 str))) str
  (field pair second))

(defn make-pair ((s str)) (Pair2 i64 str)
  (make (Pair2 i64 str) (first 1) (second s)))

(defn main () unit
  (let ((owned string (string "abc")))
    (println (apply (fn ((x str)) (len x)) "lit"))
    (println (apply (fn ((x str)) (len x)) (ref owned)))
    (println ((make-len) (ref owned)))
    (println (second-of (make-pair (ref owned))))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "3\n3\n3\nabc\n");
}

#[test]
fn environment_lookup_apis_accept_borrowed_str_names() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("env.lust");
    write(
        &source,
        r#"(defstruct Binding
  (name string)
  (value i64))

(defstruct Env
  (bindings (vec Binding)))

(defn env-new () Env
  (make Env (bindings (vector Binding))))

(defn env-push ((env (mutref Env)) (name string) (value i64)) unit
  (push! (field env bindings) (make Binding (name name) (value value))))

(defn env-lookup ((env (ref Env)) (name str)) (Result i64 string)
  (let ((mut i usize (len (field env bindings))))
    (while (> i 0)
      (set! i (- i 1))
      (when (= (field (at-ref (field env bindings) i) name) name)
        (return (make (Result i64 string)
          (Ok (field (at-ref (field env bindings) i) value))))))
    (make (Result i64 string) (Err (fmt "unbound variable: {}" name)))))

(defn env-set ((env (mutref Env)) (name str) (value i64)) (Result unit string)
  (let ((mut i usize (len (field env bindings))))
    (while (> i 0)
      (set! i (- i 1))
      (when (= (field (at-ref (field env bindings) i) name) name)
        (set! (field (at (field env bindings) i) value) value)
        (return (make (Result unit string) (Ok pass)))))
    (make (Result unit string) (Err (fmt "unbound variable: {}" name)))))

(defn env-pop-to ((env (mutref Env)) (len-before usize)) unit
  (while (> (len (field env bindings)) len-before)
    (let ((_ Binding (pop! (field env bindings))))
      pass)))

(defn main () unit
  (let ((mut env Env (env-new)))
    (let ((x string (string "x")))
      (env-push (mutref env) (clone x) 1)
      (env-push (mutref env) (clone x) 2)
      (println (env-lookup (ref env) "x"))
      (println (env-set (mutref env) (ref x) 7))
      (println (env-lookup (ref env) "x"))
      (env-pop-to (mutref env) 1)
      (println (env-lookup (ref env) (ref x)))
      (println (env-lookup (ref env) "missing")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "Ok(2)\nOk(())\nOk(7)\nOk(1)\nErr(\"unbound variable: missing\")\n"
    );
}

#[test]
fn borrowed_str_vector_elements_flow_out_without_cloning() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("vecborrow.lust");
    write(
        &source,
        r#"(defn first-or-empty ((xs (ref (vec str)))) str
  (if (> (len xs) 0) (at-ref xs 0) ""))

(defn main () unit
  (let ((owned string (string "owned")))
    (let ((xs (vec str) (vector str (ref owned) "literal")))
      (println (first-or-empty (ref xs)))
      (println (len xs))
      (println owned))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(json["stdout"], "owned\n2\nowned\n");
}

#[test]
fn closure_str_lifetimes_are_higher_ranked_and_boxable() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("closurelifetimes.lust");
    write(
        &source,
        r#"(defstruct Handler
  (callback (fn (str) str)))

(defn use-zero ((f (fn () str))) str
  (f))

(defn use-two ((f (fn (str str) str)) (a str) (b str)) str
  (f a b))

(defn use-nested ((f (fn (str) (fn (str) str))) (x str)) str
  ((f x) "inner"))

(defn main () unit
  (println (use-zero (fn () "static")))
  (println (use-two (fn ((a str) (b str)) (if (> (len a) (len b)) a b)) "a" "bbb"))
  (let ((h Handler (make Handler (callback (fn ((s str)) s)))))
    (println ((field h callback) "abc")))
  (println (use-nested (fn ((_ignored str)) (fn ((inner str)) inner)) "outer"))
  (let ((mut ops (vec (fn (str) str)) (vector (fn (str) str))))
    (push! ops (fn ((s str)) s))
    (set! (at ops 0) (fn ((_s str)) "assigned"))
    (println ((at-ref ops 0) "xyz"))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(json["stdout"], "static\nbbb\nabc\ninner\nassigned\n");
}

#[test]
fn borrowed_str_closure_boxing_works_across_modules() {
    let temp = tempfile::tempdir().unwrap();
    let main = temp.path().join("main.lust");
    let helper = temp.path().join("helper.lust");
    write(
        &helper,
        r#"(defstruct pub Handler
  (callback (fn (str) str)))

(defn pub run-callback ((s str)) str
  (let ((h Handler (make Handler (callback (fn ((x str)) x)))))
    ((field h callback) s)))
"#,
    );
    write(
        &main,
        r#"(mod helper)

(defn main () unit
  (println (helper/run-callback "abc")))
"#,
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(json["stdout"], "abc\n");
}

#[test]
fn generic_hrtb_closure_boxing_uses_generated_helpers() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("genericbox.lust");
    write(
        &source,
        r#"(defn make-op (F) ((_x F)) (vec (fn (str F) str))
  (let ((mut ops (vec (fn (str F) str)) (vector (fn (str F) str))))
    (push! ops (fn ((s str) (_x F)) s))
    ops))

(defn main () unit
  (let ((ops (vec (fn (str string) str)) (make-op (string "unused"))))
    (println ((at-ref ops 0) "chosen" (string "input")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(json["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(
        json["stdout"],
        "chosen
"
    );
}

#[test]
fn trait_methods_can_return_borrowed_str() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("traitborrow.lust");
    write(
        &source,
        r#"(defstruct Label
  (text string))

(deftrait Name
  (name-of ((value (ref Self))) str))

(impl Name for Label
  (name-of ((value (ref Label))) str
    (ref (field value text))))

(defn main () unit
  (let ((x Label (make Label (text (string "abc")))))
    (println (name-of (ref x)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "abc\n");
}

#[test]
fn borrowed_str_cannot_escape_its_owner() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("escape.lust");
    write(
        &source,
        r#"(defn bad ((_s str)) str
  (let ((owned string (string "local")))
    (ref owned)))

(defn main () unit
  (println (bad "x")))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["backendCode"] == "E0515"),
        "{diagnostics:?}"
    );
}

#[test]
fn reference_returns_use_one_conservative_implicit_lifetime() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("refreturn.lust");
    write(
        &source,
        r#"(defn choose-ref ((a (ref i64)) (b (ref i64)) (flag bool)) (ref i64)
  (if flag a b))

(defn main () unit
  (let ((x i64 1) (y i64 2))
    (println (deref (choose-ref (ref x) (ref y) true)))
    (println (deref (choose-ref (ref x) (ref y) false)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "1\n2\n");
}

#[test]
fn vm_interpreter_computes_recursive_fibonacci() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("vm.lust");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/vm.lust"),
        &source,
    )
    .unwrap();
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[lines.len() - 2], "55", "fib(10) result");
    assert_eq!(lines[lines.len() - 1], "1832", "step count");
}

#[test]
fn string_operations_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("strings.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (uppercase "hello"))
  (println (lowercase "SHOUT"))
  (println (trim "  pad  "))
  (println (split "a,b,c" ","))
  (println (join (vector string "x" "y") "-"))
  (println (replace "aaa" "a" "b"))
  (println (contains "hello world" "world"))
  (println (starts-with "pre-x" "pre"))
  (println (ends-with "x-post" "post"))
  ;; owned receivers are never consumed: reuse after each operation
  (let ((text string (string "reuse")))
    (println (uppercase text))
    (println (contains text "use"))
    (println text)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "HELLO\nshout\npad\n[\"a\", \"b\", \"c\"]\nx-y\nbbb\ntrue\ntrue\ntrue\nREUSE\ntrue\nreuse\n"
    );
}

#[test]
fn file_io_roundtrip_and_predicates() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("io.lust");
    let target = temp.path().join("out.txt");
    let program = r#"(defn main () unit
  (let ((path string (string "TARGET")))
    (let ((_ unit (expect (write-file path "file contents") "write failed")))
      pass)
    (println (expect (read-file path) "read failed"))
    (println (= path "TARGET"))
    (println (file-exists? path))
    (println (file-exists? "missing-no-such-file.txt"))))"#
        .replace("TARGET", &target.display().to_string());
    write(&source, &program);
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "file contents\ntrue\ntrue\nfalse\n");
}

#[test]
fn missing_file_returns_err_with_path_and_os_error() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("missing.lust");
    write(
        &source,
        "(defn main () unit
  (match (read-file \"definitely-missing.txt\")
    ((Ok text) (println text))
    ((Err err) (println err))))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["exitCode"], 0);
    assert_eq!(json["stderr"], "");
    let stdout = json["stdout"].as_str().unwrap();
    assert!(
        stdout.contains("read-file 'definitely-missing.txt'"),
        "error names the path: {}",
        stdout
    );
    assert!(
        stdout.contains("No such file or directory"),
        "error carries the os error: {}",
        stdout
    );
}

#[test]
fn program_args_forward_after_double_dash() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("args.lust");
    write(
        &source,
        "(defn main () unit
  (println (len (args)))
  (println (at-ref (args) 1)))
",
    );
    let output = run_lust(
        &[
            "run",
            source.to_str().unwrap(),
            "--json",
            "--",
            "first",
            "second",
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "3\nfirst\n");
}

#[test]
fn exit_code_propagates_and_halts() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("exit.lust");
    write(
        &source,
        "(defn main () unit
  (println \"before\")
  (exit 3)
  (println \"after\"))
",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    assert_eq!(output.status.code(), Some(3));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("before"));
    assert!(!stdout.contains("after"));
}

#[test]
fn swap_reorders_noncopy_elements() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("swap.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((mut words (vec string) (vector string "one" "two" "three")))
    (swap! words 0 2)
    (println words)))"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "[\"three\", \"two\", \"one\"]\n");
}

#[test]
fn swap_through_shared_reference_refused() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badswap.lust");
    write(
        &source,
        r#"(defn inspect ((v (ref (vec i64)))) unit
  (swap! v 0 1))

(defn main () unit
  (println "x"))"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["message"]
            .as_str()
            .unwrap_or("")
            .contains("shared vector reference")),
        "shared-ref swap refused: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
}

#[test]
fn comparisons_peel_references() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("cmp.lust");
    write(
        &source,
        r#"(defn contains-value ((T PartialEq)) ((items (vec T)) (target T)) bool
  (let ((mut found bool false) (mut i i64 0))
    (while (< i (as (len items) i64))
      (when (= (at-ref items i) target)
        (set! found true))
      (set! i (+ i 1)))
    found))

(defn main () unit
  (println (contains-value (vector i64 3 1 4) 1))
  (println (contains-value (vector string "x" "y") (string "y")))
  (let ((v (vec string) (vector string "a" "b")))
    (println (= (at-ref v 0) (at-ref v 1)))
    (println (< (at-ref v 0) (at-ref v 1))))
  (let ((n i64 5))
    (println (= (ref n) 5))))"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "true\ntrue\nfalse\ntrue\ntrue\n");
}

#[test]
fn wordfreq_counts_a_fixture_correctly() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("input.txt");
    write(&fixture, "the quick brown fox\nthe fox\nthe end\n");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/wordfreq.lust");
    let output = run_lust(
        &[
            "run",
            example.to_str().unwrap(),
            "--json",
            "--",
            fixture.to_str().unwrap(),
        ],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = json["stdout"].as_str().unwrap();
    assert!(
        stdout.contains("3 the"),
        "the x3 leads the output: {}",
        stdout
    );
    assert!(stdout.contains("2 fox"), "fox x2 present: {}", stdout);
}

#[test]
fn string_op_type_errors_are_precise() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badop.lust");
    write(
        &source,
        "(defn main () unit
  (println (trim 5)))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["message"]
            .as_str()
            .unwrap_or("")
            .contains("requires string operands")),
        "type error precise: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
}

#[test]
fn range_loops_cover_the_iteration_matrix() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("range.lust");
    write(
        &source,
        r#"(defn main () unit
  ;; literal bounds count in i64 by default
  (for ((i i64) (range 0 3))
    (println i))
  ;; usize loop variables index directly — no conversion ceremony
  (let ((words (vec string) (vector string "a" "b")))
    (for ((i usize) (range 0 (len words)))
      (println (at-ref words i))))
  ;; negative bounds count upward through zero
  (for ((i i64) (range -2 1))
    (println i))
  ;; empty and descending ranges yield nothing — Rust semantics
  (for ((i i64) (range 5 0))
    (println "unreached"))
  ;; break and continue work inside range loops
  (for ((i i64) (range 0 10))
    (when (= i 1) (continue))
    (when (= i 3) (break))
    (println i)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "0\n1\n2\na\nb\n-2\n-1\n0\n0\n2\n");
}
