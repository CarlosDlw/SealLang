//! The syntax tree the current lowering pass reads.
//!
//! A lowering pass normally reads the file it was built from, borrowed for the
//! whole pass. An expansion breaks that assumption: the expander emits tokens,
//! the parser builds a fresh tree for them, and that tree only lives as long as
//! the call being lowered. The reference therefore either borrows a file's tree
//! or owns a fragment's tree, and every read goes through the same deref.

use std::ops::Deref;
use std::rc::Rc;

use seal_ast::Ast;

/// The tree a pass is currently lowering.
pub(crate) enum AstRef<'a> {
    /// A file's tree, borrowed for the whole pass.
    Borrowed(&'a Ast),
    /// A fragment's tree, owned because the expansion produced it.
    Owned(Rc<Ast>),
}

impl<'a> AstRef<'a> {
    /// Borrows a file's tree.
    #[inline]
    pub(crate) fn borrowed(ast: &'a Ast) -> Self {
        Self::Borrowed(ast)
    }

    /// Takes ownership of a fragment's tree.
    #[inline]
    pub(crate) fn owned(ast: Ast) -> Self {
        Self::Owned(Rc::new(ast))
    }
}

impl Clone for AstRef<'_> {
    fn clone(&self) -> Self {
        match self {
            Self::Borrowed(ast) => Self::Borrowed(ast),
            Self::Owned(ast) => Self::Owned(Rc::clone(ast)),
        }
    }
}

impl Deref for AstRef<'_> {
    type Target = Ast;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(ast) => ast,
            Self::Owned(ast) => ast,
        }
    }
}
