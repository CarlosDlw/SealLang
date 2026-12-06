//! Answering a macro's type questions from the driver.
//!
//! The engine runs a macro body over handles, and a handle carries no scope, so
//! the front end answers. This module is the adapter: it keeps the live lowering
//! pass, the tree that pass is building, and the session's interner, and turns
//! each kernel question into the one front-end call that already implements it.
//!
//! There is one implementation of every rule. Name resolution is the pass's,
//! rendering is the type context's, and layout is the layout context's, so a
//! macro's answer cannot disagree with what the compiler computes for the same
//! type at the same place.

use std::rc::Rc;

use seal_hir::{Hir, TypeQueries, TypeQueryError, TypeQueryKind};
use seal_layout::{LayoutCtxt, LayoutError};
use seal_lexer::Token;
use seal_span::Span;
use seal_supermacro::{Queries, QueryError, QueryOutcome};
use seal_symbol::Interner;
use seal_ty::TyId;

/// The front end behind one invocation's type questions.
pub(crate) struct TypeHost<'a> {
    /// The live pass, driving the invocation's expansion.
    queries: &'a mut dyn TypeQueries,
    /// The tree the pass is building, shared rather than borrowed.
    hir: Rc<Hir>,
    interner: &'a Interner,
    pointer_width: u8,
}

impl<'a> TypeHost<'a> {
    /// Builds the provider for one invocation.
    pub(crate) fn new(
        queries: &'a mut dyn TypeQueries,
        hir: Rc<Hir>,
        interner: &'a Interner,
        pointer_width: u8,
    ) -> Self {
        Self {
            queries,
            hir,
            interner,
            pointer_width,
        }
    }

    /// Turns a boundary word back into a type the front end can read.
    ///
    /// The word is the type's index in the invocation's table, which the kernel
    /// produced from a front-end answer; a word outside the index range cannot
    /// name a type and is refused instead of truncated.
    fn type_of(&self, ty: u64) -> Result<TyId, QueryError> {
        let Ok(index) = u32::try_from(ty) else {
            return Err(QueryError {
                kind: TypeQueryKind::InvalidTarget.tag(),
                message: "the type is outside the front end's range".to_owned(),
                span: Span::default(),
            });
        };
        TyId::from_u32(index).ok_or_else(|| QueryError {
            kind: TypeQueryKind::InvalidTarget.tag(),
            message: "the type is not one the front end produced".to_owned(),
            span: Span::default(),
        })
    }

    /// Maps a front-end refusal onto the boundary vocabulary.
    fn refusal(error: TypeQueryError) -> QueryError {
        QueryError {
            kind: error.kind.tag(),
            message: error.message,
            span: error.span,
        }
    }
}

impl Queries for TypeHost<'_> {
    fn resolve_type(&mut self, tokens: &[Token], span: Span) -> QueryOutcome {
        match self.queries.resolve_type(tokens, span) {
            Ok(ty) => QueryOutcome::Type(u64::from(ty.index())),
            Err(error) => QueryOutcome::Error(Self::refusal(error)),
        }
    }

    fn type_name(&mut self, ty: u64) -> String {
        match self.type_of(ty) {
            Ok(ty) => self
                .hir
                .ty_ctxt()
                .display_with(ty, self.interner)
                .to_string(),
            Err(error) => error.message,
        }
    }

    fn type_source(&mut self, ty: u64) -> String {
        self.type_name(ty)
    }

    fn type_layout(&mut self, ty: u64) -> QueryOutcome {
        let ty = match self.type_of(ty) {
            Ok(ty) => ty,
            Err(error) => return QueryOutcome::Error(error),
        };
        let ctxt = LayoutCtxt::new(self.hir.ty_ctxt(), self.pointer_width);
        match ctxt.layout_of(ty) {
            Ok(layout) => QueryOutcome::Layout {
                size: layout.size(),
                align: layout.align(),
            },
            Err(error) => QueryOutcome::Error(QueryError {
                kind: layout_kind(&error),
                message: error.to_string(),
                span: Span::default(),
            }),
        }
    }
}

/// Maps a layout failure onto the stable refusal kinds.
///
/// A type whose size depends on an unresolved parameter or projection is not
/// invalid: the layout exists once the parameter is instantiated, which is a
/// phase this query cannot wait for. Every other failure is a property of the
/// type itself.
fn layout_kind(error: &LayoutError) -> u64 {
    let kind = match error {
        LayoutError::Unknown(_)
        | LayoutError::Parameter(_)
        | LayoutError::Projection(_)
        | LayoutError::Dependent(_) => TypeQueryKind::PhaseUnavailable,
        LayoutError::Recursive(_)
        | LayoutError::Unsized(_)
        | LayoutError::TooLarge(_)
        | LayoutError::TooManyVariants(_) => TypeQueryKind::InvalidTarget,
        LayoutError::UnsizedFieldOffset(_, _)
        | LayoutError::UnknownField(_, _)
        | LayoutError::NotAStruct(_)
        | LayoutError::NotAnEnum(_)
        | LayoutError::NotATuple(_)
        | LayoutError::UnknownTupleField(_, _)
        | LayoutError::InvalidOffsetPath(_) => TypeQueryKind::Unsupported,
    };
    kind.tag()
}
