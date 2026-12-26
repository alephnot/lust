//! Browser bundle emitter (`lust build --web`): generates a self-contained
//! `index.html`, JS loader glue with a panic/trace bridge pointing back to
//! `.lustmap.json`, and runs `wasm-bindgen` / `wasm-opt` when installed.

use crate::codegen::RustOutput;
use crate::diagnostic::Diagnostic;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct WebBundleReport {
    pub bundle_dir: PathBuf,
    pub index_html: PathBuf,
    pub loader_js: PathBuf,
    pub source_map: PathBuf,
    pub wasm_file: PathBuf,
    pub wasm_bindgen_used: bool,
    pub wasm_opt_used: bool,
}

fn tool_exists(name: &str) -> bool {
    Command::new(name)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn render_index_html(title: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{title}</title>
  <style>
    html, body {{ margin: 0; height: 100%; background: #0f1117; color: #e6edf3; font-family: system-ui, sans-serif; }}
    canvas {{ display: block; width: 100vw; height: 100vh; }}
    #lust-status {{ position: fixed; top: 8px; left: 8px; font: 12px/1.4 ui-monospace, monospace; opacity: 0.75; pointer-events: none; }}
  </style>
</head>
<body>
  <canvas id="lust-canvas"></canvas>
  <div id="lust-status">loading {title}...</div>
  <script type="module" src="./loader.js"></script>
</body>
</html>
"#
    )
}

pub fn render_loader_js(wasm_name: &str, has_bindgen: bool) -> String {
    if has_bindgen {
        format!(
            r#"import init from "./{wasm_name}_bg.js";

const status = document.getElementById("lust-status");
async function boot() {{
  try {{
    await init("./{wasm_name}_bg.wasm");
    if (status) status.textContent = "running";
  }} catch (err) {{
    console.error("[lust] wasm boot failed:", err);
    if (status) status.textContent = "error: " + err;
  }}
}}
boot();

if (typeof EventSource !== "undefined") {{
  const es = new EventSource("/__lust_reload");
  es.onmessage = (ev) => {{ if (ev.data === "reload") location.reload(); }};
}}
"#
        )
    } else {
        format!(
            r#"const status = document.getElementById("lust-status");

async function loadLustWasm() {{
  const resp = await fetch("./{wasm_name}");
  const bytes = await resp.arrayBuffer();
  const imports = {{
    env: {{
      lust_console_log: (ptr, len) => {{
        const slice = new Uint8Array(memory.buffer, ptr, len);
        console.log(new TextDecoder().decode(slice));
      }},
      lust_panic: (ptr, len) => {{
        const slice = new Uint8Array(memory.buffer, ptr, len);
        const msg = new TextDecoder().decode(slice);
        console.error("[lust panic]", msg, "(remap via: lust map-trace --map app.lustmap.json)");
        if (status) status.textContent = "panic: " + msg;
      }},
      lust_now_ms: () => performance.now(),
    }},
  }};
  const {{ instance }} = await WebAssembly.instantiate(bytes, imports);
  var memory = instance.exports.memory;
  if (typeof instance.exports.main === "function") {{
    instance.exports.main();
  }}
  if (status) status.textContent = "running";
}}

loadLustWasm().catch((err) => {{
  console.error("[lust] load failed:", err);
  if (status) status.textContent = "error: " + err;
}});

if (typeof EventSource !== "undefined") {{
  const es = new EventSource("/__lust_reload");
  es.onmessage = (ev) => {{ if (ev.data === "reload") location.reload(); }};
}}
"#
        )
    }
}

pub fn emit_web_bundle(
    bundle_dir: &Path,
    stem: &str,
    wasm_path: &Path,
    rust: &RustOutput,
    root_rs_name: &str,
    root_lust_file: &str,
    module_sources: &HashMap<String, String>,
) -> Result<WebBundleReport, Diagnostic> {
    fs::create_dir_all(bundle_dir).map_err(|e| {
        Diagnostic::error(
            "LST0001",
            format!(
                "failed to create web bundle dir '{}': {}",
                bundle_dir.display(),
                e
            ),
            None,
        )
    })?;
    let dest_wasm_name = format!("{}.wasm", stem);
    let dest_wasm = bundle_dir.join(&dest_wasm_name);
    if wasm_path.is_file() {
        fs::copy(wasm_path, &dest_wasm).map_err(|e| {
            Diagnostic::error(
                "LST0001",
                format!("failed to copy wasm artifact: {}", e),
                None,
            )
        })?;
    }

    let mut wasm_bindgen_used = false;
    if wasm_path.is_file() && tool_exists("wasm-bindgen") {
        let status = Command::new("wasm-bindgen")
            .args(["--target", "web", "--out-dir"])
            .arg(bundle_dir)
            .args(["--out-name", &format!("{}_bg", stem)])
            .arg(&dest_wasm)
            .status();
        wasm_bindgen_used = status.is_ok_and(|s| s.success());
    }

    let mut wasm_opt_used = false;
    if dest_wasm.is_file() && tool_exists("wasm-opt") {
        let opt_target = if wasm_bindgen_used {
            bundle_dir.join(format!("{}_bg.wasm", stem))
        } else {
            dest_wasm.clone()
        };
        let status = Command::new("wasm-opt")
            .args(["-Oz", "-o"])
            .arg(&opt_target)
            .arg(&opt_target)
            .status();
        wasm_opt_used = status.is_ok_and(|s| s.success());
    }

    let source_map = bundle_dir.join(format!("{}.lustmap.json", stem));
    let map_val = rust.source_map_json(root_rs_name, root_lust_file, module_sources);
    let map_json = serde_json::to_string_pretty(&map_val).expect("source map serializes");
    fs::write(&source_map, map_json).map_err(|e| {
        Diagnostic::error(
            "LST0001",
            format!("failed to write web source map: {}", e),
            None,
        )
    })?;

    let index_html = bundle_dir.join("index.html");
    fs::write(&index_html, render_index_html(stem)).map_err(|e| {
        Diagnostic::error(
            "LST0001",
            format!("failed to write index.html: {}", e),
            None,
        )
    })?;

    let loader_js = bundle_dir.join("loader.js");
    let loader_wasm_arg = if wasm_bindgen_used {
        stem
    } else {
        &dest_wasm_name
    };
    fs::write(
        &loader_js,
        render_loader_js(loader_wasm_arg, wasm_bindgen_used),
    )
    .map_err(|e| Diagnostic::error("LST0001", format!("failed to write loader.js: {}", e), None))?;

    Ok(WebBundleReport {
        bundle_dir: bundle_dir.to_path_buf(),
        index_html,
        loader_js,
        source_map,
        wasm_file: dest_wasm,
        wasm_bindgen_used,
        wasm_opt_used,
    })
}
