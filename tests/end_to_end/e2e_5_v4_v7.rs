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

#[test]
fn v4_p1_enum_struct_variants() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_struct_variant.lust");
    write(
        &source,
        r#"(defenum Shape
  (Circle (radius f64))
  (Rect (w f64) (h f64))
  (Dot))

(defenum (Boxed T)
  (Wrap (item T))
  (Empty))

(defn area ((s (ref Shape))) f64
  (match s
    ((Circle (radius r)) (* (pi) (* r r)))
    ((Rect (w width) (h height)) (* width height))
    ((Dot) 0.0)))

(defn has-radius ((s (ref Shape))) bool
  (match s
    ((Circle ..) true)
    (_ false)))

(defn main () unit
  (let ((c Shape (Circle (radius 2.0)))
        (r Shape (make Shape (Rect (w 3.0) (h 4.0))))
        (d Shape (Dot)))
    (assert (> (area (ref c)) 12.0))
    (assert (= (area (ref r)) 12.0))
    (assert (= (area (ref d)) 0.0))
    (assert (has-radius (ref c)))
    (assert (not (has-radius (ref r)))))
  (let ((b (Boxed i64) (Wrap (item 99))))
    (match b
      ((Wrap item) (assert (= item 99)))
      ((Empty) (panic "unreachable")))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    // Inspect records variant-field definitions and references for rename.
    let insp = json_stdout(&run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        dir,
    ));
    assert!(
        insp["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "enum/Shape/variant/Circle/field/radius"
                && d["kind"] == "variant-field"),
        "{insp}"
    );
    assert!(
        insp["references"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["target"] == "enum/Shape/variant/Circle/field/radius"
                && r["kind"] == "variant-field"),
        "{insp}"
    );

    // Type-directed rename of a struct-variant field rewrites declaration, construction, and match.
    let patch_file = dir.join("rename.json");
    write(
        &patch_file,
        r#"{"schemaVersion":1,"operations":[{"op":"rename","id":"enum/Shape/variant/Circle/field/radius","newName":"rad"}]}"#,
    );
    let patched = json_stdout(&run_lust(
        &[
            "patch",
            source.to_str().unwrap(),
            "--ops",
            patch_file.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        dir,
    ));
    assert!(
        patched["ok"] == true && patched["verificationOk"] == true,
        "{patched}"
    );
    let patched_src = patched["patchedSource"].as_str().unwrap();
    assert!(patched_src.contains("(Circle (rad f64))"), "{patched_src}");
    assert!(patched_src.contains("(Circle (rad 2.0))"), "{patched_src}");
    assert!(patched_src.contains("(Circle (rad r))"), "{patched_src}");

    // Mixing named and positional fields is rejected (LST2003).
    let mixed = dir.join("mixed.lust");
    write(
        &mixed,
        "(defenum Bad (V (a i64) i64))\n(defn main () unit pass)\n",
    );
    let mixed_j = json_stdout(&run_lust(
        &[
            "check",
            mixed.to_str().unwrap(),
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    assert!(
        mixed_j["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST2003"),
        "{mixed_j}"
    );
}

#[test]
fn v4_p1_letrec_values_and_generator_try_letrec() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_lr_gen.lust");
    write(
        &source,
        r#"(defn apply-i64 ((f (fn (i64) i64)) (x i64)) i64
  (f x))

(defgen parse-stream ((inputs (vec string))) (Result i64 string)
  (let ((mut i usize 0))
    (while (< i (len inputs))
      (let ((raw string (clone (at-ref inputs i))))
        (letrec ((bump ((x i64)) i64 (+ x 10)))
          (let ((n i64 (try (parse-int (ref raw)) (fn (e) (fmt "row {}: {}" i e)))))
            (yield (make (Result i64 string) (Ok (bump n)))))))
      (set! i (+ i 1)))))

(defn main () unit
  (let ((offset i64 5))
    (letrec ((fact ((n i64)) i64
               (if (<= n 1) 1 (* n (fact (- n 1)))))
             (shifted ((n i64)) i64
               (+ (fact n) offset)))
      (let ((f (fn (i64) i64) fact))
        (assert (= (f 5) 120)))
      (assert (= (apply-i64 fact 6) 720))
      (assert (= (apply-i64 shifted 4) 29))))
  (let ((inputs (vec string) (vector string (string "1") (string "oops") (string "3")))
        (mut ok-sum i64 0)
        (mut err-count i64 0))
    (for ((item (Result i64 string)) (parse-stream inputs))
      (match item
        ((Ok v) (set! ok-sum (+ ok-sum v)))
        ((Err msg)
         (assert (contains (ref msg) "row 1:"))
         (set! err-count (+ err-count 1)))))
    (assert (= ok-sum 11))
    (assert (= err-count 1))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn v4_p1_traits_supertraits_defaults_inherent_and_static() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_traits.lust");
    write(
        &source,
        r#"(deftrait Named
  (label ((self (ref Self))) str))

(deftrait Entity
  (super Named)
  (type Id i64)
  (entity-id ((self (ref Self))) (assoc Self Id)))

(deftrait CallbackHost
  (store-cb ((self (mutref Self)) (cb (fn (i64) i64) static)) unit))

(defstruct Player
  (id i64)
  (name string)
  (cb (fn (i64) i64)))

(impl Player
  (score-plus ((p (ref Player)) (bonus i64)) i64
    (+ (field p id) bonus)))

(impl Named for Player
  (label ((self (ref Self))) str
    (ref (field self name))))

(impl Entity for Player
  (entity-id ((self (ref Self))) i64
    (field self id)))

(impl CallbackHost for Player
  (store-cb ((self (mutref Self)) (cb (fn (i64) i64) static)) unit
    (set! (field self cb) cb)))

(defn show-entity ((T Entity)) ((x (ref T))) str
  (label x))

(defn main () unit
  (let ((mut p Player (make Player (id 7) (name (string "nova")) (cb (fn ((x i64)) x)))))
    (assert (= (show-entity (ref p)) "nova"))
    (assert (= (entity-id (ref p)) 7))
    (assert (= (score-plus (ref p) 3) 10))
    (store-cb (mutref p) (fn ((x i64)) (* x 2)))
    (assert (= ((field p cb) 21) 42))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn v4_p1_bidirectional_generic_and_nested_inference() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_bidir.lust");
    write(
        &source,
        r#"(defn apply-to (T U) ((x T) (f (fn (T) U))) U
  (f x))

(defn id-val (T) ((x T)) T
  x)

(defn main () unit
  (assert (= (apply-to 41 (fn (n) (+ n 1))) 42))
  (let ((nested-none (Maybe (Maybe i64)) (Some (None)))
        (nested-ok (Maybe (Result i64 string)) (Some (Ok 99)))
        (via-id (Maybe i64) (id-val (None))))
    (assert (= nested-none (Some (None))))
    (assert (= via-id (None)))
    (match nested-ok
      ((Some inner)
       (match inner
         ((Ok v) (assert (= v 99)))
         ((Err _) (panic "unexpected err"))))
      ((None) (panic "unexpected none")))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn v4_p1_dyn_trait_generic_traits_and_generic_impls() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p1_dyn_gen_traits.lust");
    write(
        &source,
        r#"(deftrait Named
  (label ((self (ref Self))) str))

(deftrait (Tag T)
  (tag-val ((self (ref Self))) T))

(defstruct User
  (name string)
  (code i64))

(defstruct (Wrap T)
  (value T))

(impl Named for User
  (label ((self (ref Self))) str
    (ref (field self name))))

(impl (Tag i64) for User
  (tag-val ((self (ref Self))) i64
    (field self code)))

(impl (T) Named for (Wrap T)
  (label ((self (ref Self))) str
    "wrapped"))

(impl ((T Display)) (Tag string) for (Wrap T)
  (tag-val ((self (ref Self))) string
    (fmt "{}" (field self value))))

(defn show-dyn ((x (ref (dyn Named)))) str
  (label x))

(defn as-dyn ((u (ref User))) (ref (dyn Named))
  u)

(defn main () unit
  (let ((u User (make User (name (string "ada")) (code 42)))
        (w (Wrap i64) (make (Wrap i64) (value 7))))
    (assert (= (show-dyn (ref u)) "ada"))
    (assert (= (show-dyn (ref w)) "wrapped"))
    (let ((d (ref (dyn Named)) (ref u)))
      (assert (= (label d) "ada")))
    (assert (= (label (as-dyn (ref u))) "ada"))
    (assert (= (tag-val (ref u)) 42))
    (assert (= (ref (tag-val (ref w))) "7"))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn v4_p2_mcp_parity_and_persistent_inspect_ids() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let src_a = dir.join("a.lust");
    let src_b = dir.join("b.lust");
    let fn_text = "(defn helper ((x i64)) i64 (+ x 1))\n";
    write(&src_a, &format!("{fn_text}(defn main () unit pass)\n"));
    write(
        &src_b,
        &format!("\n\n\n{fn_text}(defn main () unit pass)\n"),
    );

    let insp_a = json_stdout(&run_lust(
        &["inspect", src_a.to_str().unwrap(), "--json"],
        dir,
    ));
    let insp_b = json_stdout(&run_lust(
        &["inspect", src_b.to_str().unwrap(), "--json"],
        dir,
    ));
    let find_pid = |v: &Value| -> String {
        v["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == "function/helper")
            .unwrap()["persistentId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let pid_a = find_pid(&insp_a);
    let pid_b = find_pid(&insp_b);
    assert!(pid_a.starts_with("function:"), "{pid_a}");
    assert_eq!(
        pid_a, pid_b,
        "persistentId must remain stable across line shifts"
    );

    // MCP exposes the full 23-tool surface, including test, new, cache, registry, and map-trace.
    let new_dir = dir.join("mcp_new_proj");
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("mcp server spawns");
    let session = format!(
        "{}\n{}\n{}\n{}\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
        format_args!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"new","arguments":{{"path":"{}"}}}}}}"#,
            new_dir.display()
        ),
        format_args!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"test","arguments":{{"path":"{}"}}}}}}"#,
            new_dir.display()
        ),
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"cache","arguments":{"action":"status"}}}"#,
    );
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(session.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    let tool_names: Vec<&str> = lines[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in [
        "test",
        "new",
        "cache",
        "registry",
        "map-trace",
        "symbol",
        "references",
        "callers",
        "callees",
        "explain",
        "tree",
        "outdated",
        "audit",
    ] {
        assert!(
            tool_names.contains(&expected),
            "missing {expected} in {tool_names:?}"
        );
    }
    assert_eq!(tool_names.len(), 24, "{tool_names:?}");
    assert_eq!(lines[1]["result"]["isError"], false, "{:?}", lines[1]);
    assert_eq!(lines[2]["result"]["isError"], false, "{:?}", lines[2]);
    assert_eq!(lines[3]["result"]["isError"], false, "{:?}", lines[3]);

    // Exercise MCP registry index, cache dir override, and live map-trace.
    let reg = dir.join("mcp_reg");
    fs::create_dir_all(reg.join("m/1.0.0/src")).unwrap();
    write(
        &reg.join("m/1.0.0/lust.toml"),
        "[package]\nname = \"m\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&reg.join("m/1.0.0/src/lib.lust"), "(defn pub x () i64 1)\n");
    let map_file = dir.join("fake.lustmap.json");
    write(
        &map_file,
        &serde_json::to_string(&json!({
            "schemaVersion": 1,
            "generatedFile": "target/lust/fake.rs",
            "segments": [{
                "rustStartLine": 1, "rustEndLine": 1,
                "rustStartCol": 1, "rustEndCol": 10,
                "sourceFile": src_a.display().to_string(),
                "startLine": 1, "startCol": 1, "endLine": 1, "endCol": 10
            }]
        }))
        .unwrap(),
    );
    let mut child2 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let session2 = format!(
        "{}\n{}\n{}\n",
        format_args!(
            r#"{{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{{"name":"registry","arguments":{{"action":"index","dir":"{}"}}}}}}"#,
            reg.display()
        ),
        format_args!(
            r#"{{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{{"name":"cache","arguments":{{"action":"status","dir":"{}"}}}}}}"#,
            dir.join("custom_cache").display()
        ),
        format_args!(
            r#"{{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{{"name":"map-trace","arguments":{{"map":"{}","trace":"panic at target/lust/fake.rs:1:5"}}}}}}"#,
            map_file.display()
        ),
    );
    {
        use std::io::Write;
        child2
            .stdin
            .take()
            .unwrap()
            .write_all(session2.as_bytes())
            .unwrap();
    }
    let out2 = child2.wait_with_output().unwrap();
    assert!(out2.status.success());
    let lines2: Vec<Value> = String::from_utf8(out2.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines2.len(), 3, "{lines2:?}");
    assert_eq!(lines2[0]["result"]["isError"], false, "{:?}", lines2[0]);
    assert_eq!(
        lines2[0]["result"]["structuredContent"]["index"]["schemaVersion"],
        1
    );
    assert_eq!(lines2[1]["result"]["isError"], false, "{:?}", lines2[1]);
    assert!(lines2[1]["result"]["structuredContent"]["incrementalDb"].is_object());
    assert_eq!(lines2[2]["result"]["isError"], false, "{:?}", lines2[2]);
}

#[test]
fn v4_p2_effects_inference_and_enforcement() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p2_effects.lust");
    write(
        &source,
        r#"(defn add-pure ((a i64) (b i64)) i64
  (effects pure)
  (+ a b))

(defn greet ((name str)) unit
  (effects io)
  (println name))

(defn call-greet ((name str)) unit
  (greet name))

(defn load-it ((p str)) (Result string string)
  (effects fs)
  (read-file p))

(defn main () unit
  (assert (= (add-pure 20 22) 42))
  (greet "ok"))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    let insp = json_stdout(&run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        dir,
    ));
    let effects_of = |id: &str| -> Vec<String> {
        insp["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == id)
            .unwrap()["effects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(effects_of("function/add-pure"), vec!["pure"]);
    assert_eq!(effects_of("function/call-greet"), vec!["io"]);
    assert_eq!(effects_of("function/load-it"), vec!["fs"]);

    // Transitive violation: pure function calling an io helper reports LST3044.
    let bad = dir.join("bad_effects.lust");
    write(
        &bad,
        "(defn emit-msg ((s str)) unit (println s))\n(defn liar () unit (effects pure) (emit-msg \"nope\"))\n(defn main () unit pass)\n",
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
            .any(|d| d["code"] == "LST3044"),
        "{bad_j}"
    );
}

#[test]
fn v4_p2_ownership_hints_and_clone_fix() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let source = dir.join("p2_own.lust");
    write(
        &source,
        r#"(defn count-chars ((s string)) usize
  (len (ref s)))

(defn redundant ((x i64)) i64
  (clone x))

(defn main () unit
  (assert (= (count-chars (string "abc")) 3))
  (assert (= (redundant 42) 42)))
"#,
    );
    let insp = json_stdout(&run_lust(
        &["inspect", source.to_str().unwrap(), "--json"],
        dir,
    ));
    let hints = insp["ownershipHints"].as_array().unwrap();
    assert!(
        hints
            .iter()
            .any(|h| h["kind"] == "borrow-param" && h["target"] == "s"),
        "{hints:?}"
    );
    assert!(
        hints.iter().any(|h| h["kind"] == "redundant-clone"),
        "{hints:?}"
    );

    let fixed = json_stdout(&run_lust(
        &["fix", source.to_str().unwrap(), "--dry-run", "--json"],
        dir,
    ));
    assert!(
        fixed["ok"] == true && fixed["verificationOk"] == true,
        "{fixed}"
    );
    let fixed_src = fixed["repairedSource"].as_str().unwrap();
    assert!(
        !fixed_src.contains("(clone x)"),
        "expected redundant clone removed: {fixed_src}"
    );
}

#[test]
fn v4_p2_structured_concurrency_stdlib() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("std/concurrency.lust"),
        dir.join("concurrency.lust"),
    )
    .unwrap();
    let source = dir.join("main.lust");
    write(
        &source,
        r#"(mod concurrency)

(defn main () unit
  (let ((tok concurrency/CancelToken (concurrency/cancel-token))
        (tok2 concurrency/CancelToken (concurrency/clone-token (ref tok))))
    (assert (not (concurrency/cancelled? (ref tok))))
    (concurrency/cancel! (ref tok2))
    (assert (concurrency/cancelled? (ref tok)))
    (match (concurrency/check-cancelled (ref tok))
      ((Ok _) (panic "expected cancelled"))
      ((Err msg) (assert (= (ref msg) "cancelled")))))
  (let ((dl i64 (concurrency/deadline-from-now 500)))
    (assert (not (concurrency/deadline-exceeded? dl)))
    (assert (> (concurrency/deadline-remaining dl) 0)))
  (let ((mut handles (vec (thread i64)) (vector (thread i64))))
    (push! handles (thread-spawn (fn move () 10)))
    (push! handles (thread-spawn (fn move () 20)))
    (push! handles (thread-spawn (fn move () 12)))
    (match (concurrency/join-all! handles)
      ((Ok vals)
       (assert (= (len vals) 3))
       (assert (= (+ (at vals 0) (+ (at vals 1) (at vals 2))) 42)))
      ((Err msg) (panic msg))))
  (let ((fast (thread i64) (thread-spawn (fn move () 99)))
        (slow (thread i64) (thread-spawn (fn move () (sleep-ms 60) 7))))
    (match (concurrency/join-timeout-ms fast 500 1)
      ((Ok v) (assert (= v 99)))
      ((Err msg) (panic msg)))
    (match (concurrency/join-timeout-ms slow 5 1)
      ((Ok _) (panic "expected timeout"))
      ((Err msg) (assert (= (ref msg) "deadline exceeded")))))
  (let ((a (thread i64) (thread-spawn (fn move () (sleep-ms 40) 1)))
        (b (thread i64) (thread-spawn (fn move () 2))))
    (match (concurrency/select-first a b 1)
      ((Ok v) (assert (= v 2)))
      ((Err msg) (panic msg)))))
"#,
    );
    let run = run_lust(&["run", source.to_str().unwrap()], dir);
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let cache_j = json_stdout(&run_lust(&["cache", "status", "--json"], dir));
    assert!(cache_j["incrementalDb"]["modules"].is_u64(), "{cache_j}");
    assert!(
        cache_j["incrementalDb"]["definitions"].is_u64(),
        "{cache_j}"
    );
}

#[test]
fn v4_registry_index_cli_and_incremental_db_multifile() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    // 1. lust registry index generates deterministic index.json with sha256 + yanked flags.
    let reg = dir.join("registry");
    let pkg_a = reg.join("alpha/1.0.0");
    let pkg_y = reg.join("alpha/0.9.0");
    fs::create_dir_all(pkg_a.join("src")).unwrap();
    fs::create_dir_all(pkg_y.join("src")).unwrap();
    write(
        &pkg_a.join("lust.toml"),
        "[package]\nname = \"alpha\"\nversion = \"1.0.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&pkg_a.join("src/lib.lust"), "(defn pub v () i64 1)\n");
    write(
        &pkg_y.join("lust.toml"),
        "[package]\nname = \"alpha\"\nversion = \"0.9.0\"\nentry = \"src/lib.lust\"\n",
    );
    write(&pkg_y.join("src/lib.lust"), "(defn pub v () i64 0)\n");
    write(&pkg_y.join("yanked"), "superseded\n");

    let idx_out = reg.join("index.json");
    let idx_j = json_stdout(&run_lust(
        &[
            "registry",
            "index",
            reg.to_str().unwrap(),
            "-o",
            idx_out.to_str().unwrap(),
            "--json",
        ],
        dir,
    ));
    assert_eq!(idx_j["ok"], true, "{idx_j}");
    assert!(idx_out.is_file());
    let disk_idx: Value = serde_json::from_str(&fs::read_to_string(&idx_out).unwrap()).unwrap();
    assert_eq!(disk_idx["schemaVersion"], 1);
    assert_eq!(
        disk_idx["packages"]["alpha"]["versions"]["1.0.0"]["yanked"],
        false
    );
    assert_eq!(
        disk_idx["packages"]["alpha"]["versions"]["0.9.0"]["yanked"],
        true
    );

    // 2. Multi-file check writes exact per-module hashes & defs into the per-project DB and mirrors the latest summary to incremental-db.json.
    let proj = dir.join("mf");
    fs::create_dir_all(&proj).unwrap();
    write(
        &proj.join("math.lust"),
        "(defn pub sq ((x i64)) i64 (* x x))\n",
    );
    write(
        &proj.join("main.lust"),
        "(mod math)\n(defn main () unit (assert (= (math/sq 6) 36)))\n",
    );
    let chk = json_stdout(&run_lust(
        &["check", proj.join("main.lust").to_str().unwrap(), "--json"],
        &proj,
    ));
    assert_eq!(chk["ok"], true, "{chk}");
    let db_path = proj.join("target/lust/.lust-cache/incremental-db.json");
    let db: Value = serde_json::from_str(&fs::read_to_string(&db_path).unwrap()).unwrap();
    assert!(
        db["modules"]["math"]["content_hash"]
            .as_str()
            .is_some_and(|h| h.len() == 64),
        "{db}"
    );
    assert!(
        db["modules"]["main"]["content_hash"]
            .as_str()
            .is_some_and(|h| h.len() == 64),
        "{db}"
    );
    assert!(
        db["modules"]["math"]["defs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "function/math/sq"),
        "{db}"
    );
    assert!(
        db["modules"]["main"]["defs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "function/main"),
        "{db}"
    );
}

#[test]
fn read_bytes_mono_time_ns_and_cross_module_recursive_enum() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::write(
        proj.join("tree.lust"),
        "(defenum pub Node\n  (Leaf u8)\n  (Branch (vec Node))\n  (Named (tag (vec Node))))\n\n\
         (defn pub sum-node ((n (ref Node))) i64\n  (match n\n    ((Leaf v) (as (deref v) i64))\n    ((Branch items)\n      (let ((mut total i64 0) (mut i usize 0))\n        (while (< i (len (deref items)))\n          (set! total (+ total (sum-node (at-ref (deref items) i))))\n          (set! i (+ i 1)))\n        total))\n    ((Named (tag items))\n      (let ((mut total i64 0) (mut i usize 0))\n        (while (< i (len (deref items)))\n          (set! total (+ total (sum-node (at-ref (deref items) i))))\n          (set! i (+ i 1)))\n        total))))\n",
    )
    .unwrap();
    let bin_path = proj.join("raw.bin");
    fs::write(&bin_path, [0u8, 128u8, 255u8]).unwrap();
    fs::write(
        proj.join("main.lust"),
        format!(
            "(mod tree)\n\n\
             (defn main () unit\n  (let ((bytes (vec u8) (unwrap (read-bytes \"{}\")))\n        (t0 i64 (mono-time-ns))\n        (mut kids (vec tree/Node) (vector tree/Node))\n        (mut named-kids (vec tree/Node) (vector tree/Node)))\n    (push! kids (make tree/Node (Leaf (at bytes 0))))\n    (push! kids (make tree/Node (Leaf (at bytes 1))))\n    (push! named-kids (make tree/Node (Leaf (at bytes 2))))\n    (let ((root tree/Node (make tree/Node (Branch (vector tree/Node (make tree/Node (Branch kids)) (make tree/Node (Named (tag named-kids)))))))\n          (t1 i64 (mono-time-ns)))\n      (assert (>= t1 t0))\n      (assert (= (len bytes) 3))\n      (println (tree/sum-node (ref root))))))\n",
            bin_path.display().to_string().replace('\\', "\\\\")
        ),
    )
    .unwrap();
    let out = run_lust(&["run", proj.join("main.lust").to_str().unwrap()], proj);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "383");
}

#[test]
fn v5_p0_std_math_3d_identities_and_invariants() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("std/math.lust"),
        proj.join("math.lust"),
    )
    .unwrap();
    fs::write(
        proj.join("main.lust"),
        r#"(mod math)

(defn approx ((a f32) (b f32) (eps f32)) bool
  (<= (abs (- a b)) eps))

(defn mat4-approx ((a math/Mat4) (b math/Mat4) (eps f32)) bool
  (let ((ac (array f32 16) (field a cols))
        (bc (array f32 16) (field b cols))
        (mut i usize 0))
    (while (< i 16)
      (if (not (approx (array-get ac i) (array-get bc i) eps))
        (return false)
        (set! i (+ i 1))))
    true))

(defn main () unit
  (assert (approx (math/lerp-f32 2.0 10.0 0.25) 4.0 0.0001))
  (assert (approx (math/clamp-f32 -3.0 0.0 5.0) 0.0 0.0001))
  (assert (approx (math/clamp-f32 9.0 0.0 5.0) 5.0 0.0001))
  (assert (approx (math/clamp-f32 2.5 0.0 5.0) 2.5 0.0001))

  (let ((vlerp math/Vec3 (math/vec3-lerp (math/vec3 0.0 2.0 4.0) (math/vec3 10.0 6.0 0.0) 0.5)))
    (assert (approx (field vlerp x) 5.0 0.0001))
    (assert (approx (field vlerp y) 4.0 0.0001))
    (assert (approx (field vlerp z) 2.0 0.0001)))

  (let ((half-pi f32 (* (as (pi) f32) 0.5))
        (qz math/Quat (math/quat-from-axis-angle (math/vec3 0.0 0.0 1.0) half-pi))
        (q2 math/Quat (math/quat-mul qz qz))
        (rz math/Mat4 (math/mat4-from-quat qz))
        (px math/Vec4 (math/mat4-transform-vec4 rz (math/vec4 1.0 0.0 0.0 1.0))))
    (assert (approx (field px x) 0.0 0.0001))
    (assert (approx (field px y) 1.0 0.0001))
    (assert (approx (field px z) 0.0 0.0001))
    (let ((r180 math/Mat4 (math/mat4-from-quat q2))
          (p2 math/Vec4 (math/mat4-transform-vec4 r180 (math/vec4 1.0 0.0 0.0 1.0))))
      (assert (approx (field p2 x) -1.0 0.0001))
      (assert (approx (field p2 y) 0.0 0.0001)))
    (let ((qs math/Quat (math/quat-slerp (math/quat-identity) qz 0.5))
          (rs math/Mat4 (math/mat4-from-quat qs))
          (ps math/Vec4 (math/mat4-transform-vec4 rs (math/vec4 1.0 0.0 0.0 1.0)))
          (inv-sqrt2 f32 (/ 1.0 (sqrt (as 2.0 f32)))))
      (assert (approx (field ps x) inv-sqrt2 0.0001))
      (assert (approx (field ps y) inv-sqrt2 0.0001)))
    (let ((qneg math/Quat (make math/Quat
                            (x (- 0.0 (field qz x)))
                            (y (- 0.0 (field qz y)))
                            (z (- 0.0 (field qz z)))
                            (w (- 0.0 (field qz w)))))
          (qs2 math/Quat (math/quat-slerp (math/quat-identity) qneg 0.5))
          (rs2 math/Mat4 (math/mat4-from-quat qs2))
          (ps2 math/Vec4 (math/mat4-transform-vec4 rs2 (math/vec4 1.0 0.0 0.0 1.0)))
          (inv-sqrt2 f32 (/ 1.0 (sqrt (as 2.0 f32)))))
      (assert (approx (field ps2 x) inv-sqrt2 0.0001))
      (assert (approx (field ps2 y) inv-sqrt2 0.0001)))
    (assert (mat4-approx (math/mat4-mul rz (math/mat4-transpose rz)) (math/mat4-identity) 0.0001)))

  (let ((view math/Mat4 (math/mat4-look-at (math/vec3 0.0 0.0 5.0) (math/vec3 0.0 0.0 0.0) (math/vec3 0.0 1.0 0.0)))
        (origin-view math/Vec4 (math/mat4-transform-vec4 view (math/vec4 0.0 0.0 0.0 1.0))))
    (assert (approx (field origin-view x) 0.0 0.0001))
    (assert (approx (field origin-view y) 0.0 0.0001))
    (assert (approx (field origin-view z) -5.0 0.0001))
    (assert (approx (field origin-view w) 1.0 0.0001))
    (let ((ortho math/Mat4 (math/mat4-ortho -2.0 2.0 -1.0 1.0 1.0 9.0))
          (p-near math/Vec4 (math/mat4-transform-vec4 ortho (math/vec4 2.0 1.0 -1.0 1.0)))
          (p-far math/Vec4 (math/mat4-transform-vec4 ortho (math/vec4 -2.0 -1.0 -9.0 1.0))))
      (assert (approx (field p-near x) 1.0 0.0001))
      (assert (approx (field p-near y) 1.0 0.0001))
      (assert (approx (field p-near z) 0.0 0.0001))
      (assert (approx (field p-far x) -1.0 0.0001))
      (assert (approx (field p-far y) -1.0 0.0001))
      (assert (approx (field p-far z) 1.0 0.0001)))
    (let ((tr math/Mat4 (math/mat4-translation (math/vec3 3.0 -2.0 7.0)))
          (rot math/Mat4 (math/mat4-from-quat (math/quat-from-axis-angle (math/vec3 1.0 2.0 0.5) 0.9)))
          (sc math/Mat4 (math/mat4-scale (math/vec3 2.0 3.0 0.5)))
          (model math/Mat4 (math/mat4-mul (math/mat4-mul tr rot) sc))
          (mvp math/Mat4 (math/mat4-mul (math/mat4-perspective 1.0 1.5 0.1 100.0) (math/mat4-mul view model))))
      (match (math/mat4-inverse mvp)
        ((Some inv)
          (assert (mat4-approx (math/mat4-mul mvp inv) (math/mat4-identity) 0.001)))
        ((None) (panic "expected invertible MVP matrix")))))

  (let ((zero math/Mat4 (make math/Mat4 (cols (array-repeat f32 0.0 16)))))
    (match (math/mat4-inverse zero)
      ((Some _) (panic "expected singular matrix inverse to be None"))
      ((None) pass)))

  (println "std/math 3d ok"))
"#,
    )
    .unwrap();
    let out = run_lust(&["run", proj.join("main.lust").to_str().unwrap()], proj);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "std/math 3d ok"
    );
}

#[test]
fn v5_p0_variadic_comparisons_and_assign_target_audit() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::write(
        proj.join("main.lust"),
        r#"(defn bump ((counter (mutref i64)) (v i64)) i64
  (set! (deref counter) (+ (deref counter) 1))
  v)

(defn check-mutrefs ((a (mutref i64)) (b (mutref i64)) (c (mutref i64))) bool
  (< a b c))

(defn main () unit
  (let ((mut calls i64 0))
    (assert (< (bump (mutref calls) 1) (bump (mutref calls) 2) (bump (mutref calls) 5)))
    (assert (= calls 3)))
  (assert (= 7 7 7 7))
  (assert (not (= 7 7 8)))
  (assert (<= 1 1 2 2 5))
  (assert (> 9 5 2 0))
  (assert (>= 9 9 3 1))
  (assert (not (< 1 3 2)))
  (assert (< (string "alpha") (string "beta") (string "gamma")))
  (assert (= (None) (make (Maybe i64) (None)) (None)))
  (let ((mut x i64 1) (mut y i64 2) (mut z i64 3))
    (assert (check-mutrefs (mutref x) (mutref y) (mutref z))))
  (assert (= (+ 1 2 3 4) 10))
  (println "variadic ok"))
"#,
    )
    .unwrap();
    let out = run_lust(&["run", proj.join("main.lust").to_str().unwrap()], proj);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "variadic ok");

    let ne_file = proj.join("ne.lust");
    fs::write(&ne_file, "(defn main () unit (assert (!= 1 2 3)))\n").unwrap();
    let ne_json = json_stdout(&run_lust(
        &["check", ne_file.to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(ne_json["ok"], false, "{ne_json}");
    assert!(
        ne_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3003"),
        "{ne_json}"
    );

    let assign_file = proj.join("bad_assign.lust");
    fs::write(
        &assign_file,
        "(defn main () unit (let ((mut a (array i64 2) (array i64 1 2))) (set! (array-get a 0) 9)))\n",
    )
    .unwrap();
    let assign_json = json_stdout(&run_lust(
        &["check", assign_file.to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(assign_json["ok"], false, "{assign_json}");
    assert!(
        assign_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3024"
                && d["help"].as_str().is_some_and(|h| h.contains("array-set!"))),
        "{assign_json}"
    );
}

#[test]
fn v5_p0_incremental_rlib_cache_hits_misses_and_prune() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::write(
        proj.join("math.lust"),
        "(defn pub sq ((x i64)) i64 (* x x))\n",
    )
    .unwrap();
    fs::write(
        proj.join("alpha.lust"),
        "(defn pub bump ((x i64)) i64 (+ x 1))\n",
    )
    .unwrap();
    fs::write(
        proj.join("main.lust"),
        "(mod math)\n(mod alpha)\n(defn main () unit (println (+ (math/sq 3) (alpha/bump 4))))\n",
    )
    .unwrap();
    let chk1 = json_stdout(&run_lust(
        &["check", proj.join("main.lust").to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(chk1["ok"], true, "{chk1}");
    let status1 = json_stdout(&run_lust(&["cache", "status", "--json"], proj));
    assert_eq!(status1["rlibCount"].as_u64(), Some(2), "{status1}");
    assert_eq!(
        status1["incrementalDb"]["rlibMisses"].as_u64(),
        Some(2),
        "{status1}"
    );
    assert_eq!(
        status1["incrementalDb"]["rlibHits"].as_u64(),
        Some(0),
        "{status1}"
    );

    fs::write(
        proj.join("alpha.lust"),
        "(defn pub bump ((x i64)) i64 (+ x 2))\n",
    )
    .unwrap();
    let chk2 = json_stdout(&run_lust(
        &["check", proj.join("main.lust").to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(chk2["ok"], true, "{chk2}");
    let status2 = json_stdout(&run_lust(&["cache", "status", "--json"], proj));
    assert_eq!(status2["rlibCount"].as_u64(), Some(3), "{status2}");
    assert_eq!(
        status2["incrementalDb"]["rlibHits"].as_u64(),
        Some(1),
        "{status2}"
    );
    assert_eq!(
        status2["incrementalDb"]["rlibMisses"].as_u64(),
        Some(1),
        "{status2}"
    );

    let pruned = json_stdout(&run_lust(
        &["cache", "prune", "--max-entries", "1", "--json"],
        proj,
    ));
    assert_eq!(pruned["ok"], true, "{pruned}");
    let status3 = json_stdout(&run_lust(&["cache", "status", "--json"], proj));
    assert_eq!(status3["rlibCount"].as_u64(), Some(1), "{status3}");
}

#[test]
fn v5_p1_lsp_capabilities_end_to_end() {
    use std::io::{BufRead, BufReader, Read, Write};
    let temp = tempfile::tempdir().unwrap();
    let main_path = temp.path().join("main.lust");
    let initial = "(defn add ((a i64) (b i64)) i64 (+ (clone a) b))\n(defn main () unit\n  (println (add 1 2)))\n";
    write(&main_path, initial);
    let uri = format!("file://{}", main_path.display());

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
    let recv_id = |stdout: &mut BufReader<std::process::ChildStdout>, target: i64| {
        loop {
            let msg = recv(stdout);
            if msg.get("id").and_then(|v| v.as_i64()) == Some(target) {
                return msg;
            }
        }
    };

    send(
        &mut stdin,
        serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    );
    let init = recv_id(&mut stdout, 1);
    let caps = &init["result"]["capabilities"];
    assert_eq!(caps["textDocumentSync"], 2, "{init}");
    assert_eq!(caps["codeActionProvider"], true);
    assert_eq!(caps["inlayHintProvider"], true);
    assert_eq!(caps["workspaceSymbolProvider"], true);
    assert!(caps["semanticTokensProvider"]["full"] == true);

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": { "uri": uri, "languageId": "lust", "version": 1, "text": initial } }
        }),
    );
    let _ = recv(&mut stdout);

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/completion",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 2, "character": 15 } }
        }),
    );
    let comp = recv_id(&mut stdout, 2);
    assert!(
        comp["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "add"),
        "{comp}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/signatureHelp",
            "params": { "textDocument": { "uri": uri }, "position": { "line": 2, "character": 18 } }
        }),
    );
    let sig = recv_id(&mut stdout, 3);
    assert_eq!(sig["result"]["activeParameter"], 1, "{sig}");
    assert!(
        sig["result"]["signatures"][0]["label"]
            .as_str()
            .is_some_and(|s| s.contains("add")),
        "{sig}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": uri },
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 2, "character": 30 } }
            }
        }),
    );
    let actions = recv_id(&mut stdout, 4);
    assert!(
        actions["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["title"].as_str().is_some_and(|t| t.contains("LST3502"))),
        "{actions}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "textDocument/inlayHint",
            "params": {
                "textDocument": { "uri": uri },
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 2, "character": 30 } }
            }
        }),
    );
    let hints = recv_id(&mut stdout, 5);
    assert!(
        hints["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["label"] == " [pure]")
            && hints["result"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["label"] == " [io]"),
        "{hints}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "textDocument/semanticTokens/full",
            "params": { "textDocument": { "uri": uri } }
        }),
    );
    let sem = recv_id(&mut stdout, 6);
    let data = sem["result"]["data"].as_array().unwrap();
    assert!(!data.is_empty() && data.len() % 5 == 0, "{sem}");

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "workspace/symbol",
            "params": { "query": "AD" }
        }),
    );
    let ws = recv_id(&mut stdout, 7);
    assert!(
        ws["result"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "add"),
        "{ws}"
    );

    send(
        &mut stdin,
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri, "version": 2 },
                "contentChanges": [{
                    "range": { "start": { "line": 2, "character": 16 }, "end": { "line": 2, "character": 17 } },
                    "text": "40"
                }]
            }
        }),
    );
    let diag = recv(&mut stdout);
    assert_eq!(diag["method"], "textDocument/publishDiagnostics", "{diag}");
    assert!(
        diag["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["severity"] != 1),
        "{diag}"
    );

    send(
        &mut stdin,
        serde_json::json!({ "jsonrpc": "2.0", "id": 8, "method": "shutdown", "params": null }),
    );
    let _ = recv_id(&mut stdout, 8);
    send(
        &mut stdin,
        serde_json::json!({ "jsonrpc": "2.0", "method": "exit", "params": null }),
    );
    assert!(child.wait().unwrap().success());
}

#[test]
fn v5_p1_higher_order_effects_and_ownership_hints() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    let path = proj.join("main.lust");
    fs::write(
        &path,
        r#"(deftrait Speaker
  (speak ((s (ref Self))) unit))

(defstruct Loud (id i64))

(impl Speaker for Loud
  (speak ((s (ref Loud))) unit
    (println (field (deref s) id))))

(defn use-speaker ((T Speaker)) ((item (ref T))) unit
  (speak item))

(defn use-dyn ((item (ref (dyn Speaker)))) unit
  (speak item))

(defn read-only-mutref ((x (mutref i64))) i64
  (deref x))

(defn unused-helper () unit
  pass)

(defn single-lt ('a) ((s (str 'a))) usize
  (len s))

(defn main () unit
  (let ((dead-var i64 42)
        (mut n i64 7)
        (loud Loud (make Loud (id 1))))
    (use-speaker (ref loud))
    (use-dyn (ref loud))
    (println (read-only-mutref (mutref n)))
    (println (single-lt "ok"))))
"#,
    )
    .unwrap();
    let insp = json_stdout(&run_lust(
        &["inspect", path.to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(insp["ok"], true, "{insp}");
    let defs = insp["definitions"].as_array().unwrap();
    for name in ["use-speaker", "use-dyn"] {
        let def = defs
            .iter()
            .find(|d| d["name"] == name && d["kind"] == "function")
            .unwrap();
        assert!(
            def["effects"].as_array().unwrap().iter().any(|e| e == "io"),
            "expected io effect on {name}: {def}"
        );
    }
    let hints = insp["ownershipHints"].as_array().unwrap();
    for expected_kind in [
        "mutref-param",
        "unused-let",
        "dead-defn",
        "redundant-lifetime",
    ] {
        assert!(
            hints.iter().any(|h| h["kind"] == expected_kind),
            "missing hint {expected_kind} in {hints:?}"
        );
    }

    let bad = proj.join("bad_eff.lust");
    fs::write(
        &bad,
        r#"(deftrait Speaker (speak ((s (ref Self))) unit))
(defstruct Loud (id i64))
(impl Speaker for Loud (speak ((s (ref Loud))) unit (println (field (deref s) id))))
(defn claimed-pure ((T Speaker)) ((item (ref T))) unit (effects pure) (speak item))
(defn main () unit (let ((l Loud (make Loud (id 1)))) (claimed-pure (ref l))))
"#,
    )
    .unwrap();
    let bad_json = json_stdout(&run_lust(&["check", bad.to_str().unwrap(), "--json"], proj));
    assert_eq!(bad_json["ok"], false, "{bad_json}");
    assert!(
        bad_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST3044"),
        "{bad_json}"
    );
}

#[test]
fn v5_p1_thread_scope_channels_and_async_combinators() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("std/concurrency.lust"),
        proj.join("concurrency.lust"),
    )
    .unwrap();
    let main_path = proj.join("main.lust");
    fs::write(
        &main_path,
        r#"(mod concurrency)

(defasync compute ((x i64)) i64
  x)

(defn main () unit
  (let ((data (vec i64) (vector i64 10 20 30)))
    (let ((results (vec i64)
            (thread-scope
              (fn () (+ (at data 0) (at data 1)))
              (fn () (+ (at data 1) (at data 2))))))
      (assert (= (at results 0) 30))
      (assert (= (at results 1) 50))))

  (let ((pair (Pair (concurrency/Sender i64) (concurrency/Receiver i64))
              (concurrency/mpsc-channel))
        (tx (concurrency/Sender i64) (field pair first))
        (rx (concurrency/Receiver i64) (field pair second)))
    (unwrap (concurrency/channel-send! (ref tx) 11))
    (unwrap (concurrency/channel-send! (ref tx) 22))
    (concurrency/channel-close! (ref tx))
    (match (concurrency/channel-send! (ref tx) 33)
      ((Ok _) (panic "expected closed channel Err"))
      ((Err _) pass))
    (assert (= (unwrap (concurrency/channel-recv-timeout-ms (ref rx) 100 1)) 11))
    (match (concurrency/channel-try-recv! (ref rx))
      ((Some v) (assert (= v 22)))
      ((None) (panic "expected 22")))
    (match (concurrency/channel-try-recv! (ref rx))
      ((None) pass)
      ((Some _) (panic "expected empty channel"))))

  (let ((op (Pair (concurrency/OneshotSender string) (concurrency/OneshotReceiver string))
            (concurrency/oneshot-channel))
        (otx (concurrency/OneshotSender string) (field op first))
        (orx (concurrency/OneshotReceiver string) (field op second)))
    (unwrap (concurrency/oneshot-send! (ref otx) (string "done")))
    (match (concurrency/oneshot-send! (ref otx) (string "dup"))
      ((Ok _) (panic "expected duplicate oneshot Err"))
      ((Err _) pass))
    (match (concurrency/oneshot-try-recv! (ref orx))
      ((Some s) (assert (= s "done")))
      ((None) (panic "expected oneshot value")))
    (match (concurrency/oneshot-try-recv! (ref orx))
      ((None) pass)
      ((Some _) (panic "expected consumed oneshot"))))

  (let ((picked i64 (block-on (async-select (compute 7) (compute 9)))))
    (assert (= picked 7)))
  (let ((timed (Result i64 string) (block-on (async-timeout (compute 42) 500))))
    (assert (= (unwrap timed) 42)))

  (println "concurrency ok"))
"#,
    )
    .unwrap();
    let out = run_lust(&["run", main_path.to_str().unwrap()], proj);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "concurrency ok"
    );

    let wasm_bad = proj.join("wasm_scope.lust");
    fs::write(
        &wasm_bad,
        "(defn main () unit (let ((_ (vec i64) (thread-scope (fn () 1)))) pass))\n",
    )
    .unwrap();
    let wasm_json = json_stdout(&run_lust(
        &[
            "check",
            wasm_bad.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--json",
        ],
        proj,
    ));
    assert_eq!(wasm_json["ok"], false, "{wasm_json}");
    assert!(
        wasm_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST6028"),
        "{wasm_json}"
    );
}

#[test]
fn v5_p1_repl_commands_history_and_test_parallel_snapshot_bench() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    let hist = proj.join("repl_history");

    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .current_dir(proj)
        .env("LUST_REPL_HISTORY", &hist)
        .args(["repl", "--json"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "(defn add1 ((x i64)) i64 (+ x 1))").unwrap();
        writeln!(stdin, ":effects").unwrap();
        writeln!(stdin, ":effects (println \"hi\")").unwrap();
        writeln!(stdin, ":hints").unwrap();
        writeln!(stdin, ":doc add1").unwrap();
        writeln!(stdin, ":doc defn").unwrap();
        writeln!(stdin, ":history").unwrap();
        writeln!(stdin, ":quit").unwrap();
    }
    let repl_out = child.wait_with_output().unwrap();
    assert!(repl_out.status.success());
    let stdout = String::from_utf8_lossy(&repl_out.stdout);
    let lines: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        lines.iter().any(|v| v["kind"] == "effects"
            && v["message"]
                .as_str()
                .is_some_and(|m| m.contains("add1: [pure]"))),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|v| v["kind"] == "effects" && v["message"] == "[io]"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|v| v["kind"] == "hints" && v["ok"] == true),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(
            |v| v["kind"] == "doc" && v["message"].as_str().is_some_and(|m| m.contains("add1"))
        ),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(
            |v| v["kind"] == "doc" && v["message"].as_str().is_some_and(|m| m.contains("defn"))
        ),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|v| v["kind"] == "history"
            && v["message"]
                .as_str()
                .is_some_and(|m| m.contains(":doc add1"))),
        "{lines:?}"
    );
    assert!(hist.is_file(), "expected persistent REPL history file");

    let tdir = proj.join("suite");
    fs::create_dir_all(&tdir).unwrap();
    let t1 = tdir.join("a_test.lust");
    let t2 = tdir.join("b_test.lust");
    fs::write(
        &t1,
        "(deftest a-ok (println \"snap-a\") (assert (= 1 1)))\n",
    )
    .unwrap();
    fs::write(&t2, "(deftest b-ok (assert (= 2 2)))\n").unwrap();

    let upd = json_stdout(&run_lust(
        &[
            "test",
            tdir.to_str().unwrap(),
            "--parallel",
            "--update-snapshots",
            "--json",
        ],
        proj,
    ));
    assert_eq!(upd["schemaVersion"], 1);
    assert_eq!(upd["ok"], true, "{upd}");
    assert_eq!(upd["passed"], 2, "{upd}");

    let snap_ok = json_stdout(&run_lust(
        &[
            "test",
            tdir.to_str().unwrap(),
            "--jobs",
            "2",
            "--snapshot",
            "--bench",
            "--bench-iters",
            "2",
            "--json",
        ],
        proj,
    ));
    assert_eq!(snap_ok["ok"], true, "{snap_ok}");
    assert_eq!(snap_ok["bench"]["iterations"], 2, "{snap_ok}");
    assert_eq!(snap_ok["bench"]["release"], true, "{snap_ok}");
    assert!(
        snap_ok["tests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["suiteBestMs"].as_f64().is_some()),
        "{snap_ok}"
    );

    fs::write(
        &t1,
        "(deftest a-ok (println \"changed\") (assert (= 1 1)))\n",
    )
    .unwrap();
    let snap_fail = json_stdout(&run_lust(
        &["test", t1.to_str().unwrap(), "--snapshot", "--json"],
        proj,
    ));
    assert_eq!(snap_fail["ok"], false, "{snap_fail}");
    assert!(
        snap_fail["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("snapshot mismatch"))),
        "{snap_fail}"
    );
}

#[test]
fn v5_p2_patch_const_rename_convert_to_ref_and_extract() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    let file = proj.join("main.lust");
    let src = "(defconst answer i64 42)\n(defn show ((s string)) usize (len s))\n(defn main () unit\n  (println (+ answer 1))\n  (println (show (string \"hi\"))))\n";
    fs::write(&file, src).unwrap();

    let ops_rename = serde_json::json!({
        "schemaVersion": 1,
        "operations": [{ "op": "rename", "id": "const/answer", "newName": "magic" }]
    });
    let ops_path = proj.join("ops.json");
    fs::write(&ops_path, ops_rename.to_string()).unwrap();
    let res1 = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        proj,
    ));
    assert_eq!(res1["ok"], true, "{res1}");
    assert_eq!(res1["verificationOk"], true, "{res1}");
    let after1 = fs::read_to_string(&file).unwrap();
    assert!(after1.contains("(defconst magic i64 42)"), "{after1}");
    assert!(after1.contains("(+ magic 1)"), "{after1}");

    let ops_ref = serde_json::json!({
        "schemaVersion": 1,
        "operations": [{ "op": "convert-to-ref", "id": "function/show", "param": "s" }]
    });
    fs::write(&ops_path, ops_ref.to_string()).unwrap();
    let res2 = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--dry-run",
            "--json",
        ],
        proj,
    ));
    assert_eq!(res2["ok"], true, "{res2}");
    assert!(
        res2["patchedSource"]
            .as_str()
            .is_some_and(|s| s.contains("(s (ref string))")),
        "{res2}"
    );

    let start = after1.find("(+ magic 1)").unwrap();
    let end = start + "(+ magic 1)".len();
    let ops_ext = serde_json::json!({
        "schemaVersion": 1,
        "operations": [{
            "op": "extract-function",
            "span": { "startByte": start, "endByte": end },
            "name": "next-magic",
            "params": [],
            "returnType": "i64"
        }]
    });
    fs::write(&ops_path, ops_ext.to_string()).unwrap();
    let res3 = json_stdout(&run_lust(
        &[
            "patch",
            file.to_str().unwrap(),
            "--ops",
            ops_path.to_str().unwrap(),
            "--require-clean",
            "--json",
        ],
        proj,
    ));
    assert_eq!(res3["ok"], true, "{res3}");
    assert_eq!(res3["verificationOk"], true, "{res3}");
    let after3 = fs::read_to_string(&file).unwrap();
    assert!(after3.contains("(defn next-magic () i64"), "{after3}");
    assert!(after3.contains("(println (next-magic))"), "{after3}");
}

#[test]
fn v5_p2_workspace_tree_outdated_audit_and_registry_fetch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let reg = root.join("reg");
    let v1 = reg.join("util/1.0.0");
    let v2 = reg.join("util/1.2.0");
    let v3 = reg.join("util/2.0.0");
    for (p, ver) in [(&v1, "1.0.0"), (&v2, "1.2.0"), (&v3, "2.0.0")] {
        fs::create_dir_all(p.join("src")).unwrap();
        fs::write(
            p.join("lust.toml"),
            format!("[package]\nname = \"util\"\nversion = \"{ver}\"\nentry = \"src/lib.lust\"\n"),
        )
        .unwrap();
        fs::write(p.join("src/lib.lust"), "(defn pub f () i64 1)\n").unwrap();
    }
    fs::write(v3.join("yanked"), "").unwrap();
    let idx_path = reg.join("index.json");
    let idx_res = json_stdout(&run_lust(
        &[
            "registry",
            "index",
            reg.to_str().unwrap(),
            "-o",
            idx_path.to_str().unwrap(),
            "--json",
        ],
        root,
    ));
    assert_eq!(idx_res["ok"], true, "{idx_res}");

    let cache_dir = root.join("cache");
    let fetched = json_stdout(&run_lust(
        &["registry", "fetch", reg.to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(fetched["ok"], true, "{fetched}");
    assert_eq!(fetched["fromCache"], false, "{fetched}");
    assert!(
        fetched["index"]["packages"]["util"].is_object(),
        "{fetched}"
    );
    let _ = cache_dir;

    let app = root.join("ws/app");
    let lib = root.join("ws/corelib");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::create_dir_all(lib.join("src")).unwrap();
    fs::write(
        root.join("ws/lust.toml"),
        "[workspace]\nmembers = [\"app\", \"corelib\"]\n",
    )
    .unwrap();
    fs::write(
        app.join("lust.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.lust\"\n\n[dependencies]\nutil = {{ registry = \"{}\", version = \"=1.0.0\" }}\n",
            reg.display()
        ),
    )
    .unwrap();
    fs::write(app.join("src/main.lust"), "(defn main () unit pass)\n").unwrap();
    fs::write(
        lib.join("lust.toml"),
        "[package]\nname = \"corelib\"\nversion = \"0.2.0\"\nentry = \"src/lib.lust\"\n",
    )
    .unwrap();
    fs::write(lib.join("src/lib.lust"), "(defn pub k () i64 2)\n").unwrap();

    let tree = json_stdout(&run_lust(
        &["tree", root.join("ws").to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(tree["ok"], true, "{tree}");
    assert_eq!(tree["workspace"], true, "{tree}");
    assert_eq!(tree["packages"].as_array().unwrap().len(), 2, "{tree}");

    let outdated = json_stdout(&run_lust(
        &["outdated", root.join("ws").to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(outdated["ok"], true, "{outdated}");
    let items = outdated["outdated"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{outdated}");
    assert_eq!(items[0]["current"], "1.0.0", "{outdated}");
    assert_eq!(items[0]["latest"], "1.2.0", "{outdated}");

    let audit = json_stdout(&run_lust(
        &["audit", root.join("ws").to_str().unwrap(), "--json"],
        root,
    ));
    assert_eq!(audit["ok"], true, "{audit}");
}

#[test]
fn v6_p0_inspect_slices_guide_filter_and_explain() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();
    let file = proj.join("app.lust");
    fs::write(
        &file,
        "(defn helper ((x i64)) i64 (+ x 1))\n(defn main () unit (println (helper 41)))\n",
    )
    .unwrap();

    let summary = json_stdout(&run_lust(
        &["inspect", file.to_str().unwrap(), "--summary", "--json"],
        proj,
    ));
    assert_eq!(summary["ok"], true, "{summary}");
    assert!(summary.get("references").is_none(), "{summary}");
    assert!(
        summary["totalReferences"].as_u64().unwrap() > 0,
        "{summary}"
    );
    assert!(
        summary["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["owner"].is_null()),
        "{summary}"
    );

    let callers = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--callers",
            "helper",
            "--json",
        ],
        proj,
    ));
    assert!(
        callers["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "main"),
        "{callers}"
    );

    let callees = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--callees",
            "main",
            "--json",
        ],
        proj,
    ));
    assert!(
        callees["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "helper"),
        "{callees}"
    );

    let eff = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--effects-only",
            "--json",
        ],
        proj,
    ));
    assert!(
        eff["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "helper"),
        "{eff}"
    );

    let capped = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--summary",
            "--max-items",
            "1",
            "--json",
        ],
        proj,
    ));
    assert_eq!(capped["definitions"].as_array().unwrap().len(), 1);
    assert_eq!(capped["truncated"], true, "{capped}");

    let guide_sec = json_stdout(&run_lust(&["guide", "--section", "mcp", "--json"], proj));
    assert_eq!(guide_sec["section"], "mcp", "{guide_sec}");
    assert!(guide_sec.to_string().len() < 4096, "{guide_sec}");

    let guide_lookup = json_stdout(&run_lust(
        &["guide", "--lookup", "thread-scope", "--json"],
        proj,
    ));
    assert!(
        guide_lookup["matches"].to_string().contains("thread-scope"),
        "{guide_lookup}"
    );
    assert!(guide_lookup.to_string().len() < 4096, "{guide_lookup}");

    let exp_lst = json_stdout(&run_lust(&["explain", "LST3044", "--json"], proj));
    assert_eq!(exp_lst["ok"], true, "{exp_lst}");
    assert_eq!(exp_lst["explanation"]["kind"], "lust");

    let exp_e = json_stdout(&run_lust(&["explain", "E0382", "--json"], proj));
    assert_eq!(exp_e["ok"], true, "{exp_e}");
    assert_eq!(exp_e["explanation"]["kind"], "rustc");

    let bad = run_lust(&["explain", "LST9999", "--json"], proj);
    assert!(!bad.status.success());
    let bad_json: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(bad_json["ok"], false, "{bad_json}");

    let full_game = run_lust(
        &["inspect", "examples/webgpu_game", "--json"],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    let sum_game = run_lust(
        &["inspect", "examples/webgpu_game", "--summary", "--json"],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    let sum_root = run_lust(
        &[
            "inspect",
            "examples/webgpu_game",
            "--summary",
            "--file-filter",
            "webgpu_game",
            "--json",
        ],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    let hints_game = json_stdout(&run_lust(
        &["inspect", "examples/webgpu_game", "--hints-only", "--json"],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    ));
    assert!(full_game.status.success() && sum_game.status.success() && sum_root.status.success());
    assert!(
        sum_game.stdout.len() < 120_000,
        "all-module summary should be <120KB, got {} bytes (full was {} bytes)",
        sum_game.stdout.len(),
        full_game.stdout.len()
    );
    assert!(
        sum_root.stdout.len() < 15_000,
        "root-file summary should be <15KB, got {} bytes",
        sum_root.stdout.len()
    );
    assert!(
        hints_game["ownershipHints"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["kind"] != "unused-let"),
        "expected zero false-positive unused-let hints on webgpu_game: {hints_game}"
    );
}

#[test]
fn v6_p0_backend_ownership_help_and_actionable_hints() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();

    let moved = proj.join("moved.lust");
    fs::write(
        &moved,
        "(defn take-str ((s string)) unit (println s))\n(defn main () unit (let ((s string (string \"hi\"))) (take-str s) (println s)))\n",
    )
    .unwrap();
    let moved_json = json_stdout(&run_lust(
        &["check", moved.to_str().unwrap(), "--json"],
        proj,
    ));
    assert_eq!(moved_json["ok"], false, "{moved_json}");
    assert!(
        moved_json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| {
                d["backendCode"] == "E0382"
                    && d["help"]
                        .as_str()
                        .is_some_and(|h| h.contains("(ref x)") && h.contains("(clone x)"))
            }),
        "{moved_json}"
    );

    let hints_file = proj.join("hints.lust");
    fs::write(
        &hints_file,
        "(defn peek ((s string)) usize (len s))\n(defn ro ((x (mutref i64))) i64 (deref x))\n(defn main () unit\n  (let ((dead i64 1) (mut n i64 2))\n    (println (peek (string \"a\")))\n    (println (ro (mutref n)))))\n",
    )
    .unwrap();
    let hints = json_stdout(&run_lust(
        &[
            "inspect",
            hints_file.to_str().unwrap(),
            "--hints-only",
            "--json",
        ],
        proj,
    ));
    let arr = hints["ownershipHints"].as_array().unwrap();
    for (kind, expected_prefix) in [
        ("unused-let", "prefix-unused-dead"),
        ("mutref-param", "weaken-mutref-x"),
        ("borrow-param", "borrow-param-s"),
    ] {
        let hit = arr.iter().find(|h| h["kind"] == kind).unwrap();
        assert_eq!(hit["fixId"], expected_prefix, "{hit}");
        assert!(
            hit["edits"].as_array().is_some_and(|e| !e.is_empty()),
            "missing TextEdit on {kind}: {hit}"
        );
    }
}

#[test]
fn v6_p1_mcp_query_tools_and_fmt_dir_stdin() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path();

    let fmt_dir = json_stdout(&run_lust(
        &["fmt", "std", "--check", "--json"],
        Path::new(env!("CARGO_MANIFEST_DIR")),
    ));
    assert_eq!(fmt_dir["ok"], true, "{fmt_dir}");
    assert_eq!(fmt_dir["checked"], 9, "{fmt_dir}");

    let mut fmt_child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["fmt", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    fmt_child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"(defn   main () unit   (println  \"ok\"))\n")
        .unwrap();
    let fmt_out = fmt_child.wait_with_output().unwrap();
    assert!(fmt_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&fmt_out.stdout),
        "(defn main () unit\n  (println \"ok\"))\n"
    );

    let session = [
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"symbol","arguments":{"path":"examples/webgpu_game","query":"step-game"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"callers","arguments":{"path":"examples/webgpu_game","query":"step-game"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"callees","arguments":{"path":"examples/webgpu_game","query":"step-game"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"explain","arguments":{"code":"E0382"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"tree","arguments":{"path":"examples/logtool"}}}).to_string(),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"guide","arguments":{"section":"mcp"}}}).to_string(),
    ]
    .join("\n")
        + "\n";
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    mcp.stdin
        .as_mut()
        .unwrap()
        .write_all(session.as_bytes())
        .unwrap();
    drop(mcp.stdin.take());
    let mcp_out = mcp.wait_with_output().unwrap();
    assert!(mcp_out.status.success());
    let responses: Vec<Value> = String::from_utf8_lossy(&mcp_out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(responses.len(), 6, "{responses:?}");
    for r in &responses {
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(
            r["result"]["structuredContent"].to_string().len() < 10_000,
            "MCP query tool exceeded 10KB: {r}"
        );
    }
    let _ = proj;
}

#[test]
fn v6_p1_workspace_check_and_patch_persistent_id_apply_hint() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let ws = root.join("ws");
    fs::create_dir_all(ws.join("a/src")).unwrap();
    fs::create_dir_all(ws.join("b/src")).unwrap();
    fs::write(
        ws.join("lust.toml"),
        "[workspace]\nmembers = [\"a\", \"b\"]\n",
    )
    .unwrap();
    fs::write(
        ws.join("a/lust.toml"),
        "[package]\nname = \"a\"\nversion = \"0.1.0\"\nentry = \"src/lib.lust\"\n",
    )
    .unwrap();
    fs::write(ws.join("a/src/lib.lust"), "(defn pub f () i64 1)\n").unwrap();
    fs::write(
        ws.join("b/lust.toml"),
        "[package]\nname = \"b\"\nversion = \"0.1.0\"\nentry = \"src/main.lust\"\n",
    )
    .unwrap();
    fs::write(
        ws.join("b/src/main.lust"),
        "(defn main () unit (println 2))\n",
    )
    .unwrap();

    let chk_all = json_stdout(&run_lust(&["check", ws.to_str().unwrap(), "--json"], root));
    assert_eq!(chk_all["ok"], true, "{chk_all}");
    assert_eq!(chk_all["workspace"], true, "{chk_all}");
    assert_eq!(chk_all["members"].as_array().unwrap().len(), 2, "{chk_all}");

    let chk_one = json_stdout(&run_lust(
        &["check", ws.to_str().unwrap(), "--member", "a", "--json"],
        root,
    ));
    assert_eq!(chk_one["ok"], true, "{chk_one}");
    assert_eq!(chk_one["members"].as_array().unwrap().len(), 1, "{chk_one}");
    assert_eq!(chk_one["members"][0]["member"], "a", "{chk_one}");

    let file = root.join("app.lust");
    fs::write(
        &file,
        "(defn helper ((x i64)) i64 (+ x 1))\n(defn main () unit\n  (let ((dead i64 9))\n    (println (helper 41))))\n",
    )
    .unwrap();
    let sym = json_stdout(&run_lust(
        &[
            "inspect",
            file.to_str().unwrap(),
            "--symbol",
            "helper",
            "--no-refs",
            "--json",
        ],
        root,
    ));
    let pid = sym["definitions"][0]["persistentId"]
        .as_str()
        .unwrap()
        .to_owned();
    let ops_path = root.join("ops.json");
    fs::write(
        &ops_path,
        json!({
            "schemaVersion": 1,
            "operations": [
                { "op": "rename", "id": pid, "newName": "inc" },
                { "op": "apply-hint", "fixId": "prefix-unused-dead" }
            ]
        })
        .to_string(),
    )
    .unwrap();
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
    let after = fs::read_to_string(&file).unwrap();
    assert!(after.contains("(defn inc ((x i64)) i64"), "{after}");
    assert!(after.contains("(println (inc 41))"), "{after}");
    assert!(after.contains("(_dead i64 9)"), "{after}");
}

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

    // Reject recursive, generic, main, and fn-value-referenced definitions cleanly.
    let guarded = root.join("guarded.lust");
    let orig = r#"(defn rec ((n i64)) i64
  (if (<= n 0) 0 (rec (- n 1))))

(defn gen (T U) ((x T) (y U)) T x)

(defn cb ((x i64)) i64 (+ x 1))

(defn apply-cb ((f (fn (i64) i64)) (v i64)) i64 (f v))

(defn main () unit
  (println (rec 1))
  (println (gen 2 3))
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
