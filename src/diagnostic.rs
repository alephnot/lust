use crate::source::{SourceFile, Span};
use serde::{Deserialize, Serialize};

/// Frozen JSON envelope schema version for CLI and MCP responses.
/// Additive optional fields remain compatible within version 1; breaking
/// changes to required fields or semantics require bumping this constant.
pub const SCHEMA_VERSION: u32 = 1;

/// Frozen Model Context Protocol stdio transport version.
pub const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

/// Canonical registry of every diagnostic code emitted by the compiler.
/// Locked by a unit test scanning `src/` so new codes cannot ship undocumented.
pub const DIAGNOSTIC_CODES: &[(&str, &str)] = &[
    ("LST0001", "I/O or toolchain invocation failure"),
    ("LST1001", "unclosed list delimiter"),
    ("LST1002", "mismatched opening and closing delimiters"),
    ("LST1003", "unexpected closing delimiter"),
    ("LST1006", "unsupported reader character"),
    ("LST1007", "unknown string escape sequence"),
    ("LST1008", "unterminated string literal"),
    ("LST1009", "invalid character literal"),
    ("LST2001", "invalid top-level form"),
    ("LST2002", "invalid or unknown type syntax"),
    ("LST2003", "malformed declaration header or signature"),
    ("LST2004", "duplicate struct definition"),
    ("LST2005", "duplicate function definition"),
    ("LST2006", "duplicate top-level value or type name"),
    ("LST2007", "type or variant name is not UpperCamelCase"),
    ("LST2008", "invalid value/field/parameter identifier"),
    ("LST2009", "duplicate struct field"),
    ("LST2010", "duplicate function parameter"),
    ("LST2011", "unknown user-defined type"),
    ("LST2013", "invalid main entrypoint signature"),
    ("LST2014", "missing main entrypoint for build or run"),
    ("LST2015", "duplicate enum definition"),
    ("LST2016", "duplicate enum variant"),
    ("LST2017", "unannotated reference field in struct or enum"),
    ("LST2018", "infinite-size recursive type definition"),
    ("LST2019", "invalid type parameter"),
    ("LST2020", "duplicate type or lifetime parameter"),
    ("LST2021", "wrong number of type arguments"),
    ("LST2022", "missing type arguments for generic type"),
    ("LST2023", "unused type or lifetime parameter on data type"),
    ("LST2024", "type parameter shadows user-defined type"),
    ("LST2025", "type parameter used as type constructor"),
    ("LST2026", "unused function type parameter"),
    ("LST2027", "invalid, duplicate, or unknown trait bound"),
    ("LST2028", "trait bound placed on data type definition"),
    (
        "LST2031",
        "cannot store function-typed parameter in trait impl method",
    ),
    ("LST2032", "duplicate trait definition"),
    ("LST2033", "malformed deftrait declaration"),
    ("LST2034", "trait method missing Self receiver parameter"),
    ("LST2035", "malformed impl block"),
    ("LST2036", "unknown trait or implementing type in impl"),
    ("LST2037", "impl targeting generic type instantiation"),
    ("LST2038", "duplicate impl of trait for type"),
    ("LST2039", "impl missing required method or associated type"),
    ("LST2040", "undeclared or duplicate item in impl"),
    ("LST2041", "impl method signature mismatch"),
    (
        "LST2042",
        "type does not implement trait or associated type",
    ),
    (
        "LST2043",
        "missing or ambiguous trait bound or associated type",
    ),
    ("LST2044", "trait is private to another module"),
    ("LST2045", "attempt to redefine prelude type"),
    (
        "LST2046",
        "invalid, ordered, undeclared, or missing lifetime parameter",
    ),
    (
        "LST2047",
        "invalid repr/derive attribute or GPU layout constraint violation",
    ),
    ("LST2048", "invalid fixed-size array length"),
    ("LST2050", "invalid foreign function interface declaration"),
    ("LST3001", "unknown variable"),
    ("LST3002", "unknown function or builtin"),
    ("LST3003", "form arity or structural syntax mismatch"),
    ("LST3004", "type mismatch"),
    (
        "LST3005",
        "mutation of immutable binding or shared reference",
    ),
    ("LST3006", "unknown struct field"),
    ("LST3007", "duplicate struct field initializer"),
    ("LST3008", "missing struct field initializer"),
    ("LST3009", "empty list is not a value"),
    ("LST3010", "calling non-function value"),
    ("LST3012", "return or try used inside closure"),
    ("LST3018", "break or continue used outside loop"),
    ("LST3019", "implicit copy of non-Copy element"),
    ("LST3021", "unsupported as cast"),
    ("LST3022", "fmt template is not a string literal"),
    ("LST3023", "fmt template placeholder mismatch"),
    ("LST3024", "unsupported assignment target"),
    ("LST3025", "unsupported reference depth or target in match"),
    ("LST3026", "unknown enum variant in pattern or constructor"),
    ("LST3028", "unreachable match arm"),
    ("LST3029", "non-exhaustive match"),
    ("LST3030", "invalid iterable in for loop"),
    ("LST3031", "unsupported match pattern"),
    (
        "LST3032",
        "uninferrable generic argument or float match pattern",
    ),
    (
        "LST3033",
        "conflicting generic inference or inconsistent or-pattern bindings",
    ),
    (
        "LST3034",
        "type parameter missing required builtin trait bound",
    ),
    ("LST3035", "try operand is neither Result nor Maybe"),
    ("LST3036", "try error type mismatch"),
    (
        "LST3037",
        "try container mismatch with enclosing function return",
    ),
    ("LST3038", "ambiguous unqualified enum variant constructor"),
    (
        "LST3039",
        "unsolved type parameter in variant constructor shorthand",
    ),
    ("LST3040", "Result/Maybe combinator container mismatch"),
    (
        "LST3041",
        "expected callable argument in combinator or callback",
    ),
    (
        "LST3042",
        "combinator callback return type mismatch or async form misuse",
    ),
    ("LST3043", "hash key type parameter missing Hash bound"),
    (
        "LST3044",
        "function exceeds its declared (effects ...) boundary or names an unknown effect",
    ),
    (
        "LST3045",
        "type parameter instantiation violates a struct/enum trait bound",
    ),
    ("LST3501", "warning: discarding non-unit value"),
    ("LST3502", "warning: redundant clone of Copy scalar value"),
    (
        "LST3503",
        "warning: duplicate literal match arm shadowed by an earlier unguarded arm",
    ),
    ("LST4001", "malformed defmacro definition"),
    ("LST4002", "duplicate macro definition"),
    ("LST4003", "macro arity mismatch"),
    ("LST4004", "macro expansion exceeded recursion depth limit"),
    (
        "LST4005",
        "invalid quasiquote/unquote/unquote-splicing usage",
    ),
    ("LST4006", "macro attempts to shadow core form"),
    ("LST5001", "rustc backend error"),
    ("LST5501", "rustc backend warning"),
    ("LST5801", "rustc backend note"),
    (
        "LST6001",
        "unreadable module file or non-canonical formatting",
    ),
    ("LST6003", "malformed mod declaration"),
    ("LST6004", "invalid module name"),
    ("LST6005", "duplicate module declaration"),
    ("LST6006", "malformed qualified reference"),
    ("LST6007", "reference to undeclared module"),
    ("LST6008", "cross-module access to private definition"),
    ("LST6020", "invalid lust.toml manifest entry"),
    (
        "LST6021",
        "active rustc does not match manifest rustc_version pin",
    ),
    (
        "LST6022",
        "invalid or unavailable compilation target triple",
    ),
    (
        "LST6023",
        "malformed or invalid cfg/cfg-if conditional compilation form",
    ),
    ("LST6024", "invalid or missing embedded asset path"),
    ("LST6025", "Cargo crate dependency graph or lust.lock error"),
    (
        "LST6026",
        "malformed or invalid module re-export (use/pub use)",
    ),
    ("LST6027", "invalid WGSL shader source"),
    (
        "LST6028",
        "operation unavailable on the browser compilation target",
    ),
    ("LST6029", "invalid or incompatible wasm build artifact"),
    ("LST7001", "no applicable fix available"),
    ("LST7002", "selected fixes overlap"),
    ("LST8001", "patch produced no result"),
    ("LST8002", "patch base hash mismatch"),
    ("LST8003", "unknown patch operation"),
    (
        "LST8004",
        "patch span out of bounds, inverted, or mid-character",
    ),
    ("LST8005", "overlapping patch edits"),
    ("LST8006", "unknown graph definition id in patch"),
    ("LST8007", "definition kind cannot be renamed"),
    ("LST8008", "imprecise reference span during rename"),
    ("LST8009", "invalid replacement identifier in rename"),
    ("LST8010", "conflicting patch operation arguments"),
    ("LST8011", "graph or definitions unavailable for patch"),
    ("LST8013", "patch write-time staleness or write failure"),
];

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FixCost {
    Zero,
    Allocation,
    BehaviorChange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiagnosticTag {
    Unnecessary,
    Deprecated,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedInformation {
    pub message: String,
    pub span: Span,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<FixCost>,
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
    /// Secondary spans providing macro, trait, or borrow provenance context.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_information: Vec<RelatedInformation>,
    /// Classification tags for editor/agent triage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<DiagnosticTag>,
    /// Optional provenance or explanation URI (defaults to `lust://diagnostics/<code>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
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
            related_information: Vec::new(),
            tags: Vec::new(),
            why: None,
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
            related_information: Vec::new(),
            tags: Vec::new(),
            why: None,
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
    #[serde(skip_serializing_if = "Vec::is_empty", rename = "relatedInformation")]
    pub related_information: Vec<RelatedInformationJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<DiagnosticTag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Serialize)]
pub struct RelatedInformationJson {
    pub message: String,
    pub span: SpanJson,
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
    let expansion_stack: Vec<ExpansionContextJson> = diagnostic
        .expansion_stack
        .iter()
        .map(to_expansion_json)
        .collect();
    let mut related_information: Vec<RelatedInformationJson> = diagnostic
        .related_information
        .iter()
        .map(|info| {
            let (line, column) = source.line_col(info.span.start);
            let (end_line, end_column) = source.line_col(info.span.end);
            RelatedInformationJson {
                message: info.message.clone(),
                span: SpanJson {
                    path: info.file.clone().unwrap_or_else(|| source.path.clone()),
                    start_byte: info.span.start,
                    end_byte: info.span.end,
                    line,
                    column,
                    end_line,
                    end_column,
                },
            }
        })
        .collect();
    if related_information.is_empty() && !diagnostic.expansion_stack.is_empty() {
        for ctx in &diagnostic.expansion_stack {
            let (line, column) = source.line_col(ctx.invocation_span.start);
            let (end_line, end_column) = source.line_col(ctx.invocation_span.end);
            related_information.push(RelatedInformationJson {
                message: format!("expanded from macro '{}'", ctx.macro_name),
                span: SpanJson {
                    path: source.path.clone(),
                    start_byte: ctx.invocation_span.start,
                    end_byte: ctx.invocation_span.end,
                    line,
                    column,
                    end_line,
                    end_column,
                },
            });
        }
    }
    let tags = effective_tags(diagnostic);
    let why = effective_why(diagnostic);
    let fixes = diagnostic
        .fixes
        .iter()
        .cloned()
        .map(|mut f| {
            if f.cost.is_none() {
                f.cost = Some(infer_fix_cost(f.safety, &f.summary));
            }
            f
        })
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
        fixes,
        expansion,
        expansion_stack,
        related_information,
        tags,
        why,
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

pub fn explain_code(raw: &str) -> Option<serde_json::Value> {
    let code = raw.trim().to_ascii_uppercase();
    if let Some((_, desc)) = DIAGNOSTIC_CODES.iter().find(|(c, _)| *c == code) {
        let prefix = code.get(..4).unwrap_or("");
        let (category, advice, example) = match prefix {
            "LST1" => (
                "lex/parse",
                "Run `lust fix FILE --dry-run --json` for mechanical delimiter repairs, or `lust fmt` after fixing syntax.",
                "Broken: (defn main () unit (println 1)   Fixed: (defn main () unit (println 1))",
            ),
            "LST2" => (
                "declaration/layout/lifetime",
                "Check top-level signatures, explicit lifetime parameters ('a), (repr C) derives, and type parameter bounds.",
                "Borrowed struct field: (defstruct (View 'a) (s (str 'a)))",
            ),
            "LST3" => (
                "type/effect/pattern",
                "Check explicit types, no implicit numeric casts (use `as`), exhaustive match arms, (effects ...) clauses, and LST3502 clone fixes.",
                "Explicit cast: (+ (as x i64) y); redundant Copy clone: `lust fix` removes it automatically",
            ),
            "LST4" => (
                "macro/expansion",
                "Run `lust expand FILE` and inspect `expansionStack` to trace the offending macro invocation.",
                "Keep helper references module-qualified inside pub macro templates",
            ),
            "LST5" => (
                "backend/rustc",
                "Inspect `backendCode` and `lust explain <E-code>` for Lust-vocabulary ownership guidance; backend fixes stay manual-review.",
                "Use `(ref x)` to borrow, `(clone x)` to duplicate explicitly, or `(fn move ...)` for escaping closures",
            ),
            "LST6" => (
                "cli/package/shader/target",
                "Check lust.toml/lust.lock, target availability (`rustup target add wasm32-unknown-unknown`), WGSL validity, and browser-safe builtins.",
                "Gate OS-only calls with `(cfg native ...)` and validate shaders via `naga`",
            ),
            "LST8" => (
                "patch/rename",
                "Check baseSha256 freshness, valid UTF-8 byte spans, non-overlapping edits, and valid target identifiers.",
                "Fetch fresh ids via `lust inspect FILE --summary --json` and retry the atomic patch",
            ),
            _ => (
                "io/general",
                "Verify the path exists, is readable, and matches the expected CLI contract.",
                "Use `lust check FILE --json` for structured path diagnostics",
            ),
        };
        return Some(serde_json::json!({
            "code": code,
            "kind": "lust",
            "category": category,
            "summary": desc,
            "advice": advice,
            "example": example,
        }));
    }
    let (summary, advice, example) = match code.as_str() {
        "E0382" => (
            "use of moved value",
            "Borrow with `(ref x)` when the callee only reads, reorder uses before the move, or add an explicit `(clone x)` when an owned copy is intended.",
            "(let ((s string (string \"hi\"))) (println (len (ref s))) (println s))",
        ),
        "E0499" => (
            "cannot borrow value as mutable more than once at a time",
            "End the first `(mutref ...)` borrow before taking the next one (scope with `let`/`do` or pass separate struct fields).",
            "(let ((a (mutref i64) (mutref (field p x)))) (set! (deref a) 1)) (set! (field p y) 2)",
        ),
        "E0502" => (
            "cannot borrow value as mutable because it is also borrowed as immutable",
            "Finish reading `(ref ...)` values (or clone a small `Copy`/scalar value) before mutating via `set!`, `push!`, or `(mutref ...)`.",
            "(let ((n usize (len xs))) (push! xs (as n i64)))",
        ),
        "E0505" => (
            "cannot move out of value because it is borrowed",
            "Drop or finish using the `(ref ...)`/`(mutref ...)` borrow before moving the owner, or pass `(ref x)` downstream.",
            "(let ((k usize (len (ref s)))) (consume s))",
        ),
        "E0506" => (
            "cannot assign to value because it is borrowed",
            "Complete the read borrow before calling `(set! place ...)` on the same binding or field.",
            "(let ((v i64 (deref r))) (set! x (+ v 1)))",
        ),
        "E0507" => (
            "cannot move out of a borrowed value",
            "Match through `(ref ...)` and borrow fields, or add an explicit `(clone ...)` when moving an owned field out of a reference is intended.",
            "(match r ((Some v) (clone (deref v))) ((None) (string \"\")))",
        ),
        "E0597" | "E0373" => (
            "borrowed value does not live long enough / closure outlives capture",
            "Return an owned value (`string`, `(vec T)`) instead of a borrow of a local, tie input/output lifetimes with `'a`, or use `(fn move ...)` for escaping closures.",
            "(fn move ((x i64)) (+ x 1))",
        ),
        "E0716" => (
            "temporary value dropped while borrowed",
            "Bind the expression producing the temporary to a `let` local before taking `(ref ...)` or `(mutref ...)` of it.",
            "(let ((tmp string (fmt \"{}\" x))) (use-str (ref tmp)))",
        ),
        "E0596" => (
            "cannot borrow value as mutable",
            "Declare the binding with `(mut name Type ...)` or accept `(mutref T)` in the function signature before mutating or passing `(mutref name)`.",
            "(let ((mut xs (vec i64) (vector i64 1))) (push! xs 2))",
        ),
        "E0503" => (
            "cannot use value because it was mutably borrowed",
            "Finish mutating through `(mutref ...)` before reading the owner again, or copy a `Copy` value before starting the mutable borrow.",
            "(let ((a (mutref i64) (mutref x))) (set! (deref a) 2)) (println x)",
        ),
        "E0384" => (
            "cannot assign twice to immutable variable",
            "Mark the binding mutable with `(mut name Type init)` (or pass `(mutref T)` for parameter mutation).",
            "(let ((mut count i64 0)) (set! count (+ count 1)))",
        ),
        "E0515" => (
            "cannot return value referencing local variable",
            "Return an owned value (`string`, `(vec T)`, struct) or `(clone ...)` instead of returning `(ref local)` or a slice borrowed from a local.",
            "(defn make-msg () string (string \"hello\"))",
        ),
        "E0521" => (
            "borrowed data escapes outside of function",
            "Return an owned value, tie input/output lifetimes with `('a)`, or move owned data into escaping closures with `(fn move ...)`.",
            "(defn keep ('a) ((s (str 'a))) (str 'a) s)",
        ),
        "E0621" => (
            "explicit lifetime required in the type of parameter",
            "Add a shared lifetime parameter `('a)` on `defn`/`defstruct`/`defenum` linking the borrowed input and output types.",
            "(defn pick ('a) ((flag bool) (a (str 'a)) (b (str 'a))) (str 'a) (if flag a b))",
        ),
        "E0277" => (
            "trait bound not satisfied (Copy, Clone, Send, Pod, Zeroable, Display, Hash, or user trait)",
            "Add the missing bound on the generic function parameter (e.g. `((T Clone))`), add `(derive Copy Pod Zeroable)` for GPU structs, or avoid capturing `rc`/`rc-mut` in `thread-spawn`/`thread-scope`.",
            "(defn dup ((T Clone)) ((x (ref T))) T (clone (deref x)))",
        ),
        _ => return None,
    };
    Some(serde_json::json!({
        "code": code,
        "kind": "rustc",
        "category": "ownership/trait",
        "summary": summary,
        "advice": advice,
        "example": example,
    }))
}

pub fn infer_fix_cost(safety: FixSafety, summary: &str) -> FixCost {
    match safety {
        FixSafety::Mechanical | FixSafety::BehaviorPreserving => FixCost::Zero,
        FixSafety::ManualReview => {
            if summary.contains("clone") {
                FixCost::Allocation
            } else {
                FixCost::BehaviorChange
            }
        }
    }
}

pub fn effective_tags(diagnostic: &Diagnostic) -> Vec<DiagnosticTag> {
    if !diagnostic.tags.is_empty() {
        return diagnostic.tags.clone();
    }
    let mut tags = Vec::new();
    let is_unnecessary = diagnostic.code == "LST3502"
        || matches!(
            diagnostic.backend_code.as_deref(),
            Some("dead_code" | "unused_variables" | "unused_mut" | "unused_imports")
        );
    if is_unnecessary {
        tags.push(DiagnosticTag::Unnecessary);
    } else if diagnostic.backend_code.as_deref() == Some("deprecated") {
        tags.push(DiagnosticTag::Deprecated);
    }
    tags
}

pub fn effective_why(diagnostic: &Diagnostic) -> Option<String> {
    diagnostic.why.clone().or_else(|| {
        DIAGNOSTIC_CODES
            .iter()
            .any(|(c, _)| *c == diagnostic.code)
            .then(|| format!("lust://diagnostics/{}", diagnostic.code))
    })
}

pub fn fix(id: &str, summary: &str, safety: FixSafety, edits: Vec<TextEdit>) -> Fix {
    Fix {
        id: id.to_owned(),
        summary: summary.to_owned(),
        safety,
        cost: Some(infer_fix_cost(safety, summary)),
        edits,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    #[test]
    fn diagnostic_registry_covers_all_emitted_codes() {
        let mut seen = BTreeSet::new();
        let mut prev: Option<&str> = None;
        for (code, desc) in DIAGNOSTIC_CODES {
            assert!(!desc.is_empty(), "empty description for {code}");
            assert!(seen.insert(*code), "duplicate code {code}");
            if let Some(p) = prev {
                assert!(p < *code, "registry out of order: {p} >= {code}");
            }
            prev = Some(code);
        }

        fn scan_dir(dir: &Path, registry: &BTreeSet<&str>, missing: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan_dir(&path, registry, missing);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let bytes = text.as_bytes();
                    let mut i = 0;
                    while i + 8 < bytes.len() {
                        if bytes[i] == b'"'
                            && &bytes[i + 1..i + 4] == b"LST"
                            && bytes[i + 4..i + 8].iter().all(u8::is_ascii_digit)
                            && !bytes[i + 8].is_ascii_alphanumeric()
                        {
                            let code = std::str::from_utf8(&bytes[i + 1..i + 8]).unwrap();
                            if !registry.contains(code) {
                                missing.push(format!("{}: {}", path.display(), code));
                            }
                            i += 8;
                        } else {
                            i += 1;
                        }
                    }
                }
            }
        }

        let mut missing = Vec::new();
        scan_dir(Path::new("src"), &seen, &mut missing);
        assert!(
            missing.is_empty(),
            "unregistered diagnostic codes: {:?}",
            missing
        );
    }
}
