use super::*;

#[test]
fn v3_packages_path_version_cycle_and_legacy_compat() {
    let temp = tempfile::tempdir().unwrap();

    // Incompatible version requirement on a path dep.
    let util = temp.path().join("util");
    write_lust_package(&util, "util", "1.0.0", "(defn pub value () i64 1)\n");
    let bad = temp.path().join("bad-app");
    fs::create_dir_all(&bad).unwrap();
    write(
        &bad.join("lust.toml"),
        "[package]\nname = \"bad-app\"\nentry = \"main.lust\"\n\n[dependencies]\nutil = { path = \"../util\", version = \"~2\" }\n",
    );
    write(
        &bad.join("main.lust"),
        "(mod util)\n(defn main () unit pass)\n",
    );
    let incompatible = run_lust(&["check", bad.to_str().unwrap(), "--json"], temp.path());
    let incompatible_json = json_stdout(&incompatible);
    assert!(!incompatible.status.success(), "{incompatible_json}");
    assert!(
        incompatible_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("does not satisfy")))),
        "{incompatible_json}"
    );

    // Dependency cycle a -> b -> a is rejected.
    let dep_a = temp.path().join("dep-a");
    let dep_b = temp.path().join("dep-b");
    write_lust_package(&dep_a, "dep-a", "0.1.0", "(defn pub a () i64 1)\n");
    write_lust_package(&dep_b, "dep_b", "0.1.0", "(defn pub b () i64 2)\n");
    // Give each package a [dependencies] section pointing at the other.
    for (pkg, other) in [(&dep_a, "dep-b"), (&dep_b, "dep-a")] {
        let manifest = fs::read_to_string(pkg.join("lust.toml")).unwrap();
        write(
            &pkg.join("lust.toml"),
            &format!(
                "{}\n[dependencies]\n{} = {{ path = \"../{}\" }}\n",
                manifest, other, other
            ),
        );
    }
    let cyclic = temp.path().join("cyclic-app");
    fs::create_dir_all(&cyclic).unwrap();
    write(
        &cyclic.join("lust.toml"),
        "[package]\nname = \"cyclic-app\"\nentry = \"main.lust\"\n\n[dependencies]\ndep-a = { path = \"../dep-a\" }\n",
    );
    write(
        &cyclic.join("main.lust"),
        "(mod dep-a)\n(defn main () unit pass)\n",
    );
    let cycle = run_lust(&["check", cyclic.to_str().unwrap(), "--json"], temp.path());
    let cycle_json = json_stdout(&cycle);
    assert!(!cycle.status.success(), "{cycle_json}");
    assert!(
        cycle_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"].as_str().is_some_and(|m| m.contains("cycle")))),
        "{cycle_json}"
    );

    // Legacy bare quoted path and standalone .lust file stay unversioned:
    // they resolve, run, and never produce a lust.lock.
    let solo = temp.path().join("solo.lust");
    write(&solo, "(defn pub lone () i64 5)\n");
    let legacy = temp.path().join("legacy-app");
    fs::create_dir_all(&legacy).unwrap();
    write(
        &legacy.join("lust.toml"),
        "[package]\nname = \"legacy-app\"\nentry = \"main.lust\"\n\n[dependencies]\nutil = \"../util\"\nsolo = \"../solo.lust\"\n",
    );
    write(
        &legacy.join("main.lust"),
        "(mod util)\n(mod solo)\n(defn main () unit\n  (println (+ (util/value) (solo/lone))))\n",
    );
    let ok = run_lust(&["run", legacy.to_str().unwrap(), "--json"], temp.path());
    let ok_json = json_stdout(&ok);
    assert!(ok.status.success(), "{ok_json}");
    assert_eq!(ok_json["stdout"], "6\n");
    assert!(
        !legacy.join("lust.lock").exists(),
        "unversioned path-only graphs do not lock"
    );
}

#[test]
fn v3_packages_git_head_commit_pinned_in_lock() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("gitdep");
    fs::create_dir_all(repo.join("src")).unwrap();
    write(
        &repo.join("lust.toml"),
        "[package]\nname = \"gitdep\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&repo.join("src/lib.lust"), "(defn pub value () i64 1)\n");
    git(&repo, &["init", "--quiet"]);
    let commit1 = git_commit(&repo, "initial");

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"git-app\"\nentry = \"main.lust\"\n\n[dependencies]\ngitdep = { git = \"../gitdep\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod gitdep)\n(defn main () unit\n  (println (gitdep/value)))\n",
    );

    let first = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let first_json = json_stdout(&first);
    assert!(first.status.success(), "{first_json}");
    assert_eq!(first_json["stdout"], "1\n");
    let lock_path = app.join("lust.lock");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["gitdep"]["commit"], commit1.as_str());

    // A new upstream commit must not move a --locked build.
    write(&repo.join("src/lib.lust"), "(defn pub value () i64 2)\n");
    let commit2 = git_commit(&repo, "bump");
    assert_ne!(commit1, commit2);
    let locked_bin = temp.path().join("git-app-locked");
    let locked = run_lust(
        &[
            "build",
            app.to_str().unwrap(),
            "--locked",
            "-o",
            locked_bin.to_str().unwrap(),
            "--json",
        ],
        temp.path(),
    );
    let locked_json = json_stdout(&locked);
    assert!(locked.status.success(), "{locked_json}");
    let locked_run = Command::new(&locked_bin).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&locked_run.stdout), "1\n");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["gitdep"]["commit"], commit1.as_str());

    // The committed lock keeps pinning HEAD even for unlocked builds (same
    // semantics as cargo: the lock moves only when it is removed or the
    // declared source changes).
    let again = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let again_json = json_stdout(&again);
    assert!(again.status.success(), "{again_json}");
    assert_eq!(again_json["stdout"], "1\n");

    // Removing the lock re-resolves HEAD to the new commit and re-locks.
    fs::remove_file(&lock_path).unwrap();
    let fresh = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let fresh_json = json_stdout(&fresh);
    assert!(fresh.status.success(), "{fresh_json}");
    assert_eq!(fresh_json["stdout"], "2\n");
    let lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["packages"]["gitdep"]["commit"], commit2.as_str());
}

#[test]
fn v3_packages_git_invalid_lock_commit_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("gitdep");
    fs::create_dir_all(repo.join("src")).unwrap();
    write(
        &repo.join("lust.toml"),
        "[package]\nname = \"gitdep\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&repo.join("src/lib.lust"), "(defn pub value () i64 1)\n");
    git(&repo, &["init", "--quiet"]);
    git_commit(&repo, "initial");

    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"git-app\"\nentry = \"main.lust\"\n\n[dependencies]\ngitdep = { git = \"../gitdep\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod gitdep)\n(defn main () unit\n  (println (gitdep/value)))\n",
    );
    let first = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    assert!(first.status.success(), "{}", json_stdout(&first));

    // Corrupt the pinned commit: it must be a full hex object id before any
    // checkout is attempted.
    let lock_path = app.join("lust.lock");
    let mut lock: Value = serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    lock["packages"]["gitdep"]["commit"] = json!("g".repeat(40));
    fs::write(&lock_path, serde_json::to_string_pretty(&lock).unwrap()).unwrap();
    let bad = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let bad_json = json_stdout(&bad);
    assert!(!bad.status.success(), "{bad_json}");
    assert!(
        bad_json["diagnostics"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d["code"] == "LST6025"
                && d["message"].as_str().is_some_and(|m| m.contains("commit")))),
        "{bad_json}"
    );
}

#[test]
fn v3_packages_transitive_crates_path_merge() {
    let temp = tempfile::tempdir().unwrap();
    // Rust crate used only by the intermediate Lust package.
    let math_dir = temp.path().join("trans-math");
    write_rust_crate(
        &math_dir,
        "trans-math",
        "pub fn triple(x: i64) -> i64 { x * 3 }\n",
    );
    // Intermediate Lust package declaring the crate itself; its relative
    // path must normalize against the dep's own manifest dir.
    let mid = temp.path().join("mid");
    fs::create_dir_all(mid.join("src")).unwrap();
    write(
        &mid.join("lust.toml"),
        "[package]\nname = \"mid\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n\n[crates]\ntrans-math = { path = \"../trans-math\", default-features = false }\n",
    );
    write(
        &mid.join("src/lib.lust"),
        "(defextern tm-triple \"trans_math::triple\" ((x i64)) i64)\n(defn pub helper ((x i64)) i64 (tm-triple x))\n",
    );
    // Root app depends on mid; the merged Cargo graph must include
    // trans-math even though the root manifest declares no [crates].
    let app = temp.path().join("app");
    fs::create_dir_all(&app).unwrap();
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"trans-app\"\nentry = \"main.lust\"\n\n[dependencies]\nmid = { path = \"../mid\" }\n",
    );
    write(
        &app.join("main.lust"),
        "(mod mid)\n(defn main () unit\n  (println (mid/helper 14)))\n",
    );

    // Feature unification is edge-based like Cargo: the transitive false edge
    // stays false until any edge asks for defaults, at which point the merged
    // canonical dependency enables them.
    let (mut resolved, manifest_diags) = lust::manifest::load_manifest(&app.join("lust.toml"));
    assert!(manifest_diags.is_empty(), "{manifest_diags:?}");
    let manifest = resolved.as_mut().expect("root manifest parses");
    let resolve_diags = lust::packages::resolve(manifest);
    assert!(resolve_diags.is_empty(), "{resolve_diags:?}");
    let trans_math = manifest
        .crates
        .iter()
        .find(|dep| dep.name == "trans-math")
        .expect("transitive crate merged");
    assert!(!trans_math.default_features);
    write(
        &app.join("lust.toml"),
        "[package]\nname = \"trans-app\"\nentry = \"main.lust\"\n\n[dependencies]\nmid = { path = \"../mid\" }\n\n[crates]\ntrans-math = { path = \"../trans-math\" }\n",
    );
    let (mut resolved, manifest_diags) = lust::manifest::load_manifest(&app.join("lust.toml"));
    assert!(manifest_diags.is_empty(), "{manifest_diags:?}");
    let manifest = resolved.as_mut().expect("root manifest parses");
    let resolve_diags = lust::packages::resolve(manifest);
    assert!(resolve_diags.is_empty(), "{resolve_diags:?}");
    let trans_math = manifest
        .crates
        .iter()
        .find(|dep| dep.name == "trans-math")
        .expect("transitive crate merged");
    assert!(trans_math.default_features);

    let check = run_lust(&["check", app.to_str().unwrap(), "--json"], temp.path());
    let check_json = json_stdout(&check);
    assert!(check.status.success(), "{check_json}");
    let run = run_lust(&["run", app.to_str().unwrap(), "--json"], temp.path());
    let run_json = json_stdout(&run);
    assert!(run.status.success(), "{run_json}");
    assert_eq!(run_json["stdout"], "42\n");
}

// ---------------------------------------------------------------------------
// v3 shaders: checked (wgsl ...) literals, .wgsl asset validation, std DSL
// ---------------------------------------------------------------------------

#[test]
fn v3_shader_wgsl_literal_checks_as_str() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // A valid literal type-checks as `str` and prints its validated source.
    let good = dir.join("good.lust");
    write(
        &good,
        "(defn main () unit\n  (println (wgsl \"@fragment fn main() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }\")))\n",
    );
    let run = run_lust(&["run", good.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        String::from_utf8_lossy(&run.stdout).contains("@fragment fn main"),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );

    // A semantic WGSL failure is LST6027 attributed to the literal's span.
    let bad = dir.join("bad.lust");
    write(
        &bad,
        "(defn main () unit\n  (let ((s str (wgsl \"fn main() { oops\"))) pass))\n",
    );
    let j = json_stdout(&run_lust(
        &["check", bad.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    let diags = j["diagnostics"].as_array().unwrap();
    let shader_diag = diags.iter().find(|d| d["code"] == "LST6027");
    assert!(shader_diag.is_some(), "{j}");
    let span = &shader_diag.unwrap()["span"];
    assert!(
        span["startByte"].as_u64().unwrap_or(0) > 0,
        "literal diagnostic must carry a source span: {j}"
    );

    // A non-literal argument is LST3003.
    let nonlit = dir.join("nonlit.lust");
    write(
        &nonlit,
        "(defn main () unit (let ((s str (wgsl 42))) pass))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            nonlit.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert_eq!(j["diagnostics"][0]["code"], "LST3003", "{j}");
}

#[test]
fn v3_shader_wgsl_asset_validation_invalidation_and_cfg() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let shader = dir.join("shader.wgsl");
    fs::write(
        &shader,
        "@fragment\nfn main() -> @location(0) vec4<f32> {\n  return vec4<f32>(0.0, 1.0, 0.0, 1.0);\n}\n",
    )
    .unwrap();
    let main = dir.join("main.lust");
    write(
        &main,
        "(defn main () unit (println (include-str \"shader.wgsl\")))\n",
    );
    let run = run_lust(&["run", main.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        String::from_utf8_lossy(&run.stdout).contains("@fragment"),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );

    // Corrupting the asset fails the build with LST6027 attributed to the
    // shader file itself (path + line), not the including .lust file.
    fs::write(&shader, "fn main() { this is not (( wgsl").unwrap();
    let j = json_stdout(&run_lust(
        &["check", main.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    let diags = j["diagnostics"].as_array().unwrap();
    let shader_diag = diags.iter().find(|d| d["code"] == "LST6027");
    assert!(shader_diag.is_some(), "{j}");
    let diag = shader_diag.unwrap();
    assert!(
        diag["file"]
            .as_str()
            .is_some_and(|f| f.ends_with("shader.wgsl")),
        "asset diagnostic must name the shader file: {diag}"
    );

    // Restoring valid WGSL clears the error — no stale cache.
    fs::write(
        &shader,
        "@fragment\nfn main() -> @location(0) vec4<f32> {\n  return vec4<f32>(1.0);\n}\n",
    )
    .unwrap();
    let j = json_stdout(&run_lust(
        &["check", main.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        !j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6027"),
        "{j}"
    );

    // An asset referenced only from an untaken cfg branch is never embedded
    // or validated.
    fs::write(&shader, "total ((( garbage").unwrap();
    let gated = dir.join("gated.lust");
    write(
        &gated,
        "(cfg wasm (defn hidden () unit (let ((s str (include-str \"shader.wgsl\"))) pass)))\n(defn main () unit (println \"cfg-ok\"))\n",
    );
    let run = run_lust(&["run", gated.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "cfg-ok");
}

#[test]
fn v3_shader_wgsl_std_dsl_fragment_builder() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // std/wgsl.lust ships as an optional library; keep it named wgsl.lust so
    // the module-qualified `wgsl/` references inside its defsyntax templates
    // resolve.
    write(&dir.join("wgsl.lust"), include_str!("../../std/wgsl.lust"));
    let main = dir.join("main.lust");
    write(
        &main,
        "(mod wgsl)\n(defn main () unit\n  (println (wgsl/shader 1.0 0.5 0.0))\n  (println (wgsl/shader \"vec4<f32>(0.25, 0.5, 0.75, 1.0)\"))\n  (println (wgsl/solid-fragment \"0.1\" \"0.2\" \"0.3\")))\n",
    );
    let run = run_lust(&["run", main.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("vec4<f32>(1.0, 0.5, 0.0, 1.0)"), "{stdout}");
    assert!(
        stdout.contains("vec4<f32>(0.25, 0.5, 0.75, 1.0)"),
        "{stdout}"
    );
    assert!(stdout.contains("vec4<f32>(0.1, 0.2, 0.3, 1.0)"), "{stdout}");

    // Malformed WGSL produced by the DSL is still a compile error.
    let bad = dir.join("bad.lust");
    write(
        &bad,
        "(mod wgsl)\n(defn main () unit (println (wgsl/shader \"vec4<f32>(\")))\n",
    );
    let j = json_stdout(&run_lust(
        &["check", bad.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6027"),
        "{j}"
    );
}

// ---------------------------------------------------------------------------
// v3 browser targets: Raw/Bindgen ABI gating, host module, web bundle
// ---------------------------------------------------------------------------

#[test]
fn v3_browser_gating_emit_and_web_rejections() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // println + clocks are legal on the browser ABI: they lower to the
    // __lust_web host imports and lust_start is exported once.
    let web_ok = dir.join("web_ok.lust");
    write(
        &web_ok,
        "(defn main () unit\n  (println \"hi\")\n  (eprintln \"err\")\n  (println (unix-time-ms))\n  (println (mono-time-ms)))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "emit",
            web_ok.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--json",
        ],
        dir,
    ));
    let rust = j["rust"].as_str().expect("emit --json carries rust");
    assert!(rust.contains("mod __lust_web"), "{rust}");
    assert!(rust.contains("wasm_import_module = \"env\""), "{rust}");
    assert!(rust.contains("fn lust_start()"), "{rust}");
    assert!(rust.contains("__lust_web::now(true)"), "{rust}");
    assert!(rust.contains("__lust_web::now(false)"), "{rust}");

    // The same program on the native target uses std I/O instead.
    let j_native = json_stdout(&run_lust(
        &["emit", web_ok.to_str().unwrap(), "--json"],
        dir,
    ));
    let rust_native = j_native["rust"].as_str().unwrap();
    assert!(!rust_native.contains("__lust_web"), "{rust_native}");
    assert!(rust_native.contains("UNIX_EPOCH"), "{rust_native}");

    // Blocking host I/O is rejected with LST6028 on browser targets.
    let web_bad = dir.join("web_bad.lust");
    write(
        &web_bad,
        "(defn main () unit (println (read-file \"x\")))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            web_bad.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6028"),
        "{j}"
    );
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["help"]
                .as_str()
                .is_some_and(|h| h.contains("fetch-bytes"))),
        "filesystem rejection should point at the browser asset adapter: {j}"
    );

    // The audit is exhaustive rather than one-example-deep: every blocking
    // filesystem/stream/process/thread/environment builtin is gated before
    // ordinary typechecking on browser targets.
    let blocked_cases = [
        ("env-var", "(env-var \"X\")"),
        ("args", "(args)"),
        ("exit", "(exit 0)"),
        ("read-file", "(read-file \"x\")"),
        ("read-dir", "(read-dir \"x\")"),
        ("write-file", "(write-file \"x\" \"y\")"),
        ("file-exists?", "(file-exists? \"x\")"),
        ("is-dir?", "(is-dir? \"x\")"),
        ("is-file?", "(is-file? \"x\")"),
        ("create-dir-all", "(create-dir-all \"x\")"),
        ("remove-file", "(remove-file \"x\")"),
        ("open-reader", "(open-reader \"x\")"),
        ("open-writer", "(open-writer \"x\")"),
        ("open-appender", "(open-appender \"x\")"),
        ("stdin-reader", "(stdin-reader)"),
        ("read-line!", "(read-line! 0)"),
        ("read-rest!", "(read-rest! 0)"),
        ("write-string!", "(write-string! 0 \"x\")"),
        ("write-line!", "(write-line! 0 \"x\")"),
        ("flush!", "(flush! 0)"),
        ("run-program", "(run-program \"x\" (vector string))"),
        (
            "run-program-inherit",
            "(run-program-inherit \"x\" (vector string))",
        ),
        ("sleep-ms", "(sleep-ms 1)"),
        ("thread-spawn", "(thread-spawn (fn move () pass))"),
        ("thread-join", "(thread-join 0)"),
    ];
    for (index, (name, call)) in blocked_cases.iter().enumerate() {
        let file = dir.join(format!("blocked_{index}.lust"));
        write(
            &file,
            &format!("(defn main () unit\n  (let ((_v i64 0))\n    {call}\n    pass))\n"),
        );
        let j = json_stdout(&run_lust(
            &[
                "check",
                file.to_str().unwrap(),
                "--target",
                "wasm32-unknown-unknown",
                "--frontend-only",
                "--json",
            ],
            dir,
        ));
        assert!(
            j["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "LST6028" && d["message"].as_str().unwrap().contains(name)),
            "{name} should be browser-gated: {j}"
        );
    }

    // --web requires a non-library wasm32-unknown-unknown build up front.
    let lib_j = json_stdout(&run_lust(
        &[
            "build",
            web_ok.to_str().unwrap(),
            "--web",
            "--lib",
            "--json",
        ],
        dir,
    ));
    assert_eq!(lib_j["diagnostics"][0]["code"], "LST6022", "{lib_j}");
    let native_j = json_stdout(&run_lust(
        &[
            "build",
            web_ok.to_str().unwrap(),
            "--web",
            "--target",
            "x86_64-unknown-linux-gnu",
            "--json",
        ],
        dir,
    ));
    assert_eq!(native_j["diagnostics"][0]["code"], "LST6022", "{native_j}");

    // Real wasm artifact + bundle when the target is installed.
    let target_installed = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).contains("wasm32-unknown-unknown"))
        .unwrap_or(false);
    if !target_installed {
        eprintln!("skipping real wasm build: wasm32-unknown-unknown not installed");
        return;
    }
    let wasm_out = dir.join("app.wasm");
    let build = run_lust(
        &[
            "build",
            web_ok.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "-o",
            wasm_out.to_str().unwrap(),
            "--json",
        ],
        dir,
    );
    let build_j = json_stdout(&build);
    assert!(build.status.success(), "{build_j}");
    let wasm_bytes = fs::read(&wasm_out).unwrap();
    assert_eq!(&wasm_bytes[..4], &[0x00, 0x61, 0x73, 0x6d], "wasm magic");
    assert_eq!(&wasm_bytes[4..8], &[1, 0, 0, 0], "wasm version");

    let bundle = dir.join("bundle");
    let web_build = run_lust(
        &[
            "build",
            web_ok.to_str().unwrap(),
            "--web",
            "-o",
            bundle.to_str().unwrap(),
            "--json",
        ],
        dir,
    );
    let web_j = json_stdout(&web_build);
    assert!(web_build.status.success(), "{web_j}");
    let bundle_j = &web_j["webBundle"];
    for key in ["indexHtml", "loaderJs", "sourceMap", "wasm"] {
        let path = bundle_j[key].as_str().expect(key);
        assert!(Path::new(path).is_file(), "missing bundle file {path}");
    }
    assert_eq!(bundle_j["wasmBindgen"], false, "{web_j}");
    let loader = fs::read_to_string(bundle_j["loaderJs"].as_str().unwrap()).unwrap();
    assert!(loader.contains("lust_start()"), "{loader}");
    assert!(
        loader.contains("WebAssembly.instantiateStreaming"),
        "{loader}"
    );
}

// ---------------------------------------------------------------------------
// v3 interop: defopaque/defextern/defexport/defasync typed FFI + async
// ---------------------------------------------------------------------------

#[test]
fn v3_interop_opaque_externs_c_export_and_async_block_on() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // Native run exercising every foreign kind that links locally:
    // opaque alias + Rust path extern + method extern + C import +
    // generic extern + defasync/await/block-on.
    let main = dir.join("main.lust");
    write(
        &main,
        r#"(defopaque pub Duration "std::time::Duration")

(defextern pub duration-from-secs "std::time::Duration::from_secs" ((s u64)) Duration)
(defextern as-secs (method "as_secs") ((d Duration)) u64)
(defextern plus (c "abs") ((x i32)) i32)
(defextern id (T) "std::convert::identity" ((x T)) T)
(defextern copy-id ((T (rust "std::marker::Copy"))) "std::convert::identity" ((x T)) T)
(defexport c twice ((x i32)) i32 (+ x x))

(deftrait Seconds (seconds ((value (ref Self))) u64))
(impl Seconds for Duration
  (seconds ((value (ref Duration))) u64 (as-secs (deref value))))

(defasync pub add-one ((x i64)) i64 (+ x 1))
(defasync pub work () unit (println (await (add-one 41))))

(defn main () unit
  (let ((d Duration (duration-from-secs 2)))
    (println (as-secs d))
    (println (seconds (ref d))))
  (println (plus -5))
  (println (id 99))
  (println (copy-id 7))
  (println (block-on (add-one 1)))
  (block-on (work))
  (assert (= (twice 21) 42)))
"#,
    );
    let run = run_lust(&["run", main.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "2\n2\n5\n99\n7\n2\n42\n"
    );

    // Emitted shapes: C export is a real extern "C" symbol; async fn keeps
    // its future signature; block-on uses the safe Wake helper.
    let j = json_stdout(&run_lust(&["emit", main.to_str().unwrap(), "--json"], dir));
    let rust = j["rust"].as_str().unwrap();
    assert!(rust.contains("#[unsafe(no_mangle)]"), "{rust}");
    assert!(rust.contains("pub extern \"C\" fn twice"), "{rust}");
    assert!(rust.contains("async fn add_one"), "{rust}");
    assert!(rust.contains("__lust_block_on"), "{rust}");
    assert!(
        rust.contains("Poll::Pending => std::thread::park()"),
        "{rust}"
    );
    // Opaque lowers to a plain alias — no struct, no derives.
    assert!(
        rust.contains("type Duration = std::time::Duration;"),
        "{rust}"
    );
    assert!(!rust.contains("struct Duration"), "{rust}");
}

#[test]
fn v3_interop_js_bindgen_emit_and_ffi_validation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // js import/export require the Bindgen ABI: a wasm32 target plus
    // wasm-bindgen in [crates]. `emit` does not invoke Cargo, so this stays
    // offline while still exercising the gated code paths.
    let pkg = dir.join("pkg");
    fs::create_dir_all(&pkg).unwrap();
    write(
        &pkg.join("lust.toml"),
        "[package]\nname = \"ffi-smoke\"\nentry = \"main.lust\"\n\n[crates]\nwasm-bindgen = \"=0.2.105\"\n",
    );
    let main = pkg.join("main.lust");
    write(
        &main,
        "(defextern notify (js \"notify\") ((x f32)) unit)\n(defexport js double ((x f32)) f32 (+ x x))\n(defn main () unit (notify (as 1.5 f32)))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "emit",
            pkg.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["ok"] == true || j["diagnostics"].as_array().unwrap().is_empty(),
        "{j}"
    );
    let rust = j["rust"].as_str().unwrap();
    assert!(rust.contains("wasm_bindgen"), "{rust}");
    assert!(rust.contains("js_name = \"notify\""), "{rust}");
    assert!(rust.contains("pub fn double"), "{rust}");
    assert!(rust.contains("pub fn lust_start"), "{rust}");

    // The same declarations on native are LST2050.
    let native = dir.join("native.lust");
    write(
        &native,
        "(defextern notify (js \"notify\") ((x f32)) unit)\n(defexport js double ((x f32)) f32 (+ x x))\n(defn main () unit pass)\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            native.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let codes: Vec<&str> = j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert_eq!(codes.iter().filter(|c| **c == "LST2050").count(), 2, "{j}");

    // Invalid FFI forms: opaque misuse, bad paths, method without receiver,
    // non-scalar js/c signature, defexport defaults.
    let cases: Vec<(&str, &str)> = vec![
        (
            "(defopaque dev \"std::time::Duration\") (defn main () unit pass)",
            "LST2008",
        ),
        (
            "(defopaque Dev \"not a path\") (defn main () unit pass)",
            "LST2050",
        ),
        (
            "(defextern f (method \"len\") () i32) (defn main () unit pass)",
            "LST2050",
        ),
        (
            "(defextern f (c \"sn\") ((s str)) i32) (defn main () unit pass)",
            "LST2050",
        ),
        (
            "(defexport c f ((x str)) str x) (defn main () unit pass)",
            "LST2050",
        ),
        (
            "(defopaque Dev \"std::time::Duration\") (defn f ((d Dev)) i64 (field d x)) (defn main () unit pass)",
            "LST3006",
        ),
    ];
    for (idx, (source, expected)) in cases.iter().enumerate() {
        let f = dir.join(format!("case{idx}.lust"));
        write(&f, source);
        let j = json_stdout(&run_lust(
            &["check", f.to_str().unwrap(), "--frontend-only", "--json"],
            dir,
        ));
        assert!(
            j["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == *expected),
            "case {idx} expected {expected}: {j}"
        );
    }
}

#[test]
fn v3_interop_async_contexts_and_spawn_local_gating() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // await outside async context -> LST3042; await on a non-future -> LST3042.
    let bad_await = dir.join("bad_await.lust");
    write(
        &bad_await,
        "(defasync pub f () i64 1)\n(defn g () i64 (await (f)))\n(defn main () unit pass)\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            bad_await.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3042"),
        "{j}"
    );

    let bad_ty = dir.join("bad_ty.lust");
    write(
        &bad_ty,
        "(defasync pub f () i64 (await 5))\n(defn main () unit pass)\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            bad_ty.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3042" && d["message"].as_str().unwrap().contains("future")),
        "{j}"
    );

    // spawn-local on native -> LST3042; on wasm without wasm-bindgen -> LST3042;
    // on wasm with wasm-bindgen but no futures crate -> LST3042.
    let spawn = dir.join("spawn.lust");
    write(
        &spawn,
        "(defasync pub f () unit pass)\n(defn main () unit (spawn-local (f)))\n",
    );
    for args in [
        vec![
            "check",
            spawn.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        vec![
            "check",
            spawn.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
    ] {
        let j = json_stdout(&run_lust(&args, dir));
        assert!(
            j["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "LST3042"),
            "{args:?}: {j}"
        );
    }

    // block-on on a browser target -> LST3042.
    let block = dir.join("block.lust");
    write(
        &block,
        "(defasync pub f () unit pass)\n(defn main () unit (block-on (f)))\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            block.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3042"),
        "{j}"
    );

    // A (future T) is not iterable.
    let iter = dir.join("iter.lust");
    write(
        &iter,
        "(defasync pub f () i64 1)\n(defn main () unit (for ((x i64) (f)) (println x)))\n",
    );
    let j = json_stdout(&run_lust(
        &["check", iter.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["severity"] == "error"),
        "{j}"
    );
}

// ---------------------------------------------------------------------------
// v3 GPU compute and async inference regression oracles
// ---------------------------------------------------------------------------

#[test]
fn v3_async_generic_return_inference_flows_through_await_and_block_on() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let source = dir.join("async_inference.lust");
    write(
        &source,
        r#"(defasync pub return-only (T) ((_x i64)) T
  (panic "unreachable"))

(defasync pub wrapper ((x i64)) (vec i64)
  (await (return-only x)))

(defn main () unit
  (let ((_nested (vec i64) (block-on (wrapper 1))))
    (let ((_direct (vec i64) (block-on (return-only 2))))
      pass)))
"#,
    );
    let output = run_lust(&["check", source.to_str().unwrap(), "--json"], dir);
    let j = json_stdout(&output);
    assert!(
        output.status.success()
            && j["ok"] == true
            && j["diagnostics"].as_array().unwrap().is_empty(),
        "await/block-on should propagate expected types through (future T): {j}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn v3_wgpu_compute_example_typechecks_zero_diagnostics() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = run_lust(
        &[
            "check",
            "examples/webgpu_compute",
            "--frontend-only",
            "--json",
        ],
        root,
    );
    let j = json_stdout(&output);
    assert!(
        output.status.success()
            && j["ok"] == true
            && j["diagnostics"].as_array().unwrap().is_empty(),
        "compute example frontend must stay clean: {j}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn audit_repairs_defproc_diagnostics_overflow_and_expand_dir() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let cases = [
        (
            "bad_arity.lust",
            "(defproc bad () (car))\n(defn main () unit (println (bad)))\n",
        ),
        (
            "bad_let.lust",
            "(defproc bad () (let ((x)) x))\n(defn main () unit (println (bad)))\n",
        ),
        (
            "bad_head.lust",
            "(defproc bad () ((list) 1))\n(defn main () unit (println (bad)))\n",
        ),
        (
            "overflow.lust",
            "(defproc bad () (+ 9223372036854775807 1))\n(defn main () unit (println (bad)))\n",
        ),
    ];
    for (name, source) in cases {
        let path = dir.join(name);
        write(&path, source);
        let j = json_stdout(&run_lust(
            &["check", path.to_str().unwrap(), "--frontend-only", "--json"],
            dir,
        ));
        assert!(
            j["ok"] == false
                && j["diagnostics"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|d| d["code"] == "LST4001"),
            "{name} should emit LST4001: {j}"
        );
    }

    let pkg = dir.join("expand_pkg");
    fs::create_dir_all(pkg.join("src")).unwrap();
    write(
        &pkg.join("lust.toml"),
        "[package]\nname = \"expand_pkg\"\nentry = \"src/main.lust\"\n",
    );
    write(
        &pkg.join("src/main.lust"),
        "(defmacro id (x) (quasiquote (unquote x)))\n(defn main () unit (println (id 7)))\n",
    );
    let expanded = run_lust(&["expand", pkg.to_str().unwrap(), "--json"], dir);
    let j = json_stdout(&expanded);
    assert!(
        expanded.status.success()
            && j["ok"] == true
            && j["expanded"].as_str().unwrap().contains("(println 7)"),
        "expand should resolve package directories via lust.toml: {j}"
    );
}

#[test]
fn audit_repairs_web_escaping_manifest_validation_and_registry_escape() {
    let html =
        lust::web::render_index_html("<script>&\"'", &[std::path::PathBuf::from("src/a\"b.js")]);
    assert!(!html.contains("<script>&"), "{html}");
    assert!(html.contains("&lt;script&gt;&amp;&quot;&#39;"), "{html}");
    assert!(html.contains("./src/a&quot;b.js"), "{html}");

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let bad_manifests = [
        "[package]\nname = \"w\"\n[web]\nassets = [\"assets/\"]\n",
        "[package]\nname = \"w\"\n[web]\nassets = [\"assets//a.bin\"]\n",
        "[package]\nname = \"w\"\n[web]\nassets = [\"assets/A.bin\", \"assets/a.bin\"]\n",
        "[package]\nname = \"w\"\n[crates]\nfoo = { git = \"--upload-pack=x\" }\n",
        "[package]\nname = \"w\"\n[crates]\nfoo = { git = \"https://example.com/r.git\", tag = \"--bad\" }\n",
    ];
    for (idx, body) in bad_manifests.iter().enumerate() {
        let p = dir.join(format!("bad_{idx}.toml"));
        write(&p, body);
        let (_, diags) = lust::manifest::load_manifest(&p);
        assert!(
            diags
                .iter()
                .any(|d| d.severity == lust::diagnostic::Severity::Error),
            "manifest {idx} should fail validation:\n{body}"
        );
    }

    #[cfg(unix)]
    {
        let reg = dir.join("registry");
        let outside = dir.join("outside");
        fs::create_dir_all(reg.join("evil")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, reg.join("evil/1.0.0")).unwrap();
        let app = dir.join("app");
        fs::create_dir_all(&app).unwrap();
        write(
            &app.join("lust.toml"),
            "[package]\nname = \"app\"\n[dependencies]\nevil = { registry = \"../registry\", version = \"1\" }\n",
        );
        let (mut manifest, diags) = lust::manifest::load_manifest(&app.join("lust.toml"));
        assert!(diags.is_empty(), "{diags:?}");
        let res_diags = lust::packages::resolve(manifest.as_mut().unwrap());
        assert!(
            res_diags
                .iter()
                .any(|d| d.code == "LST6025" && d.message.contains("resolves outside registry")),
            "registry symlink escape must fail before reading/hashing: {res_diags:?}"
        );
    }
}

#[test]
fn audit_repairs_spawn_local_expected_unit_inference() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    write(
        &dir.join("lust.toml"),
        "[package]\nname = \"spawn_infer\"\nentry = \"src/main.lust\"\n\n[crates]\nwasm-bindgen = \"=0.2.105\"\nwasm-bindgen-futures = \"=0.4.55\"\n",
    );
    write(
        &dir.join("src/main.lust"),
        "(defasync return-only (T) () T (panic \"unreachable\"))\n(defn main () unit (spawn-local (return-only)))\n",
    );
    let out = run_lust(
        &[
            "check",
            dir.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        dir,
    );
    let j = json_stdout(&out);
    assert!(
        out.status.success() && j["ok"] == true && j["diagnostics"].as_array().unwrap().is_empty(),
        "spawn-local should propagate expected (future unit): {j}"
    );
}

#[test]
fn v4_p0_bitwise_overflow_euclid_float_predicates_and_formatter() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p0_nums.lust");
    write(
        &source,
        r#"(defn main () unit
  (let ((a u8 200)
        (b u8 100)
        (m u8 15))
    (assert (= (bit-and a m) 8))
    (assert (= (bit-or (as 12 u8) (as 3 u8)) 15))
    (assert (= (bit-xor (as 12 u8) (as 10 u8)) 6))
    (assert (= (bit-not (as 0 u8)) 255))
    (assert (= (shl (as 1 u8) 4) 16))
    (assert (= (shr (as 16 u8) 2) 4))
    (assert (= (popcount (as 11 u8)) 3))
    (assert (= (leading-zeros (as 1 u8)) 7))
    (assert (= (trailing-zeros (as 8 u8)) 3))
    (assert (= (div-euclid -7 3) -3))
    (assert (= (rem-euclid -7 3) 2))
    (assert (= (wrapping-add a b) 44))
    (assert (= (wrapping-sub b a) 156))
    (assert (= (wrapping-mul (as 20 u8) (as 20 u8)) 144))
    (assert (= (saturating-add a b) 255))
    (assert (= (saturating-sub b a) 0))
    (assert (= (saturating-mul (as 20 u8) (as 20 u8)) 255))
    (let ((ok-sum (Maybe u8) (checked-add (as 10 u8) (as 20 u8)))
          (ov-sum (Maybe u8) (checked-add a b))
          (ov-sub (Maybe u8) (checked-sub b a))
          (ov-mul (Maybe u8) (checked-mul (as 20 u8) (as 20 u8))))
      (assert (= ok-sum (Some (as 30 u8))))
      (assert (= ov-sum (make (Maybe u8) (None))))
      (assert (= ov-sub (make (Maybe u8) (None))))
      (assert (= ov-mul (make (Maybe u8) (None)))))
    (let ((pos-inf f64 (inf))
          (n-inf f64 (neg-inf))
          (pos-inf32 f32 (inf)))
      (let ((nan-v f64 (+ pos-inf n-inf)))
        (assert (is-infinite? pos-inf))
        (assert (is-infinite? n-inf))
        (assert (is-infinite? pos-inf32))
        (assert (not (is-finite? pos-inf)))
        (assert (is-finite? 3.5))
        (assert (is-nan? nan-v))
        (assert (not (is-nan? 1.0)))))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Type mismatch and macro-shadowing diagnostics remain precise.
    let bad_type = dir.join("p0_bad.lust");
    write(
        &bad_type,
        "(defn main () unit\n  (println (bit-and 1.5 2.0))\n  (println (is-nan? 1)))\n",
    );
    let bad_j = json_stdout(&run_lust(
        &[
            "check",
            bad_type.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let codes: Vec<_> = bad_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.iter().filter(|c| **c == "LST3004").count() >= 2,
        "{bad_j}"
    );

    let shadow = dir.join("p0_shadow.lust");
    write(
        &shadow,
        "(defmacro bit-and (a b) (quasiquote (+ (unquote a) (unquote b))))\n(defn main () unit pass)\n",
    );
    let shadow_j = json_stdout(&run_lust(
        &[
            "check",
            shadow.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        shadow_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4006"),
        "{shadow_j}"
    );

    // Updated defmacro help text no longer claims procedural macros are absent.
    let bad_mac = dir.join("bad_mac.lust");
    write(&bad_mac, "(defmacro f (x) x)\n(defn main () unit pass)\n");
    let mac_j = json_stdout(&run_lust(
        &[
            "check",
            bad_mac.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        !mac_j.to_string().contains("deliberately not yet available"),
        "{mac_j}"
    );

    // Bespoke canonical formatting for v2/v3 block forms and `defn pub`.
    let fmt_file = dir.join("fmt_forms.lust");
    write(
        &fmt_file,
        "(defn pub helper ((x i64)) i64 (+ x 1))\n(defgen pub count ((n i64)) i64 (yield n))\n(deftrait pub Draw (draw ((self (ref Self))) unit))\n(impl Draw for i64 (draw ((self (ref i64))) unit pass))\n(defproc pub mk (x) (quasiquote (unquote x)))\n(cfg wasm (defn w () unit pass))\n(cfg-if (wasm (defn a () unit pass)) (else (defn b () unit pass)))\n",
    );
    let fmt_out = run_lust(&["fmt", fmt_file.to_str().unwrap(), "--write"], dir);
    assert!(fmt_out.status.success());
    let formatted = fs::read_to_string(&fmt_file).unwrap();
    assert!(
        formatted.contains("(defn pub helper ((x i64)) i64\n  (+ x 1))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(defgen pub count ((n i64)) i64\n  (yield n))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(deftrait pub Draw\n  (draw ((self (ref Self))) unit))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(impl Draw for i64\n  (draw ((self (ref i64))) unit pass))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(defproc pub mk (x)\n  (quasiquote (unquote x)))"),
        "{formatted}"
    );
    assert!(
        formatted.contains("(cfg wasm\n  (defn w () unit\n    pass))"),
        "{formatted}"
    );
    assert!(
        formatted
            .contains("(cfg-if\n  (wasm (defn a () unit pass))\n  (else (defn b () unit pass)))"),
        "{formatted}"
    );
    assert!(
        run_lust(&["fmt", fmt_file.to_str().unwrap(), "--check"], dir)
            .status
            .success(),
        "formatted output must be idempotent:\n{formatted}"
    );
}

#[test]
fn v4_p0_collections_at_mut_and_utf8_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p0_coll.lust");
    write(
        &source,
        r#"(defn bump-first ((xs (mutref (vec i64)))) unit
  (let ((slot (mutref i64) (at-mut xs 0)))
    (set! (deref slot) (+ (deref slot) 10))))

(defn main () unit
  (let ((mut xs (vec i64) (vec-with-capacity i64 8)))
    (push! xs 1)
    (push! xs 2)
    (push! xs 3)
    (bump-first (mutref xs))
    (assert (= (at xs 0) 11))
    (vec-insert! xs 1 99)
    (assert (= (len xs) 4))
    (assert (= (at xs 1) 99))
    (let ((removed i64 (vec-remove! xs 1)))
      (assert (= removed 99)))
    (vec-reverse! xs)
    (assert (= (at xs 0) 3))
    (assert (vec-contains? (ref xs) 11))
    (assert (not (vec-contains? (ref xs) 42)))
    (let ((extra (vec i64) (vector i64 7 8)))
      (vec-extend! xs extra))
    (assert (= (len xs) 5))
    (vec-truncate! xs 4)
    (assert (= (len xs) 4))
    (vec-clear! xs)
    (assert (= (len xs) 0)))

  (let ((mut words (vec string) (vector string "alpha" "beta")))
    (assert (vec-contains? (ref words) "beta"))
    (assert (not (vec-contains? (ref words) "gamma")))
    (let ((removed string (vec-remove! words 0)))
      (assert (= (ref removed) "alpha"))))

  (let ((mut m (hashmap string i64) (hashmap string i64)))
    (map-insert! m "a" 1)
    (map-insert! m "b" 2)
    (let ((mut ks (vec string) (map-keys (ref m)))
          (mut vs (vec i64) (map-values (ref m))))
      (sort! ks)
      (sort! vs)
      (assert (= (len ks) 2))
      (assert (= (ref (at-ref ks 0)) "a"))
      (assert (= (at vs 1) 2))))

  (let ((bytes (vec u8) (str-as-bytes "hello!")))
    (assert (= (len bytes) 6))
    (let ((sub (vec u8) (bytes-slice (ref bytes) 0 5))
          (tail (vec u8) (bytes-slice (ref bytes) 5)))
      (assert (= (len sub) 5))
      (assert (= (len tail) 1))
      (let ((ok-s (Result string string) (from-utf8 sub)))
        (assert (= (unwrap ok-s) "hello")))
      (let ((ok-owned (Result string string) (from-utf8 (bytes-slice (ref bytes) 0 2))))
        (assert (= (unwrap ok-owned) "he")))))

  (let ((bad (vec u8) (vector u8 255 254)))
    (let ((res (Result string string) (from-utf8 (ref bad))))
      (match res
        ((Ok _) (panic "invalid utf8 must fail"))
        ((Err msg) (assert (contains (ref msg) "from-utf8")))))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Shared reference mutation refusal (LST3005) and macro-shadowing (LST4006).
    let bad_mut = dir.join("bad_mut.lust");
    write(
        &bad_mut,
        "(defn ro ((xs (ref (vec i64)))) unit\n  (vec-clear! xs)\n  (let ((_s (mutref i64) (at-mut xs 0))) pass))\n(defn main () unit pass)\n",
    );
    let bad_j = json_stdout(&run_lust(
        &[
            "check",
            bad_mut.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let codes: Vec<_> = bad_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.iter().filter(|c| **c == "LST3005").count() >= 2,
        "{bad_j}"
    );

    let shadow = dir.join("shadow_coll.lust");
    write(
        &shadow,
        "(defmacro map-keys (m) (quasiquote (unquote m)))\n(defn main () unit pass)\n",
    );
    let shadow_j = json_stdout(&run_lust(
        &[
            "check",
            shadow.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        shadow_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4006"),
        "{shadow_j}"
    );
}

#[test]
fn v4_p0_defconst_and_deftype() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    write(
        &dir.join("defs.lust"),
        r#"(defstruct pub Point (x i64) (y i64))
(deftype pub Pt Point)
(deftype pub (Res T) (Result T string))
(deftype PrivateAlias i64)
(defconst pub base-val i64 40)
(defconst secret-val i64 99)
(defconst pub banner-label str "lust-const")
(defn pub make-pt ((x Pt)) Pt x)
"#,
    );
    write(
        &dir.join("main.lust"),
        r#"(mod defs)
(deftype Quad (array f32 4))
(defconst total i64 (+ later-val defs/base-val))
(defconst later-val i64 2)
(defconst zero-quad Quad (array f32 0.0 0.0 0.0 1.0))

(defn unwrap-res ((r (defs/Res i64))) i64
  (unwrap r))

(defn shadow-check ((total i64)) i64
  total)

(defn main () unit
  (assert (= total 42))
  (assert (= (shadow-check 7) 7))
  (assert (= defs/banner-label "lust-const"))
  (assert (= (array-len zero-quad) 4))
  (let ((p defs/Pt (defs/make-pt (make defs/Pt (x total) (y 8)))))
    (assert (= (+ (field p x) (field p y)) 50)))
  (assert (= (unwrap-res (make (Result i64 string) (Ok total))) 42)))
"#,
    );
    let run = run_lust(&["run", dir.join("main.lust").to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Inspect surfaces const definitions and references.
    let insp = json_stdout(&run_lust(
        &["inspect", dir.join("main.lust").to_str().unwrap(), "--json"],
        dir,
    ));
    assert!(
        insp["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "const/total" && d["kind"] == "const"),
        "{insp}"
    );
    assert!(
        insp["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "const" && r["target"] == "const/total"),
        "{insp}"
    );

    // Privacy, cycles, prelude collision, and alias arity diagnostics.
    let priv_file = dir.join("priv.lust");
    write(
        &priv_file,
        "(mod defs)\n(defn main () unit\n  (let ((_x defs/PrivateAlias 1)) (println defs/secret-val)))\n",
    );
    let priv_j = json_stdout(&run_lust(
        &[
            "check",
            priv_file.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let priv_codes: Vec<_> = priv_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        priv_codes.iter().filter(|c| **c == "LST6008").count() >= 2,
        "{priv_j}"
    );

    let cyc = dir.join("cyc.lust");
    write(
        &cyc,
        "(deftype A B)\n(deftype B A)\n(defn main () unit pass)\n",
    );
    let cyc_j = json_stdout(&run_lust(
        &["check", cyc.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    assert!(
        cyc_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2018"),
        "{cyc_j}"
    );

    let prelude = dir.join("prelude_alias.lust");
    write(&prelude, "(deftype Result i64)\n(defn main () unit pass)\n");
    let pre_j = json_stdout(&run_lust(
        &[
            "check",
            prelude.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        pre_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2045"),
        "{pre_j}"
    );

    let bad_arity = dir.join("alias_arity.lust");
    write(
        &bad_arity,
        "(deftype (Wrap T) (vec T))\n(defn f ((x Wrap) (y (Wrap i64 i64))) unit pass)\n(defn main () unit pass)\n",
    );
    let ar_j = json_stdout(&run_lust(
        &[
            "check",
            bad_arity.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let ar_codes: Vec<_> = ar_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        ar_codes.contains(&"LST2022") && ar_codes.contains(&"LST2021"),
        "{ar_j}"
    );

    let fmt_file = dir.join("fmt_const.lust");
    write(&fmt_file, "(defconst pub limit usize 64)\n");
    assert!(
        run_lust(&["fmt", fmt_file.to_str().unwrap(), "--check"], dir)
            .status
            .success()
    );
}

#[test]
fn v4_p0_tuples_and_struct_update() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p0_tuple_update.lust");
    write(
        &source,
        r#"(defstruct Point (derive Copy)
  (x i64)
  (y i64)
  (z i64))

(deftype Triple (tuple u8 str bool))

(defn swap-pair ((t (tuple i64 string))) (tuple string i64)
  (let (((tuple n s) (tuple i64 string) t))
    (tuple s n)))

(defn main () unit
  (let ((t Triple (tuple 7 "ok" true)))
    (assert (= (tuple-get t 0) 7))
    (assert (= (tuple-get t 1) "ok"))
    (assert (tuple-get t 2))
    (let (((tuple a b c) Triple t))
      (assert (= a 7))
      (assert (= b "ok"))
      (assert c)))
  (let ((sw (tuple string i64) (swap-pair (tuple 42 "hi"))))
    (assert (= (ref (tuple-get sw 0)) "hi"))
    (assert (= (tuple-get sw 1) 42)))
  (let ((p1 Point (make Point (x 1) (y 2) (z 3))))
    (let ((p2 Point (make Point (.. p1) (x 10)))
          (p3 Point (make Point (.. p1))))
      (assert (= (field p2 x) 10))
      (assert (= (field p2 y) 2))
      (assert (= (field p2 z) 3))
      (assert (= (field p3 x) 1)))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    let bad = dir.join("bad_tuple.lust");
    write(
        &bad,
        "(defstruct P (x i64) (y i64))\n(defn f ((t (tuple i64))) unit pass)\n(defn main () unit\n  (let ((a (tuple i64 i64) (tuple 1 2)) (p P (make P (x 1) (y 2))))\n    (println (tuple-get a 5))\n    (let ((_q P (make P (.. p) (.. p)))) pass)))\n",
    );
    let bad_j = json_stdout(&run_lust(
        &["check", bad.to_str().unwrap(), "--frontend-only", "--json"],
        dir,
    ));
    let codes: Vec<_> = bad_j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.contains(&"LST2002") && codes.contains(&"LST3003") && codes.contains(&"LST3007"),
        "{bad_j}"
    );
}

#[test]
fn v4_p0_match_structs_arrays_tuples_ranges_and_deep_refs() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p0_match.lust");
    write(
        &source,
        r#"(defstruct Point (derive Copy)
  (x i64)
  (y i64))

(defn classify-pt ((p Point)) i64
  (match p
    ((Point (x 0) (y 0)) 0)
    ((Point (x 0) ..) 1)
    ((Point x y) (+ x y))))

(defn classify-arr ((a (array i64 3))) i64
  (match a
    ((array 1 2 3) 100)
    ((array x _ z) (+ x z))))

(defn classify-tuple ((t (tuple bool i64))) i64
  (match t
    ((tuple true n) n)
    ((tuple false _) -1)))

(defn classify-num ((n i64)) str
  (match n
    ((range 0 10) "digit")
    ((range= 10 20) "teens")
    (_ "other")))

(defn classify-ch ((c char)) str
  (match c
    ((range= 'a' 'z') "lower")
    (_ "other")))

(defn match-deep ((r (ref (ref (Maybe i64))))) i64
  (match r
    ((Some v) (deref v))
    ((None) 0)))

(defn main () unit
  (assert (= (classify-pt (make Point (x 0) (y 0))) 0))
  (assert (= (classify-pt (make Point (x 0) (y 9))) 1))
  (assert (= (classify-pt (make Point (x 3) (y 4))) 7))
  (assert (= (classify-arr (array i64 1 2 3)) 100))
  (assert (= (classify-arr (array i64 10 99 5)) 15))
  (assert (= (classify-tuple (tuple true 42)) 42))
  (assert (= (classify-tuple (tuple false 42)) -1))
  (assert (= (classify-num 5) "digit"))
  (assert (= (classify-num 10) "teens"))
  (assert (= (classify-num 20) "teens"))
  (assert (= (classify-num 21) "other"))
  (assert (= (classify-ch 'm') "lower"))
  (assert (= (classify-ch 'Z') "other"))
  (let ((m (Maybe i64) (Some 77)))
    (let ((r1 (ref (Maybe i64)) (ref m)))
      (let ((r2 (ref (ref (Maybe i64))) (ref r1)))
        (assert (= (match-deep r2) 77)))))
  (let ((pt Point (make Point (x 8) (y 9))))
    (assert (= (match (ref pt) ((Point x y) (+ (deref x) (deref y)))) 17))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Non-exhaustive struct match is caught by the frontend (LST3029).
    let non_ex = dir.join("non_ex_struct.lust");
    write(
        &non_ex,
        "(defstruct P (x i64) (y i64))\n(defn f ((p P)) i64 (match p ((P (x 0) ..) 1)))\n(defn main () unit pass)\n",
    );
    let ne_j = json_stdout(&run_lust(
        &[
            "check",
            non_ex.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        ne_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3029"),
        "{ne_j}"
    );
}

#[test]
fn v4_p1_bidirectional_closure_try_and_with_context() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_t1.lust");
    write(
        &source,
        r#"(defn apply-i64 ((f (fn (i64) i64)) (x i64)) i64
  (f x))

(defn parse-pair ((a str) (b str)) (Result i64 string)
  (let ((x i64 (try (with-context (parse-int a) "first")))
        (y i64 (try (parse-int b) (fn (e) (fmt "second: {}" e)))))
    (make (Result i64 string) (Ok (+ x y)))))

(defn early-in-closure ((x i64)) i64
  (let ((f (fn (i64) i64) (fn ((n i64)) -> i64
             (when (< n 0)
               (return 0))
             (* n 2))))
    (f x)))

(defn try-in-closure ((s str)) (Result i64 string)
  (let ((f (fn (str) (Result i64 string)) (fn ((txt str)) -> (Result i64 string)
             (let ((n i64 (try (parse-int txt))))
               (make (Result i64 string) (Ok (+ n 1)))))))
    (f s)))

(defn main () unit
  (let ((none-val (Maybe u8) (checked-add (as 200 u8) (as 100 u8))))
    (assert (= none-val (None)))
    (assert (= (None) none-val)))
  (assert (= (apply-i64 (fn (n) (+ n 10)) 5) 15))
  (assert (= (early-in-closure -4) 0))
  (assert (= (early-in-closure 6) 12))
  (assert (= (unwrap (try-in-closure "41")) 42))
  (assert (= (unwrap (parse-pair "20" "22")) 42))
  (match (parse-pair "bad" "22")
    ((Ok _) (panic "expected error"))
    ((Err msg) (assert (contains (ref msg) "first:"))))
  (match (parse-pair "20" "bad")
    ((Ok _) (panic "expected error"))
    ((Err msg) (assert (contains (ref msg) "second:")))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Unannotated closure still rejects early return/try with LST3012.
    let bad = dir.join("unann_closure.lust");
    write(
        &bad,
        "(defn main () unit\n  (let ((f (fn (i64) i64) (fn ((x i64)) (return x))))\n    (println (f 1))))\n",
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
            .any(|d| d["code"] == "LST3012"),
        "{bad_j}"
    );
}

#[test]
fn v4_p1_defproc_recursion_and_defsyntax_fragments() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_macros.lust");
    write(
        &source,
        r#"(defproc fact-ast (n)
  (if (< n 2)
    (quote 1)
    (* n (fact-ast (- n 1)))))

(defproc helper-double (x)
  (+ x x))

(defproc doubled-fact (n)
  (helper-double (fact-ast n)))

(defsyntax typed-bind
  ()
  ((typed-bind name:ident ty:ty val:expr body:expr)
   (let ((name ty val)) body)))

(defn main () unit
  (assert (= (fact-ast 5) 120))
  (assert (= (doubled-fact 4) 48))
  (assert (= (typed-bind answer i64 42 answer) 42))
  (assert (= (typed-bind nums (vec i64) (vector i64 1 2 3) (len nums)) 3)))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Non-matching fragment specifiers fail with LST4003; unknown specifiers fail with LST4001.
    let bad_frag = dir.join("bad_frag.lust");
    write(
        &bad_frag,
        "(defsyntax only-id () ((only-id x:ident) x))\n(defn main () unit (println (only-id 42)))\n",
    );
    let bf_j = json_stdout(&run_lust(
        &[
            "check",
            bad_frag.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        bf_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4003"),
        "{bf_j}"
    );

    let bad_spec = dir.join("bad_spec.lust");
    write(
        &bad_spec,
        "(defsyntax bad () ((bad x:bogus) x))\n(defn main () unit pass)\n",
    );
    let bs_j = json_stdout(&run_lust(
        &[
            "check",
            bad_spec.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        bs_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4001"),
        "{bs_j}"
    );

    // Infinite recursion in defproc hits the recursion-depth cap (LST4004) without overflowing.
    let loop_proc = dir.join("loop_proc.lust");
    write(
        &loop_proc,
        "(defproc spin (n) (spin (+ n 1)))\n(defn main () unit (println (spin 0)))\n",
    );
    let lp_j = json_stdout(&run_lust(
        &[
            "check",
            loop_proc.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        lp_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST4004"),
        "{lp_j}"
    );
}

#[test]
fn v4_p1_generic_defgen_and_richer_defexport() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_gen_exp.lust");
    write(
        &source,
        r#"(defstruct Vec2 (repr C) (derive Copy)
  (x f32)
  (y f32))

(deftype Point2 Vec2)

(defexport c add-vec2 ((a Point2) (b Point2)) Point2
  (make Point2
    (x (+ (field a x) (field b x)))
    (y (+ (field a y) (field b y)))))

(defgen repeat-val ((T Clone)) ((val T) (count i64)) T
  (let ((mut i i64 0))
    (while (< i count)
      (yield (clone val))
      (set! i (+ i 1)))))

(defgen yield-str ('a) ((s (str 'a))) (str 'a)
  (yield s))

(defn main () unit
  (let ((mut sum i64 0))
    (for ((x i64) (repeat-val 7 4))
      (set! sum (+ sum x)))
    (assert (= sum 28)))
  (let ((mut words (vec string) (vector string)))
    (for ((w str) (yield-str "hello"))
      (push! words w))
    (assert (= (len words) 1))
    (assert (= (ref (at-ref words 0)) "hello")))
  (let ((v Vec2 (add-vec2 (make Vec2 (x 1.0) (y 2.0)) (make Vec2 (x 3.0) (y 4.0)))))
    (assert (= (field v x) 4.0))
    (assert (= (field v y) 6.0))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // defexport js accepts str params, string, and byte vecs under wasm-bindgen; rejects str returns.
    let js_pkg = dir.join("js_pkg");
    fs::create_dir_all(js_pkg.join("src")).unwrap();
    write(
        &js_pkg.join("lust.toml"),
        "[package]\nname = \"js_pkg\"\nentry = \"src/main.lust\"\n\n[crates]\nwasm-bindgen = \"=0.2.105\"\n",
    );
    write(
        &js_pkg.join("src/main.lust"),
        "(defexport js greet ((name str)) string (fmt \"hi {}\" name))\n(defexport js invert ((bytes (vec u8))) (vec u8) bytes)\n(defn main () unit pass)\n",
    );
    let js_j = json_stdout(&run_lust(
        &[
            "check",
            js_pkg.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        js_j["ok"] == true && js_j["diagnostics"].as_array().unwrap().is_empty(),
        "defexport js should accept str/string/(vec u8): {js_j}"
    );

    let bad_c = dir.join("bad_c.lust");
    write(
        &bad_c,
        "(defstruct NonC (x i64))\n(defexport c take-nonc ((p NonC)) i32 0)\n(defn main () unit pass)\n",
    );
    let bad_cj = json_stdout(&run_lust(
        &[
            "check",
            bad_c.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        bad_cj["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2050"),
        "{bad_cj}"
    );
}
