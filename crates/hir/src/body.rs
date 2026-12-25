//! Lowered bodies, blocks, and statements.

use seal_def::DefId;
use seal_index::{Idx, IndexVec};
use seal_span::Span;
use seal_ty::{SubstsId, TyId};

use crate::expr::{Expr, ExprKind};
use crate::id::{BodyId, HirBlockId, HirExprId, HirPatternId, HirStmtId};
use crate::pattern::Pattern;

/// What one macro call produced inside a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacroProduction {
    /// The span of the call, which is what every later phase knows it by.
    pub call: Span,
    /// The node the call stands for.
    pub produced: Produced,
}

/// A node an invocation produced.
///
/// The variant is the position the call occupied, so a consumer reads what the
/// call became instead of re-deriving it from the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Produced {
    /// The expression the call stands for.
    Expr(HirExprId),
    /// The type the call stands for.
    Ty(TyId),
    /// The pattern the call stands for.
    Pattern(HirPatternId),
    /// The first statement the call stands for, and how many it produced.
    ///
    /// A statement macro expands to a list, and the list is spliced into the
    /// enclosing block, so the records name the first of the run they wrote.
    Statements {
        /// The first statement of the run.
        first: HirStmtId,
        /// How many statements the call produced.
        count: u32,
    },
}

/// What an executable body belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyKind {
    /// A function body. It may have parameters.
    Function,
    /// A constant initializer. It has no parameters.
    Const,
    /// An anonymous const expression lowered from a type-level argument,
    /// array length, or const default.
    ConstExpr,
    /// A static initializer. It has no parameters.
    Static {
        /// Whether the static is declared `mut`.
        mutable: bool,
    },
    /// A closure body.
    ///
    /// The parameters are the closure's own, without a receiver. The body is an
    /// ordinary block whose value is the closure's result.
    Closure,
}

/// An executable body, owned by a function, constant, static, or closure.
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    /// This body's position in the tree's arena.
    ///
    /// A body owns its nodes, so a consumer that reads them must also name this
    /// body whenever a result table is keyed by both.
    pub(crate) id: BodyId,
    /// The definition this body implements.
    pub owner: DefId,
    /// What kind of initializer or function the owner declares.
    pub kind: BodyKind,
    /// The declared return type; `None` means unit.
    pub ret: Option<TyId>,
    /// Whether this is the body of a `const func`.
    ///
    /// Only a [`BodyKind::Function`] may be const; value initializers and
    /// trait default bodies are always `false`.
    pub is_const: bool,
    /// Whether this is the body of an `unsafe func`.
    ///
    /// The flag belongs to the signature. It does not make the body an unsafe
    /// context: every unsafe operation inside still needs an `unsafe` block.
    pub is_unsafe: bool,
    /// Parameters in source order.
    ///
    /// A closure parameter without a type annotation keeps the error type as a
    /// placeholder: its real type comes from the expected signature, which only
    /// type checking knows.
    pub params: Vec<ParamData>,
    /// The root block, which is one of this body's blocks.
    pub root: HirBlockId,
    /// The blocks this body owns.
    ///
    /// A body owns its nodes: the ids are indices into this body's arena, so
    /// another body neither renumbers them nor can reach them.
    blocks: IndexVec<HirBlockId, Block>,
    /// The patterns this body owns.
    patterns: IndexVec<HirPatternId, Pattern>,
    /// The statements this body owns.
    stmts: IndexVec<HirStmtId, Stmt>,
    /// The expressions this body owns.
    exprs: IndexVec<HirExprId, Expr>,
    /// The links from a macro call to the node it produced.
    ///
    /// Lowering substitutes an expansion in place, so the produced node carries
    /// the fragment's spans and nothing points back at the call. The records are
    /// what let a later phase answer "what does this call evaluate to" from the
    /// node the compiler actually checked.
    macro_productions: Vec<MacroProduction>,
}

impl Body {
    /// Starts a body whose root block is not lowered yet.
    ///
    /// Lowering pushes the frame before it walks the source, fills the fields
    /// it only learns at the end, and hands the finished body to the tree. The
    /// placeholder root is never observable: reading a body's root before the
    /// end of its own lowering is an internal bug.
    pub(crate) fn unfinished(owner: DefId, kind: BodyKind) -> Self {
        Self {
            id: BodyId::from_usize(0),
            owner,
            kind,
            ret: None,
            is_const: false,
            is_unsafe: false,
            params: Vec::new(),
            root: HirBlockId::from_usize(0),
            blocks: IndexVec::new(),
            patterns: IndexVec::new(),
            stmts: IndexVec::new(),
            exprs: IndexVec::new(),
            macro_productions: Vec::new(),
        }
    }

    /// Returns this body's id.
    pub fn id(&self) -> BodyId {
        self.id
    }

    /// Returns one of this body's blocks.
    ///
    /// # Panics
    ///
    /// Panics if `id` belongs to another body.
    pub fn block(&self, id: HirBlockId) -> &Block {
        &self.blocks[id]
    }

    /// Returns every block this body owns.
    pub fn blocks(&self) -> &IndexVec<HirBlockId, Block> {
        &self.blocks
    }

    /// Appends one block to this body and returns its id.
    pub(crate) fn push_block(&mut self, block: Block) -> HirBlockId {
        self.blocks.push(block)
    }

    /// Returns one of this body's patterns.
    ///
    /// # Panics
    ///
    /// Panics if `id` belongs to another body.
    pub fn pattern(&self, id: HirPatternId) -> &Pattern {
        &self.patterns[id]
    }

    /// Returns every pattern this body owns.
    pub fn patterns(&self) -> &IndexVec<HirPatternId, Pattern> {
        &self.patterns
    }

    /// Appends one pattern to this body and returns its id.
    pub(crate) fn push_pattern(&mut self, pattern: Pattern) -> HirPatternId {
        self.patterns.push(pattern)
    }

    /// Returns one of this body's statements.
    ///
    /// # Panics
    ///
    /// Panics if `id` belongs to another body.
    pub fn stmt(&self, id: HirStmtId) -> &Stmt {
        &self.stmts[id]
    }

    /// Returns every statement this body owns.
    pub fn stmts(&self) -> &IndexVec<HirStmtId, Stmt> {
        &self.stmts
    }

    /// Appends one statement to this body and returns its id.
    pub(crate) fn push_stmt(&mut self, stmt: Stmt) -> HirStmtId {
        self.stmts.push(stmt)
    }

    /// Returns one of this body's expressions.
    ///
    /// # Panics
    ///
    /// Panics if `id` belongs to another body.
    pub fn expr(&self, id: HirExprId) -> &Expr {
        &self.exprs[id]
    }

    /// Returns every expression this body owns.
    pub fn exprs(&self) -> &IndexVec<HirExprId, Expr> {
        &self.exprs
    }

    /// Appends one expression to this body and returns its id.
    pub(crate) fn push_expr(&mut self, expr: Expr) -> HirExprId {
        self.exprs.push(expr)
    }

    /// Returns every link from a macro call to what it produced.
    pub fn macro_productions(&self) -> &[MacroProduction] {
        &self.macro_productions
    }

    /// Records what one macro call produced.
    pub(crate) fn push_macro_production(&mut self, production: MacroProduction) {
        self.macro_productions.push(production);
    }

    /// Returns the resolved type arguments attached to `expr`, if written.
    ///
    /// For a qualified associated function these belong to the aggregate; for
    /// a free function they are the function's own arguments.
    pub fn expr_args(&self, expr: HirExprId) -> Option<SubstsId> {
        match self.expr(expr).kind {
            ExprKind::Path { args, .. }
            | ExprKind::Struct { args, .. }
            | ExprKind::Variant { args, .. } => args,
            _ => None,
        }
    }

    /// Returns the explicit generic arguments written on a method call.
    ///
    /// They stay in lowered form until method resolution knows the parameter
    /// kinds; a method call with no argument list returns `None`.
    pub fn method_generic_args(&self, expr: HirExprId) -> Option<&crate::MethodGenericArgs> {
        match &self.expr(expr).kind {
            ExprKind::MethodCall { generic_args, .. } => generic_args.as_ref(),
            _ => None,
        }
    }

    /// Returns the explicit type arguments written on a function name.
    ///
    /// For an associated function this is the list after its name, separate
    /// from any aggregate arguments written before it. A method call stores
    /// its arguments here too.
    pub fn expr_function_args(&self, expr: HirExprId) -> Option<SubstsId> {
        match self.expr(expr).kind {
            ExprKind::Path { function_args, .. } => function_args,
            _ => None,
        }
    }

    /// Returns the qualifier type of an associated function with a generic
    /// implementation, when the path wrote one.
    pub fn expr_associated_self(&self, expr: HirExprId) -> Option<TyId> {
        match self.expr(expr).kind {
            ExprKind::Path {
                res: crate::Res::AssociatedFunction { self_ty, .. },
                ..
            } => Some(self_ty),
            _ => None,
        }
    }
}

/// A lowered parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParamData {
    /// The parameter's definition, which carries its name and spans.
    ///
    /// A plain single-binding parameter uses its own parameter definition. A
    /// structural pattern has a hidden synthetic parameter definition here and
    /// exposes its bindings through `pattern`.
    pub def: DefId,
    /// The lowered declared type.
    pub ty: TyId,
    /// The lowered parameter pattern for a structural or binding-mode pattern.
    ///
    /// `None` for a plain top-level single binding, including a receiver.
    pub pattern: Option<HirPatternId>,
}

/// A lowered block.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// Statements in source order.
    pub statements: Vec<HirStmtId>,
    /// The block's value, if it has a tail expression.
    pub tail: Option<HirExprId>,
    /// The block's source range, braces included.
    pub span: Span,
}

/// What a lowered `for` loop iterates.
#[derive(Clone, Debug, PartialEq)]
pub enum ForSource {
    /// An integer range. Both bounds have the same integer type.
    Range {
        /// The first value, included.
        start: HirExprId,
        /// The end value, excluded or included according to `inclusive`.
        end: HirExprId,
        /// `true` for `..=`, `false` for `..`.
        inclusive: bool,
    },
    /// An array, or a reference to an array or slice.
    Expr(HirExprId),
}

/// A lowered statement.
#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    /// What the statement is.
    pub kind: StmtKind,
    /// The statement's source range.
    pub span: Span,
}

/// The kinds of lowered statement.
#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    /// A `let` binding.
    ///
    /// The binding is not in scope in its own initializer, so `let x = x;`
    /// reads an outer `x`, exactly as written.
    Let {
        /// The lowered binding pattern.
        pattern: HirPatternId,
        /// The lowered type annotation, if any.
        ty: Option<TyId>,
        /// The initializer, if any.
        init: Option<HirExprId>,
        /// The failure block of `let ... else`, if any.
        else_block: Option<HirBlockId>,
    },
    /// A block-scope constant declaration.
    ///
    /// The initializer is the body owned by `def`, not an expression of the
    /// enclosing function.
    Const {
        /// The constant's definition.
        def: DefId,
    },
    /// A block-scope static declaration.
    ///
    /// The initializer is the body owned by `def`, shared by every execution of
    /// the declaration.
    Static {
        /// The static's definition.
        def: DefId,
    },
    /// A `return`, with an optional value.
    Return(Option<HirExprId>),
    /// A `while` loop.
    While {
        /// Evaluated before every iteration; it must have type `bool`.
        condition: HirExprId,
        /// The loop body.
        body: HirBlockId,
    },
    /// A `while let` loop.
    WhileLet {
        /// Matched against the scrutinee before every iteration.
        pattern: HirPatternId,
        /// Evaluated before every iteration.
        scrutinee: HirExprId,
        /// The loop body.
        body: HirBlockId,
    },
    /// A `for` loop over an iterable value.
    For {
        /// Matched against each element; type checking requires it to be
        /// irrefutable.
        pattern: crate::id::HirPatternId,
        /// What the loop iterates.
        source: ForSource,
        /// The loop body.
        body: HirBlockId,
    },
    /// A `break`, which exits the innermost loop.
    Break,
    /// A `continue`, which starts the next iteration of the innermost loop.
    Continue,
    /// An expression evaluated for its effects.
    Expr(HirExprId),
    /// Syntax that could not be lowered, after a diagnostic was reported.
    Error,
}
