//! The syntax tree the current lowering pass reads.
//!
//! A lowering pass normally reads the file it was built from, borrowed for the
//! whole pass. An expansion breaks that assumption: the expander emits tokens,
//! the parser builds a fresh tree for them, and that tree only lives as long as
//! the call being lowered. A cached header snapshot reads shared trees owned by
//! its callers. The reference therefore borrows a caller's tree, shares an
//! owned tree, or owns a fragment's tree, and every read goes through the same
//! deref.

use std::ops::Deref;
use std::sync::Arc;

use seal_ast::Ast;

/// The tree a pass is currently lowering.
pub(crate) enum AstRef<'a> {
    /// A file's tree, borrowed for the whole pass.
    Borrowed(&'a Ast),
    /// A tree shared with a parse cache or a cached snapshot.
    Shared(Arc<Ast>),
}

impl<'a> AstRef<'a> {
    /// Borrows a file's tree.
    #[inline]
    pub(crate) fn borrowed(ast: &'a Ast) -> Self {
        Self::Borrowed(ast)
    }

    /// Shares a tree owned by the caller.
    #[inline]
    pub(crate) fn shared(ast: Arc<Ast>) -> Self {
        Self::Shared(ast)
    }

    /// Takes ownership of a fragment's tree.
    #[inline]
    pub(crate) fn owned(ast: Ast) -> Self {
        Self::Shared(Arc::new(ast))
    }

    /// Returns an owned reference when the tree is already shared.
    ///
    /// A frozen snapshot holds only shared trees; a call that still borrows
    /// its source cannot be frozen without copying the tree.
    pub(crate) fn into_owned(self) -> Option<AstRef<'static>> {
        match self {
            Self::Borrowed(_) => None,
            Self::Shared(ast) => Some(AstRef::Shared(ast)),
        }
    }
}

impl Clone for AstRef<'_> {
    fn clone(&self) -> Self {
        match self {
            Self::Borrowed(ast) => Self::Borrowed(ast),
            Self::Shared(ast) => Self::Shared(Arc::clone(ast)),
        }
    }
}

impl Deref for AstRef<'_> {
    type Target = Ast;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(ast) => ast,
            Self::Shared(ast) => ast,
        }
    }
}
