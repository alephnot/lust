//! WGSL validation for embedded `.wgsl` assets and `(wgsl "...")` literals.
//!
//! Parsing and semantic checking are delegated to `naga`; this module adapts
//! its diagnostics back onto Lust `SourceFile`/span coordinates with the
//! LST6027 code.

use crate::diagnostic::Diagnostic;
use crate::source::{SourceFile, Span};
use std::ops::Range;

/// A naga rejection with the byte range in the WGSL source that produced it,
/// when naga could attribute one.
pub struct WgslError {
    /// Primary message plus the `source()` chain, one per line.
    pub message: String,
    /// Byte range within the WGSL source text.
    pub range: Option<Range<usize>>,
}

impl WgslError {
    fn new(error: &dyn std::error::Error, range: Option<Range<usize>>) -> Self {
        let mut message = error.to_string();
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            message.push_str("\ncaused by: ");
            message.push_str(&cause.to_string());
            source = cause.source();
        }
        Self { message, range }
    }
}

/// Parse and semantically validate WGSL `source`. `Capabilities::empty()`
/// keeps validation strict: no extensions, no relaxed rules.
pub fn validate(source: &str) -> Result<(), WgslError> {
    let module = naga::front::wgsl::parse_str(source).map_err(|error| {
        let range = error
            .labels()
            .find_map(|(span, _)| span.to_range())
            .map(|range| range.start..range.end);
        WgslError::new(&error, range)
    })?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    );
    validator.validate(&module).map_err(|error| {
        let range = error
            .spans()
            .find_map(|(span, _)| span.to_range())
            .map(|range| range.start..range.end);
        WgslError::new(error.as_inner(), range)
    })?;
    Ok(())
}

/// LST6027 diagnostic for a WGSL asset file: `wgsl_file` is the parsed
/// `.wgsl` source, `span` selects the offending byte range inside it (or the
/// whole file when naga gave no range), and `fallback` attributes errors
/// that cannot be placed.
pub fn asset_diagnostic(wgsl_file: &SourceFile, error: &WgslError) -> Diagnostic {
    let span = error
        .range
        .clone()
        .filter(|range| range.end <= wgsl_file.text.len() && range.start <= range.end)
        .map(|range| Span {
            start: range.start,
            end: range.end,
        })
        .unwrap_or(Span {
            start: 0,
            end: wgsl_file.text.len(),
        });
    let mut diagnostic = Diagnostic::error("LST6027", "invalid WGSL shader", Some(span))
        .help("naga rejected the shader source");
    diagnostic.file = Some(wgsl_file.path.clone());
    diagnostic.actual = Some(error.message.clone());
    diagnostic
}

/// LST6027 diagnostic retargeted to a span inside the Lust file that embeds
/// the shader (an `include-str` call site or a `(wgsl "...")` literal). The
/// naga detail cannot be mapped back through string escapes, so it is
/// reported verbatim.
pub fn literal_diagnostic(error: &WgslError, span: Span, file: Option<String>) -> Diagnostic {
    let mut diagnostic = Diagnostic::error("LST6027", "invalid WGSL shader", Some(span))
        .help("naga rejected the shader source");
    diagnostic.file = file;
    diagnostic.actual = Some(error.message.clone());
    diagnostic
}

/// Convenience wrapper kept for callers that only have the shader text and a
/// fallback span in an enclosing Lust file.
pub fn validate_wgsl(source: &str, file: &SourceFile, span: Span) -> Result<(), Diagnostic> {
    validate(source).map_err(|error| literal_diagnostic(&error, span, Some(file.path.clone())))
}
