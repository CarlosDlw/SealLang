//! The lossless syntax tree a supermacro reads.
//!
//! A macro that writes declarations needs to see and reproduce the syntax of
//! what it wrote. The token API answers "which tokens", but not "which
//! declaration, member, statement, expression, type, or pattern" they belong
//! to. This crate answers the second question without a second parser: the
//! fragment's AST already has that structure, and this crate turns it into a
//! tree whose nodes carry exact token ranges.
//!
//! The tree is built from a parse whose token spans are the token indices. That
//! is why a node's range is exact even when every token of a macro expansion
//! shares the call site's span. The real tokens are the ones the tree stores, so
//! printing a source-backed node reproduces its source bytes, comments
//! included, and printing a generated node produces a deterministic canonical
//! form.
//!
//! # Example
//!
//! ```ignore
//! let tree = Tree::build(FragmentKind::Item, &tokens, &interner)?;
//! let item = tree.roots()[0];
//! assert_eq!(tree.kind(item), Some(NodeKind::Struct));
//! assert_eq!(text(&tree, item, &source_map, &interner), "struct A { x: i32 }");
//! ```

#![warn(missing_docs)]

mod error;
pub mod kind;
mod print;
mod tree;
mod walk;

pub use error::{TreeError, ViewError};
pub use kind::NodeKind;
pub use print::{canonical, text};
pub use tree::{ErrorInfo, NodeData, NodeId, Tree};

#[cfg(test)]
mod tests;
