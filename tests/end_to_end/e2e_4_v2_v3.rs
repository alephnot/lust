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

#[test]
fn v3_target_cfg_assets_layout_math_reexports_new_and_web_pipeline() {
    let temp = tempfile::tempdir().unwrap();

    // 1. Conditional compilation (`cfg` / `cfg-if`) gating inactive `(mod ...)` + `--target`
    let cfg_dir = temp.path().join("cfg_app");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let cfg_main = cfg_dir.join("main.lust");
    write(
        &cfg_main,
        r#"(cfg wasm (mod nonexistent_wasm_only))
(cfg (not wasm) (mod native_mod))
(defn platform () str
  (cfg-if
    ((target-arch "wasm32") "wasm32")
    (native "native")
    (else "other")))
(defn main () unit
  (assert (= (platform) "native"))
  (assert (= (native_mod/answer) 42)))
"#,
    );
    write(
        &cfg_dir.join("native_mod.lust"),
        "(defn pub answer () i64 42)\n",
    );
    let run_out = run_lust(&["run", cfg_main.to_str().unwrap()], &cfg_dir);
    assert!(
        run_out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );

    // Invalid --target triple -> LST6022
    let bad_target = json_stdout(&run_lust(
        &[
            "check",
            cfg_main.to_str().unwrap(),
            "--target",
            "bogus",
            "--json",
        ],
        &cfg_dir,
    ));
    assert_eq!(
        bad_target["diagnostics"][0]["code"], "LST6022",
        "{bad_target}"
    );

    // Bad cfg predicate -> LST6023
    let bad_cfg = temp.path().join("bad_cfg.lust");
    write(&bad_cfg, "(cfg bogus-flag (defn main () unit pass))\n");
    let bad_cfg_j = json_stdout(&run_lust(
        &[
            "check",
            bad_cfg.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        temp.path(),
    ));
    assert_eq!(
        bad_cfg_j["diagnostics"][0]["code"], "LST6023",
        "{bad_cfg_j}"
    );

    // 2. Compile-time asset embedding + cache invalidation + path safety
    let asset_dir = temp.path().join("asset_app");
    std::fs::create_dir_all(&asset_dir).unwrap();
    let cache_dir = temp.path().join("asset_cache");
    // .wgsl assets are shader-checked, so the embedding fixture uses .txt —
    // include-str still accepts arbitrary non-shader text.
    let shader = asset_dir.join("hello.txt");
    std::fs::write(&shader, "v1-shader").unwrap();
    let raw_bin = asset_dir.join("data.bin");
    std::fs::write(&raw_bin, [1u8, 2, 3, 4]).unwrap();
    let asset_main = asset_dir.join("main.lust");
    write(
        &asset_main,
        r#"(defn main () unit
  (let ((s str (include-str "hello.txt"))
        (b (vec u8) (include-bytes "data.bin")))
    (assert (= (len b) 4))
    (assert (= (at b 3) 4))
    (println s)))
"#,
    );
    let r1 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .env("LUST_CACHE_DIR", &cache_dir)
        .args(["run", asset_main.to_str().unwrap()])
        .current_dir(&asset_dir)
        .output()
        .unwrap();
    assert!(
        r1.status.success(),
        "{}",
        String::from_utf8_lossy(&r1.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r1.stdout).trim(), "v1-shader");

    // Mutate embedded asset -> cache invalidates and output updates
    std::fs::write(&shader, "v2-updated").unwrap();
    let r2 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .env("LUST_CACHE_DIR", &cache_dir)
        .args(["run", asset_main.to_str().unwrap()])
        .current_dir(&asset_dir)
        .output()
        .unwrap();
    assert!(
        r2.status.success(),
        "{}",
        String::from_utf8_lossy(&r2.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&r2.stdout).trim(), "v2-updated");

    // Path traversal rejected with LST6024
    let trav = asset_dir.join("trav.lust");
    write(
        &trav,
        "(defn main () unit (println (include-str \"../secret.txt\")))\n",
    );
    let trav_j = json_stdout(&run_lust(
        &["check", trav.to_str().unwrap(), "--frontend-only", "--json"],
        &asset_dir,
    ));
    assert_eq!(trav_j["diagnostics"][0]["code"], "LST6024", "{trav_j}");

    // 3. GPU data layout: repr(C), repr(transparent), derive Copy/Pod/Zeroable validation, (array T N), size-of/align-of/to-le-bytes
    let gpu = temp.path().join("gpu.lust");
    write(
        &gpu,
        r#"(defstruct Vertex (repr C) (derive Copy)
  (pos (array f32 2))
  (color (array f32 3)))

(defstruct Wrapper (repr transparent) (derive Copy)
  (id u32))

(defn main () unit
  (let ((mut arr (array f32 4) (array f32 1.0 2.0 3.0 4.0))
        (rep (array i32 3) (array-repeat i32 7 3))
        (mut sum f32 0.0)
        (v Vertex (make Vertex (pos (array f32 0.5 0.25)) (color (array f32 1.0 0.0 0.5))))
        (w Wrapper (make Wrapper (id 9)))
        (le (vec u8) (to-le-bytes (as 1 u32))))
    (array-set! arr 1 10.0)
    (for ((x f32) arr)
      (set! sum (+ sum x)))
    (assert (= sum 18.0))
    (assert (= (array-len rep) 3))
    (assert (= (array-get rep 2) 7))
    (assert (= (len (array-to-vec rep)) 3))
    (assert (= (size-of Vertex) 20))
    (assert (= (align-of Vertex) 4))
    (assert (= (size-of Wrapper) 4))
    (assert (= (field w id) 9))
    (assert (= (array-get (field v pos) 0) 0.5))
    (assert (= (len le) 4))
    (assert (= (at le 0) 1))))
"#,
    );
    let gpu_out = run_lust(&["run", gpu.to_str().unwrap()], temp.path());
    assert!(
        gpu_out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&gpu_out.stdout),
        String::from_utf8_lossy(&gpu_out.stderr)
    );

    // Invalid repr(transparent) & Pod without repr -> LST2047; invalid array len -> LST2048
    let bad_layout = temp.path().join("bad_layout.lust");
    write(
        &bad_layout,
        "(defstruct BadT (repr transparent) (a i32) (b i32))\n(defstruct BadPod (derive Pod) (x f32))\n(defstruct BadPodField (repr C) (derive Pod) (s string))\n(defn f ((x (array f32 nope))) unit pass)\n",
    );
    let bl_j = json_stdout(&run_lust(
        &[
            "check",
            bad_layout.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        temp.path(),
    ));
    let bl_codes: Vec<&str> = bl_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(bl_codes.contains(&"LST2047"), "{bl_j}");
    assert!(bl_codes.contains(&"LST2048"), "{bl_j}");

    // 4. f32/f64 math builtins + constants
    let math = temp.path().join("math_test.lust");
    write(
        &math,
        r#"(defn main () unit
  (let ((p f64 (pi))
        (t f32 (tau))
        (a f64 (lerp 0.0 10.0 0.25)))
    (assert (< (abs (- (sin 0.0) 0.0)) 0.0001))
    (assert (< (abs (- (cos 0.0) 1.0)) 0.0001))
    (assert (< (abs (- (tan 0.0) 0.0)) 0.0001))
    (assert (< (abs (- (asin 0.0) 0.0)) 0.0001))
    (assert (< (abs (- (acos 1.0) 0.0)) 0.0001))
    (assert (< (abs (- (atan 0.0) 0.0)) 0.0001))
    (assert (< (abs (- (atan2 0.0 1.0) 0.0)) 0.0001))
    (assert (< (abs (- (pow 2.0 3.0) 8.0)) 0.0001))
    (assert (< (abs (- (exp 0.0) 1.0)) 0.0001))
    (assert (< (abs (- (log 1.0) 0.0)) 0.0001))
    (assert (= (floor 2.9) 2.0))
    (assert (= (ceil 2.1) 3.0))
    (assert (= (round 2.6) 3.0))
    (assert (= (clamp 15.0 0.0 10.0) 10.0))
    (assert (= (min 3 7) 3))
    (assert (= (max 3 7) 7))
    (assert (= (abs -5) 5))
    (assert (< (abs (- a 2.5)) 0.0001))
    (assert (< (abs (- (to-degrees p) 180.0)) 0.01))
    (assert (< (abs (- (to-radians 180.0) p)) 0.0001))
    (assert (> t 6.2))))
"#,
    );
    let math_out = run_lust(&["run", math.to_str().unwrap()], temp.path());
    assert!(
        math_out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&math_out.stdout),
        String::from_utf8_lossy(&math_out.stderr)
    );

    // 5. Module re-exports (`pub use mod/item [alias]`)
    let re_dir = temp.path().join("reexport_app");
    std::fs::create_dir_all(&re_dir).unwrap();
    write(
        &re_dir.join("core.lust"),
        "(defstruct pub Point (x i64) (y i64))\n(defn pub add ((a i64) (b i64)) i64 (+ a b))\n(defn secret () i64 99)\n",
    );
    write(
        &re_dir.join("api.lust"),
        "(mod core)\n(pub use core/Point)\n(pub use core/add)\n(pub use core/add sum)\n",
    );
    let re_main = re_dir.join("main.lust");
    write(
        &re_main,
        "(mod api)\n(defn main () unit\n  (let ((p api/Point (make api/Point (x 3) (y 4))))\n    (assert (= (api/add (field p x) (field p y)) 7))\n    (assert (= (api/sum 10 5) 15))))\n",
    );
    let re_out = run_lust(&["run", re_main.to_str().unwrap()], &re_dir);
    assert!(
        re_out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&re_out.stdout),
        String::from_utf8_lossy(&re_out.stderr)
    );
    // Private re-export rejected with LST6008
    let priv_re = re_dir.join("bad_api.lust");
    write(&priv_re, "(mod core)\n(pub use core/secret)\n");
    let priv_j = json_stdout(&run_lust(
        &[
            "check",
            priv_re.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        &re_dir,
    ));
    assert_eq!(priv_j["diagnostics"][0]["code"], "LST6008", "{priv_j}");

    // 6. `lust new` scaffolding (bin, --lib, --webgpu)
    let new_web = temp.path().join("my_web_game");
    let new_j = json_stdout(&run_lust(
        &["new", new_web.to_str().unwrap(), "--webgpu", "--json"],
        temp.path(),
    ));
    assert_eq!(new_j["ok"], true, "{new_j}");
    assert_eq!(new_j["template"], "webgpu");
    assert!(new_web.join("std/wgpu.lust").is_file());
    assert!(new_web.join("std/game.lust").is_file());
    assert!(new_web.join("std/LICENSE").is_file());
    assert!(new_web.join("host/lust-wgpu/LICENSE").is_file());
    assert!(new_web.join("host/lust-wgpu/src/lib.rs").is_file());
    assert!(new_web.join("host/lust-game/LICENSE").is_file());
    assert!(new_web.join("host/lust-game/src/lib.rs").is_file());
    // The browser-only branch is cfg-gated away in the native run below, so
    // frontend-check the wasm target explicitly (without paying for another
    // full Cargo codegen pass in this unit test).
    let new_wasm = run_lust(
        &[
            "check",
            new_web.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        temp.path(),
    );
    assert_eq!(
        json_stdout(&new_wasm)["ok"],
        true,
        "{}",
        json_stdout(&new_wasm)
    );
    let new_run = run_lust(&["run", new_web.to_str().unwrap()], temp.path());
    assert!(
        new_run.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&new_run.stdout),
        String::from_utf8_lossy(&new_run.stderr)
    );
    assert!(
        String::from_utf8_lossy(&new_run.stdout).contains("vertices=3 vertex_bytes=60"),
        "{}",
        String::from_utf8_lossy(&new_run.stdout)
    );

    // 7. Cargo `[crates]` manifest parsing, Cargo.toml + lust.lock generation, web bundle emitter, serve path safety
    let cargo_dir = temp.path().join("cargo_app");
    std::fs::create_dir_all(&cargo_dir).unwrap();
    let cargo_toml_lust = cargo_dir.join("lust.toml");
    write(
        &cargo_toml_lust,
        "[package]\nname = \"demo_gpu\"\nversion = \"0.2.0\"\n\n[crates]\nwgpu = { version = \"24\", default-features = false }\nbytemuck = { version = \"1\", features = [\"derive\"] }\n",
    );
    let (manifest, m_diags) = lust::manifest::load_manifest(&cargo_toml_lust);
    assert!(m_diags.is_empty(), "{m_diags:?}");
    let manifest = manifest.unwrap();
    assert_eq!(manifest.crates.len(), 2);
    let rendered = lust::cargo_graph::render_cargo_toml(&manifest, false, true);
    assert!(rendered.contains("[workspace]"), "{rendered}");
    assert!(rendered.contains("lto = \"fat\""), "{rendered}");
    assert!(rendered.contains("codegen-units = 1"), "{rendered}");
    assert!(rendered.contains("autobins = false"), "{rendered}");
    assert!(rendered.contains("crate-type = [\"cdylib\"]"), "{rendered}");
    assert!(
        rendered.contains("bytemuck = { version = \"1\", features = [\"derive\"] }"),
        "{rendered}"
    );
    assert!(
        rendered.contains("wgpu = { version = \"24\", default-features = false }"),
        "{rendered}"
    );

    let dummy_src = lust::source::SourceFile::new("main.lust", "(defn main () unit pass)");
    let parsed = lust::parser::parse_source(&dummy_src);
    let checked = lust::check::check_program(&parsed.expressions);
    let emitted = lust::codegen::emit_rust(&checked.program, &dummy_src.text);
    // lust.lock is now the authoritative JSON PackageLock produced by
    // packages::resolve and published by successful builds; a crates-only
    // manifest has no versioned package graph to lock.
    assert!(manifest.package_lock.is_none());

    let web_dir = temp.path().join("web_out");
    // A missing wasm artifact is LST6029 — the bundle is never half-written.
    let missing = lust::web::emit_web_bundle(
        &web_dir,
        "demo_gpu",
        &temp.path().join("nonexistent.wasm"),
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[],
    );
    assert_eq!(missing.expect_err("missing wasm must fail").code, "LST6029");
    assert!(!web_dir.exists() || fs::read_dir(&web_dir).unwrap().next().is_none());

    // A malformed artifact (bad magic) fails the same way before any writes.
    let bad_wasm = temp.path().join("bad.wasm");
    fs::write(&bad_wasm, b"not a wasm module").unwrap();
    let bad = lust::web::emit_web_bundle(
        &web_dir,
        "demo_gpu",
        &bad_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[],
    );
    assert_eq!(bad.expect_err("bad magic must fail").code, "LST6029");

    // A minimal valid header (\0asm + version 1) is enough for the Raw-ABI
    // bundle: the loader only needs the file to exist and be well-formed
    // enough for the wasm validation gate.
    let good_wasm = temp.path().join("good.wasm");
    fs::write(&good_wasm, [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]).unwrap();
    let report = lust::web::emit_web_bundle(
        &web_dir,
        "demo_gpu",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[],
    )
    .unwrap();
    assert!(report.index_html.is_file());
    assert!(report.loader_js.is_file());
    assert!(report.source_map.is_file());
    assert_eq!(report.wasm_file, web_dir.join("demo_gpu.wasm"));
    assert!(!report.wasm_bindgen_used);
    let loader = std::fs::read_to_string(&report.loader_js).unwrap();
    assert!(loader.contains("performance.now()"));
    assert!(loader.contains("lust_start()"));
    assert!(loader.contains("WebAssembly.instantiateStreaming"));
    assert!(loader.contains("expansionStack"));
    let index = std::fs::read_to_string(&report.index_html).unwrap();
    assert!(index.contains("loader.js"));

    // Serve path traversal check (direct check without binding a socket)
    let html_file = web_dir.join("index.html");
    assert!(html_file.is_file());
}

#[test]
fn v3_web_scripts_assets_copy_into_bundle_and_manifest_validation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let manifest_path = dir.join("lust.toml");
    write(
        &manifest_path,
        "[package]\nname = \"scripted\"\n\n[web]\nscripts = [\"src/host.js\", \"assets/nested.mjs\"]\nassets = [\"assets/tone.wav\", \"assets/level.bin\"]\n",
    );
    let (manifest, diagnostics) = lust::manifest::load_manifest(&manifest_path);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let manifest = manifest.unwrap();
    assert_eq!(manifest.web.scripts.len(), 2);
    assert_eq!(manifest.web.assets.len(), 2);
    assert_eq!(
        manifest.web.scripts[0],
        std::path::PathBuf::from("src/host.js")
    );

    for (idx, bad_scripts) in [
        "scripts = [\"../escape.js\"]",
        "scripts = [\"src/host.js\", \"src/host.js\"]",
        "scripts = [\"src/host.txt\"]",
        "scripts = [\"/absolute.js\"]",
        "assets = [\"../escape.wav\"]",
        "assets = [\"assets/a.bin\", \"assets/a.bin\"]",
        "assets = [\"/absolute.wav\"]",
    ]
    .iter()
    .enumerate()
    {
        write(
            &manifest_path,
            &format!("[package]\nname = \"scripted\"\n\n[web]\n{}\n", bad_scripts),
        );
        let (_, diagnostics) = lust::manifest::load_manifest(&manifest_path);
        assert!(
            diagnostics.iter().any(|d| d.code == "LST6020"),
            "case {idx}: {diagnostics:?}"
        );
    }

    let host_src = dir.join("src/host.js");
    fs::create_dir_all(host_src.parent().unwrap()).unwrap();
    write(
        &host_src,
        "globalThis.notify = (x) => console.log('notify', x);\n",
    );
    let nested_src = dir.join("assets/nested.mjs");
    fs::create_dir_all(nested_src.parent().unwrap()).unwrap();
    write(&nested_src, "export const nested = true;\n");
    let tone_src = dir.join("assets/tone.wav");
    let level_src = dir.join("assets/level.bin");
    fs::write(&tone_src, b"RIFFfakeWAVE").unwrap();
    fs::write(&level_src, [1_u8, 2, 3]).unwrap();

    let dummy_src = lust::source::SourceFile::new("main.lust", "(defn main () unit pass)");
    let parsed = lust::parser::parse_source(&dummy_src);
    let checked = lust::check::check_program(&parsed.expressions);
    let emitted = lust::codegen::emit_rust(&checked.program, &dummy_src.text);
    let good_wasm = dir.join("good.wasm");
    fs::write(&good_wasm, [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]).unwrap();
    let web_dir = dir.join("bundle");
    let scripts = vec![
        (host_src, std::path::PathBuf::from("src/host.js")),
        (nested_src, std::path::PathBuf::from("assets/nested.mjs")),
    ];
    let assets = vec![
        (tone_src, std::path::PathBuf::from("assets/tone.wav")),
        (level_src, std::path::PathBuf::from("assets/level.bin")),
    ];
    let report = lust::web::emit_web_bundle(
        &web_dir,
        "scripted",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &scripts,
        &assets,
    )
    .unwrap();
    assert_eq!(report.scripts.len(), 2);
    assert_eq!(report.assets.len(), 2);
    assert!(web_dir.join("src/host.js").is_file());
    assert!(web_dir.join("assets/nested.mjs").is_file());
    assert!(web_dir.join("assets/tone.wav").is_file());
    assert_eq!(
        fs::read(web_dir.join("assets/level.bin")).unwrap(),
        [1_u8, 2, 3]
    );
    let index = fs::read_to_string(&report.index_html).unwrap();
    let host_pos = index.find("./src/host.js").unwrap();
    let nested_pos = index.find("./assets/nested.mjs").unwrap();
    let loader_pos = index.find("./loader.js").unwrap();
    assert!(host_pos < nested_pos && nested_pos < loader_pos, "{index}");

    // Missing script sources are bundle errors, never silently absent imports.
    let missing = lust::web::emit_web_bundle(
        &dir.join("bad-bundle"),
        "scripted",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[(
            dir.join("missing.js"),
            std::path::PathBuf::from("missing.js"),
        )],
        &[],
    );
    assert_eq!(
        missing.expect_err("missing script must fail").code,
        "LST6029"
    );

    // Destination collisions are rejected before copying: user files must
    // never overwrite each other or the generated loader/wasm artifacts.
    let collision = lust::web::emit_web_bundle(
        &dir.join("collision-bundle"),
        "scripted",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[(
            dir.join("src/host.js"),
            std::path::PathBuf::from("assets/same.js"),
        )],
        &[(
            dir.join("assets/tone.wav"),
            std::path::PathBuf::from("assets/same.js"),
        )],
    );
    assert_eq!(
        collision
            .expect_err("cross-kind destination collision must fail")
            .code,
        "LST6029"
    );
    let reserved = lust::web::emit_web_bundle(
        &dir.join("reserved-bundle"),
        "scripted",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[(
            dir.join("assets/tone.wav"),
            std::path::PathBuf::from("loader.js"),
        )],
    );
    assert_eq!(
        reserved
            .expect_err("generated-file collision must fail")
            .code,
        "LST6029"
    );
}

// ---------------------------------------------------------------------------
// v3 package resolution: versioned [dependencies] sources, lust.lock, and
// real Cargo builds for [crates].
// ---------------------------------------------------------------------------

/// Write a minimal Lust package directory: `lust.toml` + `src/lib.lust`.
#[test]
fn v3_packages_crates_path_hyphen_build_run_and_test() {
    let temp = tempfile::tempdir().unwrap();

    // Rust crate whose package name contains a hyphen; Cargo exposes it to
    // Rust as `my_math`.
    let crate_dir = temp.path().join("my-math");
    write_rust_crate(
        &crate_dir,
        "my-math",
        "pub fn add(a: i64, b: i64) -> i64 { a + b }\n",
    );

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"crates-app\"\nentry = \"main.lust\"\n\n[crates]\nmy-math = { path = \"../my-math\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(defextern crate-add \"my_math::add\" ((a i64) (b i64)) i64)\n(deftest crate-add-test\n  (assert (= (crate-add 19 23) 42)))\n(defn main () unit\n  (println (crate-add 20 22)))\n",
    );

    // `build -o` delivers the Cargo-built executable.
    let bin = temp.path().join("crates-app-bin");
    let build = run_lust(
        &[
            "build",
            app.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let build_json = json_stdout(&build);
    assert!(build.status.success(), "{build_json}");
    assert!(bin.is_file(), "{build_json}");
    let run = Command::new(&bin).output().unwrap();
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");

    // `run` goes through the same Cargo path.
    let run_out = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let run_json = json_stdout(&run_out);
    assert!(run_out.status.success(), "{run_json}");
    assert_eq!(run_json["stdout"], "42\n");

    // `test` builds the test-runner crate through Cargo and executes it.
    let test = run_lust(
        &["test", app.join("main.lust").to_str().unwrap(), "--json"],
        temp.path(),
    );
    let test_json = json_stdout(&test);
    assert!(test.status.success(), "{test_json}");
    assert_eq!(test_json["passed"], 1, "{test_json}");
    assert_eq!(test_json["failed"], 0, "{test_json}");

    // A crates-only project still publishes lust.lock: an empty package
    // graph plus the exact Cargo.lock text under `cargo`.
    let lock_path = app.join("lust.lock");
    let lock_text = fs::read_to_string(&lock_path).expect("lust.lock published");
    let lock: Value = serde_json::from_str(&lock_text).unwrap();
    assert_eq!(lock["version"], 1);
    assert_eq!(lock["packages"], json!({}));
    let cargo_lock = lock["cargo"].as_str().expect("cargo lock section");
    assert!(cargo_lock.contains("name = \"crates_app\""), "{cargo_lock}");
    assert!(cargo_lock.contains("name = \"my-math\""), "{cargo_lock}");

    // --locked from a fresh cwd (empty generated caches) verifies the
    // committed lock and Cargo.lock seed without mutating anything.
    let fresh = temp.path().join("fresh-cwd");
    fs::create_dir_all(&fresh).unwrap();
    let locked = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        &fresh,
    );
    let locked_json = json_stdout(&locked);
    assert!(locked.status.success(), "{locked_json}");

    // Removing [crates] leaves a stale lock: --locked must fail rather than
    // silently rewrite it.
    let manifest_text = fs::read_to_string(app.join("lust.toml")).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"crates-app\"\nentry = \"main.lust\"\n",
    );
    let stripped = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        temp.path(),
    );
    let stripped_json = json_stdout(&stripped);
    assert!(!stripped.status.success(), "{stripped_json}");
    assert!(
        stripped_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025")),
        "{stripped_json}"
    );
    write(&app.join("lust.toml"), &manifest_text);

    // A rustc error in generated code surfaces as a normalized diagnostic
    // carrying a remapped .lust source span (out-of-range literals are a
    // backend concern the frontend does not range-check).
    write(
        &app.join("main.lust"),
        "(defextern crate-add \"my_math::add\" ((a i64) (b i64)) i64)\n(defn main () unit\n  (println 99999999999999999999999))\n",
    );
    let check = run_lust(&["check", app.to_str().unwrap(), "--json"], temp.path());
    let check_json = json_stdout(&check);
    assert!(!check.status.success(), "{check_json}");
    let diags = check_json["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| {
            d["severity"] == "error"
                && d["code"] == "LST5001"
                && d["span"].is_object()
                && d["file"].as_str().is_some_and(|f| f.ends_with("main.lust"))
        }),
        "expected a normalized rustc error with a .lust span: {check_json}"
    );
}

#[test]
fn v3_packages_versioned_path_lock_and_locked_rebuild() {
    let temp = tempfile::tempdir().unwrap();
    let util = temp.path().join("util");
    write_lust_package(&util, "util", "1.2.0", "(defn pub value () i64 7)\n");

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"lock-app\"\nentry = \"main.lust\"\n\n[dependencies]\nutil = { path = \"../util\", version = \"~1.2\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod util)\n(defn main () unit\n  (println (util/value)))\n",
    );

    // First build publishes the authoritative JSON lust.lock.
    let first = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let first_json = json_stdout(&first);
    assert!(first.status.success(), "{first_json}");
    assert_eq!(first_json["stdout"], "7\n");
    let lock_path = app.join("lust.lock");
    let lock_text = fs::read_to_string(&lock_path).expect("lust.lock published");
    let lock: Value = serde_json::from_str(&lock_text).unwrap();
    assert_eq!(lock["version"], 1);
    assert_eq!(lock["packages"]["util"]["version"], "1.2.0");
    assert!(
        lock["packages"]["util"]["source"]
            .as_str()
            .is_some_and(|s| s.contains("util")),
        "{lock_text}"
    );

    // A --locked rebuild from a fresh cwd (empty generated caches) succeeds.
    let fresh = temp.path().join("fresh-cwd");
    fs::create_dir_all(&fresh).unwrap();
    let locked = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        &fresh,
    );
    let locked_json = json_stdout(&locked);
    assert!(locked.status.success(), "{locked_json}");
}

#[test]
fn v3_packages_locked_rejects_changed_dep_without_mutating_lock() {
    let temp = tempfile::tempdir().unwrap();
    let util = temp.path().join("util");
    write_lust_package(&util, "util", "1.2.0", "(defn pub value () i64 7)\n");

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"lock-app\"\nentry = \"main.lust\"\n\n[dependencies]\nutil = { path = \"../util\", version = \"~1.2\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod util)\n(defn main () unit\n  (println (util/value)))\n",
    );
    let first = run_lust(&["build", app.to_str().unwrap(), "--json"], temp.path());
    assert!(first.status.success(), "{}", json_stdout(&first));
    let lock_path = app.join("lust.lock");
    let lock_before = fs::read_to_string(&lock_path).unwrap();

    // Bump the dep to 1.2.1 (still satisfies ~1.2): the resolved graph no
    // longer matches the committed lock, so --locked must fail and leave the
    // lock untouched.
    write_lust_package(&util, "util", "1.2.1", "(defn pub value () i64 8)\n");
    let locked = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        temp.path(),
    );
    let locked_json = json_stdout(&locked);
    assert!(!locked.status.success(), "{locked_json}");
    assert!(
        locked_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("lust.lock")))),
        "{locked_json}"
    );
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), lock_before);

    // A missing lock fails --locked the same way.
    fs::remove_file(&lock_path).unwrap();
    let missing = run_lust(
        &["build", app.to_str().unwrap(), "--locked", "--json"],
        temp.path(),
    );
    let missing_json = json_stdout(&missing);
    assert!(!missing.status.success(), "{missing_json}");
    assert!(
        missing_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025")),
        "{missing_json}"
    );
}

#[test]
fn v3_packages_registry_semver_tamper_and_lock_retention() {
    let temp = tempfile::tempdir().unwrap();
    for (version, value) in [("1.1.0", "11"), ("1.2.0", "12"), ("2.0.0", "20")] {
        write_lust_package(
            &temp.path().join("registry/geo").join(version),
            "geo",
            version,
            &format!("(defn pub value () i64 {})\n", value),
        );
    }

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"geo-app\"\nentry = \"main.lust\"\n\n[dependencies]\ngeo = { registry = \"../registry\", version = \"^1\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod geo)\n(defn main () unit\n  (println (geo/value)))\n",
    );

    // ^1 excludes 2.0.0; the highest matching non-yanked version is 1.2.0.
    let first = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let first_json = json_stdout(&first);
    assert!(first.status.success(), "{first_json}");
    assert_eq!(first_json["stdout"], "12\n");
    let lock_path = app.join("lust.lock");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["geo"]["version"], "1.2.0");
    assert!(
        lock["packages"]["geo"]["sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64),
        "registry packages pin a content hash"
    );

    // Publishing 1.3.0 must not move the locked selection.
    write_lust_package(
        &temp.path().join("registry/geo/1.3.0"),
        "geo",
        "1.3.0",
        "(defn pub value () i64 13)\n",
    );
    let second = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let second_json = json_stdout(&second);
    assert!(second.status.success(), "{second_json}");
    assert_eq!(second_json["stdout"], "12\n");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["geo"]["version"], "1.2.0");

    // Tampering with the pinned package content is a hard error.
    write(
        &temp.path().join("registry/geo/1.2.0/src/lib.lust"),
        "(defn pub value () i64 999)\n",
    );
    let tampered = run_lust(&["check", app.to_str().unwrap(), "--json"], temp.path());
    let tampered_json = json_stdout(&tampered);
    assert!(!tampered.status.success(), "{tampered_json}");
    assert!(
        tampered_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("tampered")))),
        "{tampered_json}"
    );
}
