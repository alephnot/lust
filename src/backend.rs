use crate::codegen::RustOutput;
use crate::diagnostic::{Diagnostic, FixSafety, Severity, TextEdit, fix};
use crate::ident::rust_value_ident;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::{Command, Output};

#[derive(Debug)]
pub struct RustcResult {
    pub success: bool,
    pub diagnostics: Vec<Diagnostic>,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Serialize, Deserialize)]
struct CachedCheckResult {
    success: bool,
    diagnostics: Vec<Diagnostic>,
}

pub(crate) fn rustc_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        Command::new("rustc")
            .arg("--version")
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .unwrap_or_default()
    })
}

fn file_sha256(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65_536];
    loop {
        let count = file.read(&mut buffer).ok()?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

pub const MAX_CACHE_ENTRIES: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheStats {
    pub cache_dir: std::path::PathBuf,
    pub entry_count: usize,
    pub ok_count: usize,
    pub bin_count: usize,
    pub rlib_count: usize,
    pub rlib_bytes: u64,
    pub total_bytes: u64,
    pub max_entries: usize,
}

pub fn resolve_cache_dir(dir_override: Option<&Path>) -> std::path::PathBuf {
    if let Some(dir) = dir_override {
        return dir.to_path_buf();
    }
    if let Ok(dir) = std::env::var("LUST_CACHE_DIR")
        && !dir.is_empty()
    {
        std::path::PathBuf::from(dir)
    } else {
        std::path::PathBuf::from("target/lust/.lust-cache")
    }
}

fn is_cache_artifact_name(name: &str) -> bool {
    !name.starts_with(".tmp.") && (name.ends_with(".ok") || name.ends_with(".bin"))
}

fn is_rlib_artifact_name(name: &str) -> bool {
    !name.starts_with(".tmp.") && name.ends_with(".rlib")
}

pub fn cache_stats(cache_dir: &Path) -> CacheStats {
    let mut stats = CacheStats {
        cache_dir: cache_dir.to_path_buf(),
        entry_count: 0,
        ok_count: 0,
        bin_count: 0,
        rlib_count: 0,
        rlib_bytes: 0,
        total_bytes: 0,
        max_entries: MAX_CACHE_ENTRIES,
    };
    if let Ok(read_dir) = std::fs::read_dir(cache_dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !is_cache_artifact_name(name) {
                continue;
            }
            stats.entry_count += 1;
            if name.ends_with(".ok") {
                stats.ok_count += 1;
            } else if name.ends_with(".bin") {
                stats.bin_count += 1;
            }
            if let Ok(meta) = entry.metadata() {
                stats.total_bytes += meta.len();
            }
        }
    }
    if let Ok(read_dir) = std::fs::read_dir(cache_dir.join("rlibs")) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !is_rlib_artifact_name(name) {
                continue;
            }
            stats.rlib_count += 1;
            if let Ok(meta) = entry.metadata() {
                let bytes = meta.len();
                stats.rlib_bytes += bytes;
                stats.total_bytes += bytes;
            }
        }
    }
    stats
}

fn prune_dir_matching(dir: &Path, max_entries: usize, keep: fn(&str) -> bool) -> usize {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut entries: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !keep(name) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        entries.push((modified, path));
    }
    if entries.len() <= max_entries {
        return 0;
    }
    entries.sort_by_key(|(modified, _)| *modified);
    let remove_count = entries.len() - max_entries;
    let mut removed = 0usize;
    for (_, path) in entries.into_iter().take(remove_count) {
        if std::fs::remove_file(path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub fn prune_cache_dir(cache_dir: &Path, max_entries: usize) -> (usize, CacheStats) {
    let removed_entries = prune_dir_matching(cache_dir, max_entries, is_cache_artifact_name);
    let removed_rlibs =
        prune_dir_matching(&cache_dir.join("rlibs"), max_entries, is_rlib_artifact_name);
    (removed_entries + removed_rlibs, cache_stats(cache_dir))
}

pub fn clear_cache_dir(cache_dir: &Path) -> std::io::Result<(usize, CacheStats)> {
    let mut removed = 0usize;
    if cache_dir.exists() {
        for entry in std::fs::read_dir(cache_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if is_cache_artifact_name(name) || name.starts_with(".tmp.") {
                std::fs::remove_file(&path)?;
                removed += 1;
            }
        }
    }
    let rlib_dir = cache_dir.join("rlibs");
    if rlib_dir.exists() {
        for entry in std::fs::read_dir(rlib_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if is_rlib_artifact_name(name) || name.starts_with(".tmp.") {
                std::fs::remove_file(&path)?;
                removed += 1;
            }
        }
    }
    Ok((removed, cache_stats(cache_dir)))
}

const CACHE_BUNDLE_MAGIC: &[u8] = b"LUSTCACHE1\n";

fn is_safe_bundle_entry_name(name: &str) -> bool {
    if name.contains('\\') || name.contains("..") {
        return false;
    }
    if let Some(rest) = name.strip_prefix("rlibs/") {
        return !rest.contains('/') && is_rlib_artifact_name(rest);
    }
    !name.contains('/') && is_cache_artifact_name(name)
}

pub fn export_cache_bundle(cache_dir: &Path, bundle_path: &Path) -> std::io::Result<(usize, u64)> {
    use std::io::Write;
    let mut entries: Vec<(String, std::path::PathBuf)> = Vec::new();
    if cache_dir.exists() {
        for entry in std::fs::read_dir(cache_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_safe_bundle_entry_name(name) {
                entries.push((name.to_owned(), path));
            }
        }
    }
    let rlib_dir = cache_dir.join("rlibs");
    if rlib_dir.exists() {
        for entry in std::fs::read_dir(rlib_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let rel = format!("rlibs/{}", name);
            if is_safe_bundle_entry_name(&rel) {
                entries.push((rel, path));
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(parent) = bundle_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = crate::fsutil::temp_sibling(bundle_path, "bundle");
    let mut total_bytes = CACHE_BUNDLE_MAGIC.len() as u64;
    let written = (|| -> std::io::Result<()> {
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        out.write_all(CACHE_BUNDLE_MAGIC)?;
        for (name, path) in &entries {
            let data = std::fs::read(path)?;
            let digest = Sha256::digest(&data);
            out.write_all(name.as_bytes())?;
            out.write_all(&[0])?;
            out.write_all(&(data.len() as u64).to_be_bytes())?;
            out.write_all(&digest)?;
            out.write_all(&data)?;
            total_bytes += name.len() as u64 + 1 + 8 + 32 + data.len() as u64;
        }
        out.flush()
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    if let Err(error) = crate::fsutil::rename_replacing(&tmp, bundle_path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok((entries.len(), total_bytes))
}

pub fn import_cache_bundle(
    cache_dir: &Path,
    bundle_path: &Path,
) -> std::io::Result<(usize, CacheStats)> {
    let raw = std::fs::read(bundle_path)?;
    let Some(mut cursor) = raw.strip_prefix(CACHE_BUNDLE_MAGIC) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid cache bundle header (expected LUSTCACHE1)",
        ));
    };
    let mut staged: Vec<(String, &[u8])> = Vec::new();
    while !cursor.is_empty() {
        let Some(nul) = cursor.iter().position(|&b| b == 0) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "truncated cache bundle entry name",
            ));
        };
        let name = std::str::from_utf8(&cursor[..nul]).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid UTF-8 in cache bundle entry name",
            )
        })?;
        if !is_safe_bundle_entry_name(name) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unsafe cache bundle entry name '{}'", name),
            ));
        }
        cursor = &cursor[nul + 1..];
        if cursor.len() < 40 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("truncated header for cache bundle entry '{}'", name),
            ));
        }
        let len_u64 = u64::from_be_bytes(cursor[..8].try_into().unwrap());
        let len = usize::try_from(len_u64).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "cache bundle entry '{}' size {} overflows usize",
                    name, len_u64
                ),
            )
        })?;
        let expected_hash = &cursor[8..40];
        cursor = &cursor[40..];
        if cursor.len() < len {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("truncated payload for cache bundle entry '{}'", name),
            ));
        }
        let payload = &cursor[..len];
        cursor = &cursor[len..];
        let actual_hash = Sha256::digest(payload);
        if actual_hash.as_slice() != expected_hash {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("SHA-256 mismatch for cache bundle entry '{}'", name),
            ));
        }
        staged.push((name.to_owned(), payload));
    }
    std::fs::create_dir_all(cache_dir)?;
    for (name, payload) in &staged {
        let dest = cache_dir.join(name);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::fsutil::write_file_atomic(&dest, payload)?;
    }
    Ok((staged.len(), cache_stats(cache_dir)))
}

fn prune_cache(cache_dir: &Path, max_entries: usize) {
    let _ = prune_dir_matching(cache_dir, max_entries, is_cache_artifact_name);
}

fn resolve_crate_name(output_binary: Option<&Path>, library: bool) -> String {
    output_binary
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .map(|stem| stem.strip_prefix("lib").unwrap_or(stem))
        .filter(|stem| library && !stem.is_empty())
        .map(crate::ident::rust_value_ident)
        .unwrap_or_else(|| "lust_program".to_owned())
}

fn cache_key(
    rust: &RustOutput,
    is_build: bool,
    release: bool,
    library: bool,
    crate_name: &str,
    target: Option<&str>,
    extern_crates: &[(String, std::path::PathBuf)],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    hasher.update(rustc_version().as_bytes());
    let target_tag = target.unwrap_or("host");
    hasher.update((target_tag.len() as u64).to_le_bytes());
    hasher.update(target_tag.as_bytes());
    hasher.update((rust.edition.len() as u64).to_le_bytes());
    hasher.update(rust.edition.as_bytes());
    hasher.update((crate_name.len() as u64).to_le_bytes());
    hasher.update(crate_name.as_bytes());
    hasher.update([is_build as u8, release as u8, library as u8]);
    hasher.update((rust.code.len() as u64).to_le_bytes());
    hasher.update(rust.code.as_bytes());
    let mut sorted_modules: Vec<_> = rust.modules.iter().collect();
    sorted_modules.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    for module in sorted_modules {
        hasher.update((module.file_name.len() as u64).to_le_bytes());
        hasher.update(module.file_name.as_bytes());
        hasher.update((module.code.len() as u64).to_le_bytes());
        hasher.update(module.code.as_bytes());
    }
    let mut sorted_externs: Vec<_> = extern_crates.iter().collect();
    sorted_externs.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path) in sorted_externs {
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        if let Some(digest) = file_sha256(path) {
            hasher.update(digest.as_bytes());
        } else {
            hasher.update(path.display().to_string().as_bytes());
        }
    }
    let mut sorted_assets: Vec<_> = rust.embedded_assets.iter().collect();
    sorted_assets.sort();
    for path in sorted_assets {
        let p = path.display().to_string();
        hasher.update((p.len() as u64).to_le_bytes());
        hasher.update(p.as_bytes());
        if let Some(digest) = file_sha256(path) {
            hasher.update(digest.as_bytes());
        }
    }
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn rustc_check_or_build(
    generated_path: &Path,
    rust: &RustOutput,
    output_binary: Option<&Path>,
    out_dir: &Path,
    release: bool,
    library: bool,
) -> std::io::Result<RustcResult> {
    rustc_check_or_build_with_externs(
        generated_path,
        rust,
        output_binary,
        out_dir,
        release,
        library,
        &[],
    )
}

pub fn rustc_check_or_build_with_externs(
    generated_path: &Path,
    rust: &RustOutput,
    output_binary: Option<&Path>,
    out_dir: &Path,
    release: bool,
    library: bool,
    extern_crates: &[(String, std::path::PathBuf)],
) -> std::io::Result<RustcResult> {
    rustc_check_or_build_with_target(
        generated_path,
        rust,
        output_binary,
        out_dir,
        release,
        library,
        extern_crates,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn rustc_check_or_build_with_target(
    generated_path: &Path,
    rust: &RustOutput,
    output_binary: Option<&Path>,
    out_dir: &Path,
    release: bool,
    library: bool,
    extern_crates: &[(String, std::path::PathBuf)],
    target: Option<&crate::target::TargetSpec>,
) -> std::io::Result<RustcResult> {
    if let Some(spec) = target
        && let Err(diag) = spec.ensure_installed()
    {
        return Ok(RustcResult {
            success: false,
            diagnostics: vec![diag],
            stdout: String::new(),
            stderr: String::new(),
        });
    }
    let target_triple = target.and_then(|t| t.effective_triple());
    let crate_name = resolve_crate_name(output_binary, library);
    let key = cache_key(
        rust,
        output_binary.is_some(),
        release,
        library,
        &crate_name,
        target_triple,
        extern_crates,
    );
    let cache_dir = if let Ok(dir) = std::env::var("LUST_CACHE_DIR")
        && !dir.is_empty()
    {
        std::path::PathBuf::from(dir)
    } else if output_binary.is_some() {
        out_dir.join(".lust-cache")
    } else {
        resolve_cache_dir(None)
    };
    if let Some(output_binary) = output_binary {
        let stamp_path = cache_dir.join(format!("{}.bin", key));
        if output_binary.exists()
            && let Ok(expected_hash) = std::fs::read_to_string(&stamp_path)
            && !expected_hash.trim().is_empty()
            && file_sha256(output_binary).as_deref() == Some(expected_hash.trim())
        {
            return Ok(RustcResult {
                success: true,
                diagnostics: Vec::new(),
                stdout: String::new(),
                stderr: String::new(),
            });
        }
    } else {
        let check_path = cache_dir.join(format!("{}.ok", key));
        if let Ok(bytes) = std::fs::read(&check_path)
            && let Ok(cached) = serde_json::from_slice::<CachedCheckResult>(&bytes)
        {
            return Ok(RustcResult {
                success: cached.success,
                diagnostics: cached.diagnostics,
                stdout: String::new(),
                stderr: String::new(),
            });
        }
    }

    let mut command = Command::new("rustc");
    command
        .arg(format!("--edition={}", rust.edition))
        .arg("--error-format=json")
        .arg("--crate-name")
        .arg(&crate_name);
    if let Some(triple) = target_triple {
        command.arg("--target").arg(triple);
    }
    for (name, path) in extern_crates {
        command
            .arg("--extern")
            .arg(format!("{}={}", name, path.display()));
    }
    if let Some(output_binary) = output_binary {
        // Browser wasm bundles are cdylibs so `lust_start` is an exported
        // symbol rather than a `_start` entry point.
        let browser_cdylib = !library && target_triple == Some("wasm32-unknown-unknown");
        if library {
            command.arg("--crate-type").arg("lib");
        } else if browser_cdylib {
            command.arg("--crate-type").arg("cdylib");
        }
        if release {
            command.arg("-O");
        } else {
            command.arg("-C").arg("opt-level=0");
        }
        command.arg("-o").arg(output_binary);
    } else {
        // Check mode compiles entrypoint-less code as a library so module
        // files — and program files before main is written — still typecheck
        // fully. Programs with a main compile as binaries so rustc's dead
        // code analysis matches what build will produce. Entrypoint
        // enforcement itself belongs to build/run.
        if library {
            command.arg("--crate-type").arg("lib");
            // A library compile is a partial crate by construction: items
            // exist to be exported, so rustc's whole-crate dead code
            // analysis would report every unused export spuriously.
            command.arg("-A").arg("dead_code");
        }
        command.arg("--emit=metadata").arg("--out-dir").arg(out_dir);
    }
    command.arg(generated_path);
    let output = command.output()?;
    let result = rustc_result_from_output(output, rust, generated_path);

    if result.success && std::fs::create_dir_all(&cache_dir).is_ok() {
        if let Some(output_binary) = output_binary {
            if let Some(digest) = file_sha256(output_binary) {
                let _ = crate::fsutil::write_file_atomic(
                    &cache_dir.join(format!("{}.bin", key)),
                    digest.as_bytes(),
                );
            }
        } else {
            let cached = CachedCheckResult {
                success: result.success,
                diagnostics: result.diagnostics.clone(),
            };
            if let Ok(json) = serde_json::to_vec(&cached) {
                let _ =
                    crate::fsutil::write_file_atomic(&cache_dir.join(format!("{}.ok", key)), &json);
            }
        }
        prune_cache(&cache_dir, MAX_CACHE_ENTRIES);
    }

    Ok(result)
}

/// Normalize rustc diagnostic JSON objects (from `--error-format=json`
/// stdout/stderr lines, or the inner `message` of cargo `compiler-message`
/// records) into Lust diagnostics with source-map remapping, de-duplication,
/// and stable fix ids.
pub(crate) fn diagnostics_from_rustc_json(
    values: impl IntoIterator<Item = serde_json::Value>,
    rust: &RustOutput,
    generated_path: &Path,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for value in values {
        if value.get("message").is_none() || value.get("spans").is_none() {
            continue;
        }
        if let Ok(rustc_diagnostic) = serde_json::from_value::<RustcDiagnostic>(value) {
            // rustc emits spanless summary/explanation records after the real
            // diagnostic. They are useful to humans in a terminal but duplicate
            // the root cause in a machine protocol, so they are filtered here.
            if !(rustc_diagnostic.spans.is_empty() && rustc_diagnostic.code.is_none()) {
                diagnostics.push(convert_diagnostic(&rustc_diagnostic, rust, generated_path));
            }
        }
    }
    // Expanded macro copies remap to identical source spans; collapse exact
    // duplicates before fix ids are assigned so numbering stays stable.
    let mut seen = std::collections::HashSet::new();
    diagnostics.retain(|diagnostic| {
        seen.insert((
            diagnostic.severity,
            diagnostic.code.clone(),
            diagnostic.message.clone(),
            diagnostic.span,
        ))
    });
    for (diagnostic_index, diagnostic) in diagnostics.iter_mut().enumerate() {
        for fix in &mut diagnostic.fixes {
            fix.id = format!("{}-d{}", fix.id, diagnostic_index);
        }
    }
    diagnostics
}

fn rustc_result_from_output(
    output: Output,
    rust: &RustOutput,
    generated_path: &Path,
) -> RustcResult {
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let values = stdout
        .lines()
        .chain(stderr.lines())
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok());
    let mut diagnostics = diagnostics_from_rustc_json(values, rust, generated_path);
    if !output.status.success() && diagnostics.is_empty() {
        diagnostics.push(
            Diagnostic::error(
                "LST5001",
                format!(
                    "rustc failed with status {} and no machine-readable diagnostic",
                    output.status
                ),
                None,
            )
            .help("inspect the raw stderr field in the JSON command result"),
        );
    }
    RustcResult {
        success: output.status.success(),
        diagnostics,
        stdout,
        stderr,
    }
}

fn convert_diagnostic(
    rustc: &RustcDiagnostic,
    rust: &RustOutput,
    generated_path: &Path,
) -> Diagnostic {
    let severity = match rustc.level.as_str() {
        "error" | "failure-note" => Severity::Error,
        "warning" => Severity::Warning,
        _ => Severity::Note,
    };
    let primary = rustc
        .spans
        .iter()
        .find(|span| span.is_primary)
        .or_else(|| rustc.spans.first());
    let source_segment = primary
        .and_then(|span| rust.map_segment_in(&span.file_name, generated_path, span.byte_start));
    let source_span = source_segment.map(|segment| segment.source_span);
    let code = match severity {
        Severity::Error => "LST5001",
        Severity::Warning => "LST5501",
        Severity::Note => "LST5801",
    };
    let mut diagnostic = if severity == Severity::Warning {
        Diagnostic::warning(code, rustc.message.clone(), source_span)
    } else {
        Diagnostic::error(code, rustc.message.clone(), source_span)
    };
    if let Some(backend_code) = &rustc.code {
        diagnostic = diagnostic.backend_code(backend_code.code.clone());
    }
    if let Some(segment) = source_segment
        && !segment.file.is_empty()
    {
        diagnostic.file = Some(segment.file.clone());
    }
    if source_span.is_none() {
        if let Some(primary) = primary {
            diagnostic = diagnostic.help(format!(
                "diagnostic could not be remapped; generated Rust location is {}:{}:{}",
                primary.file_name, primary.line_start, primary.column_start
            ));
        } else {
            diagnostic = diagnostic.help("rustc produced no primary span");
        }
    }
    for (index, child) in rustc.children.iter().enumerate() {
        let matched: Vec<(String, Vec<TextEdit>)> = child
            .spans
            .iter()
            .filter(|span| span.is_primary)
            .filter(|span| span.suggestion_applicability.as_deref() == Some("MachineApplicable"))
            .filter_map(|span| {
                let replacement = span.suggested_replacement.clone()?;
                // Rust suggests `.clone()` as a postfix insertion, but that is
                // not valid Lust surface syntax. Translate it into the
                // explicit surface form `(clone expr)` using the source-map
                // segment that contains the insertion point.
                if replacement == ".clone()" && span.byte_start == span.byte_end {
                    let expression_span =
                        rust.map_byte_in(&span.file_name, generated_path, span.byte_start)?;
                    return Some((
                        span.file_name.clone(),
                        vec![
                            TextEdit {
                                start: expression_span.start,
                                end: expression_span.start,
                                replacement: "(clone ".to_owned(),
                            },
                            TextEdit {
                                start: expression_span.end,
                                end: expression_span.end,
                                replacement: ")".to_owned(),
                            },
                        ],
                    ));
                }
                let (start, end) = rust.map_edit_range_in(
                    &span.file_name,
                    generated_path,
                    span.byte_start,
                    span.byte_end,
                )?;
                Some((
                    span.file_name.clone(),
                    vec![TextEdit {
                        start,
                        end,
                        replacement: translate_identifier_replacement(
                            rust.source_text_for_file(&span.file_name, generated_path),
                            start,
                            end,
                            replacement,
                        ),
                    }],
                ))
            })
            .collect();
        let edit_file = matched.first().map(|(file_name, _)| file_name.clone());
        let mut final_edits: Vec<TextEdit> = matched
            .into_iter()
            .flat_map(|(_, span_edits)| span_edits)
            .collect();
        if !final_edits.is_empty() {
            // Backend suggestions are syntactically exact after remapping, but
            // ownership-related repairs such as `.clone()` can have real cost
            // and semantic implications and stay manual-review even when rustc
            // marks them MachineApplicable. Strictly zero-cost hygiene lints
            // (prefixing an unused binding with `_`, removing a redundant `mut`)
            // are behavior-preserving and verified by re-running the compiler.
            let backend_code = rustc.code.as_ref().map(|code| code.code.as_str());
            let matched_source = edit_file
                .as_deref()
                .map(|file_name| rust.source_text_for_file(file_name, generated_path))
                .unwrap_or(rust.source_text.as_str());
            let (id, safety) = if severity == Severity::Warning
                && backend_code == Some("unused_variables")
                && final_edits.len() == 1
                && matched_source
                    .get(final_edits[0].start..final_edits[0].end)
                    .is_some_and(|original| final_edits[0].replacement == format!("_{original}"))
            {
                (
                    format!("unused-prefix-{}", index),
                    FixSafety::BehaviorPreserving,
                )
            } else if severity == Severity::Warning
                && backend_code == Some("unused_mut")
                && final_edits.len() == 1
                && final_edits[0].replacement.is_empty()
                && let Some(original) = matched_source.get(final_edits[0].start..final_edits[0].end)
                && let Some(mut_offset) = original.find("mut")
                && original[mut_offset..]
                    .trim_start_matches("mut")
                    .trim()
                    .is_empty()
                && original[..mut_offset]
                    .trim_start_matches('(')
                    .trim()
                    .is_empty()
            {
                // Narrow `(mut ` spans to just `mut ` so the opening delimiter
                // of the Lust binding is preserved.
                final_edits[0].start += mut_offset;
                (
                    format!("remove-unused-mut-{}", index),
                    FixSafety::BehaviorPreserving,
                )
            } else {
                (
                    format!("rustc-suggestion-{}", index),
                    FixSafety::ManualReview,
                )
            };
            diagnostic
                .fixes
                .push(fix(&id, &child.message, safety, final_edits));
        }
    }
    if !rustc.children.is_empty() {
        let child_messages = rustc
            .children
            .iter()
            .map(|child| child.message.clone())
            .collect::<Vec<_>>()
            .join("; ");
        if !child_messages.is_empty() && diagnostic.help.is_none() {
            diagnostic = diagnostic.help(child_messages);
        }
    }
    // E0499's most common Lust shape is several `(mutref ...)` borrows
    // feeding one call expression (e.g. two RNG draws as arguments); name the
    // pattern so the sequencing fix is obvious. rustc marks only the second
    // borrow primary and the first as a secondary label, so count every
    // remapped span — primary or not — whose surface text opens a `(mutref`
    // form. Enclosing-expression labels start with the call name instead, so
    // they cannot inflate the count.
    if rustc.code.as_ref().is_some_and(|code| code.code == "E0499") {
        let mut mutref_sites = std::collections::HashSet::new();
        for span in rustc
            .spans
            .iter()
            .chain(rustc.children.iter().flat_map(|child| child.spans.iter()))
        {
            let Some(segment) =
                rust.map_segment_in(&span.file_name, generated_path, span.byte_start)
            else {
                continue;
            };
            let source_text = rust.source_text_for_file(&span.file_name, generated_path);
            if source_text
                .get(segment.source_span.start..segment.source_span.end)
                .is_some_and(|slice| slice.trim_start().starts_with("(mutref"))
            {
                mutref_sites.insert((
                    segment.file.clone(),
                    segment.source_span.start,
                    segment.source_span.end,
                ));
            }
        }
        if mutref_sites.len() >= 2 {
            let targeted = "multiple `(mutref ...)` borrows feed this one expression, so rustc sees overlapping `&mut` loans of the same value; bind each borrow to a `let` first so it ends before the next begins";
            diagnostic.help = Some(match diagnostic.help.take() {
                Some(existing) => format!("{existing}; {targeted}"),
                None => targeted.to_owned(),
            });
        }
    }
    // E0502's common Lust shape mixes a `(ref ...)` read and a `(mutref ...)`
    // borrow or mutating call inside one expression; point directly at the
    // read-before-mutate sequencing fix.
    if rustc.code.as_ref().is_some_and(|code| code.code == "E0502") {
        let mut saw_ref = false;
        let mut saw_mut = false;
        for span in rustc
            .spans
            .iter()
            .chain(rustc.children.iter().flat_map(|child| child.spans.iter()))
        {
            let Some(segment) =
                rust.map_segment_in(&span.file_name, generated_path, span.byte_start)
            else {
                continue;
            };
            let source_text = rust.source_text_for_file(&span.file_name, generated_path);
            if let Some(slice) = source_text.get(segment.source_span.start..segment.source_span.end)
            {
                let trimmed = slice.trim_start();
                if trimmed.starts_with("(ref ") || trimmed.starts_with("(len ") {
                    saw_ref = true;
                }
                if trimmed.starts_with("(mutref ")
                    || trimmed.starts_with("(push! ")
                    || trimmed.starts_with("(set! ")
                    || trimmed.starts_with("(pop! ")
                {
                    saw_mut = true;
                }
            }
        }
        if saw_ref && saw_mut {
            let targeted = "a `(ref ...)` read and a mutable borrow/update overlap in this expression; bind the read value to a `let` (or `(clone ...)` a scalar/copy) before mutating";
            diagnostic.help = Some(match diagnostic.help.take() {
                Some(existing) => format!("{existing}; {targeted}"),
                None => targeted.to_owned(),
            });
        }
    }
    // Translate common rustc ownership/borrow/trait codes into Lust-vocabulary
    // guidance via the single shared table in `diagnostic::explain_code`.
    if let Some(code) = rustc.code.as_ref()
        && let Some(info) = crate::diagnostic::explain_code(&code.code)
        && info["kind"] == "rustc"
        && let Some(advice) = info["advice"].as_str()
    {
        diagnostic.help = match diagnostic.help.take() {
            None => Some(advice.to_owned()),
            Some(existing)
                if existing.contains("(ref ")
                    || existing.contains("(clone ")
                    || existing.contains("(mutref ")
                    || existing.contains("(fn move") =>
            {
                Some(existing)
            }
            Some(existing) => Some(format!("{existing}; Lust: {advice}")),
        };
    }
    diagnostic
}

fn translate_identifier_replacement(
    source_text: &str,
    start: usize,
    end: usize,
    replacement: String,
) -> String {
    let Some(original) = source_text.get(start..end) else {
        return replacement;
    };
    let rust_original = rust_value_ident(original);
    if replacement == format!("_{}", rust_original) {
        return format!("_{}", original);
    }
    replacement
}

#[derive(Debug, Deserialize)]
struct RustcDiagnostic {
    message: String,
    code: Option<RustcCode>,
    level: String,
    spans: Vec<RustcSpan>,
    #[serde(default)]
    children: Vec<RustcChild>,
}

#[derive(Debug, Deserialize)]
struct RustcCode {
    code: String,
}

#[derive(Debug, Deserialize)]
struct RustcSpan {
    file_name: String,
    byte_start: usize,
    byte_end: usize,
    line_start: usize,
    column_start: usize,
    #[serde(default)]
    is_primary: bool,
    #[serde(default)]
    suggested_replacement: Option<String>,
    #[serde(default)]
    suggestion_applicability: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RustcChild {
    message: String,
    #[serde(default)]
    spans: Vec<RustcSpan>,
}

/// Minimal standalone Rust source for the shared `lust_prelude` `.rlib`
/// enabling separate compilation of non-leaf modules referencing prelude types.
pub const LUST_PRELUDE_RS: &str = r#"#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Maybe<T> {
    None,
    Some(T),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Result<T, E> {
    Ok(T),
    Err(E),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ordering {
    Less,
    Equal,
    Greater,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Pair<A, B> {
    pub first: A,
    pub second: B,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessOutput {
    pub status: i64,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Condition {
    pub kind: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Restart<T, E> {
    Retry,
    UseValue(T),
    Propagate(E),
}

pub fn __lust_slice(s: &str, lo: usize, hi: Option<usize>) -> &str {
    let mut lo_byte = None;
    let mut hi_byte = None;
    let mut char_len = 0usize;
    for (byte, _) in s.char_indices() {
        if char_len == lo {
            lo_byte = Some(byte);
        }
        if hi == Some(char_len) {
            hi_byte = Some(byte);
        }
        char_len += 1;
    }
    let hi = hi.unwrap_or(char_len);
    if lo > hi || hi > char_len {
        panic!("slice: invalid range {}..{} for string of {} characters", lo, hi, char_len);
    }
    let start = lo_byte.unwrap_or(s.len());
    let end = hi_byte.unwrap_or(s.len());
    &s[start..end]
}

pub fn __lust_apply1<A, R, F>(f: F, a: A) -> R
where
    F: FnOnce(A) -> R,
{
    f(a)
}

pub fn __lust_index_of(haystack: &str, needle: &str) -> Maybe<usize> {
    match haystack.find(needle) {
        Some(byte) => Maybe::Some(haystack[..byte].chars().count()),
        None => Maybe::None,
    }
}

pub fn __lust_read_line(reader: &mut (dyn std::io::BufRead + Send)) -> Result<Maybe<String>, String> {
    let mut buf = String::new();
    match reader.read_line(&mut buf) {
        Ok(0) => Result::Ok(Maybe::None),
        Ok(_) => {
            if buf.ends_with('\n') {
                buf.pop();
                if buf.ends_with('\r') {
                    buf.pop();
                }
            }
            Result::Ok(Maybe::Some(buf))
        }
        Err(e) => Result::Err(format!("read-line!: {}", e)),
    }
}

pub fn __lust_read_rest(reader: &mut (dyn std::io::BufRead + Send)) -> Result<String, String> {
    let mut buf = String::new();
    match reader.read_to_string(&mut buf) {
        Ok(_) => Result::Ok(buf),
        Err(e) => Result::Err(format!("read-rest!: {}", e)),
    }
}

pub fn __lust_write_string(writer: &mut (dyn std::io::Write + Send), s: &str) -> Result<(), String> {
    match writer.write_all(s.as_bytes()) {
        Ok(()) => Result::Ok(()),
        Err(e) => Result::Err(format!("write-string!: {}", e)),
    }
}

pub fn __lust_write_line(writer: &mut (dyn std::io::Write + Send), s: &str) -> Result<(), String> {
    match writer.write_all(s.as_bytes()).and_then(|()| writer.write_all(b"\n")) {
        Ok(()) => Result::Ok(()),
        Err(e) => Result::Err(format!("write-line!: {}", e)),
    }
}

pub fn __lust_flush(writer: &mut (dyn std::io::Write + Send)) -> Result<(), String> {
    match writer.flush() {
        Ok(()) => Result::Ok(()),
        Err(e) => Result::Err(format!("flush!: {}", e)),
    }
}
"#;

/// Compile and cache the shared `lust_prelude` `.rlib` artifact under
/// `<cache_dir>/rlibs/`.
pub fn compile_cached_prelude_rlib(
    target: Option<&str>,
    cache_dir: &Path,
) -> Result<(std::path::PathBuf, bool), Diagnostic> {
    compile_cached_rlib_with_externs("lust_prelude", LUST_PRELUDE_RS, &[], target, cache_dir)
}

/// Assemble and cache a demand-emitted `lust_runtime` `.rlib` containing only
/// the requested runtime modules (`bigint`, `rational`, `complex`, `sexpr`,
/// `plist`, `pmap`), linked against `prelude_rlib`.
pub fn compile_cached_runtime_rlib(
    features: &[&str],
    prelude_rlib: &Path,
    target: Option<&str>,
    cache_dir: &Path,
) -> Result<(std::path::PathBuf, bool), Diagnostic> {
    let mut set: std::collections::BTreeSet<&str> = features.iter().copied().collect();
    if set.contains("rational") {
        set.insert("bigint");
    }
    let mut raw = String::new();
    for feat in &set {
        let block = match *feat {
            "plist" => crate::codegen::LUST_PLIST_RUNTIME,
            "pmap" => crate::codegen::LUST_PMAP_RUNTIME,
            "sexpr" => crate::codegen::LUST_SEXPR_RUNTIME,
            "bigint" => crate::codegen::LUST_BIGINT_RUNTIME,
            "rational" => crate::codegen::LUST_RATIONAL_RUNTIME,
            "complex" => crate::codegen::LUST_COMPLEX_RUNTIME,
            _ => continue,
        };
        raw.push_str(block);
        raw.push('\n');
    }
    let mut src = String::with_capacity(raw.len() + 64);
    let mut in_inherent_impl = false;
    let mut brace_depth = 0usize;
    let mut impl_depth = 0usize;
    for line in raw.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("impl") && !trimmed.contains(" for ") && trimmed.contains('{') {
            in_inherent_impl = true;
            impl_depth = brace_depth;
        }
        let rewritten = if let Some(tail) = line.strip_prefix("pub(crate) ") {
            format!("pub {tail}")
        } else if let Some(tail) = line.strip_prefix("struct LustP") {
            format!("pub struct LustP{tail}")
        } else if let Some(tail) = line.strip_prefix("enum LustP") {
            format!("pub enum LustP{tail}")
        } else if in_inherent_impl && let Some(tail) = line.strip_prefix("    fn ") {
            format!("    pub fn {tail}")
        } else {
            line.to_owned()
        };
        src.push_str(&rewritten.replace("crate::", "lust_prelude::"));
        src.push('\n');
        for b in line.bytes() {
            if b == b'{' {
                brace_depth += 1;
            } else if b == b'}' {
                brace_depth = brace_depth.saturating_sub(1);
                if in_inherent_impl && brace_depth <= impl_depth {
                    in_inherent_impl = false;
                }
            }
        }
    }
    compile_cached_rlib_with_externs(
        "lust_runtime",
        &src,
        &[("lust_prelude", prelude_rlib)],
        target,
        cache_dir,
    )
}

/// Compile a standalone Rust library module into a content-addressed `.rlib`
/// artifact inside `<cache_dir>/rlibs/`. Returns `(artifact_path, cache_hit)`.
pub fn compile_cached_rlib(
    crate_name: &str,
    rust_source: &str,
    target: Option<&str>,
    cache_dir: &Path,
) -> Result<(std::path::PathBuf, bool), Diagnostic> {
    compile_cached_rlib_with_externs(crate_name, rust_source, &[], target, cache_dir)
}

/// Compile a Rust library module linking against cached upstream `.rlib`
/// crates (such as `lust_prelude`), hashing every extern artifact path/bytes.
pub fn compile_cached_rlib_with_externs(
    crate_name: &str,
    rust_source: &str,
    externs: &[(&str, &Path)],
    target: Option<&str>,
    cache_dir: &Path,
) -> Result<(std::path::PathBuf, bool), Diagnostic> {
    let valid_crate_name = !crate_name.is_empty()
        && crate_name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && crate_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !valid_crate_name {
        return Err(Diagnostic::error(
            "LST0001",
            format!("invalid crate name '{}' for rlib cache", crate_name),
            None,
        ));
    }
    let mut hasher = Sha256::new();
    hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    hasher.update(b"\0");
    hasher.update(rustc_version().as_bytes());
    hasher.update(b"\0");
    hasher.update(target.unwrap_or("host").as_bytes());
    hasher.update(b"\0");
    hasher.update(crate_name.as_bytes());
    hasher.update(b"\0");
    hasher.update(rust_source.as_bytes());
    for (ext_name, ext_path) in externs {
        hasher.update(b"\0ext:");
        hasher.update(ext_name.as_bytes());
        hasher.update(b"=");
        if let Ok(bytes) = std::fs::read(ext_path) {
            hasher.update(Sha256::digest(&bytes));
        } else {
            hasher.update(ext_path.display().to_string().as_bytes());
        }
    }
    let key: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();
    let rlib_dir = cache_dir.join("rlibs");
    std::fs::create_dir_all(&rlib_dir).map_err(|error| {
        Diagnostic::error(
            "LST0001",
            format!(
                "failed to create rlib cache '{}': {}",
                rlib_dir.display(),
                error
            ),
            None,
        )
    })?;
    let artifact = rlib_dir.join(format!("lib{}-{}.rlib", crate_name, &key[..16]));
    if artifact.is_file() && artifact.metadata().is_ok_and(|meta| meta.len() > 0) {
        return Ok((artifact, true));
    }
    let src_tmp =
        crate::fsutil::temp_sibling(&rlib_dir.join(format!("{}.rs", crate_name)), "rlib-src");
    let out_tmp = crate::fsutil::temp_sibling(&artifact, "rlib-out");
    crate::fsutil::write_file_atomic(&src_tmp, rust_source.as_bytes()).map_err(|error| {
        Diagnostic::error(
            "LST0001",
            format!(
                "failed to stage module source '{}': {}",
                src_tmp.display(),
                error
            ),
            None,
        )
    })?;
    let mut cmd = Command::new("rustc");
    cmd.arg("--crate-type")
        .arg("lib")
        .arg("--edition")
        .arg("2024")
        .arg("--crate-name")
        .arg(crate_name)
        .arg("-o")
        .arg(&out_tmp)
        .arg(&src_tmp);
    if !externs.is_empty() {
        cmd.arg("-L")
            .arg(format!("dependency={}", rlib_dir.display()));
    }
    for (ext_name, ext_path) in externs {
        cmd.arg("--extern")
            .arg(format!("{}={}", ext_name, ext_path.display()));
    }
    if let Some(triple) = target {
        cmd.arg("--target").arg(triple);
    }
    let output = cmd.output();
    let _ = std::fs::remove_file(&src_tmp);
    let output = output.map_err(|error| {
        let _ = std::fs::remove_file(&out_tmp);
        Diagnostic::error(
            "LST5001",
            format!("failed to invoke rustc for rlib cache: {}", error),
            None,
        )
    })?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&out_tmp);
        return Err(Diagnostic::error(
            "LST5001",
            format!(
                "rustc failed building cached rlib '{}': {}",
                crate_name,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            None,
        ));
    }
    crate::fsutil::rename_replacing(&out_tmp, &artifact).map_err(|error| {
        let _ = std::fs::remove_file(&out_tmp);
        Diagnostic::error(
            "LST0001",
            format!(
                "failed to install cached rlib '{}': {}",
                artifact.display(),
                error
            ),
            None,
        )
    })?;
    Ok((artifact, false))
}

#[cfg(test)]
mod rlib_cache_tests {
    use super::*;

    #[test]
    fn compile_cached_rlib_misses_then_hits() {
        let dir = tempfile::tempdir().unwrap();
        let src = "pub fn answer() -> i64 { 42 }\n";
        let (path1, hit1) = compile_cached_rlib("lust_demo_mod", src, None, dir.path()).unwrap();
        assert!(!hit1);
        assert!(path1.is_file());
        let (path2, hit2) = compile_cached_rlib("lust_demo_mod", src, None, dir.path()).unwrap();
        assert!(hit2);
        assert_eq!(path1, path2);
        let (path3, hit3) = compile_cached_rlib(
            "lust_demo_mod",
            "pub fn answer() -> i64 { 43 }\n",
            None,
            dir.path(),
        )
        .unwrap();
        assert!(!hit3);
        assert_ne!(path1, path3);
    }

    #[test]
    fn shared_prelude_rlib_keeps_sibling_module_hits_on_edit() {
        let dir = tempfile::tempdir().unwrap();
        let (prelude1, phit1) = compile_cached_prelude_rlib(None, dir.path()).unwrap();
        assert!(!phit1);
        let (prelude2, phit2) = compile_cached_prelude_rlib(None, dir.path()).unwrap();
        assert!(phit2);
        assert_eq!(prelude1, prelude2);
        let ext = [("lust_prelude", prelude2.as_path())];
        let mod_a_v1 = "use lust_prelude::Maybe;\npub fn a() -> Maybe<i64> { Maybe::Some(1) }\n";
        let mod_b =
            "use lust_prelude::Result;\npub fn b() -> Result<i64, String> { Result::Ok(2) }\n";
        let (_, ah1) =
            compile_cached_rlib_with_externs("mod_a", mod_a_v1, &ext, None, dir.path()).unwrap();
        let (_, bh1) =
            compile_cached_rlib_with_externs("mod_b", mod_b, &ext, None, dir.path()).unwrap();
        assert!(!ah1 && !bh1);
        // Edit mod_a; both lust_prelude and mod_b remain cache hits.
        let mod_a_v2 = "use lust_prelude::Maybe;\npub fn a() -> Maybe<i64> { Maybe::Some(99) }\n";
        let (_, phit3) = compile_cached_prelude_rlib(None, dir.path()).unwrap();
        let (_, ah2) =
            compile_cached_rlib_with_externs("mod_a", mod_a_v2, &ext, None, dir.path()).unwrap();
        let (_, bh2) =
            compile_cached_rlib_with_externs("mod_b", mod_b, &ext, None, dir.path()).unwrap();
        assert!(phit3);
        assert!(!ah2);
        assert!(bh2);
    }

    #[test]
    fn cache_bundle_roundtrips_root_and_rlib_entries_and_rejects_traversal() {
        assert!(!is_safe_bundle_entry_name("../evil.ok"));
        assert!(!is_safe_bundle_entry_name("rlibs/../evil.rlib"));
        assert!(!is_safe_bundle_entry_name("other/libfoo.rlib"));
        assert!(is_safe_bundle_entry_name("rlibs/liblust_demo-1234.rlib"));

        let src_cache = tempfile::tempdir().unwrap();
        let dst_cache = tempfile::tempdir().unwrap();
        let bundle = src_cache.path().join("out.lustcache");
        std::fs::write(src_cache.path().join("abc123.ok"), b"ok").unwrap();
        std::fs::create_dir_all(src_cache.path().join("rlibs")).unwrap();
        std::fs::write(
            src_cache.path().join("rlibs/libdemo-deadbeef.rlib"),
            b"rlib-bytes",
        )
        .unwrap();

        let (exported, _) = export_cache_bundle(src_cache.path(), &bundle).unwrap();
        assert_eq!(exported, 2);
        let (imported, stats) = import_cache_bundle(dst_cache.path(), &bundle).unwrap();
        assert_eq!(imported, 2);
        assert_eq!(stats.rlib_count, 1);
        assert!(
            dst_cache
                .path()
                .join("rlibs/libdemo-deadbeef.rlib")
                .is_file()
        );
    }
}
