//! Compact facts about the expressions of one file's bodies.
//!
//! Every expression is reduced to its source range, its closed category, the
//! checked type, and the small pieces hover shows: a literal value, an operator
//! spelling, or the source type of a cast. A return statement is recorded with
//! the same shape because it is the only statement the hover describes as an
//! expression-like subject.

use seal_ast::Literal;
use seal_hir::{ExprKind, Hir, StmtKind};
use seal_symbol::Interner;
use seal_ty::TyKind;
use seal_typeck::TypeckResults;
use seal_vfs::{FileId, TextRange};

use super::declaration::DeclKey;
use super::facts::SpanFiles;
use super::snapshot::{
    DeclarationKeys, LayoutFacts, SignatureFacts, display_ty, hir_display_name, layout_of_ty,
    nominal_ty_key, span_range, value_callable,
};

/// The closed category of an expression or expression-like statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpressionCategory {
    /// A literal value.
    Literal,
    /// A resolved path used as a value.
    Path,
    /// A borrow.
    Borrow,
    /// A read through a reference.
    Deref,
    /// A `?` propagation.
    Try,
    /// A named field access.
    Field,
    /// A positional tuple field access.
    TupleField,
    /// A tuple literal.
    Tuple,
    /// A struct literal.
    Struct,
    /// A constructed enum variant.
    Variant,
    /// An array literal.
    Array,
    /// A repeated array literal.
    ArrayRepeat,
    /// An array or slice index.
    Index,
    /// A slice range.
    Slice,
    /// A borrow of a slice range.
    SliceRef,
    /// A slice length read.
    Len,
    /// The `assert` intrinsic.
    Assert,
    /// The `assert_eq` or `assert_ne` intrinsic.
    AssertEq,
    /// The `panic` intrinsic.
    Panic,
    /// The `exit` intrinsic.
    Exit,
    /// The `type_name` intrinsic.
    TypeName,
    /// The `type_of` intrinsic.
    TypeOf,
    /// The `size_of` intrinsic.
    SizeOf,
    /// The `align_of` intrinsic.
    AlignOf,
    /// The `size_of_val` intrinsic.
    SizeOfVal,
    /// The `align_of_val` intrinsic.
    AlignOfVal,
    /// The `needs_drop` intrinsic.
    NeedsDrop,
    /// The `offset_of` intrinsic.
    OffsetOf,
    /// A closure literal.
    Closure,
    /// A captured value read inside a closure.
    Capture,
    /// A `drop` call.
    Drop,
    /// A `mem::forget` call.
    Forget,
    /// A `__drop_in_place` call.
    DropInPlace,
    /// A prefix operation.
    Unary,
    /// A binary operation.
    Binary,
    /// A cast.
    Cast,
    /// An assignment or compound assignment.
    Assign,
    /// An increment or decrement.
    Update,
    /// A direct call.
    Call,
    /// A method call.
    MethodCall,
    /// A pattern match.
    Match,
    /// A block expression.
    Block,
    /// An unsafe block.
    Unsafe,
    /// A conditional expression.
    If,
    /// A conditional expression with a pattern.
    IfLet,
    /// A return statement or expression.
    Return,
    /// A `break` expression.
    Break,
    /// A `continue` expression.
    Continue,
}

impl ExpressionCategory {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Literal => "literal",
            Self::Path => "path expression",
            Self::Borrow => "borrow expression",
            Self::Deref => "dereference expression",
            Self::Try => "try expression",
            Self::Field => "field access",
            Self::TupleField => "tuple field access",
            Self::Tuple => "tuple expression",
            Self::Struct => "struct literal",
            Self::Variant => "variant construction",
            Self::Array => "array literal",
            Self::ArrayRepeat => "array repeat",
            Self::Index => "index expression",
            Self::Slice => "slice expression",
            Self::SliceRef => "slice reference",
            Self::Len => "length expression",
            Self::Assert => "assertion",
            Self::AssertEq => "equality assertion",
            Self::Panic => "panic expression",
            Self::Exit => "exit expression",
            Self::TypeName => "type name expression",
            Self::TypeOf => "type of expression",
            Self::SizeOf => "size expression",
            Self::AlignOf => "alignment expression",
            Self::SizeOfVal => "size of value expression",
            Self::AlignOfVal => "alignment of value expression",
            Self::NeedsDrop => "drop check expression",
            Self::OffsetOf => "field offset expression",
            Self::Closure => "closure expression",
            Self::Capture => "capture",
            Self::Drop => "drop expression",
            Self::Forget => "forget expression",
            Self::DropInPlace => "drop in place expression",
            Self::Unary => "unary expression",
            Self::Binary => "binary expression",
            Self::Cast => "cast expression",
            Self::Assign => "assignment",
            Self::Update => "update expression",
            Self::Call => "call expression",
            Self::MethodCall => "method call",
            Self::Match => "match expression",
            Self::Block => "block expression",
            Self::Unsafe => "unsafe block",
            Self::If => "conditional expression",
            Self::IfLet => "pattern conditional expression",
            Self::Return => "return statement",
            Self::Break => "break expression",
            Self::Continue => "continue expression",
        }
    }
}

/// One expression fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpressionFacts {
    /// The full source range of the expression or statement.
    pub range: TextRange,
    /// The checked type, when the expression has a concrete one.
    pub ty: Option<String>,
    /// The nominal identity of `ty` after references and raw pointers.
    pub ty_key: Option<DeclKey>,
    /// The signature of a callable value: a closure literal, or any expression
    /// whose type is a function pointer, such as a field or a call result.
    pub callable: Option<SignatureFacts>,
    /// What the expression is.
    pub category: ExpressionCategory,
    /// The source type of a cast, when it was checked.
    pub cast_from: Option<String>,
    /// The rendered value of a literal.
    pub literal: Option<String>,
    /// The operator spelling, for operations with one.
    pub operation: Option<String>,
    /// The layout of the checked type, when it is concrete.
    pub layout: Option<LayoutFacts>,
}

/// Collects every expression fact of `file`, in source order.
pub(crate) fn collect(
    hir: &Hir,
    files: &SpanFiles,
    results: &TypeckResults,
    file: FileId,
    keys: &DeclarationKeys,
    interner: &Interner,
) -> Vec<ExpressionFacts> {
    let mut expressions = Vec::new();
    for (owner, data) in hir.definitions().iter_enumerated() {
        if data.file.is_none() {
            continue;
        }
        if files.get(data.span.file()) != file
            && !(file.is_synthetic() && super::body_touches_file(hir, files, owner, file))
        {
            continue;
        }
        let Some(body_id) = hir.body_id_of(owner) else {
            continue;
        };
        let body = hir.body(body_id);
        for (expr_id, expr) in body.exprs().iter_enumerated() {
            if files.get(expr.span.file()) != file {
                continue;
            }
            let Some(category) = category_of(&expr.kind) else {
                continue;
            };
            let checked = results.expr_ty(body, expr_id);
            let ty = checked.and_then(|ty| display_ty(interner, hir.ty_ctxt(), ty));
            let layout = checked.and_then(|ty| layout_of_ty(hir.ty_ctxt(), ty));
            let mut literal = None;
            let mut operation = None;
            let mut cast_from = None;
            match &expr.kind {
                ExprKind::Lit(value) => literal = Some(literal_value(*value, interner)),
                ExprKind::Unary { op, .. } => operation = Some(op.as_str().to_owned()),
                ExprKind::Binary { op, .. } => operation = Some(op.as_str().to_owned()),
                ExprKind::Assign { op, .. } => operation = Some(op.as_str().to_owned()),
                ExprKind::Update { op, .. } => operation = Some(op.as_str().to_owned()),
                ExprKind::Try { .. } => operation = Some("?".to_owned()),
                ExprKind::Cast { operand, .. } => {
                    cast_from = results
                        .expr_ty(body, *operand)
                        .and_then(|ty| display_ty(interner, hir.ty_ctxt(), ty));
                }
                _ => {}
            }
            // An expression that produced a diagnostic keeps its syntactic
            // category but no fact inferred from the failed check.
            if checked.is_some_and(|ty| matches!(hir.ty_ctxt().kind(ty), TyKind::Error)) {
                literal = None;
                operation = None;
                cast_from = None;
            }
            expressions.push(ExpressionFacts {
                range: span_range(expr.span),
                ty,
                ty_key: checked.and_then(|ty| nominal_ty_key(hir, keys, ty)),
                callable: checked.and_then(|ty| value_callable(hir, results, ty, interner)),
                category,
                cast_from,
                literal,
                operation,
                layout,
            });
        }
        for stmt in body.stmts().iter() {
            if !matches!(stmt.kind, StmtKind::Return(_)) || files.get(stmt.span.file()) != file {
                continue;
            }
            expressions.push(ExpressionFacts {
                range: span_range(stmt.span),
                ty: None,
                ty_key: None,
                callable: None,
                category: ExpressionCategory::Return,
                cast_from: None,
                literal: None,
                operation: None,
                layout: None,
            });
        }
    }
    expressions.sort_by_key(|expression| (expression.range.start, expression.range.end));
    expressions
}

/// Returns the category of a lowered expression, or `None` for recovered
/// syntax that carries no fact.
fn category_of(kind: &ExprKind) -> Option<ExpressionCategory> {
    Some(match kind {
        ExprKind::Lit(_) => ExpressionCategory::Literal,
        ExprKind::Path { .. } => ExpressionCategory::Path,
        ExprKind::Borrow { .. } => ExpressionCategory::Borrow,
        ExprKind::OwnedView { .. } | ExprKind::RawView { .. } => ExpressionCategory::Borrow,
        ExprKind::Deref { .. } => ExpressionCategory::Deref,
        ExprKind::Try { .. } => ExpressionCategory::Try,
        ExprKind::Field { .. } => ExpressionCategory::Field,
        ExprKind::TupleField { .. } => ExpressionCategory::TupleField,
        ExprKind::Tuple { .. } => ExpressionCategory::Tuple,
        ExprKind::Struct { .. } => ExpressionCategory::Struct,
        ExprKind::Variant { .. } => ExpressionCategory::Variant,
        ExprKind::Array { .. } => ExpressionCategory::Array,
        ExprKind::ArrayRepeat { .. } => ExpressionCategory::ArrayRepeat,
        ExprKind::Index { .. } => ExpressionCategory::Index,
        ExprKind::Slice { .. } => ExpressionCategory::Slice,
        ExprKind::SliceRef { .. } => ExpressionCategory::SliceRef,
        ExprKind::Len { .. } => ExpressionCategory::Len,
        ExprKind::Assert { .. } => ExpressionCategory::Assert,
        ExprKind::AssertEq { .. } => ExpressionCategory::AssertEq,
        ExprKind::Panic { .. } => ExpressionCategory::Panic,
        ExprKind::Exit { .. } => ExpressionCategory::Exit,
        ExprKind::TypeName { .. }
        | ExprKind::CallerLocation { .. }
        | ExprKind::ModulePath { .. } => ExpressionCategory::TypeName,
        ExprKind::TypeOf { .. } => ExpressionCategory::TypeOf,
        ExprKind::SizeOf { .. } => ExpressionCategory::SizeOf,
        ExprKind::AlignOf { .. } => ExpressionCategory::AlignOf,
        ExprKind::SizeOfVal { .. } => ExpressionCategory::SizeOfVal,
        ExprKind::AlignOfVal { .. } => ExpressionCategory::AlignOfVal,
        ExprKind::NeedsDrop { .. } => ExpressionCategory::NeedsDrop,
        ExprKind::OffsetOf { .. } => ExpressionCategory::OffsetOf,
        ExprKind::Closure { .. } => ExpressionCategory::Closure,
        ExprKind::Capture { .. } => ExpressionCategory::Capture,
        ExprKind::Drop { .. } => ExpressionCategory::Drop,
        ExprKind::Forget { .. } => ExpressionCategory::Forget,
        ExprKind::DropInPlace { .. } => ExpressionCategory::DropInPlace,
        ExprKind::Unary { .. } => ExpressionCategory::Unary,
        ExprKind::Binary { .. } => ExpressionCategory::Binary,
        ExprKind::Cast { .. } => ExpressionCategory::Cast,
        ExprKind::Assign { .. } => ExpressionCategory::Assign,
        ExprKind::Update { .. } => ExpressionCategory::Update,
        ExprKind::Call { .. } => ExpressionCategory::Call,
        ExprKind::MethodCall { .. } => ExpressionCategory::MethodCall,
        ExprKind::Match { .. } => ExpressionCategory::Match,
        ExprKind::Block(_) => ExpressionCategory::Block,
        ExprKind::Unsafe { .. } => ExpressionCategory::Unsafe,
        ExprKind::If { .. } => ExpressionCategory::If,
        ExprKind::IfLet { .. } => ExpressionCategory::IfLet,
        ExprKind::Return(_) => ExpressionCategory::Return,
        ExprKind::Break => ExpressionCategory::Break,
        ExprKind::Continue => ExpressionCategory::Continue,
        ExprKind::Error => return None,
    })
}

/// Renders a literal's value in source form, including an explicit suffix.
fn literal_value(literal: Literal, interner: &Interner) -> String {
    match literal {
        Literal::Int { value, suffix, .. } => match suffix {
            Some(suffix) => format!("{value}{}", hir_display_name(interner, suffix)),
            None => value.to_string(),
        },
        Literal::Float { value, suffix } => {
            let value = format!("{value:?}");
            match suffix {
                Some(suffix) => format!("{value}{}", hir_display_name(interner, suffix)),
                None => value,
            }
        }
        Literal::Str(text) => format!("\"{}\"", quoted(interner.resolve(text), '"')),
        Literal::CStr(text) => format!("c\"{}\"", quoted(interner.resolve(text), '"')),
        Literal::Char(value) => format!("'{}'", quoted(&value.to_string(), '\'')),
        Literal::Bool(value) => if value { "true" } else { "false" }.to_owned(),
    }
}

/// Escapes a source string and wraps it in `quote`.
fn quoted(text: &str, quote: char) -> String {
    let mut escaped = String::new();
    for character in text.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character if character == quote => {
                escaped.push('\\');
                escaped.push(character);
            }
            character if character.is_control() => escaped.extend(character.escape_unicode()),
            character => escaped.push(character),
        }
    }
    escaped
}
