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
    /// `None` for `--prod` bundles, which omit the panic source map.
    pub source_map: Option<PathBuf>,
    pub wasm_file: PathBuf,
    pub wasm_bindgen_used: bool,
    pub wasm_opt_used: bool,
    /// Content codings precompressed next to `wasm_file` (e.g. `"br"`,
    /// `"gzip"`), empty outside `--prod` or when no compressor is installed.
    pub wasm_encodings: Vec<&'static str>,
    /// Bundle destinations of `[web].scripts`, in manifest order.
    pub scripts: Vec<PathBuf>,
    /// Bundle destinations of `[web].assets`, in manifest order.
    pub assets: Vec<PathBuf>,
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

fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn render_index_html(title: &str, scripts: &[PathBuf]) -> String {
    let title = html_escape(title);
    let script_tags = scripts
        .iter()
        .map(|path| {
            format!(
                "  <script type=\"module\" src=\"./{}\"></script>\n",
                html_escape(&path.display().to_string())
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
    html, body {{ margin: 0; height: 100%; overflow: hidden; background: #0f1117; color: #e6edf3; font-family: system-ui, sans-serif; }}
    canvas {{ display: block; width: 100vw; height: 100vh; touch-action: none; user-select: none; }}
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

/// Shape allowed inside a bundle for a `[web]` entry. The manifest parser
/// rejects invalid entries earlier; direct `emit_web_bundle` callers get the
/// same invariant here.
fn valid_bundle_rel(path: &Path, script: bool) -> bool {
    let text = path.to_string_lossy();
    !text.is_empty()
        && !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/'))
        && (!script || text.ends_with(".js") || text.ends_with(".mjs"))
}

fn valid_bundle_script_rel(path: &Path) -> bool {
    valid_bundle_rel(path, true)
}

fn valid_bundle_asset_rel(path: &Path) -> bool {
    valid_bundle_rel(path, false)
}

/// Canonical comparison key for a validated bundle-relative path. Components
/// are already guaranteed to be Normal; lowercase comparison conservatively
/// rejects collisions on case-insensitive deployment filesystems as well.
fn bundle_rel_key(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part.to_string_lossy()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
        .to_ascii_lowercase()
}

/// User scripts/assets must never overwrite each other or the generated
/// loader, HTML shell, source map, wasm, or wasm-bindgen glue. Copying is
/// otherwise order-dependent and can silently corrupt the artifact the loader
/// actually fetches.
fn validate_bundle_destinations(
    stem: &str,
    web_scripts: &[(PathBuf, PathBuf)],
    web_assets: &[(PathBuf, PathBuf)],
) -> Result<(), Diagnostic> {
    let reserved = [
        "index.html".to_owned(),
        "loader.js".to_owned(),
        format!("{stem}.lustmap.json"),
        format!("{stem}.wasm"),
        format!("{stem}_bg.wasm"),
        format!("{stem}.js"),
        format!("{stem}.wasm.br"),
        format!("{stem}.wasm.gz"),
        format!("{stem}_bg.wasm.br"),
        format!("{stem}_bg.wasm.gz"),
    ];
    let mut seen = std::collections::HashMap::new();
    for (kind, entries) in [("script", web_scripts), ("asset", web_assets)] {
        for (_, rel) in entries {
            let key = bundle_rel_key(rel);
            if reserved.iter().any(|candidate| candidate == &key) {
                return Err(Diagnostic::error(
                    "LST6029",
                    format!(
                        "web {} '{}' collides with a generated bundle file",
                        kind,
                        rel.display()
                    ),
                    None,
                )
                .help("choose a package-relative path under src/ or assets/"));
            }
            if let Some(previous) = seen.insert(key.clone(), kind) {
                return Err(Diagnostic::error(
                    "LST6029",
                    format!(
                        "web {} '{}' collides with another web {} bundle destination",
                        kind,
                        rel.display(),
                        previous
                    ),
                    None,
                ));
            }
        }
    }
    Ok(())
}

fn copy_web_entries(
    entries: &[(PathBuf, PathBuf)],
    bundle_dir: &Path,
    kind: &str,
) -> Result<Vec<PathBuf>, Diagnostic> {
    let mut copied = Vec::new();
    for (source, rel) in entries {
        let dest = bundle_dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| io_error(&format!("failed to create web {kind} directory"), &e))?;
        }
        crate::fsutil::copy_file_atomic(source, &dest).map_err(|e| {
            Diagnostic::error(
                "LST6029",
                format!(
                    "failed to copy web {} '{}' to '{}': {}",
                    kind,
                    source.display(),
                    dest.display(),
                    e
                ),
                None,
            )
        })?;
        copied.push(dest);
    }
    Ok(copied)
}

/// Substitute the per-bundle constants and splice in the ABI boot snippet.
/// `prod` bundles ship no `.lustmap.json`, so the loader gets an empty map
/// URL and skips the fetch entirely instead of eating a 404.
fn render_loader_js(
    stem: &str,
    wasm_url: &str,
    glue_url: &str,
    abi: BrowserAbi,
    prod: bool,
) -> String {
    let boot = match abi {
        BrowserAbi::Bindgen => BOOT_BINDGEN,
        _ => BOOT_RAW,
    };
    let map_url = if prod {
        String::new()
    } else {
        format!("./{stem}.lustmap.json")
    };
    LOADER_TEMPLATE
        .replace("__LUST_WASM_URL__", wasm_url)
        .replace("__LUST_GLUE_URL__", glue_url)
        .replace("__LUST_MAP_URL__", &map_url)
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
    let tmp = crate::fsutil::temp_sibling(wasm_file, "lustopt");
    let status = std::process::Command::new("wasm-opt")
        .args(["-Oz", "-o"])
        .arg(&tmp)
        .arg(wasm_file)
        .status();
    if status.is_ok_and(|s| s.success()) && tmp.is_file() {
        if crate::fsutil::rename_replacing(&tmp, wasm_file).is_ok() {
            return true;
        }
        let _ = fs::remove_file(&tmp);
    } else {
        let _ = fs::remove_file(&tmp);
    }
    false
}

/// `path` with `suffix` appended to the whole file name (`a.wasm` ->
/// `a.wasm.br`), preserving the original extension for MIME lookup.
fn suffixed_sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Compress `input` to `input{suffix}` with an external CLI when installed,
/// mirroring the optional `wasm-opt` pattern: a missing or failing tool
/// simply skips that encoding rather than failing the bundle. `args` must
/// make the tool write the compressed bytes to stdout.
fn precompress_with(tool: &str, args: &[&str], input: &Path, suffix: &str) -> bool {
    if !tool_exists(tool) {
        return false;
    }
    let Ok(output) = std::process::Command::new(tool)
        .args(args)
        .arg(input)
        .output()
    else {
        return false;
    };
    if !output.status.success() || output.stdout.is_empty() {
        return false;
    }
    let dest = suffixed_sibling(input, suffix);
    crate::fsutil::write_file_atomic(&dest, &output.stdout).is_ok()
}

/// Precompress a generated bundle file to `.br`/`.gz` siblings when the
/// corresponding CLI tools are available. Returns the encodings emitted.
fn precompress_file(path: &Path) -> Vec<&'static str> {
    let mut encodings = Vec::new();
    if precompress_with("brotli", &["-q", "11", "-c"], path, ".br") {
        encodings.push("br");
    }
    if precompress_with("gzip", &["-9", "-n", "-c"], path, ".gz") {
        encodings.push("gzip");
    }
    encodings
}

fn remove_precompressed_siblings(path: &Path) {
    for suffix in [".br", ".gz"] {
        let _ = fs::remove_file(suffixed_sibling(path, suffix));
    }
}

/// Enforce optional `[web].max_wasm_bytes` and `[web].max_wasm_br_bytes`
/// ceilings against an emitted web bundle.
pub fn verify_web_budgets(
    report: &WebBundleReport,
    max_wasm_bytes: Option<u64>,
    max_wasm_br_bytes: Option<u64>,
) -> Result<(), Diagnostic> {
    if let Some(limit) = max_wasm_bytes {
        let actual = fs::metadata(&report.wasm_file)
            .map_err(|e| io_error("failed to stat wasm artifact for budget check", &e))?
            .len();
        if actual > limit {
            return Err(Diagnostic::error(
                "LST6029",
                format!(
                    "web wasm '{}' is {actual} bytes, exceeding [web].max_wasm_bytes ({limit})",
                    report.wasm_file.display()
                ),
                None,
            )
            .help("build with --release --prod, install wasm-opt, or raise [web].max_wasm_bytes"));
        }
    }
    if let Some(limit) = max_wasm_br_bytes {
        let br_path = suffixed_sibling(&report.wasm_file, ".br");
        if !br_path.is_file() {
            return Err(Diagnostic::error(
                "LST6029",
                format!(
                    "[web].max_wasm_br_bytes ({limit}) requires '{}' (run with --prod and install brotli)",
                    br_path.display()
                ),
                None,
            ));
        }
        let actual = fs::metadata(&br_path)
            .map_err(|e| io_error("failed to stat brotli wasm artifact for budget check", &e))?
            .len();
        if actual > limit {
            return Err(Diagnostic::error(
                "LST6029",
                format!(
                    "web wasm.br '{}' is {actual} bytes, exceeding [web].max_wasm_br_bytes ({limit})",
                    br_path.display()
                ),
                None,
            )
            .help("trim assets/code or raise [web].max_wasm_br_bytes in lust.toml"));
        }
    }
    Ok(())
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
    web_assets: &[(PathBuf, PathBuf)],
    prod: bool,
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
    for (_, rel) in web_assets {
        if !valid_bundle_asset_rel(rel) {
            return Err(Diagnostic::error(
                "LST6029",
                format!(
                    "web asset '{}' is not a safe package-relative path",
                    rel.display()
                ),
                None,
            ));
        }
    }
    validate_bundle_destinations(stem, web_scripts, web_assets)?;
    fs::create_dir_all(bundle_dir).map_err(|e| io_error("failed to create web bundle dir", &e))?;

    let abi = rust.browser_abi;
    let mut wasm_bindgen_used = false;
    // The file the loader actually fetches: raw keeps `{stem}.wasm`, the
    // bindgen pipeline emits `{stem}_bg.wasm` beside `{stem}.js`.
    let (wasm_file, glue_url, wasm_url) = if abi == BrowserAbi::Bindgen {
        let raw_wasm = bundle_dir.join(format!("{stem}.wasm"));
        crate::fsutil::write_file_atomic(&raw_wasm, &wasm_bytes)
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
        crate::fsutil::write_file_atomic(&dest, &wasm_bytes)
            .map_err(|e| io_error("failed to write wasm bundle", &e))?;
        (dest, String::new(), format!("./{stem}.wasm"))
    };

    let wasm_opt_used = run_wasm_opt(&wasm_file);
    // Remove stale precompressed siblings before (re)compressing or switching
    // back to a dev build so `lust serve` never serves outdated bytes.
    remove_precompressed_siblings(&wasm_file);
    let wasm_encodings = if prod {
        precompress_file(&wasm_file)
    } else {
        Vec::new()
    };

    // `--prod` drops the panic source map entirely: on a real game it is
    // megabytes — larger than the wasm itself — and only ever fetched for
    // panic remapping. The loader skips the fetch when the URL is empty.
    let map_path = bundle_dir.join(format!("{stem}.lustmap.json"));
    let source_map = if prod {
        let _ = fs::remove_file(&map_path);
        None
    } else {
        let map_val = rust.source_map_json(root_rs_name, root_lust_file, module_sources);
        // Browser bundles are machine artifacts: compact JSON meaningfully reduces
        // startup download cost for large games without changing the schema.
        let map_json = serde_json::to_string(&map_val).expect("source map serializes");
        crate::fsutil::write_file_atomic(&map_path, map_json.as_bytes())
            .map_err(|e| io_error("failed to write web source map", &e))?;
        Some(map_path)
    };

    let copied_scripts = copy_web_entries(web_scripts, bundle_dir, "script")?;
    let copied_assets = copy_web_entries(web_assets, bundle_dir, "asset")?;

    let index_html = bundle_dir.join("index.html");
    let script_rels = web_scripts
        .iter()
        .map(|(_, rel)| rel.clone())
        .collect::<Vec<_>>();
    crate::fsutil::write_file_atomic(
        &index_html,
        render_index_html(stem, &script_rels).as_bytes(),
    )
    .map_err(|e| io_error("failed to write index.html", &e))?;

    let loader_js = bundle_dir.join("loader.js");
    crate::fsutil::write_file_atomic(
        &loader_js,
        render_loader_js(stem, &wasm_url, &glue_url, abi, prod).as_bytes(),
    )
    .map_err(|e| io_error("failed to write loader.js", &e))?;

    // Precompress companion text assets alongside the wasm in `--prod` mode.
    let mut companion_files = vec![index_html.clone(), loader_js.clone()];
    if abi == BrowserAbi::Bindgen {
        companion_files.push(bundle_dir.join(format!("{stem}.js")));
    }
    for companion in &companion_files {
        remove_precompressed_siblings(companion);
        if prod && companion.is_file() {
            let _ = precompress_file(companion);
        }
    }

    Ok(WebBundleReport {
        bundle_dir: bundle_dir.to_path_buf(),
        index_html,
        loader_js,
        source_map,
        wasm_file,
        wasm_bindgen_used,
        wasm_opt_used,
        wasm_encodings,
        scripts: copied_scripts,
        assets: copied_assets,
    })
}
