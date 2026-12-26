use std::fmt;
use std::ops::Range;

use ropey::Rope;

/// Why an edit was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditError {
    /// The range is backwards or ends after the text.
    OutOfRange,
    /// An end of the range is inside a char.
    NotCharBoundary,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            EditError::OutOfRange => "the range is outside the text",
            EditError::NotCharBoundary => "the range does not sit on char boundaries",
        })
    }
}

impl std::error::Error for EditError {}

/// The text of one note on a rope. Offsets are bytes. Only `\n` breaks a line.
#[derive(Debug, Clone, Default)]
pub struct Buffer {
    rope: Rope,
}

impl Buffer {
    pub fn new(text: &str) -> Self {
        Buffer {
            rope: Rope::from_str(text),
        }
    }

    /// The length in bytes.
    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    /// The number of lines. A text that ends in `\n` has an empty last line.
    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// The byte where a line starts; a line past the end gives the length.
    pub fn line_to_byte(&self, line: usize) -> usize {
        if line >= self.line_count() {
            return self.len();
        }
        self.rope.line_to_byte(line)
    }

    /// The line that holds a byte; a byte past the end gives the last line.
    pub fn byte_to_line(&self, byte: usize) -> usize {
        self.rope.byte_to_line(byte.min(self.len()))
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// A copy that later edits do not change. It shares the text, so it is cheap.
    pub fn snapshot(&self) -> Rope {
        self.rope.clone()
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub(crate) fn inside_crlf(&self, byte: usize) -> bool {
        byte > 0 && self.rope.get_byte(byte) == Some(b'\n') && self.rope.byte(byte - 1) == b'\r'
    }

    /// Clamps a caret to the preceding boundary of a character or CRLF pair.
    pub fn caret(&self, byte: usize) -> usize {
        let at = self
            .rope
            .char_to_byte(self.rope.byte_to_char(byte.min(self.len())));
        at - usize::from(self.inside_crlf(at))
    }

    pub fn is_char_boundary(&self, byte: usize) -> bool {
        byte <= self.len() && self.rope.char_to_byte(self.rope.byte_to_char(byte)) == byte
    }

    /// The text in a range, or `None` when the range is not valid.
    pub fn slice(&self, range: Range<usize>) -> Option<String> {
        self.check(&range).ok()?;
        let (a, b) = (
            self.rope.byte_to_char(range.start),
            self.rope.byte_to_char(range.end),
        );
        Some(self.rope.slice(a..b).to_string())
    }

    /// Replaces a byte range with `text`. A refused edit changes nothing.
    pub fn edit(&mut self, range: Range<usize>, text: &str) -> Result<(), EditError> {
        self.check(&range)?;
        let a = self.rope.byte_to_char(range.start);
        let b = self.rope.byte_to_char(range.end);
        if a < b {
            self.rope.remove(a..b);
        }
        if !text.is_empty() {
            self.rope.insert(a, text);
        }
        Ok(())
    }

    fn check(&self, range: &Range<usize>) -> Result<(), EditError> {
        if range.start > range.end || range.end > self.len() {
            return Err(EditError::OutOfRange);
        }
        if !self.is_char_boundary(range.start) || !self.is_char_boundary(range.end) {
            return Err(EditError::NotCharBoundary);
        }
        Ok(())
    }
}
