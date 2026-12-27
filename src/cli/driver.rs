use super::output::io_diagnostic;
use lust::backend::rustc_check_or_build_with_target;
use lust::diagnostic::Diagnostic;
use lust::pipeline::{CompileResult, compile_source, validate_entrypoint};
use lust::target::TargetSpec;
use std::fs;
use std::path::{Path, PathBuf};

pub fn resolve_target(
    explicit: Option<&str>,
    result: &CompileResult,
) -> Result<Option<TargetSpec>, Diagnostic> {
    if let Some(raw) = explicit {
        return TargetSpec::from_triple(raw).map(Some);
    }
    if let Some(raw) = result
        .manifest
        .as_ref()
        .and_then(|m| m.build.target.as_deref())
    {
        return TargetSpec::from_triple(raw).map(Some);
    }
    Ok(None)
}

fn extern_crates_of(result: &CompileResult) -> Vec<(String, PathBuf)> {
    result
        .manifest
        .as_ref()
        .map(|manifest| {
            manifest
                .extern_crates
                .iter()
                .map(|c| (c.name.clone(), c.path.clone()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn attach_backend_diagnostics(result: &mut CompileResult) {
    attach_backend_diagnostics_for_target(result, None);
}

struct RewrittenModule {
    source: String,
    needs_prelude: bool,
    runtime_features: Vec<&'static str>,
    sibling_deps: Vec<String>,
}

fn rewrite_module_for_rlib(
    code: &str,
    self_mod: &str,
    known_siblings: &std::collections::HashSet<String>,
    allow_self_only_as_root: bool,
) -> Option<RewrittenModule> {
    if code.contains("super::") {
        return None;
    }
    const PRELUDE_ITEMS: &[&str] = &[
        "Result",
        "Maybe",
        "Ordering",
        "Pair",
        "ProcessOutput",
        "Condition",
        "Restart",
        "__lust_slice",
        "__lust_index_of",
        "__lust_read_line",
        "__lust_read_rest",
        "__lust_write_string",
        "__lust_write_line",
        "__lust_flush",
    ];
    const RUNTIME_ITEMS: &[(&str, &str)] = &[
        ("LustBigInt", "bigint"),
        ("LustRational", "rational"),
        ("LustComplex", "complex"),
        ("LustSExpr", "sexpr"),
        ("LustPList", "plist"),
        ("LustPVec", "plist"),
        ("LustPMap", "pmap"),
        ("LustPSet", "pmap"),
    ];
    let self_prefix = format!("{self_mod}::");
    let mut out = String::with_capacity(code.len() + 32);
    let mut rest = code;
    let mut needs_prelude = false;
    let mut runtime_features: Vec<&'static str> = Vec::new();
    let mut sibling_deps = Vec::new();
    let mut seen_deps = std::collections::HashSet::new();
    while let Some(pos) = rest.find("crate::") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + "crate::".len()..];
        if !self_mod.is_empty()
            && let Some(tail) = after.strip_prefix(&self_prefix)
        {
            out.push_str("crate::");
            rest = tail;
            continue;
        }
        if let Some(name) = PRELUDE_ITEMS.iter().find(|name| {
            after.strip_prefix(**name).is_some_and(|tail| {
                !tail
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            })
        }) {
            out.push_str("lust_prelude::");
            out.push_str(name);
            rest = &after[name.len()..];
            needs_prelude = true;
            continue;
        }
        if let Some((name, feat)) = RUNTIME_ITEMS.iter().find(|(name, _)| {
            after.strip_prefix(*name).is_some_and(|tail| {
                !tail
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            })
        }) {
            out.push_str("lust_runtime::");
            out.push_str(name);
            rest = &after[name.len()..];
            needs_prelude = true;
            if !runtime_features.contains(feat) {
                runtime_features.push(feat);
            }
            continue;
        }
        let seg_len = after
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(after.len());
        let seg = &after[..seg_len];
        if seg != self_mod && known_siblings.contains(seg) && after[seg_len..].starts_with("::") {
            if seen_deps.insert(seg.to_owned()) {
                sibling_deps.push(seg.to_owned());
            }
            out.push_str(seg);
            rest = &after[seg_len..];
            continue;
        }
        if allow_self_only_as_root {
            out.push_str("crate::");
            rest = after;
            continue;
        }
        return None;
    }
    out.push_str(rest);
    // In single-crate mode module items emit `pub(crate)` (the Lust frontend
    // already enforces module visibility). Promote top-level `pub(crate)` to
    // `pub` in cached `.rlib` copies so downstream sibling `.rlib`s can resolve
    // cross-module references identically.
    let source = if allow_self_only_as_root {
        out
    } else {
        let promoted = if let Some(tail) = out.strip_prefix("pub(crate) ") {
            format!("pub {tail}")
        } else {
            out
        };
        promoted.replace("\npub(crate) ", "\npub ")
    };
    Some(RewrittenModule {
        source,
        needs_prelude,
        runtime_features,
        sibling_deps,
    })
}

struct CachedModuleRlibs {
    prelude_rlib: Option<PathBuf>,
    runtime_rlib: Option<PathBuf>,
    module_rlibs: std::collections::HashMap<String, PathBuf>,
    hits: usize,
    misses: usize,
}

fn build_cached_module_rlibs(
    result: &CompileResult,
    target: Option<&TargetSpec>,
    next_db: &mut lust::db::IncrementalDb,
    diff: &lust::db::IncrementalDiff,
) -> Option<CachedModuleRlibs> {
    let rust = result.rust.as_ref()?;
    let cache_dir = lust::backend::resolve_cache_dir(None);
    let target_triple = target.and_then(|spec| spec.triple.as_deref());
    let known_siblings: std::collections::HashSet<String> = rust
        .modules
        .iter()
        .map(|gm| lust::ident::rust_value_ident(&gm.name))
        .collect();
    let crate_to_mod: std::collections::HashMap<String, String> = rust
        .modules
        .iter()
        .map(|gm| (lust::ident::rust_value_ident(&gm.name), gm.name.clone()))
        .collect();
    let mut prepared: Vec<(String, String, RewrittenModule)> = rust
        .modules
        .iter()
        .filter_map(|gm| {
            let crate_name = lust::ident::rust_value_ident(&gm.name);
            let rw = rewrite_module_for_rlib(&gm.code, &crate_name, &known_siblings, false)?;
            Some((gm.name.clone(), crate_name, rw))
        })
        .collect();
    let mut union_rt_features: std::collections::BTreeSet<&'static str> =
        std::collections::BTreeSet::new();
    for (_, _, rw) in &prepared {
        union_rt_features.extend(rw.runtime_features.iter().copied());
    }
    let mut built_rlibs: std::collections::HashMap<String, PathBuf> =
        std::collections::HashMap::new();
    let mut rebuilt_crates: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut prelude_rlib: Option<PathBuf> = None;
    let mut prelude_attempted = false;
    let mut runtime_rlib: Option<PathBuf> = None;
    let mut runtime_attempted = false;
    let mut hits = 0usize;
    let mut misses = 0usize;

    // Topological fixed-point pass: build modules only after all sibling
    // crate dependencies have resolved .rlib artifacts. Cycles terminate
    // cleanly without hanging.
    loop {
        let mut progressed = false;
        let mut remaining = Vec::with_capacity(prepared.len());
        for (mod_name, crate_name, rw) in prepared {
            if !rw
                .sibling_deps
                .iter()
                .all(|dep| built_rlibs.contains_key(dep))
            {
                remaining.push((mod_name, crate_name, rw));
                continue;
            }
            progressed = true;
            let Some(rec) = next_db.modules.get_mut(&mod_name) else {
                continue;
            };
            let deps_unchanged = rw.sibling_deps.iter().all(|dep| {
                !rebuilt_crates.contains(dep)
                    && crate_to_mod
                        .get(dep)
                        .is_some_and(|m| diff.unchanged_modules.contains(m))
            });
            if deps_unchanged
                && diff.unchanged_modules.contains(&mod_name)
                && rw.runtime_features.is_empty()
                && let Some(existing) = rec.rlib_path.as_deref()
                && Path::new(existing).is_file()
            {
                built_rlibs.insert(crate_name, PathBuf::from(existing));
                hits += 1;
                continue;
            }
            let mut externs: Vec<(&str, &Path)> = Vec::new();
            if rw.needs_prelude {
                if !prelude_attempted {
                    prelude_attempted = true;
                    if let Ok((artifact, hit)) =
                        lust::backend::compile_cached_prelude_rlib(target_triple, &cache_dir)
                    {
                        if hit {
                            hits += 1;
                        } else {
                            misses += 1;
                        }
                        prelude_rlib = Some(artifact);
                    }
                }
                let Some(prelude_path) = prelude_rlib.as_deref() else {
                    continue;
                };
                externs.push(("lust_prelude", prelude_path));
            }
            if !rw.runtime_features.is_empty() {
                if !runtime_attempted {
                    runtime_attempted = true;
                    let feats: Vec<&str> = union_rt_features.iter().copied().collect();
                    if let Some(prelude_path) = prelude_rlib.as_deref()
                        && let Ok((artifact, hit)) = lust::backend::compile_cached_runtime_rlib(
                            &feats,
                            prelude_path,
                            target_triple,
                            &cache_dir,
                        )
                    {
                        if hit {
                            hits += 1;
                        } else {
                            misses += 1;
                        }
                        runtime_rlib = Some(artifact);
                    }
                }
                let Some(rt_path) = runtime_rlib.as_deref() else {
                    continue;
                };
                externs.push(("lust_runtime", rt_path));
            }
            for dep in &rw.sibling_deps {
                externs.push((dep.as_str(), built_rlibs[dep].as_path()));
            }
            let compiled = if externs.is_empty() {
                lust::backend::compile_cached_rlib(
                    &crate_name,
                    &rw.source,
                    target_triple,
                    &cache_dir,
                )
            } else {
                lust::backend::compile_cached_rlib_with_externs(
                    &crate_name,
                    &rw.source,
                    &externs,
                    target_triple,
                    &cache_dir,
                )
            };
            if let Ok((artifact, hit)) = compiled {
                let changed = rec.rlib_path.as_deref() != Some(artifact.to_str().unwrap_or(""));
                rec.rlib_path = Some(artifact.display().to_string());
                built_rlibs.insert(crate_name.clone(), artifact);
                if !hit || changed {
                    rebuilt_crates.insert(crate_name);
                }
                if hit {
                    hits += 1;
                } else {
                    misses += 1;
                }
            }
        }
        prepared = remaining;
        if !progressed || prepared.is_empty() {
            break;
        }
    }
    Some(CachedModuleRlibs {
        prelude_rlib,
        runtime_rlib,
        module_rlibs: built_rlibs,
        hits,
        misses,
    })
}

fn update_incremental_db(result: &CompileResult, target: Option<&TargetSpec>, allow_rlibs: bool) {
    let Some(checked) = &result.checked else {
        return;
    };
    if result.files.is_empty() {
        return;
    }
    let mut module_sources = std::collections::BTreeMap::new();
    for module in &checked.program.modules {
        if let Some(src) = result.files.get(&module.path) {
            module_sources.insert(module.name.clone(), src.text.clone());
        }
    }
    let cache_dir = lust::backend::resolve_cache_dir(None);
    let project_key = Path::new(&result.source.path)
        .canonicalize()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| result.source.path.clone());
    let prev_db = lust::db::IncrementalDb::load_for_project(&cache_dir, &project_key);
    let mut next_db = lust::db::IncrementalDb::snapshot(&checked.program, &module_sources);
    let diff = prev_db.diff(&next_db);
    next_db.preserve_rlibs(&prev_db, &diff);

    if allow_rlibs
        && let Some(built) = build_cached_module_rlibs(result, target, &mut next_db, &diff)
    {
        next_db.rlib_hits += built.hits;
        next_db.rlib_misses += built.misses;
    }

    next_db.total_rlib_hits = prev_db.total_rlib_hits + next_db.rlib_hits;
    next_db.total_rlib_misses = prev_db.total_rlib_misses + next_db.rlib_misses;
    if prev_db != next_db {
        let _ = next_db.save_for_project(&cache_dir, &project_key);
        let _ = next_db.save(&cache_dir);
    } else if lust::db::IncrementalDb::load(&cache_dir) != next_db {
        let _ = next_db.save(&cache_dir);
    }
}

fn strip_top_level_def_blocks(src: &str, strip_prelude: bool, strip_runtime: bool) -> String {
    const PRELUDE_TYPE_HEADERS: &[&str] = &[
        "pub(crate) struct ProcessOutput",
        "pub(crate) struct Pair<",
        "pub(crate) struct Condition",
        "pub(crate) enum Result<",
        "pub(crate) enum Maybe<",
        "pub(crate) enum Ordering",
        "pub(crate) enum Restart<",
        "pub struct ProcessOutput",
        "pub struct Pair<",
        "pub struct Condition",
        "pub enum Result<",
        "pub enum Maybe<",
        "pub enum Ordering",
        "pub enum Restart<",
    ];
    const PRELUDE_FN_HEADERS: &[&str] = &[
        "fn __lust_slice(",
        "fn __lust_index_of(",
        "fn __lust_read_line(",
        "fn __lust_read_rest(",
        "fn __lust_write_string(",
        "fn __lust_write_line(",
        "fn __lust_flush(",
    ];
    const RUNTIME_HEADERS: &[&str] = &[
        "pub(crate) struct LustBigInt",
        "impl LustBigInt",
        "impl std::cmp::Ord for LustBigInt",
        "impl std::cmp::PartialOrd for LustBigInt",
        "impl std::fmt::Display for LustBigInt",
        "impl std::fmt::Debug for LustBigInt",
        "pub(crate) struct LustRational",
        "impl LustRational",
        "impl std::cmp::Ord for LustRational",
        "impl std::cmp::PartialOrd for LustRational",
        "impl std::fmt::Display for LustRational",
        "impl std::fmt::Debug for LustRational",
        "pub(crate) struct LustComplex",
        "impl LustComplex",
        "impl std::fmt::Display for LustComplex",
        "pub(crate) enum LustSExpr",
        "impl LustSExpr",
        "impl std::fmt::Display for LustSExpr",
        "pub(crate) struct LustPList<",
        "struct LustPListNode<",
        "impl<T> LustPList<",
        "impl<T: PartialEq> PartialEq for LustPList<",
        "impl<T: Eq> Eq for LustPList<",
        "impl<T: std::hash::Hash> std::hash::Hash for LustPList<",
        "pub(crate) struct LustPVec<",
        "enum LustPVecNode<",
        "impl<T> LustPVec<",
        "impl<T: PartialEq + Clone> PartialEq for LustPVec<",
        "impl<T: Eq + Clone> Eq for LustPVec<",
        "impl<T: std::hash::Hash + Clone> std::hash::Hash for LustPVec<",
        "pub(crate) struct LustPMap<",
        "enum LustPMapNode<",
        "impl<K: Eq + std::hash::Hash + Clone, V: Clone> LustPMap<",
        "impl<K: Eq + std::hash::Hash + Clone, V: PartialEq + Clone> PartialEq for LustPMap<",
        "impl<K: Eq + std::hash::Hash + Clone, V: Eq + Clone> Eq for LustPMap<",
        "pub(crate) struct LustPSet<",
        "impl<T: Eq + std::hash::Hash + Clone> LustPSet<",
        "impl<T: Eq + std::hash::Hash + Clone> PartialEq for LustPSet<",
        "impl<T: Eq + std::hash::Hash + Clone> Eq for LustPSet<",
    ];
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut pending_attrs: Vec<&str> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.starts_with("#[") && !trimmed.starts_with("#![") {
            pending_attrs.push(line);
            i += 1;
            continue;
        }
        let is_prelude = strip_prelude
            && (PRELUDE_TYPE_HEADERS.iter().any(|h| line.starts_with(h))
                || PRELUDE_FN_HEADERS.iter().any(|h| line.starts_with(h)));
        let is_runtime = strip_runtime && RUNTIME_HEADERS.iter().any(|h| line.starts_with(h));
        if is_prelude || is_runtime {
            pending_attrs.clear();
            let mut depth = 0i32;
            let mut saw_brace = false;
            loop {
                for b in lines[i].bytes() {
                    if b == b'{' {
                        depth += 1;
                        saw_brace = true;
                    } else if b == b'}' {
                        depth -= 1;
                    }
                }
                let done =
                    (saw_brace && depth <= 0) || (!saw_brace && lines[i].trim_end().ends_with(';'));
                i += 1;
                if done || i >= lines.len() {
                    break;
                }
            }
            continue;
        }
        out.append(&mut pending_attrs);
        out.push(line);
        i += 1;
    }
    out.append(&mut pending_attrs);
    out.join("\n")
}

#[allow(clippy::too_many_arguments)]
fn try_build_separate_artifact(
    result: &CompileResult,
    stem: &str,
    binary: &Path,
    build_dir: &Path,
    release: bool,
    library: bool,
    target: Option<&TargetSpec>,
) -> bool {
    let (Some(checked), Some(rust)) = (&result.checked, &result.rust) else {
        return false;
    };
    if rust.modules.is_empty() || result.files.is_empty() {
        return false;
    }
    let mut module_sources = std::collections::BTreeMap::new();
    for module in &checked.program.modules {
        if let Some(src) = result.files.get(&module.path) {
            module_sources.insert(module.name.clone(), src.text.clone());
        }
    }
    let cache_dir = lust::backend::resolve_cache_dir(None);
    let project_key = Path::new(&result.source.path)
        .canonicalize()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| result.source.path.clone());
    let prev_db = lust::db::IncrementalDb::load_for_project(&cache_dir, &project_key);
    let mut next_db = lust::db::IncrementalDb::snapshot(&checked.program, &module_sources);
    let diff = prev_db.diff(&next_db);
    next_db.preserve_rlibs(&prev_db, &diff);

    let Some(built) = build_cached_module_rlibs(result, target, &mut next_db, &diff) else {
        return false;
    };
    if built.module_rlibs.len() != rust.modules.len() {
        return false;
    }
    let known_siblings: std::collections::HashSet<String> =
        built.module_rlibs.keys().cloned().collect();
    let mut stripped_lines = Vec::new();
    for line in rust.code.lines() {
        let trimmed = line.trim();
        let is_mod_decl = known_siblings.iter().any(|m| {
            trimmed == format!("pub mod {m};")
                || trimmed == format!("mod {m};")
                || trimmed == format!("pub(crate) mod {m};")
        });
        if !is_mod_decl {
            stripped_lines.push(line);
        }
    }
    let stripped = stripped_lines.join("\n");
    let Some(mut rw_root) = rewrite_module_for_rlib(&stripped, "", &known_siblings, true) else {
        return false;
    };
    let target_triple = target.and_then(|spec| spec.triple.as_deref());
    let mut cmd = std::process::Command::new("rustc");
    cmd.arg("--edition").arg("2024");
    if library {
        cmd.arg("--crate-type")
            .arg("lib")
            .arg("--crate-name")
            .arg(lust::ident::rust_value_ident(stem));
    } else {
        cmd.arg("--crate-name").arg("lust_separate_root");
    }
    cmd.arg("-L")
        .arg(format!("dependency={}", cache_dir.join("rlibs").display()));
    if release {
        cmd.arg("-C").arg("opt-level=3");
    }
    if let Some(triple) = target_triple {
        cmd.arg("--target").arg(triple);
    }
    let mut prelude_path = built.prelude_rlib.clone();
    if rw_root.needs_prelude && prelude_path.is_none() {
        if let Ok((p, _)) = lust::backend::compile_cached_prelude_rlib(target_triple, &cache_dir) {
            prelude_path = Some(p);
        } else {
            return false;
        }
    }
    let mut runtime_path = built.runtime_rlib.clone();
    if !rw_root.runtime_features.is_empty() && runtime_path.is_none() {
        let Some(p) = prelude_path.as_deref() else {
            return false;
        };
        if let Ok((rt, _)) = lust::backend::compile_cached_runtime_rlib(
            &rw_root.runtime_features,
            p,
            target_triple,
            &cache_dir,
        ) {
            runtime_path = Some(rt);
        } else {
            return false;
        }
    }
    // Keep separate_root.rs lean by stripping inline prelude/runtime bodies
    // when those crates are already linked via --extern.
    if prelude_path.is_some() || runtime_path.is_some() {
        rw_root.source = strip_top_level_def_blocks(
            &rw_root.source,
            prelude_path.is_some(),
            runtime_path.is_some(),
        );
    }
    if let Some(p) = &prelude_path {
        cmd.arg("--extern")
            .arg(format!("lust_prelude={}", p.display()));
    }
    if let Some(rt) = &runtime_path {
        cmd.arg("--extern")
            .arg(format!("lust_runtime={}", rt.display()));
    }
    for (name, path) in &built.module_rlibs {
        cmd.arg("--extern")
            .arg(format!("{name}={}", path.display()));
    }
    let root_tmp = lust::fsutil::temp_sibling(&build_dir.join("separate_root.rs"), "sep-root")
        .with_extension("rs");
    if lust::fsutil::write_file_atomic(&root_tmp, rw_root.source.as_bytes()).is_err() {
        return false;
    }
    cmd.arg("-o").arg(binary).arg(&root_tmp);
    let ok = cmd.output().is_ok_and(|o| o.status.success());
    let _ = fs::remove_file(&root_tmp);
    if ok {
        next_db.rlib_hits += built.hits;
        next_db.rlib_misses += built.misses;
        next_db.total_rlib_hits = prev_db.total_rlib_hits + next_db.rlib_hits;
        next_db.total_rlib_misses = prev_db.total_rlib_misses + next_db.rlib_misses;
        let _ = next_db.save_for_project(&cache_dir, &project_key);
        let _ = next_db.save(&cache_dir);
    }
    ok
}

pub fn attach_backend_diagnostics_for_target(
    result: &mut CompileResult,
    target_override: Option<&TargetSpec>,
) {
    if result.has_errors() {
        return;
    }
    let Some(rust) = &result.rust else {
        return;
    };
    let effective_target = match target_override {
        Some(spec) => Some(spec.clone()),
        None => match resolve_target(None, result) {
            Ok(spec) => spec,
            Err(diag) => {
                result.diagnostics.push(diag);
                return;
            }
        },
    };
    let has_crates = result
        .manifest
        .as_ref()
        .is_some_and(|manifest| !manifest.crates.is_empty());
    let externs = extern_crates_of(result);
    update_incremental_db(
        result,
        effective_target.as_ref(),
        !has_crates && externs.is_empty() && !rust.modules.is_empty(),
    );
    if has_crates {
        // `[crates]` deps resolve through Cargo; `cargo check` gives the same
        // rustc diagnostics without producing a binary.
        if let Some(spec) = effective_target.as_ref()
            && let Err(diag) = spec.ensure_installed()
        {
            result.diagnostics.push(diag);
            return;
        }
        let outcome = {
            let manifest = result.manifest.as_ref().expect("checked above");
            let rust = result.rust.as_ref().expect("checked above");
            lust::cargo_graph::run(lust::cargo_graph::CargoRequest {
                manifest,
                rust,
                target: effective_target.as_ref(),
                release: false,
                library: !lust::pipeline::has_entrypoint(result),
                output: None,
                locked: false,
            })
        };
        match outcome {
            Ok(mut cargo_outcome) => {
                lust::pipeline::apply_expansion_context(
                    &result.expanded,
                    &mut cargo_outcome.diagnostics,
                );
                result.diagnostics.extend(cargo_outcome.diagnostics);
            }
            Err(diag) => result.diagnostics.push(diag),
        }
        return;
    }
    match tempfile::tempdir() {
        Ok(tempdir) => {
            let generated = tempdir.path().join(rust.safe_root_file_name("program.rs"));
            if let Err(error) = rust.write_to_root(&generated) {
                result
                    .diagnostics
                    .push(io_diagnostic(&generated, "write generated Rust", &error));
                return;
            }
            match rustc_check_or_build_with_target(
                &generated,
                rust,
                None,
                tempdir.path(),
                false,
                !lust::pipeline::has_entrypoint(result),
                &externs,
                effective_target.as_ref(),
            ) {
                Ok(rustc) => {
                    let mut backend_diagnostics = rustc.diagnostics;
                    lust::pipeline::apply_expansion_context(
                        &result.expanded,
                        &mut backend_diagnostics,
                    );
                    result.diagnostics.extend(backend_diagnostics);
                }
                Err(error) => result.diagnostics.push(io_diagnostic(
                    Path::new(&result.source.path),
                    "invoke rustc",
                    &error,
                )),
            }
        }
        Err(error) => result.diagnostics.push(io_diagnostic(
            Path::new(&result.source.path),
            "create a temporary build directory",
            &error,
        )),
    }
}

pub fn verify_source_text(path: &Path, text: &str) -> Vec<Diagnostic> {
    let mut result = if path.exists() {
        lust::pipeline::compile_project_path_with_overlay(path, Some((path, text)))
    } else {
        compile_source(path.display().to_string(), text.to_owned())
    };
    attach_backend_diagnostics(&mut result);
    result.diagnostics
}

pub fn build_internal(
    file: &Path,
    output: Option<&Path>,
    release: bool,
) -> (CompileResult, PathBuf, PathBuf) {
    build_internal_with_options(file, output, release, false)
}

pub fn apply_library_emit(result: &mut CompileResult) {
    if result.has_errors() {
        return;
    }
    let Some(checked) = &result.checked else {
        return;
    };
    let module_sources: std::collections::HashMap<String, String> = result
        .files
        .iter()
        .map(|(path, source)| (path.clone(), source.text.clone()))
        .collect();
    let mut emitted = lust::codegen::emit_rust_with_options(
        &checked.program,
        &result.source.text,
        &module_sources,
        true,
    );
    if let Some(manifest) = &result.manifest {
        emitted.edition = manifest.build.edition.clone();
    }
    result.rust = Some(emitted);
}

pub fn build_internal_with_options(
    file: &Path,
    output: Option<&Path>,
    release: bool,
    library: bool,
) -> (CompileResult, PathBuf, PathBuf) {
    build_internal_for_target(file, output, release, library, None, false)
}

pub fn package_stem(file: &Path, result: &CompileResult) -> String {
    result
        .manifest
        .as_ref()
        .and_then(|manifest| manifest.package.name.as_deref())
        .or_else(|| {
            if file.is_dir() {
                None
            } else {
                file.file_stem().and_then(|stem| stem.to_str())
            }
        })
        .filter(|candidate| lust::manifest::is_safe_package_name(candidate))
        .unwrap_or("program")
        .to_owned()
}

pub fn build_internal_for_target(
    file: &Path,
    output: Option<&Path>,
    release: bool,
    library: bool,
    target_override: Option<&TargetSpec>,
    locked: bool,
) -> (CompileResult, PathBuf, PathBuf) {
    let (res, bin, generated, _) = build_internal_for_target_separate(
        file,
        output,
        release,
        library,
        target_override,
        locked,
        false,
    );
    (res, bin, generated)
}

#[allow(clippy::too_many_arguments)]
pub fn build_internal_for_target_separate(
    file: &Path,
    output: Option<&Path>,
    release: bool,
    library: bool,
    target_override: Option<&TargetSpec>,
    locked: bool,
    separate: bool,
) -> (CompileResult, PathBuf, PathBuf, bool) {
    let mut result = compile_file_with_options(file, target_override, release);
    if !library {
        result.diagnostics.extend(validate_entrypoint(&result));
    }
    let build_dir = PathBuf::from("target/lust");
    let effective_release = release
        || result
            .manifest
            .as_ref()
            .is_some_and(|manifest| manifest.build.release);
    let effective_target = match target_override {
        Some(spec) => Some(spec.clone()),
        None => match resolve_target(None, &result) {
            Ok(spec) => spec,
            Err(diag) => {
                result.diagnostics.push(diag);
                None
            }
        },
    };
    let stem = package_stem(file, &result);
    let binary = output.map(Path::to_path_buf).unwrap_or_else(|| {
        if library {
            build_dir.join(format!("lib{}.rlib", lust::ident::rust_value_ident(&stem)))
        } else if effective_target
            .as_ref()
            .is_some_and(TargetSpec::is_wasm_target)
        {
            build_dir.join(format!("{}.wasm", stem))
        } else {
            build_dir.join(&stem)
        }
    });
    let generated = build_dir.join(format!("{}.rs", stem));
    if result.has_errors() {
        return (result, binary, generated, false);
    }
    if library {
        apply_library_emit(&mut result);
    }
    if let Err(error) = fs::create_dir_all(&build_dir) {
        result
            .diagnostics
            .push(io_diagnostic(&build_dir, "create build directory", &error));
        return (result, binary, generated, false);
    }
    if let Some(parent) = binary.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        result
            .diagnostics
            .push(io_diagnostic(parent, "create output directory", &error));
        return (result, binary, generated, false);
    }
    let has_crates = result
        .manifest
        .as_ref()
        .is_some_and(|manifest| !manifest.crates.is_empty());
    if locked {
        verify_locked_graph(&mut result);
        if result.has_errors() {
            return (result, binary, generated, false);
        }
    }
    let Some(rust) = &result.rust else {
        return (result, binary, generated, false);
    };
    let externs = extern_crates_of(&result);
    let generated = if rust.modules.is_empty() {
        generated
    } else {
        build_dir
            .join(format!("{}.src", stem))
            .join(rust.safe_root_file_name(if library { "lib.rs" } else { "main.rs" }))
    };
    if let Some(parent) = generated.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        result.diagnostics.push(io_diagnostic(
            parent,
            "create generated source directory",
            &error,
        ));
        return (result, binary, generated, false);
    }
    if has_crates {
        if let Some(spec) = effective_target.as_ref()
            && let Err(diag) = spec.ensure_installed()
        {
            result.diagnostics.push(diag);
            return (result, binary, generated, false);
        }
        let outcome = {
            let manifest = result.manifest.as_ref().expect("checked above");
            lust::cargo_graph::run(lust::cargo_graph::CargoRequest {
                manifest,
                rust,
                target: effective_target.as_ref(),
                release: effective_release,
                library,
                output: Some(&binary),
                locked,
            })
        };
        match outcome {
            Ok(mut cargo_outcome) => {
                lust::pipeline::apply_expansion_context(
                    &result.expanded,
                    &mut cargo_outcome.diagnostics,
                );
                result.diagnostics.extend(cargo_outcome.diagnostics);
                if !result.has_errors() && !locked {
                    publish_package_lock(&mut result, cargo_outcome.cargo_lock);
                }
                return (result, binary, cargo_outcome.root_rs, false);
            }
            Err(diag) => {
                result.diagnostics.push(diag);
                return (result, binary, generated, false);
            }
        }
    }
    if let Err(error) = rust.write_to_root(&generated) {
        result
            .diagnostics
            .push(io_diagnostic(&generated, "write generated Rust", &error));
        return (result, binary, generated, false);
    }
    let used_separate = separate
        && externs.is_empty()
        && !rust.modules.is_empty()
        && try_build_separate_artifact(
            &result,
            &stem,
            &binary,
            &build_dir,
            effective_release,
            library,
            effective_target.as_ref(),
        );
    if !used_separate {
        match rustc_check_or_build_with_target(
            &generated,
            rust,
            Some(&binary),
            &build_dir,
            effective_release,
            library,
            &externs,
            effective_target.as_ref(),
        ) {
            Ok(rustc) => {
                let mut backend_diagnostics = rustc.diagnostics;
                lust::pipeline::apply_expansion_context(&result.expanded, &mut backend_diagnostics);
                result.diagnostics.extend(backend_diagnostics);
            }
            Err(error) => result
                .diagnostics
                .push(io_diagnostic(file, "invoke rustc", &error)),
        }
        if !result.has_errors() {
            update_incremental_db(
                &result,
                effective_target.as_ref(),
                !has_crates && externs.is_empty() && !rust.modules.is_empty(),
            );
        }
    }
    if !result.has_errors() && !locked {
        publish_package_lock(&mut result, None);
    }
    (result, binary, generated, used_separate)
}

/// `--locked` verification: the committed `lust.lock` must already record
/// exactly the resolved graph, including the `cargo` section whenever the
/// manifest has `[crates]`. Removed deps or crates leave a stale lock and
/// fail here instead of silently rewriting it.
fn verify_locked_graph(result: &mut CompileResult) {
    let Some(manifest) = result.manifest.as_ref() else {
        return;
    };
    let has_crates = !manifest.crates.is_empty();
    match lust::packages::read_lock(&manifest.root_dir) {
        Ok(committed) => {
            let satisfied = match (&committed, manifest.package_lock.as_ref()) {
                (None, None) => true,
                (Some(committed), Some(expected)) => {
                    lust::packages::locks_match(committed, expected)
                        && committed.cargo.is_some() == has_crates
                }
                _ => false,
            };
            if !satisfied {
                result.diagnostics.push(if committed.is_none() {
                    Diagnostic::error(
                        "LST6025",
                        "lust.lock is missing for a locked dependency graph",
                        None,
                    )
                    .help("run without --locked to create lust.lock")
                } else {
                    Diagnostic::error(
                        "LST6025",
                        "lust.lock does not match the resolved dependency graph",
                        None,
                    )
                    .help("run without --locked to update lust.lock")
                });
            }
        }
        Err(diag) => result.diagnostics.push(diag),
    }
}

/// Publish the resolved `lust.lock` to the package root after a successful
/// build. `cargo_lock` carries the exact `Cargo.lock` produced by the Cargo
/// build for `[crates]` projects (pure-Lust graphs store `None`).
fn publish_package_lock(result: &mut CompileResult, cargo_lock: Option<String>) {
    if result.has_errors() {
        return;
    }
    let Some(manifest) = result.manifest.as_ref() else {
        return;
    };
    let Some(mut lock) = manifest.package_lock.clone() else {
        return;
    };
    lock.cargo = cargo_lock;
    let path = lust::packages::lock_path(&manifest.root_dir);
    if let Err(error) = lust::packages::write_lock(&manifest.root_dir, &lock) {
        result
            .diagnostics
            .push(io_diagnostic(&path, "write lust.lock", &error));
    }
}

pub fn compile_file(file: &Path) -> CompileResult {
    compile_file_with_options(file, None, false)
}

pub fn compile_file_with_options(
    file: &Path,
    target_override: Option<&TargetSpec>,
    release_override: bool,
) -> CompileResult {
    if file.exists() {
        lust::pipeline::compile_project_with_options(
            file,
            std::collections::HashMap::new(),
            target_override,
            release_override,
        )
    } else {
        compile_source(file.display().to_string(), String::new()).with_io_error(io_diagnostic(
            file,
            "read source",
            &std::io::Error::new(std::io::ErrorKind::NotFound, "file not found"),
        ))
    }
}

trait WithIoError {
    fn with_io_error(self, diagnostic: Diagnostic) -> Self;
}

impl WithIoError for CompileResult {
    fn with_io_error(mut self, diagnostic: Diagnostic) -> Self {
        self.diagnostics.insert(0, diagnostic);
        self
    }
}
