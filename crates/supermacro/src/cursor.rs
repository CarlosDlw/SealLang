//! A cursor over one stream's top-level tokens.
//!
//! The kernel owns the tokens and the cursor only remembers a position, so a
//! macro can rewind to a mark without copying the stream. A group is one cursor
//! token; `cursor.delimited` descends into it and returns a cursor over the
//! content, which is what lets a parser walk `( ... )` without flattening the
//! delimiters into the token sequence.

use seal_span::Span;

use crate::handle::Handle;

/// The state behind a `Cursor` handle.
///
/// A cursor names a position, not a place: it is a value the kernel hands out,
/// and a macro copies the handle when it copies the cursor. Two cursors over the
/// same state are the same position, which is why [`Self::fork`] exists: a fork
/// gets state of its own, and advancing one never moves the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CursorState {
    /// The stream's top-level tokens, in order.
    pub(crate) handles: Vec<Handle>,
    /// How many of them the cursor passed.
    pub(crate) position: usize,
    /// Where leading trivia is read from: the position before the first token.
    ///
    /// A cursor the compiler opened at an invocation starts at the argument
    /// group's opening delimiter, one opened over a group starts at that group's
    /// opening delimiter, and one a macro built starts at its own first token.
    pub(crate) boundary: Span,
}

impl CursorState {
    /// Creates a cursor at the start of a stream.
    pub(crate) fn new(handles: Vec<Handle>, boundary: Span) -> Self {
        Self {
            handles,
            position: 0,
            boundary,
        }
    }

    /// Creates a cursor with this cursor's stream and position.
    ///
    /// The two cursors share the tokens and nothing else: a bump on the fork
    /// leaves the parent where it was, which is what makes a speculative parse
    /// cheap and reversible.
    pub(crate) fn fork(&self) -> Self {
        self.clone()
    }

    /// Returns the token at the cursor, if there is one.
    pub(crate) fn current(&self) -> Option<Handle> {
        self.handles.get(self.position).copied()
    }

    /// Returns whether the cursor is past the last token.
    pub(crate) fn is_eof(&self) -> bool {
        self.position >= self.handles.len()
    }

    /// Moves past one token and returns it.
    pub(crate) fn bump(&mut self) -> Option<Handle> {
        let handle = self.current()?;
        self.position += 1;
        Some(handle)
    }

    /// Moves to `mark`, when the mark is within the stream.
    pub(crate) fn reset(&mut self, mark: usize) -> bool {
        if mark > self.handles.len() {
            return false;
        }
        self.position = mark;
        true
    }
}
