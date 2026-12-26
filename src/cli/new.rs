//! `lust new <dir> [--lib | --webgpu]` package scaffolding templates.

use super::output::{io_diagnostic, print_command_json, print_human_diagnostics};
use lust::diagnostic::Diagnostic;
use lust::manifest::is_safe_package_name;
use lust::source::SourceFile;
use serde_json::{Map, json};
use std::fs;
use std::path::Path;
use std::process::ExitCode;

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
                    "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nentry = \"src/main.lust\"\n\n[build]\nedition = \"2024\"\n# target = \"wasm32-unknown-unknown\"\n\n[crates]\n# Uncomment when building with Cargo (`lust build --web`):\n# wgpu = \"24\"\n# bytemuck = {{ version = \"1\", features = [\"derive\"] }}\n# wasm-bindgen = \"0.2\"\n",
                    pkg_name
                ),
            ),
            (
                "src/shader.wgsl",
                "@vertex\nfn vs_main(@location(0) pos: vec2<f32>) -> @builtin(position) vec4<f32> {\n  return vec4<f32>(pos, 0.0, 1.0);\n}\n\n@fragment\nfn fs_main() -> @location(0) vec4<f32> {\n  return vec4<f32>(0.4, 0.8, 1.0, 1.0);\n}\n".to_owned(),
            ),
            (
                "src/main.lust",
                "(defstruct pub Vertex (repr C) (derive Copy)\n  (pos (array f32 2))\n  (color (array f32 3)))\n\n(defn shader-source () str\n  (include-str \"shader.wgsl\"))\n\n(defn make-triangle () (array Vertex 3)\n  (array Vertex\n    (make Vertex (pos (array f32 0.0 0.5)) (color (array f32 1.0 0.3 0.3)))\n    (make Vertex (pos (array f32 -0.5 -0.5)) (color (array f32 0.3 1.0 0.4)))\n    (make Vertex (pos (array f32 0.5 -0.5)) (color (array f32 0.3 0.5 1.0)))))\n\n(defn main () unit\n  (let ((verts (array Vertex 3) (make-triangle))\n        (wgsl str (shader-source)))\n    (println (fmt \"vertices={} bytes={} shader_len={}\"\n      (array-len verts)\n      (* (array-len verts) (size-of Vertex))\n      (len wgsl)))))\n".to_owned(),
            ),
        ],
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
        if let Err(error) = fs::write(&dest, content) {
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
