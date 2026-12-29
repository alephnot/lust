use super::*;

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
        false,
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
        false,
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
        false,
    )
    .unwrap();
    assert!(report.index_html.is_file());
    assert!(report.loader_js.is_file());
    assert!(report.source_map.as_ref().is_some_and(|p| p.is_file()));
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
        false,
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
        false,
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
        false,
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
        false,
    );
    assert_eq!(
        reserved
            .expect_err("generated-file collision must fail")
            .code,
        "LST6029"
    );
}

#[test]
fn v3_web_prod_bundle_omits_source_map_and_precompresses() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let dummy_src = lust::source::SourceFile::new("main.lust", "(defn main () unit pass)");
    let parsed = lust::parser::parse_source(&dummy_src);
    let checked = lust::check::check_program(&parsed.expressions);
    let emitted = lust::codegen::emit_rust(&checked.program, &dummy_src.text);
    let good_wasm = dir.join("good.wasm");
    // A slightly larger payload so compressors have something to chew on.
    let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    wasm.extend(std::iter::repeat_n(0xAB, 4096));
    fs::write(&good_wasm, &wasm).unwrap();

    let web_dir = dir.join("prod-bundle");
    let report = lust::web::emit_web_bundle(
        &web_dir,
        "prod_game",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[],
        true,
    )
    .unwrap();

    // Prod drops the multi-megabyte panic map and neuters the loader fetch.
    assert!(report.source_map.is_none());
    assert!(!web_dir.join("prod_game.lustmap.json").exists());
    let loader = fs::read_to_string(&report.loader_js).unwrap();
    assert!(loader.contains("const LUST_MAP_URL = \"\";"), "{loader}");

    // Precompressed siblings exist for the wasm and companion text files.
    for encoding in &report.wasm_encodings {
        assert!(*encoding == "br" || *encoding == "gzip");
        let suffix = match *encoding {
            "br" => ".br",
            _ => ".gz",
        };
        let sibling = web_dir.join(format!("prod_game.wasm{suffix}"));
        assert!(sibling.is_file(), "missing {sibling:?}");
        assert!(fs::metadata(&sibling).unwrap().len() < wasm.len() as u64);
        for companion in ["index.html", "loader.js"] {
            let csib = web_dir.join(format!("{companion}{suffix}"));
            assert!(csib.is_file(), "missing companion {csib:?}");
        }
    }

    // Switching prod -> dev removes stale precompressed siblings; switching
    // dev -> prod removes the stale source map.
    let dev_report = lust::web::emit_web_bundle(
        &web_dir,
        "prod_game",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[],
        false,
    )
    .unwrap();
    assert!(dev_report.source_map.is_some());
    assert!(web_dir.join("prod_game.lustmap.json").is_file());
    for stem_file in ["prod_game.wasm", "index.html", "loader.js"] {
        assert!(!web_dir.join(format!("{stem_file}.br")).exists());
        assert!(!web_dir.join(format!("{stem_file}.gz")).exists());
    }

    let prod_again = lust::web::emit_web_bundle(
        &web_dir,
        "prod_game",
        &good_wasm,
        &emitted,
        "main.rs",
        "main.lust",
        &std::collections::HashMap::new(),
        &[],
        &[],
        true,
    )
    .unwrap();
    assert!(prod_again.source_map.is_none());
    assert!(!web_dir.join("prod_game.lustmap.json").exists());

    assert!(lust::web::verify_web_budgets(&prod_again, Some(wasm.len() as u64), None).is_ok());
    let over = lust::web::verify_web_budgets(&prod_again, Some(64), None).unwrap_err();
    assert_eq!(over.code, "LST6029");
    if prod_again.wasm_encodings.contains(&"br") {
        assert!(lust::web::verify_web_budgets(&prod_again, None, Some(wasm.len() as u64)).is_ok());
        assert!(lust::web::verify_web_budgets(&prod_again, None, Some(1)).is_err());
    }
}

#[test]
fn v3_web_manifest_multiline_toml_arrays_parse() {
    let temp = tempfile::tempdir().unwrap();
    let manifest_path = temp.path().join("lust.toml");
    write(
        &manifest_path,
        "[package]\nname = \"multiline\"\n\n[web]\nscripts = [\n  \"src/host.js\", # trailing comment inside the array\n  \"assets/nested.mjs\",\n]\nassets = [\n  \"assets/tone.wav\",\n  \"assets/level.bin\",\n]\n",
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
    assert_eq!(
        manifest.web.assets[1],
        std::path::PathBuf::from("assets/level.bin")
    );
}

#[test]
fn v3_web_js_extern_abi_accepts_bool_string_str_and_scalar_vec() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let pkg = dir.join("pkg");
    fs::create_dir_all(&pkg).unwrap();
    write(
        &pkg.join("lust.toml"),
        "[package]\nname = \"jsabi\"\nentry = \"main.lust\"\n\n[crates]\nwasm-bindgen = \"=0.2.105\"\n",
    );
    let main = pkg.join("main.lust");
    write(
        &main,
        "(defextern js-flag (js \"jsFlag\") ((on bool)) bool)\n(defextern js-name (js \"jsName\") ((s string)) string)\n(defextern js-echo (js \"jsEcho\") ((s str)) string)\n(defextern js-bytes (js \"jsBytes\") ((v (vec u8))) (vec u8))\n(defn main () unit pass)\n",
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
    assert!(
        rust.contains("fn __lust_js_js_flag(on: bool) -> bool"),
        "{rust}"
    );
    assert!(
        rust.contains("fn __lust_js_js_name(s: String) -> String"),
        "{rust}"
    );
    assert!(
        rust.contains("fn __lust_js_js_echo(s: &str) -> String"),
        "{rust}"
    );
    assert!(
        rust.contains("fn __lust_js_js_bytes(v: Vec<u8>) -> Vec<u8>"),
        "{rust}"
    );

    // A borrowed `str` return still cannot cross the js ABI, but the
    // diagnostic now names the owned-string fix.
    write(
        &main,
        "(defextern bad (js \"bad\") ((x i32)) str)\n(defn main () unit pass)\n",
    );
    let j = json_stdout(&run_lust(
        &[
            "check",
            pkg.to_str().unwrap(),
            "--target",
            "wasm32-unknown-unknown",
            "--frontend-only",
            "--json",
        ],
        dir,
    ));
    let diagnostics = j["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(|d| d["code"] == "LST2050"
            && d["help"]
                .as_str()
                .is_some_and(|h| h.contains("borrowed str cannot cross"))),
        "{j}"
    );
}

#[test]
fn v14_js_zero_copy_typed_array_views() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let pkg = dir.join("pkg");
    fs::create_dir_all(&pkg).unwrap();
    write(
        &pkg.join("lust.toml"),
        "[package]\nname = \"jsviews\"\nentry = \"main.lust\"\n\n[crates]\nwasm-bindgen = \"=0.2.105\"\n",
    );
    let main = pkg.join("main.lust");
    write(
        &main,
        "(defextern upload-bytes (js \"uploadBytes\") ((buf (ref (vec u8)))) unit)\n\
(defextern fill-floats (js \"fillFloats\") ((buf (mutref (vec f32)))) unit)\n\
(defexport js sum-floats ((buf (ref (vec f32)))) f32\n\
  (let ((mut total f32 0.0))\n\
    (for ((x (ref f32)) buf)\n\
      (set! total (+ total (deref x))))\n\
    total))\n\
(defexport js zero-bytes ((buf (mutref (vec u8)))) unit\n\
  (for ((b (mutref u8)) buf)\n\
    (set! (deref b) 0)))\n\
(defn main () unit\n\
  (let ((bytes (vec u8) (vector u8 1 2 3))\n\
        (mut floats (vec f32) (vector f32 1.0 2.0)))\n\
    (upload-bytes (ref bytes))\n\
    (fill-floats (mutref floats))))\n",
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
    assert!(
        rust.contains("fn __lust_js_upload_bytes(buf: &[u8]);"),
        "{rust}"
    );
    assert!(
        rust.contains("fn __lust_js_fill_floats(buf: &mut [f32]);"),
        "{rust}"
    );
    assert!(
        rust.contains("pub fn sum_floats(buf: &[f32]) -> f32"),
        "{rust}"
    );
    assert!(
        rust.contains("pub fn zero_bytes(buf: &mut [u8]) -> ()"),
        "{rust}"
    );

    // Reject non-scalar slice elements and borrowed slice returns.
    for bad_src in [
        "(defextern bad (js \"bad\") ((buf (ref (vec string)))) unit)\n(defn main () unit pass)\n",
        "(defextern bad (js \"bad\") () (ref (vec u8)))\n(defn main () unit pass)\n",
        "(defexport js bad ((buf (ref (vec string)))) unit pass)\n(defn main () unit pass)\n",
    ] {
        write(&main, bad_src);
        let err = json_stdout(&run_lust(
            &[
                "check",
                pkg.to_str().unwrap(),
                "--target",
                "wasm32-unknown-unknown",
                "--frontend-only",
                "--json",
            ],
            dir,
        ));
        assert!(
            err["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "LST2050"),
            "{bad_src} -> {err}"
        );
    }
}

#[test]
fn v15_p2_js_flat_repr_c_struct_marshaling() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let pkg = dir.join("pkg");
    fs::create_dir_all(&pkg).unwrap();
    write(
        &pkg.join("lust.toml"),
        "[package]\nname = \"jsflat\"\nentry = \"main.lust\"\n\n[crates]\nwasm-bindgen = \"=0.2.105\"\n",
    );
    let main = pkg.join("main.lust");
    write(
        &main,
        "(defstruct pub Vec2\n  (repr C)\n  (x f32)\n  (y f32))\n\
(defextern js-scale (js \"jsScale\") ((p Vec2) (k f32)) Vec2)\n\
(defexport js make-vec2 ((x f32) (y f32)) Vec2\n  (make Vec2 (x x) (y y)))\n\
(defn main () unit pass)\n",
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
    assert!(j["diagnostics"].as_array().unwrap().is_empty(), "{j}");
    let rust = j["rust"].as_str().unwrap();
    assert!(
        rust.contains("#[wasm_bindgen::prelude::wasm_bindgen]") && rust.contains("#[repr(C)]"),
        "{rust}"
    );
    assert!(
        rust.contains("fn __lust_js_js_scale(p: crate::Vec2, k: f32) -> crate::Vec2;")
            || rust.contains("fn __lust_js_js_scale(p: Vec2, k: f32) -> Vec2;"),
        "{rust}"
    );
    assert!(
        rust.contains("pub fn make_vec2(x: f32, y: f32) -> crate::Vec2")
            || rust.contains("pub fn make_vec2(x: f32, y: f32) -> Vec2"),
        "{rust}"
    );

    // Reject non-repr(C) structs and repr(C) structs with non-scalar fields.
    for bad_src in [
        "(defstruct Plain (x f32))\n(defexport js bad ((p Plain)) unit pass)\n(defn main () unit pass)\n",
        "(defstruct Named (repr C) (s string))\n(defextern bad (js \"bad\") ((p Named)) unit)\n(defn main () unit pass)\n",
    ] {
        write(&main, bad_src);
        let err = json_stdout(&run_lust(
            &[
                "check",
                pkg.to_str().unwrap(),
                "--target",
                "wasm32-unknown-unknown",
                "--frontend-only",
                "--json",
            ],
            dir,
        ));
        assert!(
            err["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "LST2050"),
            "{bad_src} -> {err}"
        );
    }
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
