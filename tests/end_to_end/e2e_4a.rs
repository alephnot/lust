use super::*;

#[test]
fn maybe_combinator_diagnostics_report_shape_mismatches() {
    let temp = tempfile::tempdir().unwrap();
    let bad_map_ok = temp.path().join("bad_map_ok.lust");
    write(
        &bad_map_ok,
        r#"(defn main () unit
  (println (map-ok (make (Maybe i64) (Some 1)) (fn ((x i64)) (+ x 1)))))
"#,
    );
    let output = run_lust(
        &["check", bad_map_ok.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"].as_array().unwrap().iter().any(
            |d| d["code"] == "LST3040" && d["help"].as_str().unwrap_or("").contains("map-some")
        ),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );

    let bad_thunk = temp.path().join("bad_thunk.lust");
    write(
        &bad_thunk,
        r#"(defn main () unit
  (println (unwrap-or-else (make (Maybe i64) (None)) (fn ((x i64)) x))))
"#,
    );
    let output = run_lust(
        &["check", bad_thunk.to_str().unwrap(), "--json"],
        temp.path(),
    );
    assert!(!output.status.success());
    let json = json_stdout(&output);
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3041"),
        "{}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn result_maybe_bridge_helpers_and_maybe_try_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bridge.lust");
    write(
        &source,
        r#"(defn find-plus-one ((text string) (needle string)) (Maybe usize)
  (let ((idx usize (try (index-of (ref text) (ref needle)))))
    (Some (+ idx 1))))

(defn parse-maybe ((s string)) (Maybe i64)
  (ok (parse-int s)))

(defn find-required ((text string) (needle string)) (Result usize string)
  (ok-or (index-of (ref text) (ref needle)) "missing"))

(defn find-code ((text string) (needle string)) (Result usize u16)
  (ok-or (index-of (ref text) (ref needle)) 404))

(defn parse-via-maybe ((s string)) (Maybe i64)
  (let ((n i64 (try (ok (parse-int s)))))
    (Some (* n 2))))

(defn find-via-result ((text string) (needle string)) (Result usize string)
  (let ((idx usize (try (ok-or (index-of (ref text) (ref needle)) (string "not found")))))
    (Ok (+ idx 10))))

(defn main () unit
  (println (unwrap-or (find-plus-one (string "a=b") (string "=")) 0))
  (println (unwrap-or (find-plus-one (string "abc") (string "=")) 99))
  (println (unwrap-or (parse-maybe (string "42")) -1))
  (println (unwrap-or (parse-maybe (string "nope")) -1))
  (match (find-required (string "abc") (string "b"))
    ((Ok i) (println i))
    ((Err e) (println e)))
  (match (find-required (string "abc") (string "z"))
    ((Ok i) (println i))
    ((Err e) (println e)))
  (match (find-code (string "abc") (string "z"))
    ((Ok i) (println i))
    ((Err c) (println c)))
  (println (unwrap-or (parse-via-maybe (string "21")) 0))
  (println (unwrap-or (parse-via-maybe (string "x")) 77))
  (match (find-via-result (string "a:b") (string ":"))
    ((Ok i) (println i))
    ((Err e) (println e)))
  (match (find-via-result (string "ab") (string ":"))
    ((Ok i) (println i))
    ((Err e) (println e))))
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
        "2\n99\n42\n-1\n1\nmissing\n404\n42\n77\n11\nnot found\n"
    );
}

#[test]
fn result_maybe_bridge_and_try_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bad_bridge.lust");
    write(
        &source,
        r#"(defn ok-on-maybe () (Maybe i64)
  (ok (make (Maybe i64) (Some 1))))

(defn ok-or-on-result () (Result i64 string)
  (ok-or (parse-int "1") "bad"))

(defn ok-or-on-int () (Result i64 string)
  (ok-or 1 "bad"))

(defn ok-wrong-arity () (Maybe i64)
  (ok (parse-int "1") (parse-int "2")))

(defn try-maybe-in-result () (Result i64 string)
  (let ((x i64 (try (make (Maybe i64) (Some 1)))))
    (Ok x)))

(defn try-result-in-maybe () (Maybe i64)
  (let ((x i64 (try (parse-int "1"))))
    (Some x)))

(defn try-maybe-in-closure () (Maybe i64)
  (let ((f (fn (i64) i64) (fn ((x i64)) (try (make (Maybe i64) (Some x))))))
    (Some (f 1))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(!output.status.success());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let has = |code: &str, needle: &str| {
        diagnostics.iter().any(|d| {
            d["code"] == code
                && (d["message"].as_str().unwrap_or("").contains(needle)
                    || d["help"].as_str().unwrap_or("").contains(needle))
        })
    };
    assert!(
        has("LST3040", "already a Maybe"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3040", "map-error"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3040", "ok-or requires a Maybe value"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3003", "ok"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3037", "ok-or"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3037", "(ok expr)"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );
    assert!(
        has("LST3012", "try"),
        "{}",
        serde_json::to_string_pretty(diagnostics).unwrap()
    );

    // User-defined `ok` shadows the bridge combinator cleanly.
    let shadow = temp.path().join("shadow_ok.lust");
    write(
        &shadow,
        r#"(defn ok (T) ((v T)) (Result T string)
  (Ok v))

(defn main () unit
  (match (ok 9)
    ((Ok n) (println n))
    ((Err e) (println e))))
"#,
    );
    let output = run_lust(&["run", shadow.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "9\n");
}

#[test]
fn backend_cache_skips_redundant_check_and_build() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("cached.lust");
    let binary = temp.path().join("cached-bin");
    write(
        &source,
        r#"(defn main () unit
  (println "cached"))
"#,
    );
    // first check populates the cache
    let out1 = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(
        out1.status.success(),
        "{}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let cache_dir = temp.path().join("target/lust/.lust-cache");
    let has_ok = std::fs::read_dir(&cache_dir)
        .ok()
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy().ends_with(".ok"))
        })
        .unwrap_or(false);
    assert!(
        has_ok,
        "expected .ok cache stamp in {}",
        cache_dir.display()
    );

    // second check hits the cache and stays green
    let out2 = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    assert!(
        out2.status.success(),
        "{}",
        String::from_utf8_lossy(&out2.stderr)
    );

    // first build writes binary and .bin stamp; second build hits cache
    let b1 = run_lust(
        &[
            "build",
            source.to_str().unwrap(),
            "--output",
            binary.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    assert!(
        b1.status.success(),
        "{}",
        String::from_utf8_lossy(&b1.stderr)
    );
    assert!(binary.exists());
    let b2 = run_lust(
        &[
            "build",
            source.to_str().unwrap(),
            "--output",
            binary.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    assert!(
        b2.status.success(),
        "{}",
        String::from_utf8_lossy(&b2.stderr)
    );
}

#[test]
fn run_program_pipes_optional_stdin() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("runstdin.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (run-program "cat" (vector string) "hello from stdin\n")
    ((Ok out)
      (println (field out status))
      (print (field out stdout)))
    ((Err e) (println e))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "0\nhello from stdin\n");
}

#[test]
fn index_of_searches_vectors_without_consuming() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("vecidx.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((nums (vec i64) (vector i64 10 20 30 20)))
    (println (index-of nums 20))
    (println (index-of nums 99))
    (println (len nums)))
  (let ((words (vec string) (vector string (string "a") (string "b"))))
    (println (unwrap-or (index-of words (string "b")) 99))
    (println (len words))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "Some(1)\nNone\n4\n1\n2\n");
}

#[test]
fn read_dir_lists_sorted_entries_and_reports_errors() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("entries");
    std::fs::create_dir(&dir).unwrap();
    write(&dir.join("zebra.txt"), "z");
    write(&dir.join("alpha.txt"), "a");
    let source = temp.path().join("readdir.lust");
    write(
        &source,
        &format!(
            r#"(defn main () unit
  (match (read-dir "{}")
    ((Ok names)
      (for ((name string) names)
        (println name)))
    ((Err e) (println e)))
  (match (read-dir "{}/missing")
    ((Ok _) (println "unexpected"))
    ((Err e) (println (contains e "read-dir")))))
"#,
            dir.display(),
            temp.path().display()
        ),
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "alpha.txt\nzebra.txt\ntrue\n");
}

#[test]
fn slice_uses_character_indices_on_multibyte_text() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slice.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (slice "héllo wörld" 0 5))
  (println (slice "héllo wörld" 6))
  (println (char-len "héllo"))
  (println (len "héllo"))
  (println (slice "héllo" 1 2)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // char indices count scalars, never bytes: é is one index despite
    // being two bytes, and len stays byte length — distinct coherent units
    assert_eq!(json["stdout"], "héllo\nwörld\n5\n6\né\n");
}

#[test]
fn slice_of_temporary_borrows_for_the_enclosing_statement() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slicetemp.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (slice (trim "  padded  ") 0 6)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "slicing a temporary must compile — the helper boundary is what makes it legal: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "padded\n");
}

#[test]
fn slice_does_not_consume_its_operand() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slicenconsume.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((s string (string "hello world")))
    (println (string (slice s 6)))
    (println s)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "world\nhello world\n");
}

#[test]
fn slice_out_of_range_panics_with_range_and_length() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slicepanic.lust");
    write(
        &source,
        "(defn main () unit\n  (println (slice \"hello\" 3 99)))\n",
    );
    let output = run_lust(&["run", source.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("slice: invalid range 3..99 for string of 5 characters"),
        "panic must name the range and the character length: {stderr}"
    );
}

#[test]
fn slice_indices_accept_any_integer_type() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("slicetypes.lust");
    write(
        &source,
        r#"(defn grab ((s str) (i i64)) str
  (slice s i))
(defn grab-range ((s str) (lo usize) (hi u32)) str
  (slice s lo hi))
(defn main () unit
  (println (grab "abcdef" 2))
  (println (grab-range "abcdef" 1 3)))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "cdef\nbc\n");
}

#[test]
fn run_program_captures_status_and_streams() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("runprog.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (run-program (string "echo") (vector string (string "hello") (string "world")))
    ((Ok out)
      (println (field out status))
      (print (field out stdout)))
    ((Err e) (println e)))
  (match (run-program (string "false") (vector string))
    ((Ok out) (println (field out status)))
    ((Err e) (println e))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // echo succeeds with captured stdout; false exits 1 but is still a
    // successful run — nonzero exit is data, not an error
    assert_eq!(json["stdout"], "0\nhello world\n1\n");
}

#[test]
fn run_program_inherit_leaves_output_on_stdout_and_returns_status() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("runinherit.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (run-program-inherit (string "echo") (vector string (string "hello inherited")))
    ((Ok status) (println status))
    ((Err e) (println e)))
  (match (run-program-inherit (string "false") (vector string))
    ((Ok status) (println status))
    ((Err e) (println e)))
  (match (run-program-inherit (string "definitely-not-a-real-program-xyz") (vector string))
    ((Ok status) (println status))
    ((Err e) (println (contains e "definitely-not-a-real-program-xyz")))))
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
        "hello inherited
0
1
true
"
    );

    let bad = temp.path().join("runinherit_bad_arity.lust");
    write(
        &bad,
        r#"(defn main () unit
  (run-program-inherit "echo" (vector string) "stdin"))
"#,
    );
    let bad_output = run_lust(
        &["check", bad.to_str().unwrap(), "--frontend-only", "--json"],
        temp.path(),
    );
    let bad_json = json_stdout(&bad_output);
    assert!(
        bad_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["code"] == "LST3003"
                && diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains("run-program-inherit")),
        "{bad_json}"
    );
}

#[test]
fn run_program_inherit_inherits_stdin() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("runinherit_stdin.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (run-program-inherit (string "cat") (vector string))
    ((Ok status) (println (fmt "status={}" status)))
    ((Err e) (println e))))
"#,
    );
    let build = run_lust(&["build", source.to_str().unwrap(), "--json"], temp.path());
    let build_json = json_stdout(&build);
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let binary = {
        let path = std::path::PathBuf::from(build_json["binary"].as_str().unwrap());
        if path.is_absolute() {
            path
        } else {
            temp.path().join(path)
        }
    };

    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"stdin-through-child\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "stdin-through-child\nstatus=0\n"
    );
}

#[test]
fn run_program_inherit_inside_generator_still_emits_helper() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("runinherit_gen.lust");
    write(
        &source,
        r#"(defgen inherited-statuses () i64
  (run-program-inherit (string "echo") (vector string (string "generator child")))
  (yield 0))

(defn main () unit
  (for ((status i64) (inherited-statuses))
    (println status)))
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
        "generator child
0
"
    );
}

#[test]
fn run_program_reports_spawn_failures_as_errors() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("runbad.lust");
    write(
        &source,
        r#"(defn main () unit
  (match (run-program (string "definitely-not-a-real-program-xyz") (vector string))
    ((Ok out) (println (field out status)))
    ((Err e) (println (contains e "definitely-not-a-real-program-xyz")))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // the spawn failure names the program, like read-file errors name the path
    assert_eq!(json["stdout"], "true\n");
}

#[test]
fn process_output_is_a_prelude_type_that_cannot_be_redefined() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("redefine.lust");
    write(
        &source,
        "(defstruct ProcessOutput (x i64))\n(defn main () unit pass)\n",
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    // redefinition collides as a duplicate in the root module — the
    // deliberate prelude mechanism, same as Result
    assert!(
        diagnostics.iter().any(|d| d["code"] == "LST2006"),
        "redefining ProcessOutput must collide in the root like Result: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn harness_example_tests_lust_programs_meta_circularly() {
    let temp = tempfile::tempdir().unwrap();
    // a passing case
    let pass = temp.path().join("arith.lust");
    write(&pass, "(defn main () unit\n  (println (+ 2 3)))\n");
    write(&temp.path().join("arith.lust.expected"), "5\n");
    // a failing case
    let fail = temp.path().join("wrong.lust");
    write(&fail, "(defn main () unit\n  (println \"actual\"))\n");
    write(&temp.path().join("wrong.lust.expected"), "expected\n");

    let harness = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/harness.lust");
    let lust_binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/debug/lust");
    let lust = lust_binary.to_str().unwrap().to_owned();
    let output = run_lust(
        &[
            "run",
            harness.to_str().unwrap(),
            "--",
            &lust,
            pass.to_str().unwrap(),
        ],
        temp.path(),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("PASS") && stdout.contains("all tests passed"),
        "passing case must pass through the harness: {stdout} {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run_lust(
        &[
            "run",
            harness.to_str().unwrap(),
            "--",
            &lust,
            fail.to_str().unwrap(),
        ],
        temp.path(),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("FAIL") && stdout.contains("did not match"),
        "mismatched output must fail with detail: {stdout}"
    );
}

#[test]
fn zip_and_enumerate_move_elements_into_pairs() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("zip.lust");
    write(
        &source,
        r#"(defn main () unit
  (for ((pair (Pair usize string)) (enumerate (vector string (string "a") (string "b"))))
    (println (fmt "{}:{}" (field pair first) (field pair second))))
  (for ((pair (Pair string i64)) (zip (vector string (string "x") (string "y")) (vector i64 1 2 3)))
    (println (fmt "{}={}" (field pair first) (field pair second)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // enumerate counts Rust-style; zip truncates at the shorter input —
    // the third element never pairs
    assert_eq!(json["stdout"], "0:a\n1:b\nx=1\ny=2\n");
}

#[test]
fn zip_enumerate_reject_references_with_cost_visible_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("zipref.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((v (vec i64) (vector i64 1 2)))
    (println (len (enumerate (ref v))))))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| {
            d["message"]
                .as_str()
                .unwrap_or("")
                .contains("consumes owned vectors")
        }),
        "references must be rejected with ownership guidance: {}",
        serde_json::to_string_pretty(&json["diagnostics"]).unwrap()
    );
}

#[test]
fn zip_of_empty_is_empty() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("zipempty.lust");
    write(
        &source,
        r#"(defn main () unit
  (println (len (zip (vector i64) (vector string))))
  (println (len (enumerate (vector bool)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json["stdout"], "0\n0\n");
}

#[test]
fn emit_writes_per_module_rust_files_and_rustc_compiles_them() {
    let temp = tempfile::tempdir().unwrap();
    let geometry = temp.path().join("geometry.lust");
    let main = temp.path().join("main.lust");
    write(
        &geometry,
        r#"(defn pub after-eq ((text str)) str
  (match (index-of text "=")
    ((Some at) (slice text (+ at 1)))
    ((None) text)))
"#,
    );
    write(
        &main,
        r#"(mod geometry)

(defn main () unit
  (println (geometry/after-eq "k=v")))
"#,
    );

    let out_dir = temp.path().join("emitted");
    fs::create_dir_all(&out_dir).unwrap();
    let out_main = out_dir.join("main.rs");
    let emit_output = run_lust(
        &[
            "emit",
            main.to_str().unwrap(),
            "-o",
            out_main.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let emit_json = json_stdout(&emit_output);
    assert!(emit_output.status.success(), "{emit_json}");
    let root_rs = fs::read_to_string(&out_main).unwrap();
    let mod_path = out_dir.join("geometry.rs");
    let mod_rs = fs::read_to_string(&mod_path).unwrap();
    assert!(
        root_rs.contains("pub(crate) mod geometry;"),
        "root should declare external module: {root_rs}"
    );
    assert!(
        !root_rs.contains("pub(crate) mod geometry {"),
        "root should not inline module body: {root_rs}"
    );
    assert!(
        mod_rs.contains("crate::__lust_index_of(") && mod_rs.contains("crate::__lust_slice("),
        "module should reference crate-root helpers: {mod_rs}"
    );
    assert_eq!(emit_json["modules"].as_array().unwrap().len(), 1);
    assert_eq!(emit_json["modules"][0]["name"], "geometry");

    let bin = out_dir.join("app");
    let rustc_out = Command::new("rustc")
        .args([
            "--edition=2024",
            out_main.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rustc_out.status.success(),
        "{}",
        String::from_utf8_lossy(&rustc_out.stderr)
    );
    let run_out = Command::new(&bin).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run_out.stdout), "v\n");

    let build_output = run_lust(&["build", main.to_str().unwrap(), "--json"], temp.path());
    let build_json = json_stdout(&build_output);
    assert!(build_output.status.success(), "{build_json}");
    let generated_root = build_json["generatedRust"].as_str().unwrap();
    assert!(
        generated_root.ends_with("target/lust/main.src/main.rs"),
        "unexpected generatedRust: {generated_root}"
    );
    assert!(
        temp.path()
            .join("target/lust/main.src/geometry.rs")
            .exists(),
        "sibling module .rs should be written next to main.rs"
    );
}

#[test]
fn backend_diagnostic_remaps_span_in_separate_module_file() {
    let temp = tempfile::tempdir().unwrap();
    let helper = temp.path().join("helper.lust");
    let main = temp.path().join("main.lust");
    write(
        &helper,
        r#"(defn consume ((s string)) unit
  (println s))

(defn pub ok-fn () unit
  (let ((name string (string "ok")))
    (consume name)))
"#,
    );
    write(
        &main,
        r#"(mod helper)

(defn main () unit
  (helper/ok-fn))
"#,
    );

    let clean = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let clean_json = json_stdout(&clean);
    assert_eq!(clean_json["ok"], true, "{clean_json}");

    // Modify only helper.lust to introduce a use-after-move error; cache key
    // must invalidate and rustc span must remap into helper.lust (not main.lust).
    let broken_helper = r#"(defn consume ((s string)) unit
  (println s))

(defn pub ok-fn () unit
  (let ((name string (string "ok")))
    (consume name)
    (consume name)))
"#;
    write(&helper, broken_helper);

    let broken = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let broken_json = json_stdout(&broken);
    assert_eq!(broken_json["ok"], false, "{broken_json}");
    let diag = broken_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["backendCode"] == "E0382")
        .unwrap_or_else(|| panic!("expected E0382 in {broken_json}"));
    assert_eq!(
        diag["file"].as_str().unwrap(),
        helper.to_str().unwrap(),
        "diagnostic should point at helper.lust: {diag}"
    );
    let start = diag["span"]["startByte"].as_u64().unwrap() as usize;
    let end = diag["span"]["endByte"].as_u64().unwrap() as usize;
    assert_eq!(
        &broken_helper[start..end],
        "name",
        "span should slice the moved binding inside helper.lust: {diag}"
    );
}

#[test]
fn subdir_modules_compile_emit_and_remap_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let math_dir = temp.path().join("math");
    fs::create_dir_all(&math_dir).unwrap();
    let ops = math_dir.join("ops.lust");
    let vec2 = math_dir.join("vec2.lust");
    let main = temp.path().join("main.lust");

    write(
        &ops,
        r#"(defmacro pub double (x)
  (quasiquote (+ (unquote x) (unquote x))))

(defn pub add2 ((a i64) (b i64)) i64
  (+ a b))
"#,
    );
    write(
        &vec2,
        r#"(mod math/ops)

(defstruct pub Vec2
  (x i64)
  (y i64))

(defn pub norm-sq ((v Vec2)) i64
  (+ (math/ops/double (field v x)) (math/ops/add2 (field v y) 0)))
"#,
    );
    write(
        &main,
        r#"(mod math/vec2)

(defn main () unit
  (let ((v math/vec2/Vec2 (make math/vec2/Vec2 (x 3) (y 4))))
    (println (math/vec2/norm-sq v))))
"#,
    );

    let run = run_lust(&["run", main.to_str().unwrap(), "--json"], temp.path());
    let run_json = json_stdout(&run);
    assert!(run.status.success(), "{run_json}");
    assert_eq!(run_json["stdout"], "10\n");

    let out_dir = temp.path().join("emitted");
    fs::create_dir_all(&out_dir).unwrap();
    let out_main = out_dir.join("main.rs");
    let emit = run_lust(
        &[
            "emit",
            main.to_str().unwrap(),
            "-o",
            out_main.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let emit_json = json_stdout(&emit);
    assert!(emit.status.success(), "{emit_json}");
    let root_rs = fs::read_to_string(&out_main).unwrap();
    assert!(
        root_rs.contains("#[path = \"math/vec2.rs\"]\npub(crate) mod math__vec2;"),
        "expected #[path] declaration for nested module: {root_rs}"
    );
    assert!(out_dir.join("math/vec2.rs").is_file());
    assert!(out_dir.join("math/ops.rs").is_file());

    let bin = out_dir.join("app");
    let rustc_out = Command::new("rustc")
        .args([
            "--edition=2024",
            out_main.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rustc_out.status.success(),
        "{}",
        String::from_utf8_lossy(&rustc_out.stderr)
    );
    let bin_out = Command::new(&bin).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&bin_out.stdout), "10\n");

    let broken_vec2 = r#"(mod math/ops)

(defstruct pub Vec2
  (x i64)
  (y i64))

(defn consume ((s string)) unit
  (println s))

(defn pub norm-sq ((v Vec2)) i64
  (let ((label string (string "vec")))
    (consume label)
    (consume label)
    (+ (math/ops/double (field v x)) (math/ops/add2 (field v y) 0))))
"#;
    write(&vec2, broken_vec2);
    let broken = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let broken_json = json_stdout(&broken);
    assert_eq!(broken_json["ok"], false, "{broken_json}");
    let diag = broken_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["backendCode"] == "E0382")
        .unwrap_or_else(|| panic!("expected E0382 in {broken_json}"));
    assert_eq!(diag["file"].as_str().unwrap(), vec2.to_str().unwrap());
    let start = diag["span"]["startByte"].as_u64().unwrap() as usize;
    let end = diag["span"]["endByte"].as_u64().unwrap() as usize;
    assert_eq!(&broken_vec2[start..end], "label");
}

#[test]
fn subdir_modules_reject_traversal_and_invalid_segments() {
    let temp = tempfile::tempdir().unwrap();
    let main = temp.path().join("main.lust");
    write(
        &main,
        r#"(mod ../evil)
(mod math//vec2)

(defn main () unit
  (println 1))
"#,
    );
    let output = run_lust(&["check", main.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["ok"], false, "{json}");
    let codes: Vec<&str> = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert_eq!(
        codes.iter().filter(|c| **c == "LST6004").count(),
        2,
        "expected two LST6004 diagnostics: {json}"
    );
}

#[test]
fn manifest_loads_path_dependency_and_enforces_rustc_pin() {
    let temp = tempfile::tempdir().unwrap();
    let util_src = temp.path().join("util/src");
    let app_src = temp.path().join("app/src");
    fs::create_dir_all(&util_src).unwrap();
    fs::create_dir_all(&app_src).unwrap();

    write(
        &temp.path().join("util/lust.toml"),
        r#"[package]
name = "util"
version = "0.1.0"
entry = "src/lib.lust"
"#,
    );
    write(
        &util_src.join("internal.lust"),
        r#"(defn pub bump ((x i64)) i64
  (+ x 1))
"#,
    );
    write(
        &util_src.join("lib.lust"),
        r#"(mod internal)

(defn pub greet ((n i64)) i64
  (* 2 (internal/bump n)))
"#,
    );
    let manifest_path = temp.path().join("app/lust.toml");
    write(
        &manifest_path,
        r#"[package]
name = "my-app"
version = "0.1.0"
entry = "src/main.lust"

[build]
edition = "2024"

[dependencies]
util = { path = "../util" }
"#,
    );
    write(
        &app_src.join("main.lust"),
        r#"(mod util)

(defn main () unit
  (println (util/greet 20)))
"#,
    );

    let app_dir = temp.path().join("app");
    let run = run_lust(&["run", app_dir.to_str().unwrap(), "--json"], temp.path());
    let run_json = json_stdout(&run);
    assert!(run.status.success(), "{run_json}");
    assert_eq!(run_json["stdout"], "42\n");
    assert_eq!(
        run_json["binary"].as_str().unwrap(),
        "target/lust/my-app",
        "manifest package name should name the output binary: {run_json}"
    );

    write(
        &manifest_path,
        r#"[package]
name = "my-app"
version = "0.1.0"
entry = "src/main.lust"

[build]
rustc_version = "0.0.0-impossible"

[dependencies]
util = { path = "../util" }
"#,
    );
    let pinned = run_lust(
        &["check", manifest_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let pinned_json = json_stdout(&pinned);
    assert_eq!(pinned_json["ok"], false, "{pinned_json}");
    assert!(
        pinned_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6021"),
        "expected LST6021 for rustc version pin mismatch: {pinned_json}"
    );

    write(&manifest_path, "[package]\nbad line without equals\n");
    let malformed = run_lust(
        &["check", manifest_path.to_str().unwrap(), "--json"],
        temp.path(),
    );
    let malformed_json = json_stdout(&malformed);
    assert_eq!(malformed_json["ok"], false, "{malformed_json}");
    assert!(
        malformed_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6020"
                && d["file"].as_str() == Some(manifest_path.to_str().unwrap())),
        "expected LST6020 pointing at lust.toml: {malformed_json}"
    );
}

#[test]
fn hashmaps_count_lookup_iterate_and_compose() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("maps.lust");
    write(
        &source,
        r#"(defstruct Key
  (name string)
  (id i64))

(defenum Shade
  (Red)
  (Custom string))

;; Insert-or-increment through map-get-mut: the canonical counting loop.
(defn count-word ((counts (mutref (hashmap string i64))) (word string)) unit
  (match (map-get-mut counts word)
    ((Some v) (set! (deref v) (+ (deref v) 1)))
    ((None) (map-insert! counts word 1))))

;; Generic frequency table: the Hash bound enables every key operation.
(defn freq-of ((K Hash)) ((xs (vec K)) (needle K)) i64
  (let ((mut counts (hashmap K i64) (hashmap K i64)))
    (for ((x K) xs)
      (match (map-get-mut (mutref counts) x)
        ((Some v) (set! (deref v) (+ (deref v) 1)))
        ((None) (map-insert! counts x 1))))
    (unwrap-or (map-get counts needle) 0)))

(defn sum-values ((counts (ref (hashmap string i64)))) i64
  (let ((mut total i64 0))
    (for ((p (Pair (ref string) (ref i64))) counts)
      (set! total (+ total (deref (field p second)))))
    total))

(defn bump-values ((counts (mutref (hashmap string i64)))) unit
  (for ((p (Pair (ref string) (mutref i64))) counts)
    (set! (deref (field p second)) (+ (deref (field p second)) 10))))

(defn main () unit
  (let ((mut counts (hashmap string i64) (hashmap string i64)))
    (count-word (mutref counts) "hello")
    (count-word (mutref counts) "world")
    (count-word (mutref counts) "hello")
    ;; str literals look up string keys zero-cost — no allocation.
    (println (map-get counts "hello"))
    (println (map-get counts "missing"))
    (println (map-contains? counts "world"))
    (println (len counts))
    (println (map-remove! counts "world"))
    (println (len counts))
    ;; shared then mutable iteration through reference parameters
    (println (sum-values (ref counts)))
    (bump-values (mutref counts))
    (println (sum-values (ref counts)))
    ;; owned iteration consumes, order-independent aggregation
    (let ((mut keys i64 0))
      (for ((p (Pair string i64)) counts)
        (set! keys (+ keys 1)))
      (println keys)))
  ;; generic frequency over strings and integers
  (println (freq-of (vector string "a" "b" "a") "a"))
  (println (freq-of (vector i64 1 2 2 2) 2))
  ;; user struct keys: derives appear when contents admit them
  (let ((mut m (hashmap Key i64) (hashmap Key i64)))
    (map-insert! m (make Key (name "x") (id 1)) 100)
    (println (map-get m (make Key (name "x") (id 1))))
    (println (map-contains? m (make Key (name "y") (id 1)))))
  ;; enum keys with payloads
  (let ((mut m (hashmap Shade i64) (hashmap Shade i64)))
    (map-insert! m (Custom "x") 10)
    (map-insert! m (Red) 20)
    (println (map-get m (Custom "x"))))
  ;; sets: dedup, membership, removal truth, iteration
  (let ((mut s (hashset i64) (hashset i64)))
    (set-insert! s 10)
    (set-insert! s 20)
    (set-insert! s 10)
    (println (len s))
    (println (set-contains? s 10))
    (println (set-remove! s 10))
    (println (set-contains? s 10))
    (let ((mut total i64 0))
      (for ((x (ref i64)) (ref s))
        (set! total (+ total (deref x))))
      (println total)))
  ;; integer-keyed maps infer literal keys to the key type
  (let ((mut scores (hashmap u32 string) (hashmap u32 string)))
    (map-insert! scores 42 "answer")
    (println (map-contains? scores 42)))
  ;; composite values mutate in place through map-get-mut
  (let ((mut lists (hashmap string (vec i64)) (hashmap string (vec i64))))
    (map-insert! lists "evens" (vector i64 2 4))
    (match (map-get-mut (mutref lists) "evens")
      ((Some v) (push! (deref v) 6))
      ((None) pass))
    (match (map-get-ref lists "evens")
      ((Some v) (println (len (deref v))))
      ((None) (println -1))))
  ;; cloning and equality are structural
  (let ((mut a (hashmap string i64) (hashmap string i64))
        (mut b (hashmap string i64) (hashmap string i64)))
    (map-insert! a "x" 1)
    (map-insert! b "x" 1)
    (println (= a b))
    (println (len (clone a)))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["exitCode"], 0, "program failed: {}", json);
    let stdout = json["stdout"].as_str().unwrap();
    assert_eq!(
        stdout,
        concat!(
            "Some(2)\n",   // map-get copy on hello
            "None\n",      // missing key
            "true\n",      // contains world
            "2\n",         // len before remove
            "Some(1)\n",   // remove world returns owned value
            "1\n",         // len after remove
            "2\n",         // sum-values shared iteration (hello=2)
            "12\n",        // sum after bump (+10)
            "1\n",         // owned iteration key count
            "2\n",         // freq-of strings
            "3\n",         // freq-of integers
            "Some(100)\n", // struct key hit
            "false\n",     // struct key miss
            "Some(10)\n",  // enum key
            "2\n",         // set dedup len
            "true\n",      // set contains before remove
            "true\n",      // set-remove! truth
            "false\n",     // set contains after remove
            "20\n",        // set iteration sum
            "true\n",      // u32-keyed contains
            "3\n",         // vector grown in place
            "true\n",      // map equality
            "1\n",         // cloned map len
        ),
        "unexpected stdout: {}",
        stdout
    );
}

#[test]
fn hashmap_diagnostics_cover_bounds_mutability_and_shapes() {
    let temp = tempfile::tempdir().unwrap();

    // Missing Hash bound on a type parameter is a frontend error.
    let nobound = temp.path().join("nobound.lust");
    write(
        &nobound,
        r#"(defn freq-of (K) ((xs (vec K)) (needle K)) i64
  (let ((mut counts (hashmap K i64) (hashmap K i64)))
    (for ((x K) xs)
      (map-insert! counts x 1))
    (unwrap-or (map-get counts needle) 0)))
"#,
    );
    let output = run_lust(&["check", nobound.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3043") && stderr.contains("Hash bound"),
        "expected LST3043 hash bound guidance, got: {}",
        stderr
    );

    // Non-Copy values refuse copy-mode lookup; shared references refuse mutation.
    let shapes = temp.path().join("shapes.lust");
    write(
        &shapes,
        r#"(defn main () unit
  (let ((mut m (hashmap string (vec i64)) (hashmap string (vec i64))))
    (println (map-get m "a"))))
"#,
    );
    let output = run_lust(&["check", shapes.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3019") && stderr.contains("map-get-ref"),
        "expected LST3019 copy refusal, got: {}",
        stderr
    );

    let sharedmut = temp.path().join("sharedmut.lust");
    write(
        &sharedmut,
        r#"(defn main () unit
  (let ((mut m (hashmap string i64) (hashmap string i64)))
    (map-insert! m "a" 1)
    (let ((r (ref (hashmap string i64)) (ref m)))
      (println (map-get-mut r "a")))))
"#,
    );
    let output = run_lust(&["check", sharedmut.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3005") && stderr.contains("shared reference"),
        "expected LST3005 shared-ref refusal, got: {}",
        stderr
    );

    // Wrong operand shapes are frontend type errors.
    let wrongshape = temp.path().join("wrongshape.lust");
    write(
        &wrongshape,
        r#"(defn main () unit
  (let ((v (vec i64) (vector i64 1)))
    (println (map-get v 0))))
"#,
    );
    let output = run_lust(&["check", wrongshape.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3004") && stderr.contains("requires a hashmap"),
        "expected LST3004 shape error, got: {}",
        stderr
    );

    // Mutable set iteration does not exist — HashSet has no iter_mut.
    let mutset = temp.path().join("mutset.lust");
    write(
        &mutset,
        r#"(defn main () unit
  (let ((mut s (hashset i64) (hashset i64)))
    (set-insert! s 1)
    (for ((x (mutref i64)) (mutref s))
      (set! (deref x) 5))))
"#,
    );
    let output = run_lust(&["check", mutset.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST3030"),
        "expected LST3030 iteration refusal, got: {}",
        stderr
    );

    // Float keys are rejected by rustc as the concrete-instantiation
    // authority — the remapped error names the missing traits.
    let floatkey = temp.path().join("floatkey.lust");
    write(
        &floatkey,
        r#"(defn main () unit
  (let ((mut m (hashmap f64 i64) (hashmap f64 i64)))
    (map-insert! m 1.5 3)))
"#,
    );
    let output = run_lust(&["check", floatkey.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LST5001") && stderr.contains("Hash"),
        "expected remapped rustc Hash bound error, got: {}",
        stderr
    );
}

#[test]
fn hashmap_derives_reach_through_user_types() {
    let temp = tempfile::tempdir().unwrap();
    // A struct holding a hashmap derives Eq (equality works) but not Hash
    // (key use fails); the blocker reaches through nested user types.
    let source = temp.path().join("uses.lust");
    write(
        &source,
        r#"(defstruct Inventory
  (name string)
  (stock (hashmap string i64)))

(defn main () unit
  (let ((a Inventory (make Inventory (name "x") (stock (hashmap string i64))))
        (b Inventory (make Inventory (name "x") (stock (hashmap string i64)))))
    (println (= a b))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["stdout"], "true\n", "equality failed: {}", json);

    let keyuse = temp.path().join("keyuse.lust");
    write(
        &keyuse,
        r#"(defstruct Inventory
  (name string)
  (stock (hashmap string i64)))
(defstruct Nested
  (inv Inventory))
(defn main () unit
  (let ((mut m (hashmap Nested i64) (hashmap Nested i64)))
    (map-insert! m (make Nested (inv (make Inventory (name "x") (stock (hashmap string i64))))) 1)))
"#,
    );
    let output = run_lust(&["check", keyuse.to_str().unwrap()], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Hash") && !output.status.success(),
        "expected transitive Hash blockage, got: {}",
        stderr
    );
}

#[test]
fn vector_sorting_runs_correctly() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("sorting.lust");
    write(
        &source,
        r#"(defstruct Count
  (word string)
  (n i64))

;; Generic three-way comparison: the Ord bound enables cmp.
(defn max-of ((T Ord)) ((a T) (b T)) T
  (match (cmp a b)
    ((Less) b)
    ((Equal) a)
    ((Greater) a)))

(defn sort-generic ((T Ord)) ((values (mutref (vec T)))) unit
  (sort! (deref values)))

(defn main () unit
  ;; primitive ascending sorts
  (let ((mut nums (vec i64) (vector i64 3 1 4 1 5 9 2 6)))
    (sort! nums)
    (println nums))
  (let ((mut words (vec string) (vector string "pear" "apple" "banana")))
    (sort! words)
    (println words))
  (let ((mut chars (vec char) (vector char 'z' 'a' 'm')))
    (sort-generic (mutref chars))
    (println chars))
  (let ((mut bools (vec bool) (vector bool true false true)))
    (sort! bools)
    (println bools))
  ;; generic cmp on integers and strings
  (println (max-of 3 7))
  (println (max-of "xyz" "abc"))
  ;; cmp peels references transparently
  (let ((x i64 5) (y i64 9))
    (println (match (cmp (ref x) (ref y))
      ((Less) "less") ((Equal) "eq") ((Greater) "gt"))))
  ;; struct comparator: frequency descending, word ascending on ties
  (let ((mut entries (vec Count)
         (vector Count (make Count (word "pear") (n 2))
                       (make Count (word "apple") (n 2))
                       (make Count (word "fig") (n 7)))))
    (sort-by! entries (fn ((a (ref Count)) (b (ref Count)))
      (match (cmp (field (deref b) n) (field (deref a) n))
        ((Equal) (cmp (field (deref a) word) (field (deref b) word)))
        ((Less) (Less))
        ((Greater) (Greater)))))
    (for ((entry Count) entries)
      (println (field entry word))))
  ;; comparator capturing the environment
  (let ((ascending bool false)
        (mut nums (vec i64) (vector i64 1 8 3)))
    (sort-by! nums (fn ((a (ref i64)) (b (ref i64)))
      (if ascending (cmp (deref a) (deref b)) (cmp (deref b) (deref a)))))
    (println nums))
  ;; the float escape hatch: NaN policy is the user's explicit choice
  (let ((mut floats (vec f64) (vector f64 2.5 1.5 3.0)))
    (sort-by! floats (fn ((a (ref f64)) (b (ref f64)))
      (if (< (deref a) (deref b)) (Less)
        (if (> (deref a) (deref b)) (Greater) (Equal)))))
    (println floats))
  ;; stability: equal keys keep insertion order
  (let ((mut pairs (vec Count)
        (vector Count (make Count (word "first") (n 1))
                      (make Count (word "second") (n 1))
                      (make Count (word "third") (n 1)))))
    (sort-by! pairs (fn ((a (ref Count)) (b (ref Count)))
      (cmp (field (deref a) n) (field (deref b) n))))
    (for ((entry Count) pairs)
      (println (field entry word))))
  ;; field places and empty vectors sort fine
  (let ((mut empty (vec i64) (vector i64)))
    (sort! empty)
    (println (len empty))))
"#,
    );
    let output = run_lust(&["run", source.to_str().unwrap(), "--json"], temp.path());
    let json = json_stdout(&output);
    assert_eq!(json["exitCode"], 0, "program failed: {}", json);
    let stdout = json["stdout"].as_str().unwrap();
    assert_eq!(
        stdout,
        concat!(
            "[1, 1, 2, 3, 4, 5, 6, 9]\n",
            "[\"apple\", \"banana\", \"pear\"]\n",
            "['a', 'm', 'z']\n",
            "[false, true, true]\n",
            "7\n",
            "xyz\n",
            "less\n",
            "fig\n",
            "apple\n",
            "pear\n",
            "[8, 3, 1]\n",
            "[1.5, 2.5, 3.0]\n",
            "first\n",
            "second\n",
            "third\n",
            "0\n",
        ),
        "unexpected stdout: {}",
        stdout
    );
}

#[test]
fn dev_profile_overrides_manifest_release() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    write(
        &app.join("lust.toml"),
        r#"[package]
name = "profapp"
version = "0.1.0"
entry = "src/main.lust"

[build]
release = true
"#,
    );
    write(
        &app.join("src/main.lust"),
        r#"(defn main () unit
  (cfg-if (release (println "release-mode"))
    (else (println "dev-mode"))))
"#,
    );

    // Default: manifest release = true pins the release profile.
    let default_run = run_lust(&["run", ".", "--json"], &app);
    let default_json = json_stdout(&default_run);
    assert!(default_run.status.success(), "{default_json}");
    assert_eq!(default_json["stdout"], "release-mode\n", "{default_json}");

    // --dev inverts the manifest pin: cfg(release) is off and the
    // reported profile flips to dev.
    let dev_run = run_lust(&["run", "--dev", ".", "--json"], &app);
    let dev_json = json_stdout(&dev_run);
    assert!(dev_run.status.success(), "{dev_json}");
    assert_eq!(dev_json["stdout"], "dev-mode\n", "{dev_json}");

    let dev_build = run_lust(&["build", "--dev", ".", "--json"], &app);
    let dev_build_json = json_stdout(&dev_build);
    assert!(dev_build.status.success(), "{dev_build_json}");
    assert_eq!(dev_build_json["release"], false, "{dev_build_json}");

    let release_build = run_lust(&["build", ".", "--json"], &app);
    let release_build_json = json_stdout(&release_build);
    assert_eq!(release_build_json["release"], true, "{release_build_json}");

    // --dev and --release are mutually exclusive at the CLI surface.
    let conflict = run_lust(&["build", "--dev", "--release", "."], &app);
    assert!(
        !conflict.status.success(),
        "conflicting flags must fail: {}",
        String::from_utf8_lossy(&conflict.stdout)
    );
    let conflict_stderr = String::from_utf8_lossy(&conflict.stderr);
    assert!(
        conflict_stderr.contains("cannot be used with"),
        "clap conflict diagnostic expected: {conflict_stderr}"
    );
}
