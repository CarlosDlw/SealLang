//! A cursor over one stream.
//!
//! The kernel owns the stream and the cursor remembers which stream it walks and
//! how far it has walked, so a fork copies twelve bytes and a mark is one number.
//! A group is one cursor token; `cursor.delimited` descends into it and returns a
//! cursor over the content, which is what lets a parser walk `( ... )` without
//! flattening the delimiters into the token sequence.
//!
//! A cursor names a position, not a place: it is a value the kernel hands out,
//! and a macro copies the handle when it copies the cursor. Two cursors over the
//! same state are the same position, which is why [`Self::fork`] exists: a fork
//! gets state of its own, and advancing one never moves the other.

use seal_span::Span;

use crate::handle::Handle;

/// The state behind a `Cursor` handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CursorState {
    /// The stream the cursor walks.
    ///
    /// A stream is a rope, so the cursor names the root and lets the kernel
    /// resolve one position; keeping the tokens here would copy the stream on
    /// every fork, which is what a recursive-descent parser does constantly.
    pub(crate) stream: Handle,
    /// How many top-level tokens of the stream the cursor passed.
    pub(crate) position: u32,
    /// Where leading trivia is read from: the position before the first token.
    ///
    /// A cursor the compiler opened at an invocation starts at the argument
    /// group's opening delimiter, one opened over a group starts at that group's
    /// opening delimiter, and one a macro built starts at its own first token.
    pub(crate) boundary: Span,
}

impl CursorState {
    /// Creates a cursor at the start of a stream.
    pub(crate) fn new(stream: Handle, boundary: Span) -> Self {
        Self {
            stream,
            position: 0,
            boundary,
        }
    }

    /// Creates a cursor with this cursor's stream, position and boundary.
    ///
    /// The two cursors share the stream and nothing else: a bump on the fork
    /// leaves the parent where it was, which is what makes a speculative parse
    /// cheap and reversible.
    pub(crate) fn fork(&self) -> Self {
        self.clone()
    }

    /// Moves to `mark`, when the mark is within a stream of `len` tokens.
    pub(crate) fn reset(&mut self, mark: u32, len: u32) -> bool {
        if mark > len {
            return false;
        }
        self.position = mark;
        true
    }
}
