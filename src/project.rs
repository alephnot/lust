//! Module-graph loading: discovery, transitive file loading, and per-file
//! parsing/expansion.
//!
//! - `(mod geometry)` at top level loads `geometry.lust` from the package's
//!   source root; subdirectory paths like `(mod math/vec2)` load
//!   `math/vec2.lust`. Explicit `.lust` extensions and invalid segments
//!   (`. `, `..`, leading/trailing `/`) are rejected.
//! - when a `lust.toml` manifest is present, `[dependencies]` entries resolve
//!   `(mod dep)` (and `(mod dep/sub)`) from the dependency's local path.
//! - loading is transitive, deduplicated by module name, and cycle-tolerant —
//!   circular imports are legal because everything compiles as one crate
//! - `pub` macros cross module boundaries: `expand_project` registers every
//!   module's public macros before expanding, so importers can invoke them
//!   qualified (`module/macro`) even across circular imports
//! - a file may only reference modules it directly declares

use crate::diagnostic::Diagnostic;
use crate::manifest::Manifest;
use crate::parser::parse_source;
use crate::source::SourceFile;
use crate::types::is_module_name;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct ModuleUnit {
    /// Module name (simple or slash-separated subdir path); the root unit uses
    /// its file stem.
    pub name: String,
    /// Path as loaded (not necessarily canonicalized).
    pub path: String,
    pub source: SourceFile,
    /// Module names this file directly declares, in declaration order.
    pub imports: Vec<String>,
    pub expressions: Vec<crate::ast::Expr>,
    /// Parse/expansion/module-resolution diagnostics, all local to this file.
    pub diagnostics: Vec<Diagnostic>,
    pub macro_defs: Vec<crate::typed::MacroDefRecord>,
    pub macro_refs: Vec<crate::typed::MacroRefRecord>,
}

pub struct Project {
    /// Index of the root module in `modules` (always 0 by construction).
    pub root: usize,
    pub modules: Vec<ModuleUnit>,
    /// Discovered `lust.toml` manifest, if any.
    pub manifest: Option<Manifest>,
    /// Manifest parse/validation diagnostics attributed to `lust.toml`.
    pub manifest_diagnostics: Vec<Diagnostic>,
    /// Browser ABI selected by the effective target and merged `[crates]`;
    /// `Native` for non-browser targets.
    pub browser_abi: crate::target::BrowserAbi,
    /// Whether the merged `[crates]` graph provides `wasm-bindgen-futures`,
    /// required for `(spawn-local ...)` on the Bindgen ABI.
    pub wasm_bindgen_futures: bool,
}

impl Project {
    pub fn files(&self) -> HashMap<String, SourceFile> {
        self.modules
            .iter()
            .map(|module| (module.path.clone(), module.source.clone()))
            .collect()
    }
}

/// Load the transitive module graph rooted at `path`.
pub fn load_project(path: &Path) -> Project {
    load_project_with_overlay(path, None)
}

/// Load the graph with one file's content supplied from memory instead of
/// disk. Patch verification uses this to type-check edits before writing.
pub fn load_project_with_overlay(path: &Path, overlay: Option<(&Path, &str)>) -> Project {
    let overlays: HashMap<String, String> = overlay
        .map(|(overlay_path, text)| (overlay_path.display().to_string(), text.to_owned()))
        .into_iter()
        .collect();
    load_project_with_overlays(path, overlays)
}

/// Load the graph with several files' contents supplied from memory.
/// Multi-file patch verification uses this to type-check a cross-file
/// transaction before writing any of it.
pub fn load_project_with_overlays(path: &Path, overlays: HashMap<String, String>) -> Project {
    load_project_with_options(path, overlays, None, false)
}

/// Load the module graph with overlays and target/release context for
/// `(cfg ...)` and `(cfg-if ...)` conditional compilation.
pub fn load_project_with_options(
    path: &Path,
    overlays: HashMap<String, String>,
    target_override: Option<&crate::target::TargetSpec>,
    release_override: bool,
) -> Project {
    load_project_with_profile(path, overlays, target_override, release_override, false)
}

/// `load_project_with_options` plus a `--dev` inversion: when `dev_override`
/// is set the manifest's `release = true` is suppressed, so `(cfg release)`
/// stays off and dev-profile codegen applies even in release-pinned projects.
pub fn load_project_with_profile(
    path: &Path,
    overlays: HashMap<String, String>,
    target_override: Option<&crate::target::TargetSpec>,
    release_override: bool,
    dev_override: bool,
) -> Project {
    let (entry, manifest, mut manifest_diagnostics) = crate::manifest::resolve_entry(path);
    let effective_target = if let Some(target) = target_override {
        target.clone()
    } else if let Some(raw) = manifest.as_ref().and_then(|m| m.build.target.as_deref()) {
        match crate::target::TargetSpec::from_triple(raw) {
            Ok(spec) => spec,
            Err(diag) => {
                manifest_diagnostics.push(diag);
                crate::target::TargetSpec::host()
            }
        }
    } else {
        crate::target::TargetSpec::host()
    };
    let effective_release = crate::target::resolve_effective_release(
        release_override,
        dev_override,
        manifest.as_ref().is_some_and(|m| m.build.release),
    );
    let browser_abi = crate::target::browser_abi_for(
        &effective_target,
        manifest
            .as_ref()
            .map(|manifest| {
                manifest
                    .crates
                    .iter()
                    .map(|dep| dep.name.as_str())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    let cfg = crate::target::CfgContext::new(effective_target, effective_release);
    let wasm_bindgen_futures = manifest.as_ref().is_some_and(|manifest| {
        manifest
            .crates
            .iter()
            .any(|dep| dep.name == "wasm-bindgen-futures")
    });
    if !entry.is_file()
        && !overlays.contains_key(&entry.display().to_string())
        && manifest.is_some()
    {
        return Project {
            root: 0,
            modules: vec![ModuleUnit {
                name: "main".to_owned(),
                path: entry.display().to_string(),
                source: SourceFile::new(entry.display().to_string(), String::new()),
                imports: Vec::new(),
                expressions: Vec::new(),
                diagnostics: Vec::new(),
                macro_defs: Vec::new(),
                macro_refs: Vec::new(),
            }],
            manifest,
            manifest_diagnostics,
            browser_abi,
            wasm_bindgen_futures,
        };
    }
    let root_dir = entry
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let mut loader = Loader {
        modules: Vec::new(),
        indices: HashMap::new(),
        overlay: overlays,
        manifest: manifest.clone(),
        cfg: cfg.clone(),
    };
    loader.load(&entry, None, &root_dir);
    let mut project = Project {
        root: 0,
        modules: loader.modules,
        manifest,
        manifest_diagnostics,
        browser_abi,
        wasm_bindgen_futures,
    };
    expand_project(&mut project, &cfg);
    project
}

/// Project-wide macro registration and expansion. Registration scans every
/// module's defmacro forms surface-level — malformed ones simply export
/// nothing and are diagnosed properly during their own module's expansion —
/// then each file expands with the public macros of its direct imports
/// seeded under module-qualified names. Because registration completes
/// before any expansion, circular module graphs expand consistently.
fn collect_module_pub_exports(
    expressions: &[crate::ast::Expr],
) -> std::collections::HashSet<String> {
    let mut exports = std::collections::HashSet::new();
    for expr in expressions {
        let Some(items) = expr.as_list() else {
            continue;
        };
        let Some(head) = items.first().and_then(crate::ast::Expr::as_symbol) else {
            continue;
        };
        if !matches!(
            head,
            "defn"
                | "defgen"
                | "defextern"
                | "defopaque"
                | "defasync"
                | "defstruct"
                | "defenum"
                | "deftrait"
                | "defconst"
                | "deftype"
                | "defmacro"
                | "defsyntax"
                | "defproc"
        ) {
            continue;
        }
        if !items.get(1).is_some_and(|e| e.is_symbol("pub")) {
            continue;
        }
        let Some(name_expr) = items.get(2) else {
            continue;
        };
        let name = name_expr.as_symbol().or_else(|| {
            name_expr
                .as_list()
                .and_then(|list| list.first())
                .and_then(crate::ast::Expr::as_symbol)
        });
        if let Some(name) = name {
            exports.insert(name.to_owned());
        }
    }
    exports
}

fn expand_project(project: &mut Project, cfg: &crate::target::CfgContext) {
    // Registration: module name -> macro name -> definition.
    let mut registry: HashMap<String, HashMap<String, crate::expand::MacroDef>> = HashMap::new();
    for module in &project.modules {
        let pub_exports = collect_module_pub_exports(&module.expressions);
        let mut macros = HashMap::new();
        for expression in &module.expressions {
            if !matches!(
                expression.head_symbol(),
                Some("defmacro" | "defsyntax" | "defproc")
            ) {
                continue;
            }
            if let Some((name, mut def)) = crate::expand::parse_macro_definition(expression) {
                def.def_module = Some(module.name.clone());
                def.def_name = name.clone();
                def.pub_exports = pub_exports.clone();
                macros.insert(name, def);
            }
        }
        registry.insert(module.name.clone(), macros);
    }
    // Expansion: seeds are the public macros of direct imports, qualified.
    for index in 0..project.modules.len() {
        let module = &project.modules[index];
        if module
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == crate::diagnostic::Severity::Error)
        {
            continue;
        }
        let mut seed: HashMap<String, crate::expand::MacroDef> = HashMap::new();
        for import in &module.imports {
            if let Some(macros) = registry.get(import) {
                for (name, def) in macros {
                    if def.public {
                        seed.insert(format!("{}/{}", import, name), def.clone());
                    }
                }
            }
        }
        let home = module.name.clone();
        let expansion =
            crate::expand::expand_program_with_seed(&module.expressions, seed, Some(&home));
        let mut cfg_diagnostics = Vec::new();
        let expressions: Vec<crate::ast::Expr> = expansion
            .expressions
            .iter()
            .map(|expr| crate::target::eval_cfg_in_expr(expr, cfg, &mut cfg_diagnostics))
            .collect();
        let module = &mut project.modules[index];
        module.expressions = expressions;
        module.macro_defs = expansion.macro_defs;
        module.macro_refs = expansion.macro_refs;
        module.diagnostics.extend(expansion.diagnostics);
        module.diagnostics.extend(cfg_diagnostics);
    }
}

struct Loader {
    modules: Vec<ModuleUnit>,
    /// Module name → index, for deduplication and cycle cutting.
    indices: HashMap<String, usize>,
    overlay: HashMap<String, String>,
    manifest: Option<Manifest>,
    cfg: crate::target::CfgContext,
}

impl Loader {
    fn resolve_module_path(&self, module_name: &str, base_dir: &Path) -> (PathBuf, PathBuf) {
        if let Some(manifest) = &self.manifest {
            if let Some(dep) = manifest.dependency(module_name) {
                let dep_base = dep
                    .entry
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf();
                return (dep.entry.clone(), dep_base);
            }
            if let Some((prefix, rest)) = module_name.split_once('/')
                && let Some(dep) = manifest.dependency(prefix)
            {
                let dep_base = dep
                    .entry
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf();
                let mut child = dep_base.clone();
                for segment in rest.split('/') {
                    child.push(segment);
                }
                child.set_extension("lust");
                return (child, dep_base);
            }
        }
        let mut child = base_dir.to_path_buf();
        for segment in module_name.split('/') {
            child.push(segment);
        }
        child.set_extension("lust");
        (child, base_dir.to_path_buf())
    }

    fn load(&mut self, path: &Path, requested_name: Option<&str>, base_dir: &Path) -> usize {
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("main")
            .to_owned();
        let name = requested_name.unwrap_or(&stem).to_owned();
        if let Some(index) = self.indices.get(&name) {
            return *index;
        }
        // Reserve the index before recursing so circular imports terminate.
        let index = self.modules.len();
        self.indices.insert(name.clone(), index);
        self.modules.push(ModuleUnit {
            name: name.clone(),
            path: path.display().to_string(),
            source: SourceFile::new(path.display().to_string(), String::new()),
            imports: Vec::new(),
            expressions: Vec::new(),
            diagnostics: Vec::new(),
            macro_defs: Vec::new(),
            macro_refs: Vec::new(),
        });

        let overlaid = self.overlay.get(&path.display().to_string()).cloned();
        let text = match overlaid.or_else(|| std::fs::read_to_string(path).ok()) {
            Some(text) => text,
            None => {
                self.modules[index].diagnostics.push(
                    Diagnostic::error(
                        "LST6001",
                        format!("cannot read module file '{}'", path.display()),
                        None,
                    )
                    .help("module files must exist next to the file that declares them"),
                );
                return index;
            }
        };
        let source = SourceFile::new(path.display().to_string(), text);
        let parsed = parse_source(&source);
        let mut diagnostics = parsed.diagnostics;
        let (filtered_expressions, cfg_diagnostics) =
            crate::target::filter_cfg_forms(&parsed.expressions, &self.cfg);
        diagnostics.extend(cfg_diagnostics);

        // Module declarations are scanned on surface syntax: they are
        // module-system directives, not macro-expandable forms.
        let mut imports = Vec::new();
        for expression in &filtered_expressions {
            let Some(items) = expression.as_list() else {
                continue;
            };
            if items.first().and_then(crate::ast::Expr::as_symbol) != Some("mod") {
                continue;
            }
            if items.len() != 2 {
                diagnostics.push(
                    Diagnostic::error(
                        "LST6003",
                        "mod requires exactly one module name",
                        Some(expression.span),
                    )
                    .expected("(mod geometry)"),
                );
                continue;
            }
            let Some(module_name) = items[1].as_symbol().map(str::to_owned) else {
                diagnostics.push(Diagnostic::error(
                    "LST6003",
                    "module name must be a symbol",
                    Some(items[1].span),
                ));
                continue;
            };
            if module_name.ends_with(".lust") || !is_module_name(&module_name) {
                diagnostics.push(
                    Diagnostic::error(
                        "LST6004",
                        format!("invalid module name '{}'", module_name),
                        Some(items[1].span),
                    )
                    .help(
                        "use identifier segments separated by '/': (mod geometry) or (mod math/vec2)",
                    ),
                );
                continue;
            }
            if imports.contains(&module_name) {
                diagnostics.push(Diagnostic::error(
                    "LST6005",
                    format!("duplicate module declaration '{}'", module_name),
                    Some(items[1].span),
                ));
                continue;
            }
            imports.push(module_name.clone());
            let (child_path, child_base_dir) = self.resolve_module_path(&module_name, base_dir);
            if !child_path.exists() {
                diagnostics.push(
                    Diagnostic::error(
                        "LST6001",
                        format!(
                            "module '{}' not found: expected file '{}'",
                            module_name,
                            child_path.display()
                        ),
                        Some(items[1].span),
                    )
                    .help("create the file under the package root or declare a [dependencies] entry in lust.toml"),
                );
                continue;
            }
            let child_index = self.load(&child_path, Some(&module_name), &child_base_dir);
            // Loading is index-stable; duplicates surface only when two
            // different names resolve to distinct files, which cannot happen
            // through a single name. A second file claiming an existing name
            // is detected when it is loaded directly.
            let _ = child_index;
        }

        // Expansion is deferred to the project-wide pass: macro registration
        // needs every file parsed before any file expands, so that circular
        // imports cannot order-depend. Parsed forms are stashed for now.
        self.modules[index].expressions = filtered_expressions;
        self.modules[index].imports = imports;
        self.modules[index].source = source;
        self.modules[index].diagnostics = diagnostics;
        index
    }
}
