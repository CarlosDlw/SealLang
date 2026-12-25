//! Blocks, statements, and `let` bindings.

use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};

use crate::id::{BlockId, ExprId, PatternId, StmtId, TypeId};
use crate::item::{ConstDecl, StaticDecl};

/// A braced block.
///
/// `tail` is the optional final expression without a semicolon; it is the
/// block's value. Statements before it run for their effects.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// Statements in source order.
    pub statements: Vec<StmtId>,
    /// The trailing expression, if the block has one.
    pub tail: Option<ExprId>,
    /// The block's source range, braces included.
    pub span: Span,
}

/// A statement.
#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    /// What the statement is.
    pub kind: StmtKind,
    /// The statement's source range.
    pub span: Span,
}

/// The kinds of statement.
#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    /// A `let` binding.
    Let(LetStmt),
    /// A block-scope constant declaration.
    Const(ConstDecl),
    /// A block-scope static declaration.
    Static(StaticDecl),
    /// A `return`, with an optional value.
    Return(Option<ExprId>),
    /// A `while` loop.
    While {
        /// Evaluated before every iteration; it must have type `bool`.
        condition: ExprId,
        /// The loop body.
        body: BlockId,
    },
    /// A `while let` loop.
    WhileLet {
        /// Matched against the scrutinee before every iteration.
        pattern: PatternId,
        /// Evaluated before every iteration.
        scrutinee: ExprId,
        /// The loop body.
        body: BlockId,
    },
    /// A `for` loop over an iterable value.
    For {
        /// Matched against each element; it must be irrefutable.
        pattern: PatternId,
        /// What the loop iterates.
        source: ForSource,
        /// The loop body.
        body: BlockId,
    },
    /// A `break`, which exits the innermost loop.
    Break,
    /// A `continue`, which starts the next iteration of the innermost loop.
    Continue,
    /// An expression evaluated for its effects; it ended with `;`, or it is a
    /// block-like expression used as a statement.
    Expr(ExprId),
    /// Syntax the parser could not turn into a statement.
    Error,
}

/// What a `for` loop iterates.
#[derive(Clone, Debug, PartialEq)]
pub enum ForSource {
    /// An integer range, written `start..end` or `start..=end`.
    Range {
        /// The first value, included.
        start: ExprId,
        /// The end value, excluded or included according to `inclusive`.
        end: ExprId,
        /// `true` for `..=`, `false` for `..`.
        inclusive: bool,
    },
    /// An array or a reference to an array or slice.
    Expr(ExprId),
}

/// A simple binding name, with the span and context it was written in.
///
/// This is a lookup result for a plain single binding pattern, not a stored
/// node: every binding position stores a `PatternId` instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BindingName {
    /// The bound name.
    pub name: Symbol,
    /// The span of the name.
    pub name_span: Span,
    /// The syntax context the name was written in.
    pub ctx: SyntaxContextId,
}

/// A `let` binding statement.
#[derive(Clone, Debug, PartialEq)]
pub struct LetStmt {
    /// The pattern the binding matches.
    pub pattern: PatternId,
    /// The optional type annotation.
    pub ty: Option<TypeId>,
    /// The optional initializer.
    pub init: Option<ExprId>,
    /// The optional `else` block of `let ... else`.
    pub else_block: Option<BlockId>,
}
