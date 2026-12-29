//! `lust new <dir> [--lib | --webgpu]` package scaffolding templates.

use super::output::{io_diagnostic, print_command_json, print_human_diagnostics};
use lust::diagnostic::Diagnostic;
use lust::manifest::is_safe_package_name;
use lust::source::SourceFile;
use serde_json::{Map, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

// WebGPU templates are self-contained: installing the `lust` binary must be
// enough to scaffold a browser game without assuming a checkout of this
// repository exists. The pure-Lust wrappers and the two small host crates are
// therefore embedded verbatim and copied into the generated package.
const STD_WGPU_LUST: &str = include_str!("../../std/wgpu.lust");
const STD_GAME_LUST: &str = include_str!("../../std/game.lust");
const MITNC_LICENSE: &str = include_str!("../../LICENSE");
const HOST_WGPU_CARGO: &str = include_str!("../../host/lust-wgpu/Cargo.toml");
const HOST_WGPU_LIB: &str = include_str!("../../host/lust-wgpu/src/lib.rs");
const HOST_WGPU_FRAME: &str = include_str!("../../host/lust-wgpu/src/frame.rs");
const HOST_WGPU_PIPELINE: &str = include_str!("../../host/lust-wgpu/src/pipeline.rs");
const HOST_GAME_CARGO: &str = include_str!("../../host/lust-game/Cargo.toml");
const HOST_GAME_LIB: &str = include_str!("../../host/lust-game/src/lib.rs");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateKind {
    Bin,
    Lib,
    WebGpu,
}

impl TemplateKind {
    pub fn label(self) -> &'static str {
        match self {
            TemplateKind::Bin => "bin",
            TemplateKind::Lib => "lib",
            TemplateKind::WebGpu => "webgpu",
        }
    }
}

fn render_files(pkg_name: &str, kind: TemplateKind) -> Vec<(&'static str, String)> {
    match kind {
        TemplateKind::Bin => vec![
            (
                "lust.toml",
                format!(
                    "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nentry = \"src/main.lust\"\n\n[build]\nedition = \"2024\"\n",
                    pkg_name
                ),
            ),
            (
                "src/main.lust",
                format!(
                    "(defn main () unit\n  (println \"hello from {}\"))\n",
                    pkg_name
                ),
            ),
        ],
        TemplateKind::Lib => vec![
            (
                "lust.toml",
                format!(
                    "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nentry = \"src/lib.lust\"\n\n[build]\nedition = \"2024\"\n",
                    pkg_name
                ),
            ),
            (
                "src/lib.lust",
                "(defn pub add ((a i64) (b i64)) i64\n  (+ a b))\n\n(deftest add-works\n  (assert (= (add 2 3) 5)))\n".to_owned(),
            ),
        ],
        TemplateKind::WebGpu => vec![
            (
                "lust.toml",
                format!(
                    "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nentry = \"src/main.lust\"\n\n[build]\nedition = \"2024\"\nrelease = true\n\n[dependencies]\nwgpu = {{ path = \"std/wgpu.lust\" }}\ngame = {{ path = \"std/game.lust\" }}\n\n[crates]\nlust-wgpu-host = {{ path = \"host/lust-wgpu\" }}\nlust-game-host = {{ path = \"host/lust-game\" }}\nbytemuck = {{ version = \"1\", features = [\"derive\"] }}\nwasm-bindgen = \"=0.2.105\"\nwasm-bindgen-futures = \"=0.4.55\"\n",
                    pkg_name
                ),
            ),
            ("std/wgpu.lust", STD_WGPU_LUST.to_owned()),
            ("std/game.lust", STD_GAME_LUST.to_owned()),
            ("std/LICENSE", MITNC_LICENSE.to_owned()),
            ("host/lust-wgpu/Cargo.toml", HOST_WGPU_CARGO.to_owned()),
            ("host/lust-wgpu/LICENSE", MITNC_LICENSE.to_owned()),
            ("host/lust-wgpu/src/lib.rs", HOST_WGPU_LIB.to_owned()),
            ("host/lust-wgpu/src/frame.rs", HOST_WGPU_FRAME.to_owned()),
            (
                "host/lust-wgpu/src/pipeline.rs",
                HOST_WGPU_PIPELINE.to_owned(),
            ),
            ("host/lust-game/Cargo.toml", HOST_GAME_CARGO.to_owned()),
            ("host/lust-game/LICENSE", MITNC_LICENSE.to_owned()),
            ("host/lust-game/src/lib.rs", HOST_GAME_LIB.to_owned()),
            (
                "src/shader.wgsl",
                r##"struct VertexInput {
  @location(0) pos: vec2<f32>,
  @location(1) color: vec3<f32>,
};

struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) color: vec3<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
  var output: VertexOutput;
  output.position = vec4<f32>(input.pos, 0.0, 1.0);
  output.color = input.color;
  return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
  return vec4<f32>(input.color, 1.0);
}
"##
                .to_owned(),
            ),
            (
                "src/main.lust",
                r##"(mod wgpu)
(mod game)

;; CPU-side vertex layout. Keep `(size-of Vertex)`, the u32 stride below,
;; and the WGSL @location inputs in lockstep when editing this template.
(defstruct Vertex (repr C) (derive Copy Pod Zeroable)
  (pos (array f32 2))
  (color (array f32 3)))

(defstruct Resources (derive Copy)
  (device wgpu/Device)
  (pipeline wgpu/Pipeline)
  (vertex-buffer wgpu/Buffer))

(defn create-resources ((device wgpu/Device)) Resources
  (let ((shader wgpu/Shader (wgpu/create-shader device (include-str "shader.wgsl")))
        (vertices (vec Vertex)
          (vector Vertex
            (make Vertex (pos (array f32 0.0 0.62)) (color (array f32 1.0 0.25 0.22)))
            (make Vertex (pos (array f32 -0.58 -0.52)) (color (array f32 0.25 1.0 0.45)))
            (make Vertex (pos (array f32 0.58 -0.52)) (color (array f32 0.25 0.5 1.0))))))
    (let ((vertex-buffer wgpu/Buffer
            (wgpu/create-buffer-init device (wgpu/buffer-kind-vertex) (ref vertices)))
          (vertex-spec (vec u32)
            (wgpu/vertex-buffer-spec 20 (wgpu/step-vertex)
              (vector u32
                0 0 (wgpu/vertex-format-float32x2)
                1 8 (wgpu/vertex-format-float32x3)))))
      (let ((mut specs (vec (vec u32)) (vector (vec u32))))
        (push! specs vertex-spec)
        (let ((layout (vec u32) (wgpu/encode-pipeline-layout specs)))
          (let ((pipeline wgpu/Pipeline
                  (wgpu/create-pipeline device shader "vs_main" "fs_main" (ref layout)
                    (wgpu/topology-triangle-list) false)))
            (make Resources
              (device device)
              (pipeline pipeline)
              (vertex-buffer vertex-buffer))))))))

(defn render ((resources Resources) (offscreen bool)) unit
  (let ((mut frame wgpu/Frame
          (if offscreen
            (wgpu/begin-offscreen-frame (field resources device) 0.015 0.02 0.035 1.0)
            (wgpu/begin-frame (field resources device) 0.015 0.02 0.035 1.0))))
    (assert (wgpu/set-pipeline (mutref frame) (field resources pipeline)))
    (assert (wgpu/set-vertex-buffer (mutref frame) 0 (field resources vertex-buffer)))
    (assert (wgpu/draw (mutref frame) 0 3 0 1))
    (assert (wgpu/end-frame frame))))

(cfg wasm
  (defstruct SurfaceState
    (width u32)
    (height u32))

  (defn render-resized ((resources Resources) (surface-state (rc-mut SurfaceState))) unit
    (let ((size game/CanvasSize (game/canvas-size (game/default-canvas-id))))
      (with-mut surface-state
        (fn ((state (mutref SurfaceState)))
          (when (and (> (field size width) 0) (> (field size height) 0)
                     (or (not (= (field size width) (field (deref state) width)))
                         (not (= (field size height) (field (deref state) height)))))
            (assert (wgpu/resize (field resources device) (field size width) (field size height)))
            (set! (field (deref state) width) (field size width))
            (set! (field (deref state) height) (field size height)))
          (render resources false))))))

(cfg wasm
  (defasync boot-browser () unit
    (let ((device wgpu/Device (await (wgpu/init-canvas (game/default-canvas-id) 0 0))))
      (let ((resources Resources (create-resources device))
            (surface-state (rc-mut SurfaceState) (rc-mut (make SurfaceState (width 0) (height 0)))))
        ;; Render once into the exact-format offscreen oracle before entering
        ;; rAF. This makes the scaffold self-verifying in headless browsers.
        (render resources true)
        (let ((checksum u64 (await (wgpu/readback-checksum-async device))))
          (assert (not (= checksum 0)))
          (println (fmt "webgpu-template browser checksum {}" checksum)))
        (let ((_status bool (game/set-status "running")))
          (game/run-loop
            (fn move ((_time f64))
              (render-resized resources (clone surface-state)))))))))

(cfg native
  (defn run-native-check () unit
    (let ((device wgpu/Device (wgpu/init-headless 320 200)))
      (let ((resources Resources (create-resources device)))
        (render resources false)
        (let ((checksum u64 (wgpu/readback-checksum device)))
          (assert (not (= checksum 0)))
          (println (fmt "webgpu template native checksum {} vertices=3 vertex_bytes=60" checksum)))))))

(defn main () unit
  (cfg-if
    (wasm (spawn-local (boot-browser)))
    (else (run-native-check))))
"##
                .to_owned(),
            ),
        ]
    }
}

pub fn new_command(dir: &Path, lib: bool, webgpu: bool, json_output: bool) -> ExitCode {
    let kind = if webgpu {
        TemplateKind::WebGpu
    } else if lib {
        TemplateKind::Lib
    } else {
        TemplateKind::Bin
    };
    let pkg_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_owned();
    let fail = |diag: Diagnostic| -> ExitCode {
        let empty = SourceFile::new(dir.display().to_string(), String::new());
        if json_output {
            print_command_json("new", dir, &empty, &[diag], false, Map::new());
        } else {
            print_human_diagnostics(&empty, &[diag]);
        }
        ExitCode::FAILURE
    };
    if !is_safe_package_name(&pkg_name) {
        return fail(
            Diagnostic::error(
                "LST6020",
                format!("invalid package directory name '{}'", pkg_name),
                None,
            )
            .help("use ASCII letters, digits, '-' or '_' (no leading '.' or path separators)"),
        );
    }
    let files = render_files(&pkg_name, kind);
    for (rel, _) in &files {
        let dest = dir.join(rel);
        if dest.exists() {
            return fail(Diagnostic::error(
                "LST6020",
                format!("refusing to overwrite existing file '{}'", dest.display()),
                None,
            ));
        }
    }
    let mut created = Vec::with_capacity(files.len());
    for (rel, content) in files {
        let dest = dir.join(rel);
        if let Some(parent) = dest.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            return fail(io_diagnostic(parent, "create package directory", &error));
        }
        // create_new is atomic and refuses even dangling symlinks, closing the
        // TOCTOU gap between the friendly overwrite precheck above and the
        // actual file creation.
        let written = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
            .and_then(|mut file| file.write_all(content.as_bytes()));
        if let Err(error) = written {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                return fail(Diagnostic::error(
                    "LST6020",
                    format!("refusing to overwrite existing file '{}'", dest.display()),
                    None,
                ));
            }
            return fail(io_diagnostic(&dest, "write template file", &error));
        }
        created.push(dest.display().to_string());
    }
    if json_output {
        let mut extra = Map::new();
        extra.insert("package".to_owned(), json!(pkg_name));
        extra.insert("template".to_owned(), json!(kind.label()));
        extra.insert("files".to_owned(), json!(created));
        let empty = SourceFile::new(dir.display().to_string(), String::new());
        print_command_json("new", dir, &empty, &[], true, extra);
    } else {
        println!(
            "created {} package '{}' ({} files)",
            kind.label(),
            pkg_name,
            created.len()
        );
        for f in &created {
            println!("  {}", f);
        }
    }
    ExitCode::SUCCESS
}
