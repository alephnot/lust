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
    let externs = extern_crates_of(result);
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
    build_internal_for_target(file, output, release, library, None)
}

pub fn build_internal_for_target(
    file: &Path,
    output: Option<&Path>,
    release: bool,
    library: bool,
    target_override: Option<&TargetSpec>,
) -> (CompileResult, PathBuf, PathBuf) {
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
    let stem = result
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
        .to_owned();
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
        return (result, binary, generated);
    }
    if library {
        apply_library_emit(&mut result);
    }
    if let Err(error) = fs::create_dir_all(&build_dir) {
        result
            .diagnostics
            .push(io_diagnostic(&build_dir, "create build directory", &error));
        return (result, binary, generated);
    }
    if let Some(parent) = binary.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        result
            .diagnostics
            .push(io_diagnostic(parent, "create output directory", &error));
        return (result, binary, generated);
    }
    let Some(rust) = &result.rust else {
        return (result, binary, generated);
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
        return (result, binary, generated);
    }
    if let Some(manifest) = result.manifest.as_ref()
        && !manifest.crates.is_empty()
    {
        match lust::cargo_graph::generate_cargo_project(
            manifest,
            rust,
            &build_dir,
            library,
            effective_target
                .as_ref()
                .is_some_and(TargetSpec::is_wasm_target),
        ) {
            Ok(cargo_project) => {
                let target_triple = effective_target
                    .as_ref()
                    .and_then(TargetSpec::effective_triple);
                if let Some(spec) = effective_target.as_ref()
                    && let Err(diag) = spec.ensure_installed()
                {
                    result.diagnostics.push(diag);
                    return (result, binary, cargo_project.root_rs);
                }
                if let Err(diag) = lust::cargo_graph::build_cargo_project(
                    &cargo_project,
                    target_triple,
                    effective_release,
                ) {
                    result.diagnostics.push(diag);
                }
                return (result, binary, cargo_project.root_rs);
            }
            Err(error) => {
                result.diagnostics.push(io_diagnostic(
                    &build_dir,
                    "generate Cargo project",
                    &error,
                ));
                return (result, binary, generated);
            }
        }
    }
    if let Err(error) = rust.write_to_root(&generated) {
        result
            .diagnostics
            .push(io_diagnostic(&generated, "write generated Rust", &error));
        return (result, binary, generated);
    }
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
    (result, binary, generated)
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
