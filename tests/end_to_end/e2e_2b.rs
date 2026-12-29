use super::*;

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
