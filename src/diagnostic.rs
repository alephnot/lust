use crate::source::{SourceFile, Span};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FixSafety {
    Mechanical,
    BehaviorPreserving,
    ManualReview,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEdit {
    #[serde(rename = "startByte")]
    pub start: usize,
    #[serde(rename = "endByte")]
    pub end: usize,
    pub replacement: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fix {
    pub id: String,
    pub summary: String,
    pub safety: FixSafety,
    pub edits: Vec<TextEdit>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpansionContext {
    pub macro_name: String,
    pub invocation_span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    pub span: Option<Span>,
    /// Path of the file the span belongs to when compiling a multi-file
    /// project. `None` means the compilation's primary (or only) file, which
    /// keeps every single-file flow byte-compatible.
    pub file: Option<String>,
    pub expected: Option<String>,
    pub actual: Option<String>,
    pub help: Option<String>,
    pub backend_code: Option<String>,
    pub fixes: Vec<Fix>,
    /// Innermost macro expansion that produced the offending code, when diagnosable.
    pub expansion: Option<ExpansionContext>,
    /// Full macro expansion provenance stack from innermost to outermost.
    #[serde(default)]
    pub expansion_stack: Vec<ExpansionContext>,
}

impl Diagnostic {
    pub fn error(code: impl Into<String>, message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            severity: Severity::Error,
            code: code.into(),
            message: message.into(),
            span,
            file: None,
            expected: None,
            actual: None,
            help: None,
            backend_code: None,
            fixes: Vec::new(),
            expansion: None,
            expansion_stack: Vec::new(),
        }
    }

    pub fn warning(
        code: impl Into<String>,
        message: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self {
            severity: Severity::Warning,
            code: code.into(),
            message: message.into(),
            span,
            file: None,
            expected: None,
            actual: None,
            help: None,
            backend_code: None,
            fixes: Vec::new(),
            expansion: None,
            expansion_stack: Vec::new(),
        }
    }

    pub fn expected(mut self, expected: impl Into<String>) -> Self {
        self.expected = Some(expected.into());
        self
    }

    pub fn actual(mut self, actual: impl Into<String>) -> Self {
        self.actual = Some(actual.into());
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn backend_code(mut self, code: impl Into<String>) -> Self {
        self.backend_code = Some(code.into());
        self
    }

    pub fn fix(mut self, fix: Fix) -> Self {
        self.fixes.push(fix);
        self
    }
}

#[derive(Serialize)]
pub struct DiagnosticJson {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<SpanJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "backendCode")]
    pub backend_code: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<Fix>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expansion: Option<ExpansionContextJson>,
    #[serde(skip_serializing_if = "Vec::is_empty", rename = "expansionStack")]
    pub expansion_stack: Vec<ExpansionContextJson>,
}

#[derive(Serialize)]
pub struct ExpansionContextJson {
    #[serde(rename = "macro")]
    pub macro_name: String,
    pub invocation: SpanJson,
}

#[derive(Serialize)]
pub struct SpanJson {
    pub path: String,
    #[serde(rename = "startByte")]
    pub start_byte: usize,
    #[serde(rename = "endByte")]
    pub end_byte: usize,
    pub line: usize,
    pub column: usize,
    #[serde(rename = "endLine")]
    pub end_line: usize,
    #[serde(rename = "endColumn")]
    pub end_column: usize,
}

pub fn diagnostic_json(source: &SourceFile, diagnostic: &Diagnostic) -> DiagnosticJson {
    let span = diagnostic.span.map(|span| {
        let (line, column) = source.line_col(span.start);
        let (end_line, end_column) = source.line_col(span.end);
        SpanJson {
            path: source.path.clone(),
            start_byte: span.start,
            end_byte: span.end,
            line,
            column,
            end_line,
            end_column,
        }
    });
    let to_expansion_json = |context: &ExpansionContext| {
        let span = context.invocation_span;
        let (line, column) = source.line_col(span.start);
        let (end_line, end_column) = source.line_col(span.end);
        ExpansionContextJson {
            macro_name: context.macro_name.clone(),
            invocation: SpanJson {
                path: source.path.clone(),
                start_byte: span.start,
                end_byte: span.end,
                line,
                column,
                end_line,
                end_column,
            },
        }
    };
    let expansion = diagnostic.expansion.as_ref().map(to_expansion_json);
    let expansion_stack = diagnostic
        .expansion_stack
        .iter()
        .map(to_expansion_json)
        .collect();
    DiagnosticJson {
        severity: diagnostic.severity,
        code: diagnostic.code.clone(),
        message: diagnostic.message.clone(),
        file: diagnostic.file.clone(),
        span,
        expected: diagnostic.expected.clone(),
        actual: diagnostic.actual.clone(),
        help: diagnostic.help.clone(),
        backend_code: diagnostic.backend_code.clone(),
        fixes: diagnostic.fixes.clone(),
        expansion,
        expansion_stack,
    }
}

pub fn render_human(source: &SourceFile, diagnostic: &Diagnostic) -> String {
    let mut output = String::new();
    let severity = match diagnostic.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Note => "note",
    };
    if let Some(span) = diagnostic.span {
        let (line, column) = source.line_col(span.start);
        output.push_str(&format!(
            "{}[{}]: {}\n  --> {}:{}:{}\n",
            severity, diagnostic.code, diagnostic.message, source.path, line, column
        ));
        if let Some(text) = source.line_text(line) {
            output.push_str(&format!("   |\n{:3}| {}\n   | ", line, text));
            let width = span
                .len()
                .max(1)
                .min(text.chars().count().saturating_sub(column - 1).max(1));
            output.push_str(&" ".repeat(column.saturating_sub(1)));
            output.push_str(&"^".repeat(width));
            output.push('\n');
        }
    } else {
        output.push_str(&format!(
            "{}[{}]: {}\n",
            severity, diagnostic.code, diagnostic.message
        ));
    }
    if let Some(expected) = &diagnostic.expected {
        output.push_str(&format!("   = expected: {}\n", expected));
    }
    if let Some(actual) = &diagnostic.actual {
        output.push_str(&format!("   = actual: {}\n", actual));
    }
    if let Some(backend) = &diagnostic.backend_code {
        output.push_str(&format!("   = rust diagnostic: {}\n", backend));
    }
    if !diagnostic.expansion_stack.is_empty() {
        for context in &diagnostic.expansion_stack {
            let (line, column) = source.line_col(context.invocation_span.start);
            output.push_str(&format!(
                "   = in expansion of macro '{}' invoked at {}:{}:{}\n",
                context.macro_name, source.path, line, column
            ));
        }
    } else if let Some(context) = &diagnostic.expansion {
        let (line, column) = source.line_col(context.invocation_span.start);
        output.push_str(&format!(
            "   = in expansion of macro '{}' invoked at {}:{}:{}\n",
            context.macro_name, source.path, line, column
        ));
    }
    if let Some(help) = &diagnostic.help {
        output.push_str(&format!("   = help: {}\n", help));
    }
    output
}

pub fn fix(id: &str, summary: &str, safety: FixSafety, edits: Vec<TextEdit>) -> Fix {
    Fix {
        id: id.to_owned(),
        summary: summary.to_owned(),
        safety,
        edits,
    }
}
