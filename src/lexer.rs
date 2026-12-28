use crate::diagnostic::{Diagnostic, FixSafety, TextEdit, fix};
use crate::source::Span;

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Open(char),
    Close(char),
    Atom(String),
    String(String),
    /// A character literal `'a'` — apostrophes are lexically available
    /// because reader quote is not part of the syntax.
    Char(char),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub span: Span,
    pub text: String,
    pub whole_line: bool,
}

pub fn lex(source: &str) -> (Vec<Token>, Vec<Diagnostic>, Vec<Comment>) {
    let mut tokens = Vec::new();
    let mut diagnostics = Vec::new();
    let mut comments = Vec::new();
    let bytes = source.as_bytes();
    let mut index = 0;

    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => index += 1,
            b';' => {
                let start = index;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
                let line_start = source[..start]
                    .rfind('\n')
                    .map(|newline| newline + 1)
                    .unwrap_or(0);
                let whole_line = source[line_start..start]
                    .bytes()
                    .all(|byte| matches!(byte, b' ' | b'\t' | b'\r'));
                comments.push(Comment {
                    span: Span::new(start, index),
                    text: source[start..index].to_owned(),
                    whole_line,
                });
            }
            b'(' | b'[' => {
                let delimiter = byte as char;
                tokens.push(Token {
                    kind: TokenKind::Open(delimiter),
                    span: Span::new(index, index + 1),
                });
                index += 1;
            }
            b')' | b']' => {
                let delimiter = byte as char;
                tokens.push(Token {
                    kind: TokenKind::Close(delimiter),
                    span: Span::new(index, index + 1),
                });
                index += 1;
            }
            b'\'' => {
                // Char literals: exactly one character or escape sequence
                // between apostrophes, mirroring Rust's char syntax. Scan
                // ahead for the closing apostrophe; anything malformed falls
                // out as a diagnostic and the opening byte is consumed alone.
                let start = index;
                index += 1;
                let char_end = if index < bytes.len() && bytes[index] == b'\\' {
                    (index + 2 < bytes.len() && bytes[index + 2] == b'\'').then_some(index + 2)
                } else if index < bytes.len() {
                    source[index..].chars().next().and_then(|c| {
                        let next = index + c.len_utf8();
                        (next < bytes.len() && bytes[next] == b'\'').then_some(next)
                    })
                } else {
                    None
                };
                if let Some(end) = char_end {
                    let interior = &source[index..end];
                    let parsed = if let Some(escape) = interior.strip_prefix('\\') {
                        match escape {
                            "n" => Some('\n'),
                            "r" => Some('\r'),
                            "t" => Some('\t'),
                            "0" => Some('\0'),
                            "\\" => Some('\\'),
                            "\'" => Some('\''),
                            _ => None,
                        }
                    } else {
                        let mut chars = interior.chars();
                        match (chars.next(), chars.next()) {
                            (Some(c), None) => Some(c),
                            _ => None,
                        }
                    };
                    match parsed {
                        Some(c) => {
                            tokens.push(Token {
                                kind: TokenKind::Char(c),
                                span: Span::new(start, end + 1),
                            });
                            index = end + 1;
                        }
                        None => {
                            diagnostics.push(Diagnostic::error(
                                "LST1009",
                                format!("invalid character literal '{interior}'"),
                                Some(Span::new(start, end + 1)),
                            ).help("a char literal is exactly one character or one of the escapes \\n \\r \\t \\0 \\\\ \\' between apostrophes"));
                            index = end + 1;
                        }
                    }
                } else {
                    let mut scan = index;
                    let mut closed_invalid = None;
                    while scan < bytes.len() {
                        match bytes[scan] {
                            b'\'' => {
                                closed_invalid = Some(scan);
                                break;
                            }
                            b'\n' | b' ' | b'\t' | b'\r' | b'(' | b')' | b'[' | b']' => break,
                            _ => scan += 1,
                        }
                    }
                    if let Some(end) = closed_invalid {
                        let interior = &source[index..end];
                        diagnostics.push(Diagnostic::error(
                            "LST1009",
                            format!("invalid character literal '{interior}'"),
                            Some(Span::new(start, end + 1)),
                        ).help("a char literal is exactly one character or one of the escapes \\n \\r \\t \\0 \\\\ \\' between apostrophes"));
                        index = end + 1;
                    } else if index < bytes.len()
                        && (bytes[index].is_ascii_alphabetic() || bytes[index] == b'_')
                    {
                        let mut lt_scan = index + 1;
                        while lt_scan < bytes.len()
                            && (bytes[lt_scan].is_ascii_alphanumeric()
                                || bytes[lt_scan] == b'_'
                                || bytes[lt_scan] == b'-')
                        {
                            lt_scan += 1;
                        }
                        tokens.push(Token {
                            kind: TokenKind::Atom(source[start..lt_scan].to_owned()),
                            span: Span::new(start, lt_scan),
                        });
                        index = lt_scan;
                    } else {
                        diagnostics.push(
                            Diagnostic::error(
                                "LST1006",
                                "unsupported reader character '\''",
                                Some(Span::new(start, start + 1)),
                            )
                            .help("Lust uses explicit forms such as quasiquote/unquote; reader quote is not part of Lust syntax, and char literals need a closing apostrophe"),
                        );
                        // `index` already sits past the apostrophe; consuming
                        // one more byte here would skip a leading UTF-8 byte
                        // and strand the lexer on a continuation byte.
                    }
                }
            }
            b'{' | b'}' | b'`' | b',' => {
                let span = Span::new(index, index + 1);
                diagnostics.push(
                    Diagnostic::error(
                        "LST1006",
                        format!("unsupported reader character '{}'", byte as char),
                        Some(span),
                    )
                    .help("Lust uses explicit forms such as quasiquote/unquote; braces and reader quote are not part of Lust syntax"),
                );
                index += 1;
            }
            b'"' => {
                let start = index;
                index += 1;
                let mut value = String::new();
                let mut terminated = false;
                while index < bytes.len() {
                    match bytes[index] {
                        b'"' => {
                            index += 1;
                            terminated = true;
                            break;
                        }
                        b'\\' => {
                            index += 1;
                            if index >= bytes.len() {
                                break;
                            }
                            let escaped = bytes[index];
                            match escaped {
                                b'"' => value.push('"'),
                                b'\\' => value.push('\\'),
                                b'n' => value.push('\n'),
                                b'r' => value.push('\r'),
                                b't' => value.push('\t'),
                                b'0' => value.push('\0'),
                                _ => {
                                    // The escape may be multi-byte: decode the
                                    // whole char so `index` never lands on a
                                    // UTF-8 continuation byte.
                                    let ch = source[index..].chars().next().unwrap_or('\u{FFFD}');
                                    let end = index + ch.len_utf8();
                                    let span = Span::new(index.saturating_sub(1), end);
                                    diagnostics.push(
                                        Diagnostic::error(
                                            "LST1007",
                                            format!("unknown string escape '\\{ch}'"),
                                            Some(span),
                                        )
                                        .expected("one of \\\\ \\\" \\n \\r \\t \\0")
                                        .actual(format!("\\{ch}")),
                                    );
                                    value.push(ch);
                                    index = end;
                                    continue;
                                }
                            }
                            index += 1;
                        }
                        byte => {
                            let width = utf8_width(byte);
                            let end = (index + width).min(bytes.len());
                            value.push_str(&source[index..end]);
                            index = end;
                        }
                    }
                }
                let span = Span::new(start, index);
                if !terminated {
                    diagnostics.push(
                        Diagnostic::error("LST1008", "unterminated string literal", Some(span))
                            .help("close the string with a double quote")
                            .fix(fix(
                                "close-string-at-eof",
                                "Insert a closing double quote at the end of the string",
                                FixSafety::Mechanical,
                                vec![TextEdit {
                                    start: index,
                                    end: index,
                                    replacement: "\"".to_owned(),
                                }],
                            )),
                    );
                }
                tokens.push(Token {
                    kind: TokenKind::String(value),
                    span,
                });
            }
            _ => {
                let start = index;
                while index < bytes.len() {
                    match bytes[index] {
                        b' ' | b'\t' | b'\r' | b'\n' | b';' | b'(' | b')' | b'[' | b']' | b'"' => {
                            break;
                        }
                        b'{' | b'}' | b'\'' | b'`' | b',' => break,
                        _ => index += utf8_width(bytes[index]),
                    }
                }
                if start == index {
                    let width = utf8_width(bytes[index]);
                    let span = Span::new(index, index + width);
                    diagnostics.push(Diagnostic::error(
                        "LST1009",
                        format!(
                            "unexpected character '{}'",
                            source[index..index + width].to_owned()
                        ),
                        Some(span),
                    ));
                    index += width;
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Atom(source[start..index].to_owned()),
                        span: Span::new(start, index),
                    });
                }
            }
        }
    }

    (tokens, diagnostics, comments)
}

fn utf8_width(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first & 0b1110_0000 == 0b1100_0000 {
        2
    } else if first & 0b1111_0000 == 0b1110_0000 {
        3
    } else {
        4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lone_apostrophe_before_multibyte_char_stays_on_char_boundaries() {
        // Regression: the unsupported-reader-char fallback consumed one byte
        // too many, stranding the scan on a UTF-8 continuation byte and
        // panicking in the atom slice (found by fuzz/fuzz_targets/parser.rs).
        let text = "'\u{FFFD}\n";
        let (tokens, diagnostics, _) = lex(text);
        assert!(diagnostics.iter().any(|d| d.code == "LST1006"));
        for token in &tokens {
            assert!(token.span.end <= text.len());
            assert!(text.is_char_boundary(token.span.start));
            assert!(text.is_char_boundary(token.span.end));
        }
    }

    #[test]
    fn multibyte_string_escape_advances_by_char_width() {
        // Regression: `\` + a multi-byte char advanced one byte, landing the
        // string scan on a continuation byte (found by the same fuzzer).
        let text = "\"a\\éb\"";
        let (tokens, diagnostics, _) = lex(text);
        assert!(diagnostics.iter().any(|d| d.code == "LST1007"));
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].kind, TokenKind::String(_)));
        let TokenKind::String(value) = &tokens[0].kind else {
            unreachable!()
        };
        assert_eq!(value, "aéb");
    }

    #[test]
    fn lone_apostrophe_before_ascii_no_longer_eats_next_char() {
        let (_, diagnostics, _) = lex("'!");
        assert!(diagnostics.iter().any(|d| d.code == "LST1006"));
        // `!` must survive as its own token instead of being swallowed.
        let (tokens, _, _) = lex("'!");
        assert!(
            tokens
                .iter()
                .any(|t| matches!(&t.kind, TokenKind::Atom(a) if a == "!"))
        );
    }
}
