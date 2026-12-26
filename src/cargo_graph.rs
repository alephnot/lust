//! Cargo-backed `[crates]` build-graph generation.
//!
//! Each invocation materializes an isolated Cargo project under
//! `target/lust/cargo/<hash>` (keyed by canonical manifest path, build mode,
//! and target triple) with a `[workspace]` table so it never joins a parent
//! workspace, explicit `[[bin]]`/`[lib]` targets (`autobins`/`autolib`/
//! `build` disabled), the Lust-generated Rust sources under `src/`, and a
//! `Cargo.lock` seeded from the committed `lust.lock`'s `cargo` section.
//!
//! `cargo check` runs for diagnostics-only flows; `cargo build` runs when an
//! output binary is requested. Both stream `--message-format=json`; compiler
//! artifacts and diagnostics are filtered to the generated entry file via
//! `target.src_path`, then normalized through the shared backend helper.
//! All Cargo builds share one `CARGO_TARGET_DIR` (`target/lust/cargo-target`)
//! so dependency compilation is cached across projects and invocations.

use crate::codegen::RustOutput;
use crate::diagnostic::{Diagnostic, Severity};
use crate::manifest::{CrateDep, Manifest, toml_escape};
use crate::target::TargetSpec;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Inputs for one Cargo-backed compile. `output = None` selects `cargo
/// check` (diagnostics only); `Some(path)` selects `cargo build` and copies
/// the produced artifact to `path` on success.
pub struct CargoRequest<'a> {
    pub manifest: &'a Manifest,
    pub rust: &'a RustOutput,
    pub target: Option<&'a TargetSpec>,
    pub release: bool,
    pub library: bool,
    pub output: Option<&'a Path>,
    pub locked: bool,
}

/// Result of a successful Cargo invocation: the generated entry `.rs` path
/// (for diagnostics/source maps), normalized backend diagnostics, and the
/// exact `Cargo.lock` text cargo produced (captured while the project writer
/// lock is still held).
pub struct CargoOutcome {
    pub root_rs: PathBuf,
    pub diagnostics: Vec<Diagnostic>,
    pub cargo_lock: Option<String>,
}

/// A compiler-artifact message's fields we care about.
struct CargoArtifact {
    executable: Option<PathBuf>,
    filenames: Vec<PathBuf>,
}

/// Render the isolated Cargo.toml for a `[crates]` build. Kept public for the
/// existing golden test; `root_file_name` is the generated entry source name.
pub fn render_cargo_toml(manifest: &Manifest, library: bool, cdylib: bool) -> String {
    let root = if library || cdylib {
        "lib.rs"
    } else {
        "main.rs"
    };
    render_cargo_toml_inner(manifest, library, cdylib, root)
}

fn render_cargo_toml_inner(
    manifest: &Manifest,
    library: bool,
    cdylib: bool,
    root_file_name: &str,
) -> String {
    let pkg_name = manifest
        .package
        .name
        .clone()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "lust_program".to_owned())
        .replace('-', "_");
    let version = manifest
        .package
        .version
        .clone()
        .unwrap_or_else(|| "0.1.0".to_owned());
    let edition = &manifest.build.edition;
    let mut out = String::new();
    out.push_str("[package]\n");
    out.push_str(&format!("name = \"{}\"\n", toml_escape(&pkg_name)));
    out.push_str(&format!("version = \"{}\"\n", toml_escape(&version)));
    out.push_str(&format!("edition = \"{}\"\n", toml_escape(edition)));
    out.push_str("autobins = false\nautolib = false\nbuild = false\n\n");
    // An isolated workspace keeps the generated project out of any parent
    // workspace the build directory happens to sit inside.
    out.push_str("[workspace]\n\n");
    if library || cdylib {
        let mut kinds = Vec::new();
        if cdylib {
            kinds.push("\"cdylib\"");
        }
        if library {
            kinds.push("\"rlib\"");
        }
        out.push_str("[lib]\n");
        out.push_str(&format!("name = \"{}\"\n", toml_escape(&pkg_name)));
        out.push_str(&format!("path = \"src/{}\"\n", toml_escape(root_file_name)));
        out.push_str(&format!("crate-type = [{}]\n\n", kinds.join(", ")));
    } else {
        out.push_str("[[bin]]\n");
        out.push_str(&format!("name = \"{}\"\n", toml_escape(&pkg_name)));
        out.push_str(&format!(
            "path = \"src/{}\"\n\n",
            toml_escape(root_file_name)
        ));
    }
    out.push_str("[dependencies]\n");
    let mut deps: Vec<&CrateDep> = manifest.crates.iter().collect();
    deps.sort_by(|a, b| a.name.cmp(&b.name));
    for dep in deps {
        // Cargo accepts hyphenated keys (`wasm-bindgen = "..."`) and exposes
        // them to Rust as underscored crate names automatically.
        let key = if dep
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            && !dep.name.is_empty()
        {
            dep.name.clone()
        } else {
            format!("\"{}\"", toml_escape(&dep.name))
        };
        out.push_str(&format!(
            "{} = {}\n",
            key,
            dep.to_cargo_toml_value(&manifest.root_dir)
        ));
    }
    out
}

fn io_diag(path: &Path, action: &str, error: &io::Error) -> Diagnostic {
    Diagnostic::error(
        "LST0001",
        format!("failed to {} '{}': {}", action, path.display(), error),
        None,
    )
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), Diagnostic> {
    if fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| io_diag(parent, "create directory", &e))?;
    }
    let tmp = path.with_file_name(format!(
        ".{}.tmp.{}",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_owned()),
        std::process::id()
    ));
    fs::write(&tmp, bytes).map_err(|e| io_diag(&tmp, "write", &e))?;
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(io_diag(path, "rename", &error));
    }
    Ok(())
}

/// True when every generated source file already matches `rust` output, so a
/// rebuild can be skipped entirely.
fn rust_output_current(src_dir: &Path, rust: &RustOutput, root_name: &str) -> bool {
    match fs::read_to_string(src_dir.join(root_name)) {
        Ok(text) if text == rust.code => {}
        _ => return false,
    }
    rust.modules.iter().all(|module| {
        fs::read_to_string(src_dir.join(&module.file_name))
            .map(|text| text == module.code)
            .unwrap_or(false)
    })
}

fn same_path(a: &str, b: &Path) -> bool {
    let a_path = Path::new(a);
    if a_path == b {
        return true;
    }
    match (fs::canonicalize(a_path), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn parse_artifact(value: &Value) -> Option<CargoArtifact> {
    value.get("target")?;
    let executable = value
        .get("executable")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let filenames = value
        .get("filenames")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    Some(CargoArtifact {
        executable,
        filenames,
    })
}

/// Pick the artifact file to deliver: executables for bins, `.rlib` for
/// library builds, `.wasm` for cdylib wasm builds. No fallback guessing — a
/// missing expected artifact is an error, not a different file type.
fn pick_artifact(artifact: &CargoArtifact, library: bool, cdylib: bool) -> Option<PathBuf> {
    if !library && !cdylib {
        return artifact.executable.clone();
    }
    let wanted_ext = if cdylib { "wasm" } else { "rlib" };
    artifact
        .filenames
        .iter()
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some(wanted_ext))
        .cloned()
}

/// Generate the isolated project, run `cargo check`/`build`, and on success
/// copy the artifact to `req.output`. Returns the generated entry `.rs` path
/// (for diagnostics), normalized backend diagnostics, and the `Cargo.lock`
/// text cargo wrote for the project.
pub fn run(req: CargoRequest<'_>) -> Result<CargoOutcome, Diagnostic> {
    let manifest = req.manifest;
    let rust = req.rust;
    // cdylib is the browser-wasm shape only; other wasm targets (WASI etc.)
    // keep the plain bin/lib artifact kinds.
    let cdylib = !req.library
        && req
            .target
            .and_then(TargetSpec::effective_triple)
            .is_some_and(|triple| triple == "wasm32-unknown-unknown");
    let mode = if req.library {
        "lib"
    } else if cdylib {
        "cdylib"
    } else {
        "bin"
    };
    let manifest_key = manifest
        .path
        .canonicalize()
        .unwrap_or_else(|_| manifest.path.clone());
    let target_tag = req
        .target
        .and_then(TargetSpec::effective_triple)
        .unwrap_or("host");
    let mut hasher = Sha256::new();
    for part in [
        manifest_key.display().to_string(),
        mode.to_owned(),
        target_tag.to_owned(),
        manifest.build.edition.clone(),
    ] {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    let digest = hasher
        .finalize()
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect::<String>();
    let project_dir = PathBuf::from("target/lust/cargo").join(&digest[..16]);
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir)
        .map_err(|e| io_diag(&src_dir, "create cargo project directory", &e))?;

    // Serialize concurrent writers for this generated project.
    let lock_file = fs::File::create(project_dir.join(".lust-build.lock"))
        .map_err(|e| io_diag(&project_dir, "create build lock", &e))?;
    lock_file
        .lock()
        .map_err(|e| io_diag(&project_dir, "lock build directory", &e))?;

    // Inputs: manifest, entry source, module sources, seeded Cargo.lock.
    // The committed lust.lock's `cargo` section is the only lock seed — a
    // stale project-dir lock is removed so cargo never trusts unrelated
    // state.
    let root_name = rust.safe_root_file_name(if req.library || cdylib {
        "lib.rs"
    } else {
        "main.rs"
    });
    let cargo_toml = render_cargo_toml_inner(manifest, req.library, cdylib, root_name);
    write_if_changed(&project_dir.join("Cargo.toml"), cargo_toml.as_bytes())?;
    let root_rs = src_dir.join(root_name);
    if !rust_output_current(&src_dir, rust, root_name) {
        rust.write_to_root(&root_rs)
            .map_err(|e| io_diag(&root_rs, "write generated Rust", &e))?;
    }
    let seeded_lock = match crate::packages::read_lock(&manifest.root_dir)? {
        Some(lock) => lock.cargo,
        None => None,
    };
    match seeded_lock {
        Some(cargo_lock) => {
            write_if_changed(&project_dir.join("Cargo.lock"), cargo_lock.as_bytes())?;
        }
        None => {
            let stale = project_dir.join("Cargo.lock");
            if stale.exists() {
                fs::remove_file(&stale).map_err(|e| io_diag(&stale, "remove stale lock", &e))?;
            }
        }
    }

    // Cargo invocation.
    let mut cmd = Command::new("cargo");
    cmd.arg(if req.output.is_some() {
        "build"
    } else {
        "check"
    })
    .arg("--manifest-path")
    .arg(project_dir.join("Cargo.toml"))
    .arg("--message-format=json");
    // `--target` only when the caller named a target explicitly; host builds
    // must not inherit a manifest default.
    if let Some(triple) = req.target.and_then(TargetSpec::effective_triple) {
        cmd.arg("--target").arg(triple);
    }
    if req.release {
        cmd.arg("--release");
    }
    if req.locked {
        cmd.arg("--locked");
    }
    // Share one dependency cache across every generated project.
    let cargo_target = crate::backend::resolve_cache_dir(None).join("cargo-target");
    cmd.env("CARGO_TARGET_DIR", &cargo_target);
    let output = cmd.output().map_err(|error| {
        Diagnostic::error("LST6025", format!("failed to run cargo: {}", error), None)
            .help("cargo must be installed to build [crates] dependencies")
    })?;

    // Parse JSON messages; only the generated root's compiler output counts.
    let root_canonical = fs::canonicalize(&root_rs).unwrap_or_else(|_| root_rs.clone());
    let mut artifact: Option<CargoArtifact> = None;
    let mut rustc_values: Vec<Value> = Vec::new();
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let reason = value.get("reason").and_then(Value::as_str).unwrap_or("");
        let src_path = value
            .pointer("/target/src_path")
            .and_then(Value::as_str)
            .unwrap_or("");
        match reason {
            "compiler-artifact" if !src_path.is_empty() && same_path(src_path, &root_canonical) => {
                artifact = parse_artifact(&value);
            }
            "compiler-message"
                if !src_path.is_empty()
                    && same_path(src_path, &root_canonical)
                    && value.get("message").is_some() =>
            {
                rustc_values.push(value.get("message").cloned().unwrap_or(Value::Null));
            }
            _ => {}
        }
    }
    let mut diagnostics =
        crate::backend::diagnostics_from_rustc_json(rustc_values, rust, &root_canonical);
    if !output.status.success() && !diagnostics.iter().any(|d| d.severity == Severity::Error) {
        let stderr_tail = String::from_utf8_lossy(&output.stderr);
        let tail: String = stderr_tail
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        diagnostics.push(
            Diagnostic::error(
                "LST6025",
                format!("cargo {} failed for [crates] dependency graph", mode),
                None,
            )
            .help(if tail.is_empty() {
                "inspect the generated Cargo project under target/lust/cargo".to_owned()
            } else {
                format!("cargo stderr: {}", tail)
            }),
        );
    }

    if output.status.success()
        && let Some(destination) = req.output
    {
        let artifact_path = artifact
            .as_ref()
            .and_then(|a| pick_artifact(a, req.library, cdylib))
            .ok_or_else(|| {
                Diagnostic::error(
                    "LST6025",
                    format!("cargo {} produced no deliverable artifact", mode),
                    None,
                )
                .help("the generated crate may lack a bin/lib/cdylib target")
            })?;
        if let Some(parent) = destination.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| io_diag(parent, "create output directory", &e))?;
        }
        fs::copy(&artifact_path, destination).map_err(|e| {
            io_diag(
                &artifact_path,
                &format!("copy artifact to '{}'", destination.display()),
                &e,
            )
        })?;
    }

    // Capture the exact Cargo.lock while the writer lock is still held; a
    // successful build that produced none is anomalous and must not publish.
    let cargo_lock = fs::read_to_string(project_dir.join("Cargo.lock")).ok();
    if output.status.success() && req.output.is_some() && cargo_lock.is_none() {
        return Err(Diagnostic::error(
            "LST6025",
            format!("cargo {} succeeded but produced no Cargo.lock", mode),
            None,
        ));
    }

    Ok(CargoOutcome {
        root_rs,
        diagnostics,
        cargo_lock,
    })
}
