//! Lowered patterns and match arms.
//!
//! By the time a pattern reaches this representation, every enum, variant,
//! struct, and field is resolved and every binding has a definition. Later
//! phases only walk the tree; they never look a name up again.

use seal_ast::{BindingRef, PatternLiteral};
use seal_def::DefId;
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::VariantIdx;

use crate::id::{HirExprId, HirPatternId};

/// A lowered pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    /// What the pattern matches.
    pub kind: PatternKind,
    /// The source range of the whole pattern.
    pub span: Span,
}

/// The kinds of lowered pattern.
#[derive(Clone, Debug, PartialEq)]
pub enum PatternKind {
    /// `_`, which matches anything and binds nothing.
    Wildcard,
    /// A name that binds the matched value, optionally constrained by `@`.
    Binding {
        /// The bound name.
        name: Symbol,
        /// The binding's definition, which carries its scope and mutability.
        def: DefId,
        /// An explicit `ref` or `ref mut` modifier, if any.
        by_ref: Option<BindingRef>,
        /// The subpattern after `@`, if any.
        pattern: Option<HirPatternId>,
    },
    /// A reference pattern such as `&pattern` or `&mut pattern`.
    Reference {
        /// `true` for `&mut pattern`, `false` for `&pattern`.
        mutable: bool,
        /// The pattern matched against the pointee.
        pattern: HirPatternId,
    },
    /// A scalar literal compared by value.
    Literal(PatternLiteral),
    /// A scalar range such as `0..=9`, `'a'..='z'`, or `0..10`.
    Range {
        /// The first value of the range.
        start: PatternLiteral,
        /// The exclusive or inclusive end value.
        end: PatternLiteral,
        /// `true` for `..=`, `false` for `..`.
        inclusive: bool,
    },
    /// An enum variant with its fields in declaration order.
    ///
    /// A named pattern may be written in any order; lowering reorders it here so
    /// every consumer sees one canonical shape.
    Variant {
        /// The enum definition.
        adt: DefId,
        /// The variant's position in declaration order.
        variant: VariantIdx,
        /// One entry per declared field: the field definition and its pattern.
        fields: Vec<(DefId, HirPatternId)>,
    },
    /// A struct with its fields in declaration order.
    Struct {
        /// The struct definition.
        adt: DefId,
        /// One entry per declared field: the field definition and its pattern.
        fields: Vec<(DefId, HirPatternId)>,
    },
    /// A tuple pattern, with one subpattern per element.
    Tuple(Vec<HirPatternId>),
    /// A fixed-size array pattern.
    Array {
        /// Patterns for the first elements, in index order.
        prefix: Vec<HirPatternId>,
        /// Whether the pattern skips the elements between `prefix` and `suffix`.
        has_rest: bool,
        /// Patterns for the last elements, in index order.
        suffix: Vec<HirPatternId>,
    },
    /// Alternatives that bind the same names.
    Or(Vec<HirPatternId>),
    /// A pattern that could not be resolved, after a diagnostic was reported.
    Error,
}

/// One lowered arm of a `match` expression.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchArm {
    /// The pattern that selects this arm.
    pub pattern: HirPatternId,
    /// The optional guard, evaluated after the pattern matches.
    pub guard: Option<HirExprId>,
    /// The arm body.
    pub body: HirExprId,
    /// The source range of the whole arm.
    pub span: Span,
}
