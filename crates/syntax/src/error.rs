//! Errors the syntax tree reports as values.
//!
//! These never describe user syntax: a missing extent or an out-of-range token
//! index is a compiler bug, and the boundary reports it as an internal error
//! instead of panicking on user input.

use std::fmt;

use crate::kind::NodeKind;

/// Why a tree lookup failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    /// The tree does not hold a node with this id.
    NoSuchNode,
    /// The node's token range leaves the fragment's token vector.
    ExtentOutOfRange,
    /// The node has no extent, which the builder guarantees never happens.
    MissingExtent,
}

impl fmt::Display for TreeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoSuchNode => "no syntax node with that id",
            Self::ExtentOutOfRange => "a syntax node's token range leaves the fragment",
            Self::MissingExtent => "a syntax node has no token extent",
        })
    }
}

impl std::error::Error for TreeError {}

/// Why a cast from one node kind to another failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewError {
    /// The kind the node actually has.
    pub found: NodeKind,
    /// The kind the caller asked for.
    pub expected: NodeKind,
}

impl fmt::Display for ViewError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "expected a {} node, found a {} node",
            self.expected, self.found
        )
    }
}

impl std::error::Error for ViewError {}
