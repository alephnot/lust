use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Hash, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(self) -> bool {
        self.start >= self.end
    }

    pub fn join(self, other: Span) -> Span {
        Span::new(self.start.min(other.start), self.end.max(other.end))
    }
}

#[derive(Clone, Debug)]
pub struct SourceFile {
    pub path: String,
    pub text: String,
    line_starts: Vec<usize>,
}

impl SourceFile {
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let mut line_starts = vec![0];
        for (index, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }
        Self {
            path: path.into(),
            text,
            line_starts,
        }
    }

    /// Returns one-based line and column numbers for a byte offset.
    /// Columns count Unicode scalar values, not bytes, because they are meant
    /// for humans and terminal carets. Byte offsets remain authoritative.
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.text.len());
        let line_index = match self.line_starts.binary_search(&offset) {
            Ok(index) => index,
            Err(index) => index.saturating_sub(1),
        };
        let line_start = self.line_starts[line_index];
        let column = self.text[line_start..offset].chars().count() + 1;
        (line_index + 1, column)
    }

    pub fn line_text(&self, one_based_line: usize) -> Option<&str> {
        if one_based_line == 0 || one_based_line > self.line_starts.len() {
            return None;
        }
        let start = self.line_starts[one_based_line - 1];
        let end = if one_based_line == self.line_starts.len() {
            self.text.len()
        } else {
            self.line_starts[one_based_line].saturating_sub(1)
        };
        self.text.get(start..end)
    }

    pub fn eof_span(&self) -> Span {
        Span::new(self.text.len(), self.text.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_col_counts_unicode_scalars() {
        let source = SourceFile::new("x.lust", "αβ\nzz");
        assert_eq!(source.line_col(0), (1, 1));
        assert_eq!(source.line_col("α".len()), (1, 2));
        assert_eq!(source.line_col(source.text.len()), (2, 3));
    }
}
