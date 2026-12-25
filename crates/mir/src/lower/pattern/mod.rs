//! Pattern expansion and lowering.
//!
//! `expand_pattern` turns HIR patterns into flat alternatives before lowering.
//! An or-pattern contributes one flat alternative per branch, and an `@`
//! binding wraps every alternative of its subpattern with the same binding
//! definition. Each alternative has one concrete sequence of field places.
//!
//! Pattern tests of one arm form a chain: an alternative that fails tests the
//! next alternative. A guard failure is different: it skips the remaining
//! alternatives of the same arm and advances to the next arm. That keeps the
//! guard evaluated at most once for the arm that matched and leaves the
//! scrutinee untouched for later arms.
//!
//! Bindings are assigned only after the whole pattern matched. No binding is
//! assigned before a guard: guard reads lower through the matched source
//! places, and all bindings are assigned when the guard succeeds.

mod bindings;
mod expand;
mod guards;
mod lower;
mod statement;

use seal_ast::PatternLiteral;
use seal_def::DefId;
use seal_span::Span;
use seal_ty::{AdtId, VariantIdx};

/// A pattern with or-patterns expanded and every enum and struct resolved.
#[derive(Clone, Debug)]
pub(in crate::lower) struct FlatPattern {
    kind: FlatPatternKind,
    span: Span,
}

#[derive(Clone, Debug)]
enum FlatPatternKind {
    Wildcard,
    Binding {
        def: DefId,
        pattern: Option<Box<FlatPattern>>,
    },
    Reference {
        pattern: Box<FlatPattern>,
    },
    Literal(PatternLiteral),
    Range {
        start: PatternLiteral,
        end: PatternLiteral,
        inclusive: bool,
    },
    Variant {
        adt: AdtId,
        variant: VariantIdx,
        fields: Vec<(DefId, FlatPattern)>,
    },
    Struct {
        adt: AdtId,
        fields: Vec<(DefId, FlatPattern)>,
    },
    Tuple(Vec<FlatPattern>),
    Array {
        prefix: Vec<FlatPattern>,
        suffix: Vec<FlatPattern>,
        has_rest: bool,
    },
}

/// The fixed parts of an array or slice pattern.
struct ArrayParts<'a> {
    prefix: &'a [FlatPattern],
    suffix: &'a [FlatPattern],
    has_rest: bool,
    span: Span,
}
