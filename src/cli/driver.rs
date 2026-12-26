use super::output::io_diagnostic;
use lust::backend::rustc_check_or_build;
use lust::diagnostic::Diagnostic;
use lust::pipeline::{CompileResult, compile_source, validate_entrypoint};
use std::fs;
use std::path::{Path, PathBuf};

pub fn attach_backend_diagnostics(result: &mut CompileResult) {
    if result.has_errors() {
        return;
    }
    let Some(rust) = &result.rust else {
        return;
    };
    match tempfile::tempdir() {
        Ok(tempdir) => {
            let generated = tempdir.path().join(rust.safe_root_file_name("program.rs"));
            if let Err(error) = rust.write_to_root(&generated) {
                result
                    .diagnostics
                    .push(io_diagnostic(&generated, "write generated Rust", &error));
                return;
            }
            match rustc_check_or_build(
                &generated,
                rust,
                None,
                tempdir.path(),
                false,
                !lust::pipeline::has_entrypoint(result),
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
    let mut result = compile_source(path.display().to_string(), text.to_owned());
    attach_backend_diagnostics(&mut result);
    result.diagnostics
}

pub fn build_internal(
    file: &Path,
    output: Option<&Path>,
    release: bool,
) -> (CompileResult, PathBuf, PathBuf) {
    let mut result = compile_file(file);
    result.diagnostics.extend(validate_entrypoint(&result));
    let build_dir = PathBuf::from("target/lust");
    let effective_release = release
        || result
            .manifest
            .as_ref()
            .is_some_and(|manifest| manifest.build.release);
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
        .unwrap_or("program")
        .to_owned();
    let binary = output
        .map(Path::to_path_buf)
        .unwrap_or_else(|| build_dir.join(&stem));
    let generated = build_dir.join(format!("{}.rs", stem));
    if result.has_errors() {
        return (result, binary, generated);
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
    let generated = if rust.modules.is_empty() {
        generated
    } else {
        build_dir
            .join(format!("{}.src", stem))
            .join(rust.safe_root_file_name("main.rs"))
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
    if let Err(error) = rust.write_to_root(&generated) {
        result
            .diagnostics
            .push(io_diagnostic(&generated, "write generated Rust", &error));
        return (result, binary, generated);
    }
    match rustc_check_or_build(
        &generated,
        rust,
        Some(&binary),
        &build_dir,
        effective_release,
        false,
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
    if file.exists() {
        lust::pipeline::compile_project_path(file)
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
