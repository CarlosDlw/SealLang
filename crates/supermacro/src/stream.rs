//! Streams are ropes.
//!
//! A macro builds its output by joining pieces: `quote_join` in a loop, one
//! stream per element of a repetition, a slice of what a cursor read. A stream
//! that is a vector of handles copies every element on each of those steps, so
//! building *n* pieces costs O(n²), which is the single most common shape a
//! complex macro has.
//!
//! A stream here is a node in a tree that shares its children:
//!
//! ```text
//! Concat { left, right }        two streams, one after the other, O(1)
//! Slice  { source, start, end } a range of another stream, O(1)
//! Respan { source, span }       another stream, every token at one span, O(1)
//! Leaf(handles)                 the tokens themselves
//! ```
//!
//! Every node caches its length, so `token.len`, `token.at` and a range check
//! read one field instead of counting. A node also caches its depth, and a tree
//! that grows past [`MAX_STREAM_DEPTH`] is flattened once into a leaf: that keeps
//! the depth logarithmic over *n* appends, so the total cost stays O(n), and it
//! bounds every walk below.

use seal_span::Span;

use crate::handle::Handle;

/// The depth a rope may reach before a join flattens it into a leaf.
///
/// The bound is what makes a join amortized: past it, one join pays for a walk
/// over its own tokens, and that walk is what a later join would have repeated.
/// It also bounds the walk that reads one token from the middle of a rope, which
/// is at most this many nodes deep.
pub(crate) const MAX_STREAM_DEPTH: u16 = 32;

/// What a stream node holds.
#[derive(Clone, Debug)]
pub(crate) enum StreamBody {
    /// The tokens themselves, in order.
    Leaf(Vec<Handle>),
    /// Two streams, one after the other.
    Concat {
        /// The stream that comes first.
        left: Handle,
        /// The stream that comes after it.
        right: Handle,
    },
    /// A range of another stream, `len` handles from `start`.
    Slice {
        /// The stream the range is taken from.
        source: Handle,
        /// The first handle the slice holds.
        start: u32,
    },
    /// Another stream, with every token reporting at one span.
    Respan {
        /// The stream whose tokens are respanned.
        source: Handle,
        /// The span every token reports at.
        span: Span,
    },
}

/// One stream: how it is built, how long it is, and where it starts.
///
/// The node is immutable once it is in the kernel's table, so two streams can
/// name the same child without either of them owning it. `len` and `depth` are
/// cached for the same reason: a walk reads them instead of rebuilding them.
#[derive(Clone, Debug)]
pub(crate) struct StreamNode {
    /// What the node holds.
    pub(crate) body: StreamBody,
    /// How many top-level handles the stream holds.
    pub(crate) len: u32,
    /// The depth of the rope; a leaf is 1.
    pub(crate) depth: u16,
    /// Where the stream's leading trivia starts.
    pub(crate) boundary: Span,
}

/// The facts about one stream that a new node over it needs.
///
/// A node is built from what its children are, never from a copy of them: a leaf
/// holds its handles inline, so reading a node by cloning it would copy every
/// handle it holds on every join. A shape is four scalars.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    /// The stream the shape describes.
    pub(crate) handle: Handle,
    /// How many top-level handles it holds.
    pub(crate) len: u32,
    /// How deep its rope is.
    pub(crate) depth: u16,
    /// Where its leading trivia starts.
    pub(crate) boundary: Span,
}

impl StreamNode {
    /// Returns a leaf over `handles`.
    pub(crate) fn leaf(handles: Vec<Handle>, boundary: Span) -> Self {
        Self {
            len: length_of(&handles),
            body: StreamBody::Leaf(handles),
            depth: 1,
            boundary,
        }
    }

    /// Returns the shape of this node.
    pub(crate) fn shape(&self, handle: Handle) -> Shape {
        Shape {
            handle,
            len: self.len,
            depth: self.depth,
            boundary: self.boundary,
        }
    }

    /// Returns a node joining `left` and `right`, or `None` when the lengths
    /// cannot be added.
    ///
    /// The result may be deeper than [`MAX_STREAM_DEPTH`]; the kernel, which
    /// owns the table, collapses it when it is.
    pub(crate) fn concat(left: Shape, right: Shape) -> Option<Self> {
        Some(Self {
            body: StreamBody::Concat {
                left: left.handle,
                right: right.handle,
            },
            len: left.len.checked_add(right.len)?,
            depth: left.depth.max(right.depth) + 1,
            boundary: left.boundary,
        })
    }

    /// Returns a node over `start..end` of `source`.
    ///
    /// The caller checks the range against `source.len`. A slice names the stream
    /// it was taken from, so a slice of a slice is one step deeper, and the depth
    /// budget covers slices the way it covers joins: 32 nested slices of one
    /// stream collapse into a leaf instead of growing a chain nobody walks twice.
    pub(crate) fn slice(source: Shape, start: u32, end: u32) -> Self {
        Self {
            body: StreamBody::Slice {
                source: source.handle,
                start,
            },
            len: end - start,
            depth: source.depth + 1,
            boundary: source.boundary,
        }
    }

    /// Returns a node that reports every token of `source` at `span`.
    pub(crate) fn respan(source: Shape, span: Span) -> Self {
        Self {
            body: StreamBody::Respan {
                source: source.handle,
                span,
            },
            len: source.len,
            depth: source.depth + 1,
            boundary: span,
        }
    }

    /// Returns whether the stream holds no handles.
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Returns how many handles a leaf holds.
///
/// A stream of four billion handles would be 32 GiB of them, so the conversion
/// cannot fail in a compiler that fits in memory; the panic is here so the
/// invariant is stated once instead of truncated silently.
fn length_of(handles: &[Handle]) -> u32 {
    u32::try_from(handles.len()).expect("a stream shorter than four billion handles")
}
