use std::fmt;

use crate::TextRange;

/// A text edit whose byte range is invalid for the current text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The range extends past the end of the text.
    OutOfBounds,
    /// The range starts or ends inside a multi-byte character.
    NotCharBoundary,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds => f.write_str("edit range is outside the document"),
            Self::NotCharBoundary => f.write_str("edit range splits a character"),
        }
    }
}

impl std::error::Error for EditError {}

/// Replaces `range` in `text` with `replacement`.
///
/// The range is a byte range, produced by
/// [`LineIndex::offset`](crate::LineIndex::offset) for the client's positions.
/// Both ends must be character boundaries; a client that splits a character is
/// rejected instead of producing invalid UTF-8.
pub fn splice(text: &str, range: TextRange, replacement: &str) -> Result<String, EditError> {
    let end = range.end as usize;
    if end > text.len() {
        return Err(EditError::OutOfBounds);
    }
    if !text.is_char_boundary(range.start as usize) || !text.is_char_boundary(end) {
        return Err(EditError::NotCharBoundary);
    }
    let mut result = String::with_capacity(text.len() - range.len() as usize + replacement.len());
    result.push_str(&text[..range.start as usize]);
    result.push_str(replacement);
    result.push_str(&text[end..]);
    Ok(result)
}
