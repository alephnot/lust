//! Browser bundle emitter (`lust build --web`): validates the wasm
//! artifact, runs `wasm-bindgen-cli-support` for the Bindgen ABI, applies
//! `wasm-opt` when installed, and writes `index.html`, `loader.js`, and the
//! `.lustmap.json` source map into a self-contained bundle directory.

use crate::codegen::RustOutput;
use crate::diagnostic::Diagnostic;
use crate::target::BrowserAbi;
use std::fs;
use std::path::{Path, PathBuf};

const LOADER_TEMPLATE: &str = include_str!("web/loader.js");
const BOOT_RAW: &str = include_str!("web/boot_raw.js");
const BOOT_BINDGEN: &str = include_str!("web/boot_bindgen.js");

#[derive(Clone, Debug)]
pub struct WebBundleReport {
    pub bundle_dir: PathBuf,
    pub index_html: PathBuf,
    pub loader_js: PathBuf,
    pub source_map: PathBuf,
    pub wasm_file: PathBuf,
    pub wasm_bindgen_used: bool,
    pub wasm_opt_used: bool,
    /// Bundle destinations of `[web].scripts`, in manifest order.
    pub scripts: Vec<PathBuf>,
}

fn tool_exists(name: &str) -> bool {
    std::process::Command::new(name)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// A wasm module starts with the `\0asm` magic and a little-endian version
/// (currently 1). Anything else is not a loadable artifact.
fn validate_wasm(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && bytes[..4] == [0x00, 0x61, 0x73, 0x6d] && bytes[4..8] == [1, 0, 0, 0]
}

pub fn render_index_html(title: &str, scripts: &[PathBuf]) -> String {
    let script_tags = scripts
        .iter()
        .map(|path| {
            format!(
                "  <script type=\"module\" src=\"./{}\"></script>\n",
                path.display()
            )
        })
        .collect::<String>();
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <link rel="icon" href="data:," />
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
{script_tags}  <script type="module" src="./loader.js"></script>
</body>
</html>
"#
    )
}

/// Shape allowed inside a bundle for a `[web].scripts` entry. The manifest
/// parser rejects invalid entries earlier; direct `emit_web_bundle` callers
/// get the same invariant here.
fn valid_bundle_script_rel(path: &Path) -> bool {
    let text = path.to_string_lossy();
    !text.is_empty()
        && !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/'))
        && (text.ends_with(".js") || text.ends_with(".mjs"))
}

/// Substitute the per-bundle constants and splice in the ABI boot snippet.
fn render_loader_js(stem: &str, wasm_url: &str, glue_url: &str, abi: BrowserAbi) -> String {
    let boot = match abi {
        BrowserAbi::Bindgen => BOOT_BINDGEN,
        _ => BOOT_RAW,
    };
    LOADER_TEMPLATE
        .replace("__LUST_WASM_URL__", wasm_url)
        .replace("__LUST_GLUE_URL__", glue_url)
        .replace("__LUST_MAP_URL__", &format!("./{stem}.lustmap.json"))
        .replace("__LUST_STEM__", stem)
        .replace("/*__LUST_BOOT__*/", boot)
}

fn io_error(context: &str, error: &std::io::Error) -> Diagnostic {
    Diagnostic::error("LST0001", format!("{context}: {error}"), None)
}

/// `wasm-opt -Oz` with a sibling temp output renamed over the target only on
/// success, so a failed or missing tool never truncates the shipped wasm.
fn run_wasm_opt(wasm_file: &Path) -> bool {
    if !tool_exists("wasm-opt") {
        return false;
    }
    let tmp = wasm_file.with_extension("wasm.lustopt.tmp");
    let status = std::process::Command::new("wasm-opt")
        .args(["-Oz", "-o"])
        .arg(&tmp)
        .arg(wasm_file)
        .status();
    if status.is_ok_and(|s| s.success()) && tmp.is_file() {
        let _ = fs::remove_file(wasm_file);
        if fs::rename(&tmp, wasm_file).is_ok() {
            return true;
        }
        let _ = fs::remove_file(&tmp);
    } else {
        let _ = fs::remove_file(&tmp);
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub fn emit_web_bundle(
    bundle_dir: &Path,
    stem: &str,
    wasm_path: &Path,
    rust: &RustOutput,
    root_rs_name: &str,
    root_lust_file: &str,
    module_sources: &std::collections::HashMap<String, String>,
    web_scripts: &[(PathBuf, PathBuf)],
) -> Result<WebBundleReport, Diagnostic> {
    // Reject a missing or malformed artifact before writing anything: the
    // browser would only fail later with an opaque instantiation error.
    let wasm_bytes = fs::read(wasm_path).map_err(|e| {
        Diagnostic::error(
            "LST6029",
            format!(
                "web build requires a wasm artifact at '{}': {}",
                wasm_path.display(),
                e
            ),
            None,
        )
        .help("build with --target wasm32-unknown-unknown so cargo emits a .wasm artifact")
    })?;
    if !validate_wasm(&wasm_bytes) {
        return Err(Diagnostic::error(
            "LST6029",
            format!(
                "artifact '{}' is not a valid wasm module (bad magic or version)",
                wasm_path.display()
            ),
            None,
        ));
    }
    for (_, rel) in web_scripts {
        if !valid_bundle_script_rel(rel) {
            return Err(Diagnostic::error(
                "LST6029",
                format!(
                    "web script '{}' is not a safe package-relative .js/.mjs path",
                    rel.display()
                ),
                None,
            ));
        }
    }
    fs::create_dir_all(bundle_dir).map_err(|e| io_error("failed to create web bundle dir", &e))?;

    let abi = rust.browser_abi;
    let mut wasm_bindgen_used = false;
    // The file the loader actually fetches: raw keeps `{stem}.wasm`, the
    // bindgen pipeline emits `{stem}_bg.wasm` beside `{stem}.js`.
    let (wasm_file, glue_url, wasm_url) = if abi == BrowserAbi::Bindgen {
        let raw_wasm = bundle_dir.join(format!("{stem}.wasm"));
        fs::write(&raw_wasm, &wasm_bytes)
            .map_err(|e| io_error("failed to stage wasm for wasm-bindgen", &e))?;
        let mut bindgen = wasm_bindgen_cli_support::Bindgen::new();
        bindgen
            .input_path(&raw_wasm)
            .out_name(stem)
            .web(true)
            .map_err(|e| {
                Diagnostic::error(
                    "LST6029",
                    format!("wasm-bindgen web target is unavailable: {e}"),
                    None,
                )
            })?;
        bindgen.generate(bundle_dir).map_err(|e| {
            Diagnostic::error(
                "LST6029",
                format!(
                    "wasm-bindgen processing failed (wasm-bindgen version must match the \
                     wasm-bindgen crate =0.2.105): {e}"
                ),
                None,
            )
        })?;
        wasm_bindgen_used = true;
        let _ = fs::remove_file(&raw_wasm);
        (
            bundle_dir.join(format!("{stem}_bg.wasm")),
            format!("./{stem}.js"),
            format!("./{stem}_bg.wasm"),
        )
    } else {
        let dest = bundle_dir.join(format!("{stem}.wasm"));
        fs::write(&dest, &wasm_bytes).map_err(|e| io_error("failed to write wasm bundle", &e))?;
        (dest, String::new(), format!("./{stem}.wasm"))
    };

    let wasm_opt_used = run_wasm_opt(&wasm_file);

    let source_map = bundle_dir.join(format!("{stem}.lustmap.json"));
    let map_val = rust.source_map_json(root_rs_name, root_lust_file, module_sources);
    let map_json = serde_json::to_string_pretty(&map_val).expect("source map serializes");
    fs::write(&source_map, map_json).map_err(|e| io_error("failed to write web source map", &e))?;

    let mut copied_scripts = Vec::new();
    for (source, rel) in web_scripts {
        let dest = bundle_dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| io_error("failed to create web script directory", &e))?;
        }
        fs::copy(source, &dest).map_err(|e| {
            Diagnostic::error(
                "LST6029",
                format!(
                    "failed to copy web script '{}' to '{}': {}",
                    source.display(),
                    dest.display(),
                    e
                ),
                None,
            )
        })?;
        copied_scripts.push(dest);
    }

    let index_html = bundle_dir.join("index.html");
    let script_rels = web_scripts
        .iter()
        .map(|(_, rel)| rel.clone())
        .collect::<Vec<_>>();
    fs::write(&index_html, render_index_html(stem, &script_rels))
        .map_err(|e| io_error("failed to write index.html", &e))?;

    let loader_js = bundle_dir.join("loader.js");
    fs::write(
        &loader_js,
        render_loader_js(stem, &wasm_url, &glue_url, abi),
    )
    .map_err(|e| io_error("failed to write loader.js", &e))?;

    Ok(WebBundleReport {
        bundle_dir: bundle_dir.to_path_buf(),
        index_html,
        loader_js,
        source_map,
        wasm_file,
        wasm_bindgen_used,
        wasm_opt_used,
        scripts: copied_scripts,
    })
}
