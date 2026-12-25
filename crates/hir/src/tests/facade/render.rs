//! A canonical text rendering of one lowered body.
//!
//! Two lowerings of the same body give that body the same node ids, because it
//! owns its arenas and the pass lowers it the same way in both phases. Ids from
//! outside the body are not comparable: each tree interns its own types and
//! defines its own closures and locals, so the rendering prints spans, names,
//! and types through the type context's display, never an arena index from
//! another table.

use seal_def::DefId;
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::TyId;

use crate::tests::support::Fixture;
use crate::{
    Body, CaptureDef, CaptureSource, ExprKind, ForSource, Hir, HirBlockId, HirExprId, HirPatternId,
    HirStmtId, MatchArm, OffsetSelector, PatternKind, Res, StmtKind,
};

pub(super) struct Rendering<'a> {
    fixture: &'a Fixture,
    hir: &'a Hir,
}

impl<'a> Rendering<'a> {
    pub(super) fn new(fixture: &'a Fixture, hir: &'a Hir) -> Self {
        Self { fixture, hir }
    }

    /// Renders one body, its parameters, and every node reachable from its root.
    pub(super) fn body(&self, body: &Body) -> String {
        let params = body
            .params
            .iter()
            .map(|param| match param.pattern {
                Some(pattern) => format!(
                    "{}: {} pat={}",
                    self.def(param.def),
                    self.ty(param.ty),
                    self.pattern(body, pattern)
                ),
                None => format!("{}: {}", self.def(param.def), self.ty(param.ty)),
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "body {:?} ret={} const={} unsafe={} params=[{params}]\n{}",
            body.kind,
            body.ret.map_or_else(|| "-".to_owned(), |ty| self.ty(ty)),
            body.is_const,
            body.is_unsafe,
            self.block(body, body.root),
        )
    }

    fn block(&self, body: &Body, id: HirBlockId) -> String {
        let block = body.block(id);
        let mut out = format!("block#{}@{}", id.index(), self.span(block.span));
        for statement in &block.statements {
            out.push_str(&format!("\n  {}", self.statement(body, *statement)));
        }
        if let Some(tail) = block.tail {
            out.push_str(&format!("\n  tail {}", self.expr(body, tail)));
        }
        out
    }

    fn statement(&self, body: &Body, id: HirStmtId) -> String {
        let statement = body.stmt(id);
        let kind = match &statement.kind {
            StmtKind::Let {
                pattern,
                ty,
                init,
                else_block,
            } => format!(
                "Let pattern={} ty={} init={} else={}",
                self.pattern(body, *pattern),
                ty.map_or_else(|| "-".to_owned(), |ty| self.ty(ty)),
                self.optional_expr(body, *init),
                else_block
                    .map_or_else(|| "-".to_owned(), |else_block| self.block(body, else_block),),
            ),
            StmtKind::Const { def } => format!("Const def={}", self.def(*def)),
            StmtKind::Static { def } => format!("Static def={}", self.def(*def)),
            StmtKind::Return(value) => format!("Return {}", self.optional_expr(body, *value)),
            StmtKind::While {
                condition,
                body: loop_body,
            } => format!(
                "While condition={} body={}",
                self.expr(body, *condition),
                self.block(body, *loop_body)
            ),
            StmtKind::WhileLet {
                pattern,
                scrutinee,
                body: loop_body,
            } => format!(
                "WhileLet pattern={} scrutinee={} body={}",
                self.pattern(body, *pattern),
                self.expr(body, *scrutinee),
                self.block(body, *loop_body)
            ),
            StmtKind::For {
                pattern,
                source,
                body: loop_body,
            } => format!(
                "For pattern={} source={} body={}",
                self.pattern(body, *pattern),
                self.for_source(body, source),
                self.block(body, *loop_body)
            ),
            StmtKind::Break => "Break".to_owned(),
            StmtKind::Continue => "Continue".to_owned(),
            StmtKind::Expr(expr) => format!("Expr {}", self.expr(body, *expr)),
            StmtKind::Error => "Error".to_owned(),
        };
        format!("stmt#{}@{} {kind}", id.index(), self.span(statement.span))
    }

    fn for_source(&self, body: &Body, source: &ForSource) -> String {
        match source {
            ForSource::Range {
                start,
                end,
                inclusive,
            } => format!(
                "Range({}, {}, inclusive={inclusive})",
                self.expr(body, *start),
                self.expr(body, *end)
            ),
            ForSource::Expr(expr) => format!("Expr({})", self.expr(body, *expr)),
        }
    }

    fn pattern(&self, body: &Body, id: HirPatternId) -> String {
        let pattern = body.pattern(id);
        let kind = match &pattern.kind {
            PatternKind::Wildcard => "Wildcard".to_owned(),
            PatternKind::Binding {
                name,
                def,
                by_ref,
                pattern,
            } => format!(
                "Binding({} {} ref={:?} sub={})",
                self.symbol(*name),
                self.def(*def),
                by_ref,
                pattern.map_or_else(|| "-".to_owned(), |sub| self.pattern(body, sub)),
            ),
            PatternKind::Reference { mutable, pattern } => format!(
                "Reference(mutable={mutable}, {})",
                self.pattern(body, *pattern)
            ),
            PatternKind::Literal(literal) => format!("Literal({literal:?})"),
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => format!("Range({start:?}, {end:?}, inclusive={inclusive})"),
            PatternKind::Variant {
                adt,
                variant,
                fields,
            } => format!(
                "Variant({}, {variant:?}, fields=[{}])",
                self.def(*adt),
                self.field_patterns(body, fields),
            ),
            PatternKind::Struct { adt, fields } => format!(
                "Struct({}, fields=[{}])",
                self.def(*adt),
                self.field_patterns(body, fields),
            ),
            PatternKind::Tuple(elements) => format!(
                "Tuple([{}])",
                elements
                    .iter()
                    .map(|element| self.pattern(body, *element))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            PatternKind::Array {
                prefix,
                has_rest,
                suffix,
            } => format!(
                "Array(prefix=[{}], rest={has_rest}, suffix=[{}])",
                prefix
                    .iter()
                    .map(|element| self.pattern(body, *element))
                    .collect::<Vec<_>>()
                    .join(", "),
                suffix
                    .iter()
                    .map(|element| self.pattern(body, *element))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            PatternKind::Or(alternatives) => format!(
                "Or([{}])",
                alternatives
                    .iter()
                    .map(|alternative| self.pattern(body, *alternative))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            PatternKind::Error => "Error".to_owned(),
        };
        format!("pattern#{}@{} {kind}", id.index(), self.span(pattern.span))
    }

    fn field_patterns(&self, body: &Body, fields: &[(DefId, HirPatternId)]) -> String {
        fields
            .iter()
            .map(|(field, pattern)| {
                format!("{}={}", self.def(*field), self.pattern(body, *pattern))
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn expr(&self, body: &Body, id: HirExprId) -> String {
        let expr = body.expr(id);
        let kind = match &expr.kind {
            ExprKind::Lit(literal) => format!("Lit({literal:?})"),
            ExprKind::Path {
                res,
                args,
                function_args,
            } => format!(
                "Path({}, args={}, function_args={})",
                self.res(res),
                args.is_some(),
                function_args.is_some()
            ),
            ExprKind::Borrow { operand, kind } => {
                format!("Borrow({kind:?}, {})", self.expr(body, *operand))
            }
            ExprKind::OwnedView { owner, source } => format!(
                "OwnedView(owner={}, source={})",
                self.expr(body, *owner),
                self.expr(body, *source)
            ),
            ExprKind::RawView { source } => format!("RawView({})", self.expr(body, *source)),
            ExprKind::Deref { operand } => format!("Deref({})", self.expr(body, *operand)),
            ExprKind::Try {
                operand,
                question_span,
            } => format!(
                "Try({}, question={})",
                self.expr(body, *operand),
                self.span(*question_span)
            ),
            ExprKind::Field {
                base,
                name,
                name_span,
            } => format!(
                "Field({}, {}@{})",
                self.expr(body, *base),
                self.symbol(*name),
                self.span(*name_span)
            ),
            ExprKind::TupleField {
                base,
                index,
                index_span,
            } => format!(
                "TupleField({}, {index}@{})",
                self.expr(body, *base),
                self.span(*index_span)
            ),
            ExprKind::Tuple { elements } => format!("Tuple([{}])", self.exprs(body, elements)),
            ExprKind::Struct {
                adt,
                args,
                regions,
                fields,
            } => format!(
                "Struct({}, args={}, regions={}, fields=[{}])",
                self.def(*adt),
                args.is_some(),
                regions.is_some(),
                self.field_values(body, fields)
            ),
            ExprKind::Variant {
                adt,
                variant,
                args,
                regions,
                fields,
            } => format!(
                "Variant({}, {variant:?}, args={}, regions={}, fields=[{}])",
                self.def(*adt),
                args.is_some(),
                regions.is_some(),
                self.field_values(body, fields)
            ),
            ExprKind::Array { elements } => format!("Array([{}])", self.exprs(body, elements)),
            ExprKind::ArrayRepeat { value, length } => format!(
                "ArrayRepeat({}, {})",
                self.expr(body, *value),
                self.hir.ty_ctxt().display_generic_arg_with(
                    seal_ty::GenericArg::Const(*length),
                    &self.fixture.interner
                )
            ),
            ExprKind::Index { base, index } => format!(
                "Index({}, {})",
                self.expr(body, *base),
                self.expr(body, *index)
            ),
            ExprKind::Slice { base, start, end } => format!(
                "Slice({}, {}, {})",
                self.expr(body, *base),
                self.optional_expr(body, *start),
                self.optional_expr(body, *end)
            ),
            ExprKind::SliceRef {
                base,
                start,
                end,
                kind,
            } => format!(
                "SliceRef({}, {}, {}, {kind:?})",
                self.expr(body, *base),
                self.optional_expr(body, *start),
                self.optional_expr(body, *end)
            ),
            ExprKind::Len { operand } => format!("Len({})", self.expr(body, *operand)),
            ExprKind::Assert { condition, message } => format!(
                "Assert({}, message={message:?})",
                self.expr(body, *condition)
            ),
            ExprKind::AssertEq {
                lhs,
                rhs,
                equal,
                message,
            } => format!(
                "AssertEq({}, {}, equal={equal}, message={message:?})",
                self.expr(body, *lhs),
                self.expr(body, *rhs)
            ),
            ExprKind::Panic { message } => format!("Panic({})", self.expr(body, *message)),
            ExprKind::Exit { code } => format!("Exit({})", self.expr(body, *code)),
            ExprKind::CallerLocation {
                file, line, column, ..
            } => format!("CallerLocation({file:?}, {line}, {column})"),
            ExprKind::ModulePath { path } => format!("ModulePath({path:?})"),
            ExprKind::TypeName { ty } => format!("TypeName({})", self.ty(*ty)),
            ExprKind::TypeOf { operand } => format!("TypeOf({})", self.expr(body, *operand)),
            ExprKind::SizeOf { ty } => format!("SizeOf({})", self.ty(*ty)),
            ExprKind::AlignOf { ty } => format!("AlignOf({})", self.ty(*ty)),
            ExprKind::SizeOfVal { operand } => {
                format!("SizeOfVal({})", self.expr(body, *operand))
            }
            ExprKind::AlignOfVal { operand } => {
                format!("AlignOfVal({})", self.expr(body, *operand))
            }
            ExprKind::NeedsDrop { ty } => format!("NeedsDrop({})", self.ty(*ty)),
            ExprKind::OffsetOf { ty, path } => format!(
                "OffsetOf({}, path=[{}])",
                self.ty(*ty),
                path.iter()
                    .map(|selector| match selector {
                        OffsetSelector::Named { name, span } => {
                            format!("{}@{}", self.symbol(*name), self.span(*span))
                        }
                        OffsetSelector::Tuple { index, span } => {
                            format!("{index}@{}", self.span(*span))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ExprKind::Closure { closure, captures } => format!(
                "Closure({}, captures=[{}])",
                self.def(*closure),
                captures
                    .iter()
                    .map(|capture| self.capture(capture))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ExprKind::Capture { closure, index } => {
                format!("Capture({}, {index})", self.def(*closure))
            }
            ExprKind::Drop { operand } => format!("Drop({})", self.expr(body, *operand)),
            ExprKind::Forget { operand } => format!("Forget({})", self.expr(body, *operand)),
            ExprKind::DropInPlace { pointer } => {
                format!("DropInPlace({})", self.expr(body, *pointer))
            }
            ExprKind::Unary { op, operand } => {
                format!("Unary({op:?}, {})", self.expr(body, *operand))
            }
            ExprKind::Binary { op, lhs, rhs } => format!(
                "Binary({op:?}, {}, {})",
                self.expr(body, *lhs),
                self.expr(body, *rhs)
            ),
            ExprKind::Cast {
                operand,
                ty,
                as_span,
                target_span,
            } => format!(
                "Cast({}, {}, as={}, target={})",
                self.expr(body, *operand),
                self.ty(*ty),
                self.span(*as_span),
                self.span(*target_span)
            ),
            ExprKind::Assign { op, target, value } => format!(
                "Assign({op:?}, {}, {})",
                self.expr(body, *target),
                self.expr(body, *value)
            ),
            ExprKind::Update {
                op,
                target,
                postfix,
            } => format!(
                "Update({op:?}, {}, postfix={postfix})",
                self.expr(body, *target)
            ),
            ExprKind::Call { callee, args } => format!(
                "Call({}, [{}])",
                self.expr(body, *callee),
                self.exprs(body, args)
            ),
            ExprKind::MethodCall {
                receiver,
                name,
                name_span,
                generic_args,
                args,
                ..
            } => format!(
                "MethodCall({}, {}@{}, generic_args={}, [{}])",
                self.expr(body, *receiver),
                self.symbol(*name),
                self.span(*name_span),
                generic_args.is_some(),
                self.exprs(body, args)
            ),
            ExprKind::Match { scrutinee, arms } => format!(
                "Match({}, arms=[{}])",
                self.expr(body, *scrutinee),
                arms.iter()
                    .map(|arm| self.arm(body, arm))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ExprKind::Block(block) => format!("Block({})", self.block(body, *block)),
            ExprKind::Unsafe { block } => format!("Unsafe({})", self.block(body, *block)),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => format!(
                "If({}, then={}, else={})",
                self.expr(body, *condition),
                self.block(body, *then_branch),
                self.optional_block(body, *else_branch)
            ),
            ExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => format!(
                "IfLet(pattern={}, {}, then={}, else={})",
                self.pattern(body, *pattern),
                self.expr(body, *scrutinee),
                self.block(body, *then_branch),
                self.optional_block(body, *else_branch)
            ),
            ExprKind::Return(value) => format!("Return {}", self.optional_expr(body, *value)),
            ExprKind::Break => "Break".to_owned(),
            ExprKind::Continue => "Continue".to_owned(),
            ExprKind::Error => "Error".to_owned(),
        };
        format!("expr#{}@{} {kind}", id.index(), self.span(expr.span))
    }

    fn field_values(&self, body: &Body, fields: &[(DefId, HirExprId)]) -> String {
        fields
            .iter()
            .map(|(field, value)| format!("{}={}", self.def(*field), self.expr(body, *value)))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn arm(&self, body: &Body, arm: &MatchArm) -> String {
        format!(
            "arm@{} pattern={} guard={} body={}",
            self.span(arm.span),
            self.pattern(body, arm.pattern),
            self.optional_expr(body, arm.guard),
            self.expr(body, arm.body)
        )
    }

    fn res(&self, res: &Res) -> String {
        match res {
            Res::Function(def) => format!("Function({})", self.def(*def)),
            Res::AssociatedFunction { function, self_ty } => format!(
                "AssociatedFunction({} via {})",
                self.def(*function),
                self.ty(*self_ty)
            ),
            Res::TraitFunction {
                function,
                trait_ref,
            } => format!(
                "TraitFunction({} via {})",
                self.def(*function),
                self.ty(trait_ref.self_ty)
            ),
            Res::InferredTraitFunction { function, self_ty } => format!(
                "InferredTraitFunction({} via {})",
                self.def(*function),
                self.ty(*self_ty)
            ),
            Res::Const(def) => format!("Const({})", self.def(*def)),
            Res::ConstParam { param, def, ty } => {
                format!(
                    "ConstParam({}, {param:?}, {})",
                    self.def(*def),
                    self.ty(*ty)
                )
            }
            Res::AssocConst {
                constant,
                self_ty,
                trait_ref,
            } => match trait_ref {
                Some(trait_ref) => format!(
                    "AssocConst({} via {} for {})",
                    self.def(*constant),
                    self.def(trait_ref.trait_def),
                    self.ty(*self_ty)
                ),
                None => format!(
                    "AssocConst({} for {})",
                    self.def(*constant),
                    self.ty(*self_ty)
                ),
            },
            Res::Static(def) => format!("Static({})", self.def(*def)),
            Res::Variant { adt, variant, def } => {
                format!(
                    "Variant({}, {variant:?}, {})",
                    self.def(*adt),
                    self.def(*def)
                )
            }
            Res::Local(def) => format!("Local({})", self.def(*def)),
            Res::Capture { closure, index } => format!("Capture({}, {index})", self.def(*closure)),
        }
    }

    fn capture(&self, capture: &CaptureDef) -> String {
        let source = match capture.source {
            CaptureSource::Local(def) => format!("Local({})", self.def(def)),
            CaptureSource::Outer(index) => format!("Outer({index})"),
        };
        format!(
            "field={} binding={} origin={} source={source}",
            self.def(capture.field),
            self.def(capture.binding),
            self.def(capture.origin),
        )
    }

    fn exprs(&self, body: &Body, ids: &[HirExprId]) -> String {
        ids.iter()
            .map(|id| self.expr(body, *id))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn optional_expr(&self, body: &Body, id: Option<HirExprId>) -> String {
        id.map_or_else(|| "-".to_owned(), |id| self.expr(body, id))
    }

    fn optional_block(&self, body: &Body, id: Option<HirBlockId>) -> String {
        id.map_or_else(|| "-".to_owned(), |id| self.block(body, id))
    }

    fn ty(&self, ty: TyId) -> String {
        self.hir.ty_ctxt().display(ty).to_string()
    }

    fn def(&self, def: DefId) -> String {
        let data = self.hir.definitions().get(def);
        format!(
            "{:?}:{}@{}",
            data.kind,
            self.symbol(data.name),
            self.span(data.name_span)
        )
    }

    fn symbol(&self, symbol: Symbol) -> String {
        self.fixture.symbol(symbol)
    }

    fn span(&self, span: Span) -> String {
        format!(
            "{}:{}..{}",
            span.file().index(),
            span.lo().to_u32(),
            span.hi().to_u32()
        )
    }
}
