use super::*;

#[test]
fn range_rejects_non_integer_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badrange.lust");
    write(
        &source,
        "(defn main () unit
  (for ((i i64) (range 0 \"five\"))
    (println i)))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["message"]
            .as_str()
            .unwrap_or("")
            .contains("range requires integer bounds")),
        "non-integer bounds refused: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
}

#[test]
fn range_loops_are_zero_cost_counting() {
    // The partition loop shape from wordfreq: mutation of state separate
    // from the counter, dynamic bounds from parameters.
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("counting.lust");
    write(
        &source,
        r#"(defn count-evens ((lo i64) (hi i64)) i64
  (let ((mut n i64 0))
    (for ((i i64) (range lo hi))
      (when (= (% i 2) 0)
        (set! n (+ n 1))))
    n))

(defn main () unit
  (println (count-evens 0 10))
  (println (count-evens -5 5)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "5\n5\n");
}

#[test]
fn float_ranges_are_refused_in_the_frontend() {
    // Rust ranges iterate only over Step types; floats must not leak to a
    // backend trait error.
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("floatrange.lust");
    write(
        &source,
        "(defn main () unit
  (for ((x f64) (range 0.0 3.0))
    (println x)))
",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["message"]
            .as_str()
            .unwrap_or("")
            .contains("range requires integer bounds")),
        "float bounds refused in the frontend: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
    assert!(
        !diagnostics
            .iter()
            .any(|d| d["code"].as_str().unwrap_or("") == "LST5001"),
        "no backend leak: {}",
        serde_json::to_string_pretty(&json).unwrap()
    );
}

#[test]
fn parse_int_and_validity_predicate() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("parseint.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((input string (string "42")))
    (println (expect (parse-int input) "bad integer"))
    (println input))
  (println (expect (parse-int "-17") "bad integer"))
  (println (int-parses? "99"))
  (println (int-parses? "abc"))
  (println (int-parses? "12x")))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "42\n42\n-17\ntrue\nfalse\nfalse\n");
}

#[test]
fn parse_int_err_names_the_input() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("badparse.lust");
    write(
        &source,
        "(defn main () unit
  (match (parse-int \"not-a-number\")
    ((Ok n) (println n))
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
    assert_eq!(
        json["stdout"],
        "parse-int: invalid integer 'not-a-number'\n"
    );
}

#[test]
fn write_file_error_returns_err_with_path_and_os_error() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("writeerr.lust");
    write(
        &source,
        "(defn main () unit
  (match (write-file \"missing-dir/out.txt\" \"contents\")
    ((Ok _) (println \"unexpected success\"))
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
        stdout.contains("write-file 'missing-dir/out.txt'"),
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
fn try_propagates_fallible_stdlib_errors() {
    let temp = tempfile::tempdir().unwrap();
    write(&temp.path().join("good.txt"), "124\n");
    write(&temp.path().join("bad.txt"), "abc\n");
    let source = temp.path().join("propagate.lust");
    write(
        &source,
        r#"(defn read-count ((path string)) (Result i64 string)
  (let ((text string (try (read-file path))))
    (let ((n i64 (try (parse-int (trim text)))))
      (make (Result i64 string) (Ok n)))))

(defn print-outcome ((outcome (Result i64 string))) unit
  (match outcome
    ((Ok n) (println (fmt "ok {}" n)))
    ((Err err) (println (fmt "err {}" err)))))

(defn main () unit
  (print-outcome (read-count "good.txt"))
  (print-outcome (read-count "bad.txt"))
  (print-outcome (read-count "missing.txt")))
"#,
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
        stdout.contains("ok 124\n"),
        "successful propagation reaches Ok: {}",
        stdout
    );
    assert!(
        stdout.contains("err parse-int: invalid integer 'abc'\n"),
        "parse errors propagate through the smaller Ok type: {}",
        stdout
    );
    assert!(
        stdout.contains("err read-file 'missing.txt': No such file or directory"),
        "io errors propagate with path context: {}",
        stdout
    );
}

#[test]
fn try_reports_contextual_type_errors() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("tryerrors.lust");
    write(
        &source,
        r#"(defn bad-operand () (Result i64 string)
  (try 1))

(defn bad-return () i64
  (try (parse-int "1")))

(defn mismatch () (Result i64 string)
  (let ((x i64 (try (make (Result i64 i64) (Err 7)))))
    (make (Result i64 string) (Ok x))))

(defn closure-try () (Result i64 string)
  (let ((f (fn (i64) i64) (fn ((x i64)) (try (parse-int "1")))))
    (make (Result i64 string) (Ok 1))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    for code in ["LST3035", "LST3036", "LST3037", "LST3012"] {
        assert!(
            diagnostics.iter().any(|d| d["code"] == code),
            "missing {} in {}",
            code,
            serde_json::to_string_pretty(diagnostics).unwrap()
        );
    }
}

#[test]
fn unwrap_and_expect_panics_include_error_content() {
    let temp = tempfile::tempdir().unwrap();
    for (name, call, expected) in [
        (
            "unwrap",
            "(unwrap (make (Result i64 string) (Err (string \"deep reason\"))))",
            "unwrap called on Err: \"deep reason\"",
        ),
        (
            "expect",
            "(expect (make (Result i64 string) (Err (string \"deep reason\"))) \"custom context\")",
            "custom context: \"deep reason\"",
        ),
    ] {
        let source = temp.path().join(format!("{}.lust", name));
        write(
            &source,
            &format!(
                "(defn main () unit
  (println {}))
",
                call
            ),
        );
        let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
        let json = json_stdout(&output);
        assert_eq!(json["exitCode"], 101, "{} must panic", name);
        let stderr = json["stderr"].as_str().unwrap();
        assert!(
            stderr.contains(expected),
            "{} panic includes the error content; expected {:?} in {}",
            name,
            expected,
            stderr
        );
    }
}

#[test]
fn split_whitespace_handles_all_whitespace_without_empties() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("ws.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (split-whitespace "a b	c
d"))
  (println (len (split-whitespace "  spaced   out  ")))
  (println (len (split-whitespace ""))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "[\"a\", \"b\", \"c\", \"d\"]\n2\n0\n");
}

#[test]
fn arithmetic_peels_references_like_comparisons() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("arithref.lust");
    write(
        &source,
        r#"(defenum Sx
  (Num i64)
  (Sym string))

(defn eval-sx ((e (ref Sx))) i64
  (match e
    ((Num n) (+ n 100))
    ((Sym s) 0)))

(defn main () unit
  ;; match-through-reference binds (ref i64); arithmetic uses it directly
  (println (eval-sx (ref (make Sx (Num 5)))))
  (let ((x i64 7))
    (println (* (ref x) 3))
    (println (- (ref x) 2))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "105\n21\n5\n");
}

#[test]
fn mutref_coerces_into_shared_ref_expectations() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("mutrefcoerce.lust");
    write(
        &source,
        r#"(defstruct Box
  (value i64))

(defn read-value ((b (ref Box))) i64
  (field b value))

(defn main () unit
  (let ((mut bx Box (make Box (value 41)))
      (r (mutref Box) (mutref bx)))
    ;; mutref passes where ref is expected, and stays usable afterward
    (println (read-value r))
    (set! (field r value) 42)
    (println (read-value r))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "41\n42\n");
}

#[test]
fn shared_ref_never_widens_to_mutable() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("nocoerce.lust");
    write(
        &source,
        r#"(defstruct Box
  (value i64))

(defn mutate ((b (mutref Box))) unit
  (set! (field b value) 0))

(defn main () unit
  (let ((bx Box (make Box (value 1)))
      (r (ref Box) (ref bx)))
    (mutate r)))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        !json["diagnostics"].as_array().unwrap().is_empty(),
        "shared-to-mutable is refused"
    );
}

#[test]
fn sx_evaluator_demo_and_file_mode() {
    // the example lexes char-accurately — string literals with internal
    // spaces and escapes — then parses and evaluates the token stream
    let temp = tempfile::tempdir().unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/sx.lust");
    let output = run_lust(&["run", example.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "3\n12\nhello world\nnested:\n7\n5\n2\nescapes: \t tabbed\"quoted\"\n"
    );
    // file mode: multiline expressions and string literals share one stream
    let fixture = temp.path().join("exprs.txt");
    write(
        &fixture,
        "(print (+ 5 5)) (print (* 2
  (+ 1 2))) (print \"two words\")
",
    );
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
    assert_eq!(json["stdout"], "10\n6\ntwo words\n");

    // erroneous programs fail as values reported by main: exit 1, error text
    // on stdout, and no Rust panic on stderr
    for (input, expected) in [
        ("(print \"oops", "unclosed string literal"),
        ("(+ 1 \"x\")", "arithmetic on a string: x"),
        ("(/ 8 0)", "division by zero"),
        ("()", "empty list is not callable"),
    ] {
        let fixture = temp.path().join("bad.txt");
        write(&fixture, input);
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
        assert_eq!(json["exitCode"], 1, "input {} must fail", input);
        assert_eq!(json["stderr"], "", "input {} must not panic", input);
        assert!(
            json["stdout"].as_str().unwrap().contains(expected),
            "input {} expected {:?} in {:?}",
            input,
            expected,
            json["stdout"]
        );
    }
}

#[test]
fn char_literals_and_classification() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("chars.lust");
    write(
        &fixture,
        "(defn main () unit
  (println 'a')
  (println '\u{00e9}')
  (println (digit? '5'))
  (println (digit? 'x'))
  (println (alphabetic? '\u{00e9}'))
  (println (whitespace? '\\t'))
  (println (< 'a' 'z'))
  (println (= 'q' 'q')))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "a\n\u{00e9}\ntrue\nfalse\ntrue\ntrue\ntrue\ntrue\n"
    );
}

#[test]
fn chars_len_counts_characters_while_string_len_counts_bytes() {
    // the byte/char distinction is honest and deliberate: len on a string
    // is the UTF-8 byte length, mirroring Rust; character counting goes
    // through char-len or an explicit chars vector
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("width.lust");
    write(
        &fixture,
        "(defn main () unit
  (println (len \"\u{00e9}\"))
  (println (len (chars \"\u{00e9}\"))))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "2\n1\n");
}

#[test]
fn push_into_strings_builds_text() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("build.lust");
    write(
        &fixture,
        "(defn main () unit
  (let ((mut s string (string \"\")))
    (push! s 'h')
    (push! s 'i')
    (println s)
    (println (len s))))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "hi\n2\n");
}

#[test]
fn char_literal_patterns_match_and_require_catch_all() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("classify.lust");
    write(
        &fixture,
        "(defn classify ((c char)) string
  (match c
    ('0' \"zero\")
    ((or 'a' 'e' 'i' 'o' 'u') \"vowel\")
    (_ \"other\")))

(defn main () unit
  (println (classify '0'))
  (println (classify 'e'))
  (println (classify 'x')))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "zero\nvowel\nother\n");
    // char matches without a catch-all are non-exhaustive, as with integers
    let bad = temp.path().join("partial.lust");
    write(
        &bad,
        "(defn classify ((c char)) string
  (match c
    ('0' \"zero\")))

(defn main () unit
  (println (classify '0')))
",
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST3029"));
}

#[test]
fn char_operand_type_errors_are_frontend() {
    // classification is char-only, arithmetic refuses chars, malformed
    // literals are lexer errors — none leak to rustc
    let temp = tempfile::tempdir().unwrap();
    let bad = temp.path().join("bad.lust");
    write(
        &bad,
        "(defn main () unit
  (println (digit? \"a\")))
",
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST3004"));
    write(
        &bad,
        "(defn main () unit
  (println (+ 'a' 1)))
",
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST3004"));
    write(
        &bad,
        "(defn main () unit
  (println 'ab'))
",
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    assert!(json["diagnostics"].to_string().contains("LST1009"));
}
#[test]
fn prelude_cond_dispatches_and_panics_on_fallthrough() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("cond.lust");
    write(
        &fixture,
        "(defn sign ((x i64)) string
  (cond
    ((> x 0) \"positive\")
    ((< x 0) \"negative\")
    (true \"zero\")))

(defn main () unit
  (println (sign 5))
  (println (sign -3))
  (println (sign 0)))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "positive\nnegative\nzero\n");
    // exhaustive input with no matching clause panics honestly
    let fallthrough = temp.path().join("fall.lust");
    write(
        &fallthrough,
        "(defn main () unit
  (println (cond ((= 1 2) \"impossible\"))))
",
    );
    let output = run_lust(
        &["run", fallthrough.to_str().unwrap(), "--json"],
        temp.path(),
    );
    // json mode reports the program's failure in the payload: exitCode is
    // the compiled binary's status, stderr its panic output
    let json = json_stdout(&output);
    assert_eq!(json["exitCode"].as_i64(), Some(101));
    assert!(
        json["stderr"]
            .as_str()
            .unwrap_or("")
            .contains("cond: no clause matched"),
        "unexpected: {}",
        json["stderr"]
    );
}

#[test]
fn multi_clause_macros_discriminate_by_arity() {
    // arity-shaped clauses are tried in order; the first match wins —
    // the mechanism that lets recursive variadic macros terminate
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("multi.lust");
    write(
        &fixture,
        "(defmacro describe-args
  ((x)
   (quasiquote (println \"one\")))
  ((x y)
   (quasiquote (println \"two\")))
  ((x y rest ...)
   (quasiquote (println \"many\"))))

(defn main () unit
  (describe-args 1)
  (describe-args 1 2)
  (describe-args 1 2 3 4))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "one\ntwo\nmany\n");
}

#[test]
fn recursive_user_macros_terminate_through_base_clauses() {
    // the experiment this feature answers: variadic recursion needs both
    // fixed-param list splicing and arity-discriminated base cases; the
    // panic base case types as Never and unifies with any branch type
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("mycond.lust");
    write(
        &fixture,
        "(defmacro my-cond
  ((clause rest ...)
   (quasiquote
     (if (unquote-splicing clause)
       (my-cond (unquote-splicing rest)))))
  (()
   (quasiquote (panic \"my-cond: no clause matched\"))))

(defn sign ((x i64)) string
  (my-cond
    ((> x 0) \"positive\")
    (true \"other\")))

(defn main () unit
  (println (sign 5))
  (println (sign 0)))
",
    );
    let output = run_lust(&["run", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "positive\nother\n");
}

#[test]
fn splicing_non_list_fixed_params_is_a_frontend_error() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("bad.lust");
    write(
        &fixture,
        "(defmacro bad (x)
  (quasiquote (println (unquote-splicing x))))

(defn main () unit
  (bad 5))
",
    );
    let output = run_lust(&["check", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diags = json["diagnostics"].to_string();
    assert!(diags.contains("LST4005"), "unexpected: {diags}");
    assert!(diags.contains("not a list"), "unexpected: {diags}");
}

#[test]
fn arity_mismatch_lists_every_clause_shape() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("arity.lust");
    write(
        &fixture,
        "(defmacro shaped
  ((x)
   (quasiquote (unquote x)))
  ((x y)
   (quasiquote (unquote y))))

(defn main () unit
  (shaped 1 2 3))
",
    );
    let output = run_lust(&["check", fixture.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(!output.status.success());
    let diags = json["diagnostics"].to_string();
    assert!(diags.contains("LST4003"), "unexpected: {diags}");
    assert!(diags.contains(" or "), "expected alternatives: {diags}");
}

#[test]
fn variant_constructor_shorthand_constructs_and_infers() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("shorthand.lust");
    write(
        &source,
        r#"(defenum Wrap (W i64) (Nothing))
(defenum Value
  (Int i64)
  (Txt string))
(defn use-result ((r (Result i64 string))) unit
  (match r
    ((Ok n) (println n))
    ((Err e) (println e))))
(defn make-result ((flag bool)) (Result i64 string)
  (if flag (Ok 5) (Err (string "nope"))))
(defn main () unit
  (println (W 42))
  (println (Nothing))
  (use-result (Ok 9))
  (use-result (make-result false))
  (println (Int 7))
  (println (Txt (string "hi"))))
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
        "W(42)\nNothing\n9\nnope\nInt(7)\nTxt(\"hi\")\n"
    );
}

#[test]
fn constructor_shorthand_unsolved_parameter_points_to_make() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("noinfer.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (Err (string "no context"))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let error = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3039")
        .expect("expected LST3039 for unsolvable constructor inference");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("cannot infer type parameter"),
        "{error}"
    );
    assert!(
        error["help"].as_str().unwrap().contains("(make "),
        "help must point at the explicit make form: {error}"
    );
}

#[test]
fn constructor_shorthand_ambiguity_lists_candidate_enums() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("ambiguous.lust");
    write(
        &source,
        "(defenum Status (Ok i64) (Failed))\n(defn main () unit\n  (println (Ok 5)))\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let error = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3038")
        .expect("expected LST3038 ambiguity error");
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("Result"), "{message}");
    assert!(message.contains("Status"), "{message}");
}

#[test]
fn constructor_shorthand_disambiguates_through_expected_type() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("disambiguate.lust");
    write(
        &source,
        "(defenum Status (Ok i64) (Failed))\n(defn make-status () Status (Ok 5))\n(defn use-status ((s Status)) unit (println s))\n(defn main () unit\n  (use-status (make-status))\n  (use-status (Ok 99)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let errors: Vec<_> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|diagnostic| diagnostic["severity"] == "error")
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(json["stdout"], "Ok(5)\nOk(99)\n");
}

#[test]
fn constructor_shorthand_composes_with_try_and_return() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("trycomp.lust");
    write(
        &source,
        r#"(defn parse-or-err ((input str)) (Result i64 string)
  (when (= (len input) 0) (return (Err (string "empty input"))))
  (Ok (try (parse-int input))))
(defn main () unit
  (println (parse-or-err "42"))
  (println (parse-or-err "")))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Ok(42)\nErr(\"empty input\")\n");
}

#[test]
fn constructor_shorthand_invisible_variant_error_names_the_module_path() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defenum pub Shape (Circle i64) (Square i64))\n",
    );
    let main = temp.path().join("main.lust");
    write(
        &main,
        "(mod helper)\n(defn main () unit\n  (println (Circle 9)))\n",
    );
    let output = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let error = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["code"] == "LST3040")
        .expect("expected LST3040 for invisible variant constructor");
    assert!(
        error["help"].as_str().unwrap().contains("helper/Shape"),
        "help must show the qualified make form: {error}"
    );
}

#[test]
fn constructor_shorthand_in_module_sees_own_and_prelude_variants() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join("helper.lust"),
        "(defenum pub Shape (Circle i64) (Square i64))\n(defn pub make-circle ((r i64)) Shape\n  (Circle r))\n(defn pub try-result ((x i64)) (Result i64 string)\n  (Ok x))\n",
    );
    let main = temp.path().join("main.lust");
    write(
        &main,
        "(mod helper)\n(defn main () unit\n  (println (helper/make-circle 3))\n  (println (helper/try-result 5)))\n",
    );
    let output = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Circle(3)\nOk(5)\n");
}

#[test]
fn constructor_shorthand_sites_rename_through_the_graph() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rename.lust");
    write(
        &source,
        "(defenum Value\n  (Int i64)\n  (Txt string))\n(defn main () unit\n  (println (Int 42))\n  (match (Int 1)\n    ((Int n) (println n))\n    ((Txt _) pass)))\n",
    );
    let inspect = run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let graph = json_stdout(&inspect);
    let variant = graph["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|definition| definition["kind"] == "enum-variant" && definition["name"] == "Int")
        .expect("variant definition");
    let patch = format!(
        r#"{{"schemaVersion": 1, "operations": [{{"op": "rename", "id": "{}", "newName": "Num"}}]}}"#,
        variant["id"].as_str().unwrap()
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
    assert!(rewritten.contains("(Num 42)"), "{rewritten}");
    assert!(rewritten.contains("(Num 1)"), "{rewritten}");
    assert!(rewritten.contains("((Num n)"), "{rewritten}");
    assert!(!rewritten.contains("(Int "), "{rewritten}");
}

#[test]
fn interp_evaluates_closures_definitions_and_recursion() {
    let temp = tempfile::tempdir().unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/interp.lust");
    let output = run_lust(&["run", example.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "fact 10:\n3628800\nadd5 3:\n8\nshadowing:\n43\nstrings:\nhello world\ncompose:\n43\n"
    );
}

#[test]
fn interp_file_mode_and_runtime_errors() {
    let temp = tempfile::tempdir().unwrap();
    let program = temp.path().join("program.lisp");
    write(
        &program,
        r#"(define fib (lambda (n) (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2))))))
(print "fib 15:" (fib 15))
(define make-adder (lambda (x) (lambda (y) (+ x y))))
(define add100 (make-adder 100))
(print "capture:" (add100 1))
"#,
    );
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/interp.lust");
    let example = example.to_str().unwrap();
    let output = run_lust(
        &["run", example, "--", program.to_str().unwrap()],
        temp.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("fib 15:\n610"), "{stdout}");
    assert!(stdout.contains("capture:\n101"), "{stdout}");

    // unbound variables are clean evaluator errors, never panics
    let bad = temp.path().join("bad.lisp");
    write(&bad, "(print undefined-variable)\n");
    let output = run_lust(&["run", example, "--", bad.to_str().unwrap()], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("unbound variable: undefined-variable"),
        "{stdout}"
    );
    assert!(!stdout.contains("panicked"), "{stdout}");
    assert!(!output.status.success());

    // applying a non-closure value is a clean error
    write(&bad, "(define f (lambda (x) (x 1)))\n(print (f 5))\n");
    let output = run_lust(&["run", example, "--", bad.to_str().unwrap()], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("value is not callable"), "{stdout}");
    assert!(!output.status.success());

    // captured environments are independent snapshots per closure
    write(
        &bad,
        "(define counter-maker (lambda (n) (lambda () (+ n 1))))\n(define c1 (counter-maker 10))\n(define c2 (counter-maker 100))\n(print (c1) (c2))\n",
    );
    let output = run_lust(&["run", example, "--", bad.to_str().unwrap()], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("11\n101"), "{stdout}");

    // redefinition is visible through the shared globals (late binding)
    write(
        &bad,
        "(define x 1)\n(define get-x (lambda () x))\n(define x 2)\n(print (get-x))\n",
    );
    let output = run_lust(&["run", example, "--", bad.to_str().unwrap()], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.trim().ends_with('2'), "{stdout}");
}

#[test]
fn rc_constructs_shares_and_prints() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcbasic.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((x (rc i64) (rc 42)))
    (let ((y (rc i64) (clone x)))
      (println x)
      (println y)
      (println (= x y)))))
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
    // clone of an rc is a refcount bump, so both print the same contents
    // and equality compares contents through the shared pointer
    assert_eq!(json["stdout"], "42\n42\ntrue\n");
}

#[test]
fn rc_enables_recursive_linked_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcchain.lust");
    write(
        &source,
        r#"(defenum Chain
  (Empty)
  (Link i64 (rc Chain)))
(defn build ((n i64)) (rc Chain)
  (let ((mut cur (rc Chain) (rc (Empty))))
    (for ((i usize) (range 0 (as n usize)))
      (set! cur (rc (Link (as i i64) (clone cur)))))
    cur))
(defn sum-chain ((c (rc Chain))) i64
  (match c
    ((Empty) 0)
    ((Link v parent) (+ (deref v) (sum-chain (clone parent))))))
(defn main () unit
  (println (sum-chain (build 5))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // direct recursion through rc indirection is finite-sized: the shape
    // vec-only indirection could never express with sharing
    assert_eq!(json["stdout"], "10\n");
}

#[test]
fn rc_match_and_field_access_read_through() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rctransparent.lust");
    write(
        &source,
        r#"(defstruct Pair2 (left i64) (right string))
(defenum PEnv
  (Empty)
  (Node string i64 (rc PEnv)))
(defn lookup ((env (rc PEnv)) (name str)) (Result i64 string)
  (match env
    ((Empty) (Err (fmt "unbound: {}" name)))
    ((Node n v parent)
      (if (= n name)
        (Ok (deref v))
        (lookup (clone parent) name)))))
(defn main () unit
  (println (field (rc (make Pair2 (left 1) (right (string "hi")))) left))
  (println (lookup (rc (Node (string "x") 7 (rc (Empty)))) "x")))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "1\nOk(7)\n");
}

#[test]
fn rc_match_through_reference_layer_works() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcrefmatch.lust");
    write(
        &source,
        r#"(defenum Chain
  (Empty)
  (Link i64 (rc Chain)))
(defn head-of ((c (ref (rc Chain)))) i64
  (match c
    ((Empty) 0)
    ((Link v _) (deref v))))
(defn main () unit
  (let ((c (rc Chain) (rc (Link 9 (rc (Empty))))))
    (println (head-of (ref c)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "9\n");
}

#[test]
fn rc_in_generic_positions_composes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcgen.lust");
    write(
        &source,
        r#"(defstruct (Box2 T) (value T))
(defn make-shared ((x i64)) (rc (Box2 i64))
  (rc (make (Box2 i64) (value x))))
(defn unwrap-shared ((b (rc (Box2 i64)))) i64
  (field b value))
(defn generic-share (T) ((x T)) (rc T)
  (rc x))
(defn main () unit
  (println (unwrap-shared (make-shared 42)))
  (println (generic-share (string "hi"))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "42\nhi\n");
}

#[test]
fn rc_of_reference_fields_are_rejected_in_named_types() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcneg.lust");
    write(
        &source,
        "(defstruct Bad (holds (rc (ref i64))))\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST2017"),
        "rc-wrapped references must remain invalid struct fields: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn rc_mut_shares_mutates_and_builds_recursive_nodes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("rcmut.lust");
    write(
        &source,
        r#"(defstruct Node
  (value i64)
  (next (Maybe (rc-mut Node))))

(defn read-i64 ((cell (ref (rc-mut i64)))) i64
  (with-ref cell (fn ((x (ref i64))) (deref x))))

(defn main () unit
  (let ((cell (rc-mut i64) (rc-mut 10))
        (alias (rc-mut i64) (clone cell)))
    (with-mut alias (fn ((x (mutref i64)))
      (set! (deref x) (+ (deref x) 5))))
    (println (read-i64 (ref cell)))
    ;; Self-referential rc-set! evaluates value before taking borrow_mut.
    (rc-set! cell (+ (read-i64 (ref alias)) 1))
    (println (read-i64 (ref cell)))
    ;; String coercion flows through rc-set!.
    (let ((label (rc-mut string) (rc-mut (string "init"))))
      (rc-set! label "updated")
      (println (with-ref label (fn ((s (ref string))) (clone s)))))
    ;; Interior mutability on a shared vector.
    (let ((items (rc-mut (vec i64)) (rc-mut (vector i64 1)))
          (items-alias (rc-mut (vec i64)) (clone items)))
      (with-mut items-alias (fn ((xs (mutref (vec i64))))
        (push! xs 2)
        (push! xs 3)))
      (println (with-ref items (fn ((xs (ref (vec i64)))) (len xs)))))
    ;; Recursive node linking through (rc-mut Node).
    (let ((tail (rc-mut Node) (rc-mut (make Node (value 2) (next (None)))))
          (head (rc-mut Node) (rc-mut (make Node (value 1) (next (None))))))
      (with-mut head (fn ((n (mutref Node)))
        (set! (field (deref n) next) (Some (clone tail)))))
      (with-mut tail (fn ((n (mutref Node)))
        (set! (field (deref n) value) 20)))
      (println (with-ref head (fn ((n (ref Node)))
        (match (ref (field (deref n) next))
          ((Some next-node) (with-ref next-node (fn ((m (ref Node))) (field (deref m) value))))
          ((None) -1))))))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "15\n16\nupdated\n3\n20\n");
}

#[test]
fn threads_arc_and_mutex_coordinate_fan_out_workers() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("threads.lust");
    write(
        &source,
        r#"(defstruct Table
  (values (vec i64)))

(defn worker ((cell (arc-mut i64))) (thread i64)
  (thread-spawn (fn move ()
    (with-lock cell (fn ((x (mutref i64)))
      (do (set! (deref x) (+ (deref x) 1)) (deref x)))))))

(defn main () unit
  ;; Fan-out: four workers increment a shared counter through the mutex.
  (let ((counter (arc-mut i64) (arc-mut 0))
        (mut handles (vec (thread i64)) (vector (thread i64))))
    (for ((i i64) (range 0 4))
      (push! handles (worker (clone counter))))
    (for ((h (thread i64)) handles)
      (match (thread-join h)
        ((Ok v) (println v))
        ((Err msg) (println msg))))
    (println (with-lock counter (fn ((x (mutref i64))) (deref x)))))
  ;; Immutable arc sharing reads transparently, no locking at all.
  (let ((table (arc Table) (arc (make Table (values (vector i64 10 20 30)))))
        (mut readers (vec (thread i64)) (vector (thread i64))))
    (for ((i i64) (range 0 3))
      (let ((shared (arc Table) (clone table)))
        (push! readers (thread-spawn (fn move ()
          (at (field shared values) (as i usize)))))))
    (for ((h (thread i64)) readers)
      (match (thread-join h)
        ((Ok v) (println v))
        ((Err msg) (println msg)))))
  ;; arc-set! evaluates the replacement before locking — no self-deadlock.
  (let ((cell (arc-mut i64) (arc-mut 10)))
    (arc-set! cell (+ (with-lock cell (fn ((x (mutref i64))) (deref x))) 1))
    (println (with-lock cell (fn ((x (mutref i64))) (deref x)))))
  ;; Panic payloads extract into the join Result.
  (let ((h (thread i64) (thread-spawn (fn move () -> i64 (panic "boom")))))
    (match (thread-join h)
      ((Ok v) (println v))
      ((Err msg) (println msg))))
  ;; Unpinned literals inside thread bodies default to i64 like rc/vector.
  (let ((h (thread i64) (thread-spawn (fn move () 41))))
    (match (thread-join h)
      ((Ok v) (println (+ v 1)))
      ((Err msg) (println msg)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = json["stdout"].as_str().unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    // The four worker results are the distinct post-increment values 1..=4
    // in nondeterministic order; the mutex either serializes them or it
    // does not — duplicates would mean a lost update.
    let mut worker_values: Vec<i64> = lines[0..4]
        .iter()
        .map(|line| line.parse().unwrap())
        .collect();
    worker_values.sort();
    assert_eq!(worker_values, vec![1, 2, 3, 4], "stdout: {}", stdout);
    assert_eq!(lines[4], "4");
    // Immutable reads through shared arcs, then arc-set!, panic, inference.
    assert_eq!(lines[5], "10");
    assert_eq!(lines[6], "20");
    assert_eq!(lines[7], "30");
    assert_eq!(lines[8], "11");
    assert_eq!(lines[9], "boom");
    assert_eq!(lines[10], "42");
}

#[test]
fn with_lock_callback_may_mutate_captured_state() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("with_lock_fnmut.lust");
    write(
        &source,
        r#"(defn main () unit
  ;; The callback captures `out` mutably, making it FnMut rather than Fn:
  ;; the guard-call emission must still compile.
  (let ((cell (arc-mut i64) (arc-mut 0))
        (mut out (vec i64) (vector i64)))
    (with-lock cell (fn ((m (mutref i64)))
      (set! (deref m) (+ (deref m) 1))
      (push! out (deref m))))
    (with-lock cell (fn ((m (mutref i64)))
      (push! out (deref m))))
    (println (with-lock cell (fn ((m (mutref i64))) (deref m))))
    (println (len out))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = json_stdout(&output)["stdout"].as_str().unwrap().to_string();
    assert_eq!(stdout, "1\n2\n");
}

#[test]
fn threads_diagnostics_cover_send_derives_and_handle_ownership() {
    let temp = tempfile::tempdir().unwrap();

    // Frontend shape validation: wrong operands for the thread forms.
    let bad = temp.path().join("bad_threads.lust");
    write(
        &bad,
        r#"(defn main () unit
  (thread-spawn 42)
  (thread-spawn (fn move ((x i64)) x))
  (thread-join 42)
  (with-lock 42 (fn ((x (mutref i64))) x))
  (arc-set! 1 2))
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let text = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["message"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("thread-spawn expects a zero-parameter function, found"),
        "{}",
        text
    );
    assert!(text.contains("1 parameter(s)"), "{}", text);
    assert!(
        text.contains("thread-join expects a (thread T) handle"),
        "{}",
        text
    );
    assert!(
        text.contains("with-lock expects an (arc-mut T) cell"),
        "{}",
        text
    );
    assert!(
        text.contains("arc-set! expects an (arc-mut T) cell"),
        "{}",
        text
    );

    // rustc is the Send authority: capturing a single-threaded rc-mut cell
    // in a thread is the remapped E0277 that teaches arc-mut.
    let send = temp.path().join("send_violation.lust");
    write(
        &send,
        r#"(defn main () unit
  (let ((cell (rc-mut i64) (rc-mut 0)))
    (let ((h (thread unit) (thread-spawn (fn move ()
      (with-mut cell (fn ((x (mutref i64))) (set! (deref x) 1)))))))
      pass)))
"#,
    );
    let output = run_lust(&["check", send.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("cannot be sent between threads safely")
        }),
        "{:?}",
        diagnostics
    );

    // Join handles are move-only: clone refuses, and use-after-move is the
    // ownership authority's E0382.
    let clone_probe = temp.path().join("clone_handle.lust");
    write(
        &clone_probe,
        r#"(defn main () unit
  (let ((h (thread i64) (thread-spawn (fn move () 1))))
    (println (clone h))))
"#,
    );
    let output = run_lust(
        &["check", clone_probe.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("no method named `clone`")
        }),
        "{:?}",
        diagnostics
    );

    let moved = temp.path().join("use_after_move.lust");
    write(
        &moved,
        r#"(defn main () unit
  (let ((h (thread i64) (thread-spawn (fn move () 1)))
        (mut handles (vec (thread i64)) (vector (thread i64))))
    (push! handles h)
    (println (thread-join h))))
"#,
    );
    let output = run_lust(&["check", moved.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("use of moved value")
        }),
        "{:?}",
        diagnostics
    );
}

#[test]
fn threads_derive_lattice_and_cross_module_fanout() {
    let temp = tempfile::tempdir().unwrap();

    // The derive lattice: mutex interiors implement no equality at all, so
    // arc-mut fields drop PartialEq/Eq/Hash but keep Debug/Clone; thread
    // handles are not Clone, so they drop the whole derive group.
    let derives = temp.path().join("derives.lust");
    write(
        &derives,
        r#"(defstruct WithArcMut
  (cell (arc-mut i64)))
(defstruct WithThread
  (handle (thread i64)))
(defstruct WithArc
  (shared (arc i64)))

(defn main () unit
  (let ((a (arc i64) (arc 7)))
    ;; arc cloning is a refcount bump — equality and hashing still work.
    (println (= a (clone a)))))
"#,
    );
    let output = run_lust(&["emit", derives.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let emitted = String::from_utf8_lossy(&output.stdout);
    assert!(
        emitted.contains("#[derive(Debug, Clone)]\npub(crate) struct WithArcMut"),
        "arc-mut keeps Debug/Clone but drops equality and hashing: {}",
        emitted
    );
    assert!(
        emitted.contains("pub(crate) struct WithThread")
            && !emitted.contains("#[derive(Debug, Clone)]\npub(crate) struct WithThread"),
        "thread-containing structs must not derive anything: {}",
        emitted
    );
    assert!(
        emitted.contains("#[derive(Debug, Clone, PartialEq, Eq, Hash)]\npub(crate) struct WithArc"),
        "immutable arc delegates every derive: {}",
        emitted
    );
    let output = run_lust(&["run", derives.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(
        json["stdout"],
        "true
"
    );

    // Cross-module fan-out: a library function spawns and joins workers.
    let root = temp.path().join("main.lust");
    write(
        &root,
        r#"(mod pool)
(defn main () unit
  (println (pool/run-jobs 5)))
"#,
    );
    write(
        &temp.path().join("pool.lust"),
        r#"(defn pub run-jobs ((n i64)) i64
  (let ((counter (arc-mut i64) (arc-mut 0))
        (mut handles (vec (thread unit)) (vector (thread unit))))
    (for ((i i64) (range 0 n))
      (let ((alias (arc-mut i64) (clone counter)))
        (push! handles (thread-spawn (fn move ()
          (with-lock alias (fn ((x (mutref i64))) (set! (deref x) (+ (deref x) 1)))))))))
    (for ((h (thread unit)) handles)
      (let ((r (Result unit string) (thread-join h)))
        pass))
    (with-lock counter (fn ((x (mutref i64))) (deref x)))))
"#,
    );
    let output = run_lust(&["run", root.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        json["stdout"],
        "5
"
    );
}

#[test]
fn streaming_io_roundtrips_lines_and_composes_stdin() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input.txt");
    write(&input, "alpha\nbeta\ngamma\n");
    let source = temp.path().join("stream.lust");
    write(
        &source,
        r#"(defn copy-uppercase ((r reader) (w writer)) (Result unit string)
  (let ((mut r reader r)
        (mut w writer w))
    (do
      (let ((mut done bool false))
        (while (not done)
          (match (try (read-line! r))
            ((Some line) (try (write-line! w (uppercase line))))
            ((None) (set! done true)))))
      (try (flush! w))
      (Ok pass))))

(defn run ((input-path string) (output-path string)) (Result unit string)
  (let ((rdr reader (try (open-reader input-path)))
        (wtr writer (try (open-writer output-path))))
    (do
      (try (copy-uppercase rdr wtr))
      (println (try (read-file output-path)))
      (Ok pass))))

(defn main () unit
  (match (run "INPUT_PATH" "OUTPUT_PATH")
    ((Err e) (println e))
    ((Ok x) pass)))
"#
        .replace("INPUT_PATH", input.to_str().unwrap())
        .replace(
            "OUTPUT_PATH",
            temp.path().join("output.txt").to_str().unwrap(),
        )
        .as_str(),
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "ALPHA\nBETA\nGAMMA\n\n");

    // stdin composes through the same reader type — pipe processing.
    let stdin_source = temp.path().join("stdin_test.lust");
    write(
        &stdin_source,
        r#"(defn run () (Result unit string)
  (let ((r reader (stdin-reader))
        (mut r reader r))
    (do
      (match (try (read-line! r))
        ((Some line) (println (fmt "first: {}" line)))
        ((None) (println "empty")))
      (println (fmt "rest: [{}]" (try (read-rest! r))))
      (Ok pass))))

(defn main () unit
  (match (run)
    ((Err e) (println e))
    ((Ok x) pass)))
"#,
    );
    let output = run_lust_with_stdin(
        &["run", stdin_source.to_str().unwrap(), "--json"],
        temp.path(),
        "one\ntwo\n",
    );
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "first: one\nrest: [two\n]\n");
}

#[test]
fn streaming_io_error_paths_and_diagnostics_are_honest() {
    let temp = tempfile::tempdir().unwrap();

    // Invalid UTF-8 surfaces as an honest Err, not a panic or corruption.
    let binary = temp.path().join("binary.txt");
    std::fs::write(&binary, b"valid\n\xff\xfe bad\n").unwrap();
    let source = temp.path().join("utf8.lust");
    write(
        &source,
        r#"(defn run ((path string)) (Result unit string)
  (let ((r reader (try (open-reader path)))
        (mut r reader r))
    (do
      (match (try (read-line! r))
        ((Some line) (println line))
        ((None) pass))
      (println (read-line! r))
      (Ok pass))))

(defn main () unit
  (match (run "BINARY_PATH")
    ((Err e) (println e))
    ((Ok x) pass)))
"#
        .replace("BINARY_PATH", binary.to_str().unwrap())
        .as_str(),
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = json["stdout"].as_str().unwrap();
    assert!(stdout.starts_with("valid\n"), "{}", stdout);
    assert!(
        stdout.contains("Err(\"read-line!: stream did not contain valid UTF-8\")"),
        "{}",
        stdout
    );

    // Opening a missing file carries operation, path, and OS error.
    let missing = temp.path().join("missing_test.lust");
    write(
        &missing,
        r#"(defn main () unit
  (match (open-reader "/definitely-missing-dir/file.txt")
    ((Err e) (println e))
    ((Ok x) pass)))
"#,
    );
    let output = run_lust(&["run", missing.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        json["stdout"]
            .as_str()
            .unwrap()
            .contains("open-reader '/definitely-missing-dir/file.txt':"),
        "{:?}",
        json["stdout"]
    );

    // Frontend validation: wrong handle types, immutable places, non-string
    // write operands.
    let bad = temp.path().join("bad_stream.lust");
    write(
        &bad,
        r#"(defn main () unit
  (let ((mut x i64 5))
    (read-line! x)
    (write-string! x "text")
    (flush! x)))
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let text = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["message"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("read-line! requires a reader place"),
        "{}",
        text
    );
    assert!(
        text.contains("write-string! requires a writer place"),
        "{}",
        text
    );
    assert!(text.contains("flush! requires a writer place"), "{}", text);

    // Shared references cannot mutate streams, mirroring vector discipline.
    let shared = temp.path().join("shared_ref.lust");
    write(
        &shared,
        r#"(defn try-read ((r (ref reader))) unit
  (read-line! (deref r)))
(defn main () unit pass)
"#,
    );
    let output = run_lust(&["check", shared.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains("shared reference")
        }),
        "{:?}",
        diagnostics
    );
}

#[test]
fn streaming_io_handles_are_send_and_derive_blocked() {
    let temp = tempfile::tempdir().unwrap();

    // Readers cross thread boundaries: the trait objects are Send.
    let input = temp.path().join("input.txt");
    write(&input, "x\ny\nz\n");
    let source = temp.path().join("threaded.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (open-reader "INPUT_PATH")
    ((Err e) (println e))
    ((Ok rdr)
      (let ((h (thread i64) (thread-spawn (fn move ()
        (let ((mut r reader rdr)
              (mut count i64 0)
              (mut done bool false))
          (do
            (while (not done)
              (match (read-line! r)
                ((Err e) (set! done true))
                ((Ok (None)) (set! done true))
                ((Ok (Some line)) (set! count (+ count 1)))))
            count))))))
        (println (thread-join h))))))
"#
        .replace("INPUT_PATH", input.to_str().unwrap())
        .as_str(),
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Ok(3)\n");

    // Stream handles in structs drop the whole derive group, like threads.
    let derives = temp.path().join("derive_io.lust");
    write(
        &derives,
        r#"(defstruct Logger
  (out writer))
(defstruct Source
  (input reader))
(defn main () unit pass)
"#,
    );
    let output = run_lust(&["emit", derives.to_str().unwrap()], temp.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let emitted = String::from_utf8_lossy(&output.stdout);
    for name in ["Logger", "Source"] {
        let position = emitted
            .find(&format!("pub(crate) struct {}", name))
            .unwrap();
        let before = &emitted[..position];
        assert!(
            !before.trim_end().ends_with(']'),
            "{} must not derive anything: {}",
            name,
            emitted
        );
    }

    // eprint/eprintln write to stderr, not stdout.
    let eprint_source = temp.path().join("eprint_test.lust");
    write(
        &eprint_source,
        r#"(defn main () unit
  (println "out")
  (eprintln "err"))
"#,
    );
    let output = run_lust(
        &["run", eprint_source.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "out\n");
    assert_eq!(json["stderr"], "err\n");
}

#[test]
fn threads_mutex_poisoning_panics_the_next_accessor() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("poison.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((cell (arc-mut i64) (arc-mut 0)))
    (let ((alias (arc-mut i64) (clone cell)))
      (let ((h (thread unit) (thread-spawn (fn move ()
        (with-lock alias (fn ((x (mutref i64)))
          (do (set! (deref x) 99) (panic "mid-mutation"))))))))
        (println (thread-join h))))
    (println (with-lock cell (fn ((x (mutref i64))) (deref x))))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    // The join reports the panic payload, then the poisoned lock panics
    // the accessor — the process dies rather than reading inconsistent
    // state silently.
    assert_eq!(json["exitCode"], 101);
    assert!(
        json["stdout"]
            .as_str()
            .unwrap()
            .contains("Err(\"mid-mutation\")"),
        "{:?}",
        json["stdout"]
    );
    let stderr = json["stderr"].as_str().unwrap_or_default();
    assert!(
        stderr.contains("with-lock: mutex poisoned") || stderr.contains("mid-mutation"),
        "{:?}",
        stderr
    );
}

#[test]
fn rc_mut_diagnostics_and_dynamic_borrow_panic() {
    let temp = tempfile::tempdir().unwrap();
    let bad = temp.path().join("bad_rcmut.lust");
    write(
        &bad,
        r#"(defstruct Bad (holds (rc-mut (ref i64))))

(defn main () unit
  (let ((cell (rc-mut i64) (rc-mut 1)))
    (with-mut cell (fn ((x (ref i64))) (deref x)))
    (with-ref 1 (fn ((x (ref i64))) (deref x)))
    (rc-set! cell "wrong")))
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["code"] == "LST2017"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        diagnostics
            .iter()
            .filter(|d| d["code"] == "LST3004")
            .count()
            >= 3,
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );

    let conflict = temp.path().join("conflict_rcmut.lust");
    write(
        &conflict,
        r#"(defn main () unit
  (let ((cell (rc-mut i64) (rc-mut 1)))
    (with-ref cell (fn ((x (ref i64)))
      (with-mut cell (fn ((y (mutref i64)))
        (set! (deref y) (+ (deref x) 1))))))))
"#,
    );
    let output = run_lust(&["run", conflict.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_ne!(
        json["exitCode"], 0,
        "expected runtime panic exit code: {}",
        json
    );
    assert!(
        json["stderr"]
            .as_str()
            .unwrap_or("")
            .contains("already borrowed"),
        "expected RefCell BorrowMutError panic, got: {}",
        json
    );
}

#[test]
fn result_combinators_transform_and_chain() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("combinators.lust");
    write(
        &source,
        r#"(defn shout ((s string)) string (uppercase s))
(defn main () unit
  (println (map-ok (parse-int "42") (fn ((n i64)) (+ n 1))))
  (println (map-error (parse-int "xx") (fn ((e string)) (shout e))))
  (println (and-then (parse-int "3") (fn ((n i64)) (parse-int (fmt "{}" (* n 10))))))
  (println (and-then (parse-int "zz") (fn ((n i64)) (parse-int (fmt "{}" n)))))
  (println (unwrap-or (parse-int "zz") 0))
  (println (unwrap-or-else (parse-int "zz") (fn ((e string)) (as (len e) i64)))))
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
        "Ok(43)\nErr(\"PARSE-INT: INVALID INTEGER 'XX'\")\nOk(30)\nErr(\"parse-int: invalid integer 'zz'\")\n0\n31\n"
    );
}

#[test]
fn result_combinators_compose_in_realistic_chains() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("chain.lust");
    write(
        &source,
        r#"(defn read-config-int ((path string) (fallback i64)) i64
  (unwrap-or
    (and-then (read-file path)
      (fn ((contents string)) (parse-int (trim contents))))
    fallback))
(defn main () unit
  (println (read-config-int (string "/tmp/nonexistent-config-file") 7)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "7\n");
}

#[test]
fn result_combinator_operands_do_not_capture_user_bindings() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("capture.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((v i64 100))
    (println (map-ok (parse-int "1") (fn ((x i64)) (+ x v))))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the closure must see the user's v=100, not any compiler-generated
    // binding inside the emitted match arms
    assert_eq!(json["stdout"], "Ok(101)\n");
}

#[test]
fn result_combinator_type_errors_are_frontend_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("comberr.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (map-ok 5 (fn ((n i64)) n)))
  (println (map-error (parse-int "1") 7))
  (println (and-then (parse-int "1") (fn ((n i64)) n))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let codes: Vec<&str> = diagnostics
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(
        codes.contains(&"LST3040"),
        "non-Result operand must be LST3040: {codes:?}"
    );
    assert!(
        codes.contains(&"LST3041"),
        "non-function transform must be LST3041: {codes:?}"
    );
    assert!(
        codes.contains(&"LST3042"),
        "and-then non-Result return must be LST3042: {codes:?}"
    );
}

#[test]
fn user_defined_unwrap_or_shadows_the_builtin_combinator() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("shadowcomb.lust");
    write(
        &source,
        r#"(defn unwrap-or (T) ((value (Maybe T)) (default T)) T
  (match value
    ((Some x) x)
    ((None) default)))
(defn main () unit
  (println (unwrap-or (make (Maybe i64) (Some 9)) 3)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the user's own unwrap-or claims the name wholesale: it resolves for
    // their Maybe type exactly as written, and the compiler combinator
    // never interferes — fallback resolution in action
    assert_eq!(json["stdout"], "9\n");

    // and a Result-shaped call in the same program is a type error against
    // the user's signature, not a silent dispatch to the builtin
    let bad = temp.path().join("shadowbad.lust");
    write(
        &bad,
        r#"(defn unwrap-or (T) ((value (Maybe T)) (default T)) T
  (match value
    ((Some x) x)
    ((None) default)))
(defn main () unit
  (println (unwrap-or (parse-int "zz") 5)))
"#,
    );
    let output = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    // the user's generic signature governs the call — the builtin
    // combinator never fires (no LST3040), and the mismatch is reported
    // against the user's own parameter type
    assert!(
        diagnostics.iter().all(|d| d["code"] != "LST3040")
            && diagnostics.iter().any(|d| {
                d["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("generic parameter type (Maybe T)")
            }),
        "the shadowed name must keep the user's signature: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn index_of_finds_character_indices_and_composes_with_slice() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("indexof.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (index-of (string "hello world") (string "world")))
  (println (index-of (string "hello") (string "zz")))
  (println (index-of (string "héllo wörld") (string "wörld")))
  (println (index-of (string "aaa") (string "a")))
  (println (index-of (string "abc") (string "")))
  (println (index-of (string "ab") (string "abcdef"))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // "héllo wörld" finds wörld at CHARACTER index 6 — the byte index
    // would be 7 because é is two bytes. First occurrence wins, empty
    // needle matches at zero (Rust semantics), overlong needle is absent.
    assert_eq!(
        json["stdout"],
        "Some(6)\nNone\nSome(6)\nSome(0)\nSome(0)\nNone\n"
    );
}

#[test]
fn index_of_result_slices_back_into_the_same_string() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("findslice.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((text string (string "key=value with éxtra")))
    (match (index-of (ref text) (string "="))
      ((Some at) (println (slice (ref text) (+ at 1))))
      ((None) (println "absent")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the motivating composition: find-then-slice agrees on character
    // units, so the slice starts exactly after the separator even with
    // multibyte text downstream
    assert_eq!(json["stdout"], "value with éxtra\n");
}

#[test]
fn index_of_never_consumes_its_operands() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("idxown.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((hay string (string "hello")))
    (println (index-of hay (string "ell")))
    (println hay))
  (println (index-of (trim (string "  abc  ")) (string "b"))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "owned operands must survive index-of, and temporaries must search: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Some(1)\nhello\nSome(1)\n");
}

#[test]
fn index_of_rejects_non_string_operands_at_the_frontend() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("idxbad.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (index-of 42 (string "x"))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["code"] == "LST3004"
            && d["message"]
                .as_str()
                .unwrap_or("")
                .contains("index-of requires string operands")),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn prelude_maybe_composes_with_match_generics_and_combinator_shadowing() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("maybecompose.lust");
    write(
        &source,
        r#"(defn first-hit ((text str) (needle str)) (Maybe usize)
  (index-of text needle))

(defn render ((hit (Maybe usize))) string
  (match hit
    ((Some at) (fmt "at {at}"))
    ((None) (string "absent"))))

(defn main () unit
  (println (render (first-hit "a-b-c" "-")))
  (println (render (first-hit "abc" "z")))
  ;; the prelude type instantiates in generic storage positions too
  (let ((hits (vec (Maybe i64)) (vector (Maybe i64) (Some 1) (None))))
    (println (len hits))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "at 1\nabsent\n2\n");
}

#[test]
fn maybe_combinators_transform_chain_and_recover() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("maybecomb.lust");
    write(
        &source,
        r#"(defn half ((n i64)) (Maybe i64)
  (if (= (% n 2) 0)
    (Some (/ n 2))
    (None)))

(defn main () unit
  ;; map-some (fallback literal infers usize from Maybe usize)
  (println (unwrap-or (map-some (index-of "abc" "b") (fn ((i usize)) (+ i 10))) 0))
  (println (unwrap-or (map-some (index-of "abc" "z") (fn ((i usize)) (+ i 10))) 0))
  ;; and-then
  (println (unwrap-or (and-then (make (Maybe i64) (Some 8)) (fn ((n i64)) (half n))) -1))
  (println (unwrap-or (and-then (make (Maybe i64) (Some 7)) (fn ((n i64)) (half n))) -1))
  ;; or-else
  (println (unwrap-or (or-else (make (Maybe i64) (None)) (fn () (make (Maybe i64) (Some 42)))) 0))
  (println (unwrap-or (or-else (make (Maybe i64) (Some 5)) (fn () (make (Maybe i64) (Some 42)))) 0))
  ;; unwrap-or-else
  (println (unwrap-or-else (make (Maybe i64) (None)) (fn () 99)))
  (println (unwrap-or-else (make (Maybe i64) (Some 3)) (fn () 99))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "11\n0\n4\n-1\n42\n5\n99\n3\n");
}
