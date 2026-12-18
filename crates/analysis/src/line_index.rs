//! Conversion between byte offsets and the (line, UTF-16 column) positions of the LSP.

use syntax::{TextRange, TextSize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCol {
    /// Zero based line.
    pub line: u32,
    /// Zero based column, counted in UTF-16 code units.
    pub col: u32,
}

#[derive(Debug, Clone)]
pub struct LineIndex {
    /// Byte offset of the start of each line.
    starts: Vec<u32>,
    /// Whether the whole text is ASCII, in which case columns are byte offsets.
    ascii: bool,
}

impl LineIndex {
    pub fn new(text: &str) -> LineIndex {
        let mut starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i as u32 + 1);
            }
        }
        LineIndex {
            starts,
            ascii: text.is_ascii(),
        }
    }

    pub fn line_count(&self) -> u32 {
        self.starts.len() as u32
    }

    pub fn line_start(&self, line: u32) -> Option<TextSize> {
        self.starts.get(line as usize).map(|&s| TextSize::from(s))
    }

    pub fn line_col(&self, text: &str, offset: TextSize) -> LineCol {
        let offset = u32::from(offset).min(text.len() as u32);
        let line = match self.starts.binary_search(&offset) {
            Ok(l) => l,
            Err(l) => l - 1,
        };
        let start = self.starts[line];
        let col = if self.ascii {
            offset - start
        } else {
            let mut end = offset as usize;
            while end > start as usize && !text.is_char_boundary(end) {
                end -= 1;
            }
            text[start as usize..end]
                .chars()
                .map(|c| c.len_utf16() as u32)
                .sum()
        };
        LineCol {
            line: line as u32,
            col,
        }
    }

    /// The byte offset of a position. Positions past the end of a line are clamped to it.
    pub fn offset(&self, text: &str, pos: LineCol) -> TextSize {
        let Some(&start) = self.starts.get(pos.line as usize) else {
            return TextSize::of(text);
        };
        let end = self
            .starts
            .get(pos.line as usize + 1)
            .map(|&e| e as usize)
            .unwrap_or(text.len());
        let line = &text[start as usize..end];
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if self.ascii {
            return TextSize::from(start + pos.col.min(line.len() as u32));
        }
        let mut units = 0;
        let mut bytes = 0;
        for c in line.chars() {
            if units >= pos.col {
                break;
            }
            units += c.len_utf16() as u32;
            bytes += c.len_utf8() as u32;
        }
        TextSize::from(start + bytes)
    }

    pub fn range(&self, text: &str, range: TextRange) -> (LineCol, LineCol) {
        (
            self.line_col(text, range.start()),
            self.line_col(text, range.end()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_non_ascii() {
        let text = "ab\n# à é 😀 x\nlast";
        let idx = LineIndex::new(text);
        let x = text.find('x').unwrap() as u32;
        let lc = idx.line_col(text, x.into());
        assert_eq!(lc, LineCol { line: 1, col: 9 });
        assert_eq!(u32::from(idx.offset(text, lc)), x);
        assert_eq!(
            idx.line_col(text, (text.len() as u32).into()),
            LineCol { line: 2, col: 4 }
        );
    }
}
