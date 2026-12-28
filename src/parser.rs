use crate::ast::{Expr, ExprKind};
use crate::diagnostic::{Diagnostic, FixSafety, TextEdit, fix};
use crate::lexer::{Comment, Token, TokenKind};
use crate::source::{SourceFile, Span};

pub struct Parsed {
    pub expressions: Vec<Expr>,
    pub diagnostics: Vec<Diagnostic>,
    pub saw_comment: bool,
    pub comments: Vec<Comment>,
}

pub fn parse_tokens(tokens: &[Token], source_len: usize) -> (Vec<Expr>, Vec<Diagnostic>) {
    parse_tokens_inner(tokens, source_len, None)
}

fn parse_tokens_inner(
    tokens: &[Token],
    source_len: usize,
    source: Option<&SourceFile>,
) -> (Vec<Expr>, Vec<Diagnostic>) {
    let mut parser = Parser {
        tokens,
        index: 0,
        diagnostics: Vec::new(),
        source_len,
        source,
    };
    let mut expressions = Vec::new();
    while !parser.at_end() {
        if matches!(parser.peek_kind(), Some(TokenKind::Close(_))) {
            let span = parser.peek_span().unwrap();
            parser.diagnostics.push(
                Diagnostic::error("LST1003", "unexpected closing delimiter", Some(span))
                    .help("remove this delimiter or add a matching opening delimiter before it")
                    .fix(fix(
                        "remove-unexpected-close",
                        "Remove the unexpected closing delimiter",
                        FixSafety::Mechanical,
                        vec![TextEdit {
                            start: span.start,
                            end: span.end,
                            replacement: String::new(),
                        }],
                    )),
            );
            parser.index += 1;
            continue;
        }
        if let Some(expr) = parser.parse_expr() {
            expressions.push(expr);
        } else {
            parser.synchronize();
        }
    }
    (expressions, parser.diagnostics)
}

struct Parser<'a, 'b> {
    tokens: &'a [Token],
    index: usize,
    diagnostics: Vec<Diagnostic>,
    source_len: usize,
    /// Present when parsing a real `SourceFile`, enabling line/column
    /// cross-references in `LST1001` nesting hints.
    source: Option<&'b SourceFile>,
}

impl Parser<'_, '_> {
    fn at_end(&self) -> bool {
        self.index >= self.tokens.len()
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.index)
    }

    fn peek_kind(&self) -> Option<&TokenKind> {
        self.peek().map(|token| &token.kind)
    }

    fn peek_span(&self) -> Option<Span> {
        self.peek().map(|token| token.span)
    }

    /// The last-opened `LST1001` emitted inside the list opening at
    /// `open_start` — the innermost unclosed form, which is where a missing
    /// delimiter actually belongs when EOF truncates a nested file.
    fn innermost_unclosed_descendant(&self, open_start: usize) -> Option<&Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| d.code == "LST1001")
            .filter(|d| d.span.is_some_and(|s| s.start > open_start))
            .max_by_key(|d| d.span.map(|s| s.start).unwrap_or(0))
    }

    fn synchronize(&mut self) {
        if !self.at_end() {
            self.index += 1;
        }
    }

    fn parse_expr(&mut self) -> Option<Expr> {
        let token = self.peek()?.clone();
        match token.kind {
            TokenKind::Open(open) => {
                self.index += 1;
                let expected_close = matching_close(open);
                let mut items = Vec::new();
                let mut end = token.span.end;
                let mut closed = false;
                while !self.at_end() {
                    match self.peek_kind().cloned() {
                        Some(TokenKind::Close(actual)) => {
                            let close_span = self.peek_span().unwrap();
                            end = close_span.end;
                            self.index += 1;
                            if actual == expected_close || bracket_pair(actual, open) {
                                closed = true;
                            } else {
                                let opener_hint = self.source.map_or_else(
                                    || {
                                        format!(
                                            "replace '{}' with '{}' or close the inner form first",
                                            actual, expected_close
                                        )
                                    },
                                    |source| {
                                        let (line, column) = source.line_col(token.span.start);
                                        format!(
                                            "opening '{}' is at line {line} column {column}; replace '{}' with '{}' or close the inner form first",
                                            open, actual, expected_close
                                        )
                                    },
                                );
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "LST1002",
                                        format!(
                                            "mismatched delimiter: opened with '{}' and closed with '{}'",
                                            open, actual
                                        ),
                                        Some(close_span),
                                    )
                                    .expected(expected_close.to_string())
                                    .actual(actual.to_string())
                                    .help(opener_hint),
                                );
                                closed = true;
                            }
                            break;
                        }
                        Some(_) => {
                            if let Some(item) = self.parse_expr() {
                                end = item.span.end;
                                items.push(item);
                            } else {
                                self.synchronize();
                            }
                        }
                        None => break,
                    }
                }
                if !closed {
                    let span = Span::new(self.source_len, self.source_len);
                    // A missing `)` leaves every enclosing list unclosed, so
                    // the outermost diagnostic would otherwise point at e.g.
                    // the `defn` opener while the real drift sits in the
                    // innermost form. Cross-reference it by line/column.
                    let inner_hint = self
                        .innermost_unclosed_descendant(token.span.start)
                        .and_then(|inner| {
                            let source = self.source?;
                            let inner_span = inner.span?;
                            let (line, column) = source.line_col(inner_span.start);
                            let expected = inner.expected.clone().unwrap_or_else(|| ")".to_owned());
                            Some((line, column, expected))
                        });
                    let help = match inner_hint {
                        Some((line, column, expected)) => format!(
                            "innermost unclosed list opens at line {line} column {column}; the missing {expected} is probably inside it — close the list; Lust accepts [] as input but canonical output uses ()"
                        ),
                        None => {
                            "close the list; Lust accepts [] as input but canonical output uses ()"
                                .to_owned()
                        }
                    };
                    self.diagnostics.push(
                        Diagnostic::error(
                            "LST1001",
                            format!("unclosed list opened with '{}'", open),
                            Some(Span::new(token.span.start, end)),
                        )
                        .expected(expected_close.to_string())
                        .actual("end of file".to_owned())
                        .help(help)
                        .fix(fix(
                            "close-list-at-eof",
                            "Insert the missing closing delimiter at end of file",
                            FixSafety::Mechanical,
                            vec![TextEdit {
                                start: span.start,
                                end: span.end,
                                replacement: expected_close.to_string(),
                            }],
                        )),
                    );
                }
                Some(Expr::new(
                    ExprKind::List(items),
                    Span::new(token.span.start, end.max(token.span.end)),
                ))
            }
            TokenKind::Close(_) => None,
            TokenKind::Atom(atom) => {
                self.index += 1;
                Some(classify_atom(atom, token.span))
            }
            TokenKind::String(value) => {
                self.index += 1;
                Some(Expr::new(ExprKind::String(value), token.span))
            }
            TokenKind::Char(value) => {
                self.index += 1;
                Some(Expr::new(ExprKind::Char(value), token.span))
            }
        }
    }
}

fn matching_close(open: char) -> char {
    match open {
        '(' => ')',
        '[' => ']',
        _ => ')',
    }
}

fn bracket_pair(close: char, open: char) -> bool {
    matches!((open, close), ('(', ')') | ('[', ']'))
}

fn classify_atom(atom: String, span: Span) -> Expr {
    if atom == "true" {
        return Expr::new(ExprKind::Bool(true), span);
    }
    if atom == "false" {
        return Expr::new(ExprKind::Bool(false), span);
    }
    if is_integer(&atom) {
        return Expr::new(ExprKind::Integer(atom), span);
    }
    if is_float(&atom) {
        return Expr::new(ExprKind::Float(atom), span);
    }
    Expr::new(ExprKind::Symbol(atom), span)
}

fn is_integer(value: &str) -> bool {
    let digits = value.strip_prefix(['-', '+']).unwrap_or(value);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_float(value: &str) -> bool {
    let unsigned = value.strip_prefix(['-', '+']).unwrap_or(value);
    let Some((before, after)) = unsigned.split_once('.') else {
        return false;
    };
    !before.is_empty()
        && !after.is_empty()
        && before.bytes().all(|byte| byte.is_ascii_digit())
        && after.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn parse_source(source: &crate::source::SourceFile) -> Parsed {
    let (tokens, lex_diagnostics, comments) = crate::lexer::lex(&source.text);
    let (expressions, parse_diagnostics) =
        parse_tokens_inner(&tokens, source.text.len(), Some(source));
    let mut diagnostics = lex_diagnostics;
    diagnostics.extend(parse_diagnostics);
    let saw_comment = !comments.is_empty();
    Parsed {
        expressions,
        diagnostics,
        saw_comment,
        comments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SourceFile;

    #[test]
    fn parses_nested_forms_and_literals() {
        let source = SourceFile::new("test.lust", "(+ 1.5 -2 true \"x\")");
        let parsed = parse_source(&source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        assert_eq!(parsed.expressions.len(), 1);
    }

    #[test]
    fn reports_unclosed_list_with_mechanical_fix() {
        let source = SourceFile::new("test.lust", "(+ 1 2");
        let parsed = parse_source(&source);
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "LST1001")
        );
        assert!(
            parsed.diagnostics[0]
                .fixes
                .iter()
                .any(|fix| fix.id == "close-list-at-eof")
        );
    }
    #[test]
    fn nested_unclosed_lists_each_get_diagnostics() {
        let source = SourceFile::new("test.lust", "(defn main () unit\n  (println \"x\"\n");
        let parsed = parse_source(&source);
        eprintln!(
            "diags {:?}",
            parsed
                .diagnostics
                .iter()
                .map(|d| (&d.code, &d.message, d.span))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            parsed
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.code == "LST1001")
                .count(),
            2
        );
    }

    #[test]
    fn outermost_unclosed_list_help_points_at_innermost() {
        let source = SourceFile::new(
            "test.lust",
            "(defn f () unit\n  (let ((x 1))\n    (+ x 1)\n",
        );
        let parsed = parse_source(&source);
        // Diagnostic spans start at each unclosed opener, so the outermost
        // list has the smallest start offset and the innermost the largest.
        let outermost = parsed
            .diagnostics
            .iter()
            .filter(|d| d.code == "LST1001")
            .min_by_key(|d| d.span.map(|s| s.start).unwrap_or(usize::MAX))
            .expect("expected an LST1001 diagnostic");
        // The `let` opens on line 2; the defn diagnostic should name it so
        // the missing `)` is searched for there rather than at the defn.
        let help = outermost.help.as_deref().unwrap_or("");
        assert!(
            help.contains("innermost unclosed list opens at line 2 column 3"),
            "{help}"
        );
        // The inner diagnostic keeps the generic close-at-eof guidance.
        let innermost = parsed
            .diagnostics
            .iter()
            .filter(|d| d.code == "LST1001")
            .max_by_key(|d| d.span.map(|s| s.start).unwrap_or(0))
            .expect("expected an inner LST1001 diagnostic");
        assert!(
            innermost
                .help
                .as_deref()
                .unwrap_or("")
                .starts_with("close the list")
        );
    }

    #[test]
    fn mismatched_delimiter_help_points_at_opener() {
        let source = SourceFile::new("test.lust", "(defn f () unit\n  [+ 1 2)\n");
        let parsed = parse_source(&source);
        let mismatch = parsed
            .diagnostics
            .iter()
            .find(|d| d.code == "LST1002")
            .expect("expected LST1002");
        let help = mismatch.help.as_deref().unwrap_or("");
        assert!(help.contains("opening '[' is at line 2 column 3"), "{help}");
        assert!(help.contains("replace ')' with ']'"), "{help}");
    }
}
