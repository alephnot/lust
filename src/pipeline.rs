use crate::ast::Expr;
use crate::check::{CheckOutput, check_program};
use crate::codegen::{RustOutput, emit_rust};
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

    if !has_errors(&diagnostics) {
        let expansion = expand_program(&parsed.expressions);
        expanded = expansion.expressions;
        diagnostics.extend(expansion.diagnostics);
    }

    if !has_errors(&diagnostics) {
        let check_output = check_program(&expanded);
        diagnostics.extend(check_output.diagnostics.clone());
        if !has_errors(&diagnostics) {
            rust = Some(emit_rust(&check_output.program, &source.text));
        }
        checked = Some(check_output);
    }

    CompileResult {
        source,
        diagnostics,
        expanded,
        checked,
        rust,
        saw_comment: parsed.saw_comment,
    }
}

pub fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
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
        .find(|function| function.name == "main")
    {
        Some(main) => {
            if !main.params.is_empty() {
                diagnostics.push(
                    Diagnostic::error("PTH2013", "main must not take parameters", Some(main.span))
                        .expected("()")
                        .actual(format!("{} parameter(s)", main.params.len())),
                );
            }
            if main.return_type != crate::types::Type::Unit {
                diagnostics.push(
                    Diagnostic::error("PTH2013", "main must return unit in v0", Some(main.span))
                        .expected("unit")
                        .actual(main.return_type.to_string())
                        .help("use process-exit and result-oriented entrypoints when they are added; for now print or panic instead"),
                );
            }
        }
        None => {
            diagnostics.push(
                Diagnostic::error("PTH2014", "program has no main function", None)
                    .help("add (defn main () unit ...)"),
            );
        }
    }
    diagnostics
}
