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
            b'{' | b'}' | b'\'' | b'`' | b',' => {
                let span = Span::new(index, index + 1);
                diagnostics.push(
                    Diagnostic::error(
                        "PTH1006",
                        format!("unsupported reader character '{}'", byte as char),
                        Some(span),
                    )
                    .help("Parenthium uses explicit forms such as quasiquote/unquote; braces and reader quote are not part of v0 syntax"),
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
                                other => {
                                    let span = Span::new(index.saturating_sub(1), index + 1);
                                    diagnostics.push(
                                        Diagnostic::error(
                                            "PTH1007",
                                            format!("unknown string escape '\\{}'", other as char),
                                            Some(span),
                                        )
                                        .expected("one of \\\\ \\\" \\n \\r \\t \\0")
                                        .actual(format!("\\{}", other as char)),
                                    );
                                    value.push(other as char);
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
                        Diagnostic::error("PTH1008", "unterminated string literal", Some(span))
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
                        "PTH1009",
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
