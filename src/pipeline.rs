use crate::ast::{Expr, ExprKind};
use crate::check::{CheckOutput, check_program};
use crate::codegen::{RustOutput, emit_rust, emit_rust_with_sources};
use crate::diagnostic::{Diagnostic, Severity};
use crate::expand::expand_program;
use crate::parser::parse_source;
use crate::source::SourceFile;

pub struct CompileResult {
    pub source: SourceFile,
    pub diagnostics: Vec<Diagnostic>,
    pub expanded: Vec<Expr>,
    pub checked: Option<CheckOutput>,
    pub rust: Option<RustOutput>,
    pub saw_comment: bool,
    /// All files of the module graph by path when compiling a project;
    /// empty for buffer-oriented single-file compilation.
    pub files: std::collections::HashMap<String, SourceFile>,
    /// Loaded `lust.toml` manifest when compiling a project that has one.
    pub manifest: Option<crate::manifest::Manifest>,
}

impl CompileResult {
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }
}

pub fn compile_source(path: impl Into<String>, text: impl Into<String>) -> CompileResult {
    let source = SourceFile::new(path, text);
    let parsed = parse_source(&source);
    let mut diagnostics = parsed.diagnostics;
    let mut expanded = Vec::new();
    let mut checked = None;
    let mut rust = None;

    let mut macro_defs = Vec::new();
    let mut macro_refs = Vec::new();
    if !has_errors(&diagnostics) {
        let cfg = crate::target::CfgContext::default();
        let (filtered, cfg_diags) = crate::target::filter_cfg_forms(&parsed.expressions, &cfg);
        diagnostics.extend(cfg_diags);
        let expansion = expand_program(&filtered);
        let mut nested_cfg_diags = Vec::new();
        expanded = expansion
            .expressions
            .iter()
            .map(|expr| crate::target::eval_cfg_in_expr(expr, &cfg, &mut nested_cfg_diags))
            .collect();
        macro_defs = expansion.macro_defs;
        macro_refs = expansion.macro_refs;
        diagnostics.extend(expansion.diagnostics);
        diagnostics.extend(nested_cfg_diags);
    }

    let mut files = std::collections::HashMap::new();
    if !has_errors(&diagnostics) {
        let mut check_output = check_program(&expanded);
        check_output.program.macro_defs = macro_defs;
        check_output.program.macro_references = macro_refs;
        diagnostics.extend(check_output.diagnostics.clone());
        validate_embedded_shaders(&check_output, &mut files, &mut diagnostics);
        if !has_errors(&diagnostics) {
            rust = Some(emit_rust(&check_output.program, &source.text));
        }
        checked = Some(check_output);
    }

    // Macro substitution can legitimately duplicate diagnostics: an argument
    // spliced into several positions produces the same error at the same span
    // once per copy. Exact duplicates carry no extra information, so collapse
    // them while preserving order. Expansion context is intentionally ignored
    // for identity: an error inside a template is the same error no matter
    // which invocation surfaced it, and the first note is representative.
    let mut seen = std::collections::HashSet::new();
    diagnostics.retain(|diagnostic| {
        seen.insert((
            diagnostic.severity,
            diagnostic.code.clone(),
            diagnostic.message.clone(),
            diagnostic.span,
            diagnostic.file.clone(),
        ))
    });

    CompileResult {
        source,
        diagnostics,
        expanded,
        checked,
        rust,
        saw_comment: parsed.saw_comment,
        files,
        manifest: None,
    }
}

/// Validate every deduplicated embedded `.wgsl` asset exactly once. Failures
/// are attributed to the shader file itself (its own `SourceFile` is
/// registered in `files` for JSON/human rendering); non-WGSL assets pass
/// through untouched.
fn validate_embedded_shaders(
    check_output: &CheckOutput,
    files: &mut std::collections::HashMap<String, SourceFile>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for asset in &check_output.program.embedded_assets {
        if asset.extension().and_then(|ext| ext.to_str()) != Some("wgsl") {
            continue;
        }
        let display = asset.display().to_string();
        let Ok(text) = std::fs::read_to_string(asset) else {
            // check_include_asset already enforced a readable UTF-8 file;
            // a failure here is a filesystem race, not a shader error.
            continue;
        };
        let wgsl_file = SourceFile::new(display.clone(), text);
        if let Err(error) = crate::shader::validate(&wgsl_file.text) {
            diagnostics.push(crate::shader::asset_diagnostic(&wgsl_file, &error));
        }
        files.entry(display).or_insert(wgsl_file);
    }
}

/// Compile the module graph rooted at `path`, reading all files from disk.
/// Every parse/expansion diagnostic is attributed to its own file, and the
/// returned `files` map supports per-file rendering.
pub fn compile_project_path(path: &std::path::Path) -> CompileResult {
    compile_project_path_with_overlay(path, None)
}

/// Compile a project where one file's content is overlaid in memory — the
/// mechanism patch verification uses to validate edits without writing.
pub fn compile_project_path_with_overlay(
    path: &std::path::Path,
    overlay: Option<(&std::path::Path, &str)>,
) -> CompileResult {
    compile_project_with_overlays(
        path,
        overlay
            .map(|(overlay_path, text)| (overlay_path.display().to_string(), text.to_owned()))
            .into_iter()
            .collect(),
    )
}

/// Compile a project with several files overlaid in memory — multi-file
/// patch verification.
pub fn compile_project_with_overlays(
    path: &std::path::Path,
    overlays: std::collections::HashMap<String, String>,
) -> CompileResult {
    compile_project_with_options(path, overlays, None, false)
}

pub fn compile_project_with_options(
    path: &std::path::Path,
    overlays: std::collections::HashMap<String, String>,
    target_override: Option<&crate::target::TargetSpec>,
    release_override: bool,
) -> CompileResult {
    compile_project_with_profile(path, overlays, target_override, release_override, false)
}

/// `compile_project_with_options` plus the `--dev` inversion; see
/// `crate::project::load_project_with_profile`.
pub fn compile_project_with_profile(
    path: &std::path::Path,
    overlays: std::collections::HashMap<String, String>,
    target_override: Option<&crate::target::TargetSpec>,
    release_override: bool,
    dev_override: bool,
) -> CompileResult {
    let project = crate::project::load_project_with_profile(
        path,
        overlays,
        target_override,
        release_override,
        dev_override,
    );
    let mut files = project.files();
    let mut diagnostics = project.manifest_diagnostics.clone();
    if let Some(manifest) = &project.manifest {
        let manifest_path = manifest.path.display().to_string();
        if let Ok(text) = std::fs::read_to_string(&manifest.path) {
            files.insert(manifest_path.clone(), SourceFile::new(manifest_path, text));
        }
        if let Some(pin_diag) = manifest.check_rustc_version(crate::backend::rustc_version()) {
            diagnostics.push(pin_diag);
        }
    }
    for module in &project.modules {
        let file = module.path.clone();
        for diagnostic in &module.diagnostics {
            let mut diagnostic = diagnostic.clone();
            if diagnostic.file.is_none() {
                diagnostic.file = Some(file.clone());
            }
            diagnostics.push(diagnostic);
        }
    }
    let root = &project.modules[project.root];
    let mut checked = None;
    let mut rust = None;
    if !has_errors(&diagnostics) {
        let inputs: Vec<crate::check::ModuleInput<'_>> = project
            .modules
            .iter()
            .map(|module| crate::check::ModuleInput {
                name: module.name.clone(),
                path: module.path.clone(),
                imports: module.imports.clone(),
                expressions: &module.expressions,
            })
            .collect();
        let mut check_output = crate::check::check_modules_with_options(
            &inputs,
            crate::check::CheckOptions {
                browser_abi: project.browser_abi,
                wasm_bindgen_futures: project.wasm_bindgen_futures,
            },
        );
        for module in &project.modules {
            check_output
                .program
                .macro_defs
                .extend(module.macro_defs.iter().cloned());
            check_output
                .program
                .macro_references
                .extend(module.macro_refs.iter().cloned());
        }
        diagnostics.extend(check_output.diagnostics.clone());
        validate_embedded_shaders(&check_output, &mut files, &mut diagnostics);
        if !has_errors(&diagnostics) {
            let module_sources: std::collections::HashMap<String, String> = files
                .iter()
                .map(|(path, source)| (path.clone(), source.text.clone()))
                .collect();
            let mut emitted =
                emit_rust_with_sources(&check_output.program, &root.source.text, &module_sources);
            if let Some(manifest) = &project.manifest {
                emitted.edition = manifest.build.edition.clone();
            }
            rust = Some(emitted);
        }
        checked = Some(check_output);
    }

    // Same duplicate collapse as single-file compilation, but file-aware:
    // identical spans in different files are distinct diagnostics.
    let mut seen = std::collections::HashSet::new();
    diagnostics.retain(|diagnostic| {
        seen.insert((
            diagnostic.severity,
            diagnostic.code.clone(),
            diagnostic.message.clone(),
            diagnostic.span,
            diagnostic.file.clone(),
        ))
    });

    CompileResult {
        source: root.source.clone(),
        diagnostics,
        expanded: root.expressions.clone(),
        checked,
        rust,
        saw_comment: false,
        files,
        manifest: project.manifest,
    }
}

pub fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
}

/// Whether the checked program defines a root-module main, making binary
/// crate compilation appropriate.
pub fn has_entrypoint(result: &CompileResult) -> bool {
    result.checked.as_ref().is_some_and(|checked| {
        checked.program.functions.iter().any(|function| {
            function.name == "main" && function.module == checked.program.root_module
        })
    })
}

pub fn validate_entrypoint(result: &CompileResult) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let Some(checked) = &result.checked else {
        return diagnostics;
    };
    match checked
        .program
        .functions
        .iter()
        .find(|function| function.name == "main" && function.module == checked.program.root_module)
    {
        Some(main) => {
            if !main.params.is_empty() {
                diagnostics.push(
                    Diagnostic::error("LST2013", "main must not take parameters", Some(main.span))
                        .expected("()")
                        .actual(format!("{} parameter(s)", main.params.len())),
                );
            }
            if main.return_type != crate::types::Type::Unit {
                diagnostics.push(
                    Diagnostic::error("LST2013", "main must return unit", Some(main.span))
                        .expected("unit")
                        .actual(main.return_type.to_string())
                        .help("return unit from main and call (exit code) to terminate with a non-zero status"),
                );
            }
        }
        None => {
            diagnostics.push(
                Diagnostic::error("LST2014", "program has no main function", None)
                    .help("add (defn main () unit ...)"),
            );
        }
    }
    diagnostics
}

/// Build a span-to-expansion-context index over expanded expressions. Backend
/// (rustc) diagnostics bypass the checker, so their expansion context is
/// recovered post-hoc by exact span match. When several expansion copies share
/// one span, the first context in document order wins — mirroring the
/// duplicate-diagnostic collapse, which also keeps the first occurrence.
pub fn expansion_context_index(
    expanded: &[Expr],
) -> std::collections::HashMap<(usize, usize), Vec<crate::diagnostic::ExpansionContext>> {
    let mut index = std::collections::HashMap::new();
    fn walk(
        expression: &Expr,
        index: &mut std::collections::HashMap<
            (usize, usize),
            Vec<crate::diagnostic::ExpansionContext>,
        >,
    ) {
        if !expression.provenance.is_empty() {
            index
                .entry((expression.span.start, expression.span.end))
                .or_insert_with(|| {
                    expression
                        .provenance
                        .iter()
                        .rev()
                        .map(|provenance| crate::diagnostic::ExpansionContext {
                            macro_name: provenance.macro_name.clone(),
                            invocation_span: provenance.invocation_span,
                        })
                        .collect()
                });
        }
        if let ExprKind::List(items) = &expression.kind {
            for item in items {
                walk(item, index);
            }
        }
    }
    for expression in expanded {
        walk(expression, &mut index);
    }
    index
}

/// Attach expansion context to diagnostics that do not already carry it,
/// using exact span matches against expanded expressions. Used for rustc
/// diagnostics remapped through the source map.
pub fn apply_expansion_context(
    expanded: &[Expr],
    diagnostics: &mut [crate::diagnostic::Diagnostic],
) {
    if diagnostics
        .iter()
        .all(|diagnostic| diagnostic.expansion.is_some())
    {
        return;
    }
    let index = expansion_context_index(expanded);
    if index.is_empty() {
        return;
    }
    for diagnostic in diagnostics.iter_mut() {
        if diagnostic.expansion.is_some() {
            continue;
        }
        if let Some(span) = diagnostic.span
            && let Some(stack) = index.get(&(span.start, span.end))
            && let Some(innermost) = stack.first()
        {
            diagnostic.expansion = Some(innermost.clone());
            diagnostic.expansion_stack = stack.clone();
            if diagnostic.backend_code.is_some()
                && diagnostic
                    .help
                    .as_deref()
                    .is_none_or(|h| !h.contains("lust expand"))
            {
                let note = format!(
                    "error crossed macro '{}' — run `lust expand` to inspect expanded bindings",
                    innermost.macro_name
                );
                diagnostic.help = Some(match diagnostic.help.take() {
                    Some(existing) => format!("{existing}; {note}"),
                    None => note,
                });
            }
        }
    }
}
