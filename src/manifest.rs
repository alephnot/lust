//! Minimal `lust.toml` project manifest loader.
//!
//! Supported sections:
//! - `[package]`: `name`, `version`, `entry`
//! - `[build]`: `edition`, `release`, `rustc_version`, `target`
//! - `[dependencies]`: Lust packages — `alias = "../path"` (bare path),
//!   `alias = { path = "../path", version = "~1" }`,
//!   `alias = { registry = "../registry", version = "^1" }`, or
//!   `alias = { git = "../repo", rev|tag = "...", version = "1" }`
//! - `[extern]`: `alias = { rlib = "../target/release/libfoo.rlib" }` (Rust crates)
//! - `[crates]`: Rust crates resolved through Cargo — `name = "1"` or an
//!   inline table with `version`/`path`/`git`/`tag`/`rev`/`features`/`default-features`
//! - `[web]`: browser bundle extras — `scripts = ["src/host.js"]` loaded
//!   before `loader.js`, and `assets = ["assets/audio.wav"]` copied verbatim
//!   into `lust build --web` output for async fetch/decoding
//! - `[workspace]`: multi-package roots — `members = ["app", "corelib"]`,
//!   consumed by workspace-aware check/tree/outdated/audit commands
//!
//! Dependency *entries* are parsed here; versioned graph resolution,
//! registries, git checkouts, and `lust.lock` live in `crate::packages`.

use crate::diagnostic::Diagnostic;
use crate::source::Span;
use crate::types::is_value_ident;
use semver::{Version, VersionReq};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Manifest {
    pub path: PathBuf,
    pub root_dir: PathBuf,
    pub package: PackageConfig,
    pub build: BuildConfig,
    /// Raw `[dependencies]` specs in declaration order. Resolved package
    /// entries land in `dependencies` via `crate::packages::resolve`.
    pub dep_specs: Vec<DependencySpec>,
    pub dependencies: Vec<Dependency>,
    pub extern_crates: Vec<ExternCrate>,
    pub crates: Vec<CrateDep>,
    /// Browser bundle extras (`[web]`).
    pub web: WebConfig,
    /// Multi-package workspace member directories (`[workspace] members = [...]`).
    pub workspace_members: Vec<PathBuf>,
    /// Resolved package graph lock produced by `crate::packages::resolve`;
    /// `Some` only when the graph contains versioned (lockable) packages.
    pub package_lock: Option<crate::packages::PackageLock>,
}

/// A parsed `[dependencies]` entry: the alias (module name), where the
/// package comes from, and an optional semver requirement.
#[derive(Clone, Debug)]
pub struct DependencySpec {
    pub name: String,
    pub source: DepSource,
    pub req: Option<VersionReq>,
}

#[derive(Clone, Debug)]
pub enum DepSource {
    /// Local directory (or standalone `.lust` file) relative to the
    /// declaring manifest. Unversioned when `req` is `None`.
    Path(PathBuf),
    /// Local directory registry: `<registry>/<name>/<semver-version>/`.
    Registry(PathBuf),
    /// Git repository — local path or `https://` URL.
    Git {
        location: String,
        reference: GitReference,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitReference {
    Head,
    Rev(String),
    Tag(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrateDep {
    pub name: String,
    pub version: Option<String>,
    pub path: Option<PathBuf>,
    pub git: Option<String>,
    pub tag: Option<String>,
    pub rev: Option<String>,
    pub features: Vec<String>,
    /// Whether this dependency edge enables Cargo default features. Merged
    /// graphs OR this flag across edges, matching Cargo feature unification.
    pub default_features: bool,
}

/// Escape a string for embedding in a TOML basic string (used for generated
/// `Cargo.toml` values).
pub(crate) fn toml_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn toml_string(value: &str) -> String {
    format!("\"{}\"", toml_escape(value))
}

impl CrateDep {
    pub fn to_cargo_toml_value(&self, base_dir: &Path) -> String {
        let mut parts = Vec::new();
        if let Some(v) = &self.version {
            parts.push(format!("version = {}", toml_string(v)));
        }
        if let Some(p) = &self.path {
            let abs = if p.is_absolute() {
                p.clone()
            } else {
                base_dir
                    .join(p)
                    .canonicalize()
                    .unwrap_or_else(|_| base_dir.join(p))
            };
            parts.push(format!(
                "path = {}",
                toml_string(&abs.display().to_string())
            ));
        }
        if let Some(g) = &self.git {
            parts.push(format!("git = {}", toml_string(g)));
        }
        if let Some(t) = &self.tag {
            parts.push(format!("tag = {}", toml_string(t)));
        }
        if let Some(r) = &self.rev {
            parts.push(format!("rev = {}", toml_string(r)));
        }
        if !self.default_features {
            parts.push("default-features = false".to_owned());
        }
        if !self.features.is_empty() {
            let feats = self
                .features
                .iter()
                .map(|f| toml_string(f))
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("features = [{}]", feats));
        }
        format!("{{ {} }}", parts.join(", "))
    }
}

#[derive(Clone, Debug)]
pub struct ExternCrate {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Default)]
pub struct WebConfig {
    /// JavaScript modules copied into a `--web` bundle and loaded before
    /// the generated loader. Paths are relative to the package root.
    pub scripts: Vec<PathBuf>,
    /// Static assets copied under the same package-relative paths in a
    /// `--web` bundle, making them fetchable by browser game code.
    pub assets: Vec<PathBuf>,
    /// Optional raw `.wasm` byte ceiling enforced by `lust build --web --verify-budgets`.
    pub max_wasm_bytes: Option<u64>,
    /// Optional Brotli-compressed `.wasm.br` byte ceiling enforced by `lust build --web --verify-budgets`.
    pub max_wasm_br_bytes: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct PackageConfig {
    pub name: Option<String>,
    pub version: Option<String>,
    pub entry: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct BuildConfig {
    pub edition: String,
    pub release: bool,
    pub rustc_version: Option<String>,
    pub target: Option<String>,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            edition: "2024".to_owned(),
            release: false,
            rustc_version: None,
            target: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Dependency {
    pub name: String,
    pub dir: PathBuf,
    pub entry: PathBuf,
}

impl Manifest {
    pub fn resolve_entry_path(&self) -> Option<PathBuf> {
        if let Some(entry) = &self.package.entry {
            return Some(self.root_dir.join(entry));
        }
        for candidate in ["src/main.lust", "main.lust", "src/lib.lust", "lib.lust"] {
            let path = self.root_dir.join(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
        None
    }

    pub fn dependency(&self, name: &str) -> Option<&Dependency> {
        self.dependencies.iter().find(|dep| dep.name == name)
    }

    /// Check the optional `build.rustc_version` pin against the active `rustc`.
    pub fn check_rustc_version(&self, active_version: &str) -> Option<Diagnostic> {
        let required = self.build.rustc_version.as_deref()?;
        if active_version.contains(required) {
            return None;
        }
        let mut diagnostic = Diagnostic::error(
            "LST6021",
            format!(
                "active rustc '{}' does not match manifest rustc_version '{}'",
                active_version, required
            ),
            None,
        )
        .help("switch toolchains or update [build].rustc_version in lust.toml");
        diagnostic.file = Some(self.path.display().to_string());
        Some(diagnostic)
    }
}

/// Locate `lust.toml` for a CLI target:
/// - if `target` is a directory, look for `target/lust.toml`
/// - if `target` is named `lust.toml`, use it directly
/// - otherwise walk parent directories from `target` looking for `lust.toml`
pub fn find_manifest(target: &Path) -> Option<PathBuf> {
    if target.is_dir() {
        let candidate = target.join("lust.toml");
        return candidate.is_file().then_some(candidate);
    }
    if target.file_name().and_then(|n| n.to_str()) == Some("lust.toml") {
        return Some(target.to_path_buf());
    }
    let mut dir = target.parent();
    while let Some(current) = dir {
        if current.as_os_str().is_empty() {
            let candidate = Path::new("lust.toml");
            if candidate.is_file() {
                return Some(candidate.to_path_buf());
            }
            break;
        }
        let candidate = current.join("lust.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        dir = current.parent();
    }
    None
}

/// Resolve a CLI target (`.lust` file, `lust.toml`, or project directory) into
/// the root `.lust` file path plus optional parsed manifest and diagnostics.
pub fn resolve_entry(target: &Path) -> (PathBuf, Option<Manifest>, Vec<Diagnostic>) {
    let target_is_manifest =
        target.is_dir() || target.file_name().and_then(|n| n.to_str()) == Some("lust.toml");
    let Some(manifest_path) = find_manifest(target) else {
        return (target.to_path_buf(), None, Vec::new());
    };
    let (mut manifest_opt, mut diagnostics) = load_manifest(&manifest_path);
    let Some(manifest) = manifest_opt.as_mut() else {
        return (target.to_path_buf(), None, diagnostics);
    };
    // Resolve the `[dependencies]` package graph (paths, registries, git
    // checkouts, transitive deps, and the committed `lust.lock`) so module
    // loading sees the merged canonical namespace. Resolution never publishes
    // the lock — only a successful build does that.
    diagnostics.extend(crate::packages::resolve(manifest));
    let manifest = manifest_opt.expect("manifest checked above");
    if target_is_manifest {
        match manifest.resolve_entry_path() {
            Some(entry) => (entry, Some(manifest), diagnostics),
            None => {
                let mut diag = Diagnostic::error(
                    "LST6020",
                    format!(
                        "manifest '{}' specifies no entry and none of src/main.lust, main.lust, src/lib.lust, lib.lust exist",
                        manifest_path.display()
                    ),
                    None,
                )
                .help("set entry = \"path/to/main.lust\" under [package] in lust.toml");
                diag.file = Some(manifest_path.display().to_string());
                diagnostics.push(diag);
                (target.to_path_buf(), Some(manifest), diagnostics)
            }
        }
    } else {
        (target.to_path_buf(), Some(manifest), diagnostics)
    }
}

pub fn load_manifest(path: &Path) -> (Option<Manifest>, Vec<Diagnostic>) {
    let path_str = path.display().to_string();
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            let mut diag = Diagnostic::error(
                "LST6020",
                format!("failed to read manifest '{}': {}", path_str, error),
                None,
            );
            diag.file = Some(path_str);
            return (None, vec![diag]);
        }
    };
    let root_dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut manifest = Manifest {
        path: path.to_path_buf(),
        root_dir: root_dir.clone(),
        ..Manifest::default()
    };
    let mut diagnostics = Vec::new();
    let mut seen_keys: HashSet<(String, String)> = HashSet::new();
    let mut section = String::new();

    let push_error = |diagnostics: &mut Vec<Diagnostic>, message: String, span: Span| {
        let mut diag = Diagnostic::error("LST6020", message, Some(span));
        diag.file = Some(path_str.clone());
        diagnostics.push(diag);
    };

    for (line, line_span) in logical_manifest_lines(&text) {
        let stripped = strip_comment(&line).trim();
        if stripped.is_empty() {
            continue;
        }
        if let Some(rest) = stripped.strip_prefix('[') {
            let Some(name) = rest.strip_suffix(']').map(str::trim) else {
                push_error(
                    &mut diagnostics,
                    format!("malformed section header '{}'", stripped),
                    line_span,
                );
                continue;
            };
            if !matches!(
                name,
                "package" | "build" | "dependencies" | "extern" | "crates" | "web" | "workspace"
            ) {
                push_error(
                    &mut diagnostics,
                    format!("unknown manifest section '[{}]'", name),
                    line_span,
                );
                section.clear();
                continue;
            }
            section = name.to_owned();
            continue;
        }
        let Some((raw_key, raw_value)) = stripped.split_once('=') else {
            push_error(
                &mut diagnostics,
                format!("expected key = value in lust.toml, found '{}'", stripped),
                line_span,
            );
            continue;
        };
        let key = raw_key.trim();
        let value = raw_value.trim();
        if key.is_empty() {
            push_error(
                &mut diagnostics,
                "manifest key must not be empty".to_owned(),
                line_span,
            );
            continue;
        }
        if section.is_empty() {
            push_error(
                &mut diagnostics,
                format!(
                    "key '{}' must appear under [package], [build], [dependencies], [extern], [crates], or [web]",
                    key
                ),
                line_span,
            );
            continue;
        }
        if !seen_keys.insert((section.clone(), key.to_owned())) {
            push_error(
                &mut diagnostics,
                format!("duplicate key '{}' in [{}]", key, section),
                line_span,
            );
            continue;
        }

        match section.as_str() {
            "package" => match key {
                "name" => match parse_toml_string(value) {
                    Ok(v) if is_safe_package_name(&v) => manifest.package.name = Some(v),
                    Ok(v) => push_error(
                        &mut diagnostics,
                        format!(
                            "invalid package name '{}' (must not be empty, start with '.', or contain path separators)",
                            v
                        ),
                        line_span,
                    ),
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                },
                "version" => match parse_toml_string(value) {
                    Ok(v) => match Version::parse(&v) {
                        Ok(_) => manifest.package.version = Some(v),
                        Err(error) => push_error(
                            &mut diagnostics,
                            format!("invalid package version '{}': {}", v, error),
                            line_span,
                        ),
                    },
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                },
                "entry" => match parse_toml_string(value) {
                    Ok(v) => {
                        let entry = PathBuf::from(&v);
                        if entry.is_absolute()
                            || entry
                                .components()
                                .any(|c| matches!(c, std::path::Component::ParentDir))
                        {
                            push_error(
                                &mut diagnostics,
                                format!(
                                    "package entry '{}' must be a relative path without '..'",
                                    v
                                ),
                                line_span,
                            );
                        } else {
                            manifest.package.entry = Some(entry);
                        }
                    }
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                },
                other => push_error(
                    &mut diagnostics,
                    format!("unknown key '{}' in [package]", other),
                    line_span,
                ),
            },
            "build" => match key {
                "edition" => match parse_toml_string(value) {
                    Ok(v) => match v.as_str() {
                        "2015" | "2018" | "2021" | "2024" => manifest.build.edition = v,
                        _ => push_error(
                            &mut diagnostics,
                            format!("unsupported Rust edition '{}' in [build]", v),
                            line_span,
                        ),
                    },
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                },
                "release" => match value {
                    "true" => manifest.build.release = true,
                    "false" => manifest.build.release = false,
                    _ => push_error(
                        &mut diagnostics,
                        format!("expected boolean for [build].release, found '{}'", value),
                        line_span,
                    ),
                },
                "rustc_version" => match parse_toml_string(value) {
                    Ok(v) => manifest.build.rustc_version = Some(v),
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                },
                "target" => match parse_toml_string(value) {
                    Ok(v) => match crate::target::TargetSpec::from_triple(&v) {
                        Ok(_) => manifest.build.target = Some(v),
                        Err(err) => push_error(&mut diagnostics, err.message, line_span),
                    },
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                },
                other => push_error(
                    &mut diagnostics,
                    format!("unknown key '{}' in [build]", other),
                    line_span,
                ),
            },
            "dependencies" => {
                if !is_value_ident(key) {
                    push_error(
                        &mut diagnostics,
                        format!("invalid dependency name '{}'", key),
                        line_span,
                    );
                    continue;
                }
                match parse_dependency_spec(key, value) {
                    Ok(spec) => manifest.dep_specs.push(spec),
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                }
            }
            "extern" => {
                if !is_value_ident(key) || key.contains('-') {
                    push_error(
                        &mut diagnostics,
                        format!(
                            "invalid extern crate name '{}' (use lowercase ASCII Rust crate identifier)",
                            key
                        ),
                        line_span,
                    );
                    continue;
                }
                match parse_extern_spec(value) {
                    Ok(path) => {
                        let rlib_path = root_dir.join(path);
                        if !rlib_path.is_file() {
                            push_error(
                                &mut diagnostics,
                                format!(
                                    "extern crate '{}' artifact '{}' does not exist",
                                    key,
                                    rlib_path.display()
                                ),
                                line_span,
                            );
                            continue;
                        }
                        manifest.extern_crates.push(ExternCrate {
                            name: key.to_owned(),
                            path: rlib_path,
                        });
                    }
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                }
            }
            "crates" => {
                if !is_crate_dep_name(key) {
                    push_error(
                        &mut diagnostics,
                        format!(
                            "invalid crate name '{}' (use an ASCII Rust crate name such as wasm-bindgen)",
                            key
                        ),
                        line_span,
                    );
                    continue;
                }
                match parse_crate_dep(key, value) {
                    Ok(dep) => manifest.crates.push(dep),
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                }
            }
            "web" => match key {
                "scripts" => match parse_web_paths(value, "scripts", true) {
                    Ok(scripts) => manifest.web.scripts = scripts,
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                },
                "assets" => match parse_web_paths(value, "assets", false) {
                    Ok(assets) => manifest.web.assets = assets,
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                },
                "max_wasm_bytes" => match value.trim().parse::<u64>() {
                    Ok(n) if n > 0 => manifest.web.max_wasm_bytes = Some(n),
                    _ => push_error(
                        &mut diagnostics,
                        format!("[web].max_wasm_bytes must be a positive integer, got '{value}'"),
                        line_span,
                    ),
                },
                "max_wasm_br_bytes" => match value.trim().parse::<u64>() {
                    Ok(n) if n > 0 => manifest.web.max_wasm_br_bytes = Some(n),
                    _ => push_error(
                        &mut diagnostics,
                        format!(
                            "[web].max_wasm_br_bytes must be a positive integer, got '{value}'"
                        ),
                        line_span,
                    ),
                },
                other => push_error(
                    &mut diagnostics,
                    format!("unknown key '{}' in [web]", other),
                    line_span,
                ),
            },
            "workspace" => match key {
                "members" => match parse_web_paths(value, "members", false) {
                    Ok(members) => manifest.workspace_members = members,
                    Err(msg) => push_error(&mut diagnostics, msg, line_span),
                },
                other => push_error(
                    &mut diagnostics,
                    format!("unknown key '{}' in [workspace]", other),
                    line_span,
                ),
            },
            _ => {}
        }
    }

    if !manifest.extern_crates.is_empty() && !manifest.crates.is_empty() {
        let mut diag = Diagnostic::error(
            "LST6020",
            "[extern] and [crates] cannot be combined in one manifest: [extern] passes prebuilt rlibs to rustc while [crates] builds a Cargo graph",
            None,
        )
        .help("use [crates] for registry/git/path Rust dependencies, or [extern] for a single prebuilt .rlib");
        diag.file = Some(path_str.clone());
        diagnostics.push(diag);
    }

    (Some(manifest), diagnostics)
}

/// Parse one `[dependencies]` value: a bare quoted path (legacy form) or an
/// inline table `{ path|registry|git = ..., version|rev|tag = ... }`.
fn parse_dependency_spec(name: &str, raw: &str) -> Result<DependencySpec, String> {
    if raw.starts_with('"') {
        let path = parse_toml_string(raw)?;
        return Ok(DependencySpec {
            name: name.to_owned(),
            source: DepSource::Path(PathBuf::from(path)),
            req: None,
        });
    }
    let table = parse_inline_table::<LustDepTable>(raw)
        .map_err(|error| format!("invalid [dependencies] entry for '{}': {}", name, error))?;
    let sources = [
        table.path.is_some(),
        table.registry.is_some(),
        table.git.is_some(),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();
    if sources != 1 {
        return Err(format!(
            "[dependencies] entry '{}' must specify exactly one of 'path', 'registry', or 'git'",
            name
        ));
    }
    if table.git.is_none() && (table.rev.is_some() || table.tag.is_some()) {
        return Err(format!(
            "[dependencies] entry '{}': 'rev'/'tag' are only valid with a 'git' source",
            name
        ));
    }
    if table.git.is_some() && table.rev.is_some() && table.tag.is_some() {
        return Err(format!(
            "[dependencies] entry '{}': specify at most one of 'rev' or 'tag'",
            name
        ));
    }
    let req = match &table.version {
        Some(raw_req) => {
            let parsed = VersionReq::parse(raw_req).map_err(|error| {
                format!(
                    "[dependencies] entry '{}': invalid version requirement '{}': {}",
                    name, raw_req, error
                )
            })?;
            Some(parsed)
        }
        None => None,
    };
    if table.registry.is_some() && req.is_none() {
        return Err(format!(
            "[dependencies] entry '{}': 'registry' sources require a 'version' requirement",
            name
        ));
    }
    let source = if let Some(path) = table.path {
        DepSource::Path(PathBuf::from(path))
    } else if let Some(registry) = table.registry {
        DepSource::Registry(PathBuf::from(registry))
    } else {
        let git = table.git.expect("exactly one source validated above");
        validate_git_location(&git)
            .map_err(|error| format!("[dependencies] entry '{}': {}", name, error))?;
        let reference = if let Some(rev) = table.rev {
            validate_git_ref("rev", &rev)
                .map_err(|error| format!("[dependencies] entry '{}': {}", name, error))?;
            GitReference::Rev(rev)
        } else if let Some(tag) = table.tag {
            validate_git_ref("tag", &tag)
                .map_err(|error| format!("[dependencies] entry '{}': {}", name, error))?;
            GitReference::Tag(tag)
        } else {
            GitReference::Head
        };
        DepSource::Git {
            location: git,
            reference,
        }
    };
    Ok(DependencySpec {
        name: name.to_owned(),
        source,
        req,
    })
}

/// Git dependency locations are local paths (resolved against the declaring
/// manifest) or `https://` URLs; every other scheme is rejected up front.
fn validate_git_location(location: &str) -> Result<(), String> {
    if location.is_empty() || location.starts_with('-') || location.chars().any(char::is_control) {
        return Err(format!("invalid git location '{}'", location));
    }
    if location.starts_with("https://") {
        return Ok(());
    }
    if location.contains("://") || location.starts_with("git@") || location.starts_with("ssh:") {
        return Err(format!(
            "unsupported git location '{}' (use a local path or an https:// URL)",
            location
        ));
    }
    Ok(())
}

/// `rev`/`tag` values are passed to `git` as plain arguments (never through a
/// shell), so the only hard requirements are non-empty, no leading `-` (which
/// git would parse as an option), and no whitespace/control characters. Git
/// itself remains the authority on refname validity.
fn validate_git_ref(kind: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("git {} must not be empty", kind));
    }
    if value.starts_with('-') {
        return Err(format!("git {} '{}' must not start with '-'", kind, value));
    }
    if value
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(format!(
            "git {} '{}' must not contain whitespace or control characters",
            kind, value
        ));
    }
    Ok(())
}

/// Deserialize a `{ ... }` inline-table manifest value through `toml`, so
/// unknown keys, duplicate keys, and malformed values are rejected by a real
/// TOML parser instead of ad-hoc splitting.
fn parse_inline_table<T: for<'de> Deserialize<'de>>(raw: &str) -> Result<T, String> {
    let document = format!("entry = {}", raw);
    #[derive(Deserialize)]
    struct Wrapper<T> {
        entry: T,
    }
    toml::from_str::<Wrapper<T>>(&document)
        .map(|wrapper| wrapper.entry)
        .map_err(|error| error.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LustDepTable {
    path: Option<String>,
    registry: Option<String>,
    git: Option<String>,
    version: Option<String>,
    rev: Option<String>,
    tag: Option<String>,
}

/// Net `[`/`{` depth of `text` outside TOML basic (`"..."`) and literal
/// (`'...'`) strings. Manifest values are already comment-stripped, so `#`
/// only survives inside quoted strings where it is inert. A positive result
/// means the value continues onto following lines.
fn toml_value_depth(text: &str) -> i32 {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in text.chars() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if ch == '\\' => escaped = true,
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                _ => {}
            },
        }
    }
    depth
}

/// Join physical lines into logical manifest entries so multiline TOML
/// arrays (and inline tables) parse as one `key = value`. Comments are
/// stripped per physical line before joining — a `#` inside an array must
/// not truncate the value the way a single-line `strip_comment` would.
/// Returns `(comment-stripped text, byte span covering all joined lines)`;
/// single-line entries keep their exact previous span.
fn logical_manifest_lines(text: &str) -> Vec<(String, Span)> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    let mut iter = text.split_inclusive('\n');
    while let Some(raw) = iter.next() {
        let start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\r', '\n']);
        let stripped = strip_comment(line).trim();
        if stripped.is_empty() {
            continue;
        }
        // Only `key = <unclosed [ or {>` opens a continuation; section
        // headers, malformed lines, and balanced values stay single-line so
        // their existing diagnostics still fire at the same span.
        let value_start = stripped.find('=').map(|idx| idx + 1);
        let opens_value = value_start.is_some_and(|idx| {
            !stripped.starts_with('[') && toml_value_depth(&stripped[idx..]) > 0
        });
        if !opens_value {
            out.push((stripped.to_owned(), Span::new(start, start + line.len())));
            continue;
        }
        let mut joined = stripped.to_owned();
        let mut end = start + line.len();
        while toml_value_depth(&joined[joined.find('=').map(|i| i + 1).unwrap_or(0)..]) > 0 {
            let Some(next) = iter.next() else {
                break;
            };
            let next_line = next.trim_end_matches(['\r', '\n']);
            end = offset + next_line.len();
            offset += next.len();
            joined.push('\n');
            joined.push_str(strip_comment(next_line).trim_end());
        }
        out.push((joined, Span::new(start, end)));
    }
    out
}

/// Parse a `[web]` string-array path list. Bundle paths are deliberately
/// conservative: package-relative, no parent traversal, stable ASCII
/// characters, and no duplicates. Scripts additionally require `.js`/`.mjs`.
/// Entries are copied under the same relative path in the web bundle so
/// module-relative imports and fetch URLs keep working.
fn parse_web_paths(raw: &str, key: &str, scripts_only: bool) -> Result<Vec<PathBuf>, String> {
    let document = format!("items = {}", raw);
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Wrapper {
        items: Vec<String>,
    }
    let wrapper = toml::from_str::<Wrapper>(&document)
        .map_err(|error| format!("invalid [web].{} array: {}", key, error))?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in wrapper.items {
        let path = PathBuf::from(&item);
        let valid_shape = !item.is_empty()
            && !item.ends_with('/')
            && !item.contains("//")
            && !path.is_absolute()
            && path
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
            && item
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/'))
            && (!scripts_only || item.ends_with(".js") || item.ends_with(".mjs"));
        if !valid_shape {
            let requirement = if scripts_only {
                "use a package-relative .js/.mjs path without '..' or special characters"
            } else {
                "use a package-relative asset path without '..' or special characters"
            };
            return Err(format!("invalid [web] entry '{}' ({})", item, requirement));
        }
        if !seen.insert(item.to_ascii_lowercase()) {
            return Err(format!("duplicate [web] entry '{}'", item));
        }
        out.push(path);
    }
    Ok(out)
}

/// Parse `[extern]` values: a bare quoted `.rlib` path or `{ rlib = "..." }`.
fn parse_extern_spec(raw: &str) -> Result<String, String> {
    if raw.starts_with('"') {
        return parse_toml_string(raw);
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ExternTable {
        rlib: String,
    }
    parse_inline_table::<ExternTable>(raw)
        .map(|table| table.rlib)
        .map_err(|error| {
            format!(
                "expected extern rlib path string or inline table {{ rlib = \"...\" }}: {}",
                error
            )
        })
}

fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if ch == '\\' => escaped = true,
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if matches!(ch, '"' | '\'') => quote = Some(ch),
            None if ch == '#' => return &line[..idx],
            None => {}
        }
    }
    line
}

fn parse_toml_string(raw: &str) -> Result<String, String> {
    let inner = raw
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or_else(|| format!("expected double-quoted string, found '{}'", raw))?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => return Err(format!("unsupported escape '\\{}' in string", other)),
                None => return Err("unterminated escape in string".to_owned()),
            }
        } else if ch == '"' {
            return Err(format!("unexpected quote in string '{}'", raw));
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

pub fn is_safe_package_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && name != ".."
        && name != "."
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

/// Cargo crate names may contain hyphens (`wasm-bindgen`, `web-sys`) — Cargo
/// maps them to underscored Rust crate names automatically. The first
/// character must be ASCII alphabetic.
fn is_crate_dep_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn parse_crate_dep(name: &str, raw: &str) -> Result<CrateDep, String> {
    if raw.starts_with('"') {
        let version = parse_toml_string(raw)?;
        validate_version_req(name, &version)?;
        return Ok(CrateDep {
            name: name.to_owned(),
            version: Some(version),
            path: None,
            git: None,
            tag: None,
            rev: None,
            features: Vec::new(),
            default_features: true,
        });
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct CrateDepTable {
        version: Option<String>,
        path: Option<String>,
        git: Option<String>,
        tag: Option<String>,
        rev: Option<String>,
        features: Option<Vec<String>>,
        #[serde(rename = "default-features")]
        default_features: Option<bool>,
    }
    let table = parse_inline_table::<CrateDepTable>(raw)
        .map_err(|error| format!("invalid [crates] entry for '{}': {}", name, error))?;
    let sources = [
        table.version.is_some(),
        table.path.is_some(),
        table.git.is_some(),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();
    if sources == 0 {
        return Err(format!(
            "[crates] entry '{}' must specify version, path, or git",
            name
        ));
    }
    if table.path.is_some() && table.git.is_some() {
        return Err(format!(
            "[crates] entry '{}': 'path' and 'git' are ambiguous; specify exactly one",
            name
        ));
    }
    if table.git.is_none() && (table.rev.is_some() || table.tag.is_some()) {
        return Err(format!(
            "[crates] entry '{}': 'rev'/'tag' are only valid with a 'git' source",
            name
        ));
    }
    if table.git.is_some() && table.rev.is_some() && table.tag.is_some() {
        return Err(format!(
            "[crates] entry '{}': specify at most one of 'rev' or 'tag'",
            name
        ));
    }
    if let Some(version) = &table.version {
        validate_version_req(name, version)?;
    }
    if let Some(git) = &table.git
        && (git.is_empty() || git.starts_with('-') || git.chars().any(char::is_control))
    {
        return Err(format!(
            "[crates] entry '{}': invalid git location '{}'",
            name, git
        ));
    }
    if let Some(tag) = &table.tag {
        validate_git_ref("tag", tag)
            .map_err(|error| format!("[crates] entry '{}': {}", name, error))?;
    }
    if let Some(rev) = &table.rev {
        validate_git_ref("rev", rev)
            .map_err(|error| format!("[crates] entry '{}': {}", name, error))?;
    }
    Ok(CrateDep {
        name: name.to_owned(),
        version: table.version,
        path: table.path.map(PathBuf::from),
        git: table.git,
        tag: table.tag,
        rev: table.rev,
        features: table.features.unwrap_or_default(),
        default_features: table.default_features.unwrap_or(true),
    })
}

fn validate_version_req(name: &str, raw: &str) -> Result<(), String> {
    VersionReq::parse(raw).map(|_| ()).map_err(|error| {
        format!(
            "[crates] entry '{}': invalid version requirement '{}': {}",
            name, raw, error
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn toml_helpers_handle_literal_strings_and_multiline_arrays() {
        assert_eq!(strip_comment("a = 'foo#bar' # trail"), "a = 'foo#bar' ");
        assert_eq!(
            strip_comment(r##"a = "x\"#y" # trail"##),
            r##"a = "x\"#y" "##
        );
        assert_eq!(toml_value_depth("['a[b', 'c\\']"), 0);
        assert_eq!(toml_value_depth("['a[b',"), 1);

        let manifest = "assets = [\n  'a#1.png', # inline comment\n  \"b[2].png\",\n]\n";
        let lines = logical_manifest_lines(manifest);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].0.contains("'a#1.png'"));
        assert!(lines[0].0.contains("\"b[2].png\""));
        assert!(!lines[0].0.contains("inline comment"));
    }

    #[test]
    fn web_budget_keys_parse_and_reject_zero() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lust.toml");
        fs::write(
            &path,
            "[package]\nname = \"g\"\n[web]\nmax_wasm_bytes = 500000\nmax_wasm_br_bytes = 120000\n",
        )
        .unwrap();
        let (manifest, diags) = load_manifest(&path);
        assert!(diags.is_empty(), "{diags:?}");
        let m = manifest.unwrap();
        assert_eq!(m.web.max_wasm_bytes, Some(500_000));
        assert_eq!(m.web.max_wasm_br_bytes, Some(120_000));

        fs::write(
            &path,
            "[package]\nname = \"g\"\n[web]\nmax_wasm_bytes = 0\n",
        )
        .unwrap();
        let (_, diags) = load_manifest(&path);
        assert!(!diags.is_empty(), "expected error for zero budget");
    }
}
