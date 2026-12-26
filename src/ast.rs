use crate::source::Span;
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
    /// Macro-expansion provenance stack from outermost to innermost, when
    /// this node came out of template instantiation. Spans inside still point
    /// at real source text; provenance records the full chain of expansions.
    pub provenance: Vec<MacroProvenance>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MacroProvenance {
    pub macro_name: String,
    pub invocation_span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Integer(String),
    Float(String),
    String(String),
    Char(char),
    Bool(bool),
    Symbol(String),
    List(Vec<Expr>),
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self {
            kind,
            span,
            provenance: Vec::new(),
        }
    }

    pub fn symbol(value: impl Into<String>, span: Span) -> Self {
        Self::new(ExprKind::Symbol(value.into()), span)
    }

    pub fn is_symbol(&self, expected: &str) -> bool {
        matches!(&self.kind, ExprKind::Symbol(actual) if actual == expected)
    }

    pub fn as_symbol(&self) -> Option<&str> {
        match &self.kind {
            ExprKind::Symbol(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Expr]> {
        match &self.kind {
            ExprKind::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn head_symbol(&self) -> Option<&str> {
        self.as_list()?.first()?.as_symbol()
    }

    /// Push the given macro context onto every node's provenance stack
    /// (outermost first, innermost last), skipping exact duplicates so
    /// repeated re-traversal never bloats the stack.
    pub fn tag_provenance(&mut self, provenance: &MacroProvenance) {
        if !self.provenance.contains(provenance) {
            self.provenance.push(provenance.clone());
        }
        if let ExprKind::List(items) = &mut self.kind {
            for item in items {
                item.tag_provenance(provenance);
            }
        }
    }

    pub fn flat(&self) -> String {
        match &self.kind {
            ExprKind::Integer(value) | ExprKind::Float(value) => value.clone(),
            ExprKind::String(value) => escape_string(value),
            ExprKind::Char(value) => escape_char(*value),
            ExprKind::Bool(value) => value.to_string(),
            ExprKind::Symbol(value) => value.clone(),
            ExprKind::List(items) => {
                let inner = items.iter().map(Expr::flat).collect::<Vec<_>>().join(" ");
                format!("({})", inner)
            }
        }
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.flat())
    }
}

/// Render a char literal in canonical source form.
pub fn escape_char(value: char) -> String {
    match value {
        '\n' => "'\\n'".to_owned(),
        '\r' => "'\\r'".to_owned(),
        '\t' => "'\\t'".to_owned(),
        '\0' => "'\\0'".to_owned(),
        '\\' => "'\\\\'".to_owned(),
        '\'' => "'\\''".to_owned(),
        other => format!("'{other}'"),
    }
}

pub fn escape_string(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 2);
    output.push('"');
    for character in value.chars() {
        match character {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\0' => output.push_str("\\0"),
            character => output.push(character),
        }
    }
    output.push('"');
    output
}
