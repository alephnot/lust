//! Minimal `lust.toml` project manifest loader (zero external TOML dependency).
//!
//! Supported sections:
//! - `[package]`: `name`, `version`, `entry`
//! - `[build]`: `edition`, `release`, `rustc_version`
//! - `[dependencies]`: `alias = { path = "../other" }` (local Lust packages)
//! - `[extern]`: `alias = { rlib = "../target/release/libfoo.rlib" }` (Rust crates)

use crate::diagnostic::Diagnostic;
use crate::source::Span;
use crate::types::is_value_ident;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Manifest {
    pub path: PathBuf,
    pub root_dir: PathBuf,
    pub package: PackageConfig,
    pub build: BuildConfig,
    pub dependencies: Vec<Dependency>,
    pub extern_crates: Vec<ExternCrate>,
    pub crates: Vec<CrateDep>,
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
}

impl CrateDep {
    pub fn to_cargo_toml_value(&self, base_dir: &Path) -> String {
        let mut parts = Vec::new();
        if let Some(v) = &self.version {
            parts.push(format!("version = \"{}\"", v));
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
            parts.push(format!("path = \"{}\"", abs.display()));
        }
        if let Some(g) = &self.git {
            parts.push(format!("git = \"{}\"", g));
        }
        if let Some(t) = &self.tag {
            parts.push(format!("tag = \"{}\"", t));
        }
        if let Some(r) = &self.rev {
            parts.push(format!("rev = \"{}\"", r));
        }
        if !self.features.is_empty() {
            let feats = self
                .features
                .iter()
                .map(|f| format!("\"{}\"", f))
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("features = [{}]", feats));
        }
        format!("{{ {} }}", parts.join(", "))
    }

    pub fn to_lock_spec(&self) -> String {
        if let Some(v) = &self.version {
            format!("registry:{}", v)
        } else if let Some(g) = &self.git {
            format!(
                "git:{}#{}",
                g,
                self.rev
                    .as_deref()
                    .or(self.tag.as_deref())
                    .unwrap_or("HEAD")
            )
        } else if let Some(p) = &self.path {
            format!("path:{}", p.display())
        } else {
            "unspecified".to_owned()
        }
    }
}

#[derive(Clone, Debug)]
pub struct ExternCrate {
    pub name: String,
    pub path: PathBuf,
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
    let (manifest, mut diagnostics) = load_manifest(&manifest_path);
    let Some(manifest) = manifest else {
        return (target.to_path_buf(), None, diagnostics);
    };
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
    let mut offset = 0usize;

    let push_error = |diagnostics: &mut Vec<Diagnostic>, message: String, span: Span| {
        let mut diag = Diagnostic::error("LST6020", message, Some(span));
        diag.file = Some(path_str.clone());
        diagnostics.push(diag);
    };

    for raw_line in text.split_inclusive('\n') {
        let line_len = raw_line.len();
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let line_span = Span::new(offset, offset + line.len());
        offset += line_len;

        let stripped = strip_comment(line).trim();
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
                "package" | "build" | "dependencies" | "extern" | "crates"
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
                    "key '{}' must appear under [package], [build], [dependencies], or [extern]",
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
                    Ok(v) => manifest.package.version = Some(v),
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
                let dep_path = match parse_dependency_path(value) {
                    Ok(p) => root_dir.join(p),
                    Err(msg) => {
                        push_error(&mut diagnostics, msg, line_span);
                        continue;
                    }
                };
                match resolve_dependency_entry(key, &dep_path) {
                    Ok((dir, entry)) => manifest.dependencies.push(Dependency {
                        name: key.to_owned(),
                        dir,
                        entry,
                    }),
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
                let rlib_path = match parse_extern_path(value) {
                    Ok(p) => root_dir.join(p),
                    Err(msg) => {
                        push_error(&mut diagnostics, msg, line_span);
                        continue;
                    }
                };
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
            "crates" => {
                if !is_value_ident(key) || key.contains('-') {
                    push_error(
                        &mut diagnostics,
                        format!(
                            "invalid crate name '{}' (use lowercase ASCII Rust identifier)",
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
            _ => {}
        }
    }

    (Some(manifest), diagnostics)
}

fn resolve_dependency_entry(name: &str, dep_path: &Path) -> Result<(PathBuf, PathBuf), String> {
    if dep_path.is_file() {
        let dir = dep_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        return Ok((dir, dep_path.to_path_buf()));
    }
    if !dep_path.is_dir() {
        return Err(format!(
            "dependency '{}' path '{}' does not exist",
            name,
            dep_path.display()
        ));
    }
    let nested_manifest = dep_path.join("lust.toml");
    if nested_manifest.is_file() {
        let (manifest, diags) = load_manifest(&nested_manifest);
        if let Some(err) = diags.first() {
            return Err(format!(
                "invalid manifest for dependency '{}': {}",
                name, err.message
            ));
        }
        if let Some(manifest) = manifest
            && let Some(entry) = manifest.resolve_entry_path()
        {
            return Ok((dep_path.to_path_buf(), entry));
        }
    }
    let named = format!("{}.lust", name);
    for candidate in [
        "src/lib.lust",
        "lib.lust",
        named.as_str(),
        "src/main.lust",
        "main.lust",
    ] {
        let path = dep_path.join(candidate);
        if path.is_file() {
            return Ok((dep_path.to_path_buf(), path));
        }
    }
    Err(format!(
        "dependency '{}' at '{}' has no entry file (expected src/lib.lust, lib.lust, {}, or lust.toml entry)",
        name,
        dep_path.display(),
        named
    ))
}

fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
        } else if ch == '#' {
            return &line[..idx];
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

fn parse_extern_path(raw: &str) -> Result<String, String> {
    if raw.starts_with('"') {
        return parse_toml_string(raw);
    }
    let body = raw
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or_else(|| {
            format!(
                "expected extern rlib path string or inline table {{ rlib = \"...\" }}, found '{}'",
                raw
            )
        })?
        .trim();
    let mut rlib_value = None;
    for part in body.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((k, v)) = part.split_once('=') else {
            return Err(format!("malformed extern entry '{}'", part));
        };
        match k.trim() {
            "rlib" => rlib_value = Some(parse_toml_string(v.trim())?),
            other => {
                return Err(format!(
                    "unsupported extern attribute '{}' (only 'rlib' is supported)",
                    other
                ));
            }
        }
    }
    rlib_value.ok_or_else(|| "extern entry table must contain 'rlib = \"...\"'".to_owned())
}

fn parse_dependency_path(raw: &str) -> Result<String, String> {
    if raw.starts_with('"') {
        return parse_toml_string(raw);
    }
    let body = raw
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or_else(|| {
            format!(
                "expected dependency path string or inline table {{ path = \"...\" }}, found '{}'",
                raw
            )
        })?
        .trim();
    let mut path_value = None;
    for part in body.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((k, v)) = part.split_once('=') else {
            return Err(format!("malformed dependency entry '{}'", part));
        };
        match k.trim() {
            "path" => path_value = Some(parse_toml_string(v.trim())?),
            other => {
                return Err(format!(
                    "unsupported dependency attribute '{}' (only 'path' is supported)",
                    other
                ));
            }
        }
    }
    path_value.ok_or_else(|| "dependency table must include a 'path' string".to_owned())
}

fn parse_crate_dep(name: &str, raw: &str) -> Result<CrateDep, String> {
    if raw.starts_with('"') {
        let version = parse_toml_string(raw)?;
        return Ok(CrateDep {
            name: name.to_owned(),
            version: Some(version),
            path: None,
            git: None,
            tag: None,
            rev: None,
            features: Vec::new(),
        });
    }
    let body = raw
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or_else(|| {
            format!(
                "expected version string or inline table {{ version = \"...\", features = [...] }}, found '{}'",
                raw
            )
        })?
        .trim();
    let mut dep = CrateDep {
        name: name.to_owned(),
        version: None,
        path: None,
        git: None,
        tag: None,
        rev: None,
        features: Vec::new(),
    };
    let mut i = 0usize;
    let bytes = body.as_bytes();
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(format!("malformed [crates] entry for '{}'", name));
        }
        let key = body[key_start..i].trim();
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val_start = i;
        let mut depth = 0usize;
        let mut in_str = false;
        let mut esc = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if esc {
                    esc = false;
                } else if b == b'\\' {
                    esc = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else if b == b'"' {
                in_str = true;
            } else if b == b'[' {
                depth += 1;
            } else if b == b']' {
                depth = depth.saturating_sub(1);
            } else if b == b',' && depth == 0 {
                break;
            }
            i += 1;
        }
        let val = body[val_start..i].trim();
        match key {
            "version" => dep.version = Some(parse_toml_string(val)?),
            "path" => dep.path = Some(PathBuf::from(parse_toml_string(val)?)),
            "git" => dep.git = Some(parse_toml_string(val)?),
            "tag" => dep.tag = Some(parse_toml_string(val)?),
            "rev" => dep.rev = Some(parse_toml_string(val)?),
            "features" => {
                let inner = val
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .ok_or_else(|| "features must be a string array [...]".to_owned())?;
                for feat in inner.split(',') {
                    let feat = feat.trim();
                    if !feat.is_empty() {
                        dep.features.push(parse_toml_string(feat)?);
                    }
                }
            }
            other => return Err(format!("unsupported [crates] attribute '{}'", other)),
        }
    }
    if dep.version.is_none() && dep.path.is_none() && dep.git.is_none() {
        return Err(format!(
            "[crates] entry '{}' must specify version, path, or git",
            name
        ));
    }
    Ok(dep)
}
