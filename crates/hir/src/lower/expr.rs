//! Expression lowering.

use seal_ast::{ExprId as AstExprId, ExprKind as AstExprKind, Literal, PrimitiveType};
use seal_def::{DefId, ModuleId};
use seal_error_codes as codes;
use seal_hash::{FxHashMap, FxHashSet};
use seal_span::Span;
use seal_symbol::Symbol;

use super::Lowering;
use super::ValueRes;
use crate::BuiltinFunction;
use crate::Res;
use crate::TraitConstLookup;
use crate::TraitMethodLookup;
use crate::expr::{Expr, ExprKind, OffsetSelector};
use crate::id::HirExprId;
use crate::pattern::MatchArm;
use crate::primitives::primitive_kind;

/// What the first segment of a `Type::name` path resolved to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QualifiedRoot {
    /// A module the associated name is resolved in.
    Module(ModuleId),
    /// A type definition the associated name is looked up on.
    Type(DefId),
    /// Nothing resolvable; the diagnostics are already emitted.
    Missing,
}

/// One `<Type as Trait>::member` expression waiting to be lowered.
struct QualifiedMember<'a> {
    self_ty: seal_ast::TypeId,
    trait_path: &'a seal_ast::TraitPath,
    name: Symbol,
    name_span: Span,
    member_args: Option<&'a seal_ast::GenericArgs>,
    call_args: Option<&'a [AstExprId]>,
    call_span: Span,
}

/// A `path::to::Type::member` path with every solved part.
///
/// The parts travel together because each consumer needs a different subset: a
/// variant construction needs the type arguments and regions, an associated
/// function needs the member name and its own arguments.
pub(super) struct ResolvedTypeMember {
    /// The aggregate the type segment names, after alias expansion.
    pub(super) definition: DefId,
    /// The name of the type segment, for diagnostics.
    pub(super) type_name: Symbol,
    /// The span of the type segment.
    pub(super) type_span: Span,
    /// The written type arguments of the aggregate.
    pub(super) type_args: Option<seal_ty::SubstsId>,
    /// The written region arguments of the aggregate.
    pub(super) regions: Option<seal_ty::RegionList>,
    /// The name of the member after the type segment.
    pub(super) member_name: Symbol,
    /// The span of the member name.
    pub(super) member_span: Span,
    /// The arguments written on the member itself.
    pub(super) member_args: Option<seal_ast::GenericArgs>,
}

impl Lowering<'_> {
    /// Resolves the first segment of a `Type::name` path.
    ///
    /// Runs with the resolving site current, so a path written in a template
    /// consults the macro's module and file rather than the caller's.
    fn resolve_qualified_root(
        &mut self,
        type_name: Symbol,
        type_span: Span,
        ctx: seal_symbol::SyntaxContextId,
    ) -> QualifiedRoot {
        if self.type_def(type_name, type_span, ctx).is_none()
            && let Some(module) = self.module_named(type_name, type_span, ctx)
        {
            return QualifiedRoot::Module(module);
        }
        let Some(type_def) = self.type_def(type_name, type_span, ctx) else {
            if self.import_failed(type_name, ctx) {
                return QualifiedRoot::Missing;
            }
            let missing = self.interner.resolve(type_name);
            if self
                .trait_def(type_name, type_span, ctx)
                .is_some_and(|trait_def| self.hir.is_drop_trait(trait_def))
            {
                self.error(
                    codes::E3065,
                    type_span,
                    "the destructor cannot be called directly",
                )
                .help("the compiler runs `drop` when the value goes out of scope; remove this call")
                .emit();
            } else if self
                .trait_def(type_name, type_span, ctx)
                .is_some_and(|trait_def| self.hir.is_copy_trait(trait_def))
            {
                self.error(
                    codes::E2018,
                    type_span,
                    "the built-in `Copy` marker declares no associated functions",
                )
                .help("use `Copy` as a bound such as `T: Copy` instead of calling it")
                .emit();
            } else if self.trait_exists(type_name) {
                self.error(
                    codes::E2027,
                    type_span,
                    format!("`{missing}` is a trait, not a type"),
                )
                .help("call an associated function through the struct that implements it")
                .emit();
            } else if self.value_exists(type_name) {
                self.error(
                    codes::E2015,
                    type_span,
                    format!("`{missing}` is a value, not a type"),
                )
                .help("a qualified path starts with a struct name")
                .emit();
            } else {
                self.error(
                    codes::E2002,
                    type_span,
                    format!("cannot find type `{missing}` in this scope"),
                )
                .help("declare it with `struct`, or check the spelling")
                .emit();
            }
            return QualifiedRoot::Missing;
        };
        QualifiedRoot::Type(type_def)
    }

    /// Lowers one expression. `Paren` is removed: the tree already makes
    /// grouping explicit.
    pub(super) fn lower_expr(&mut self, expr: AstExprId) -> HirExprId {
        seal_cancel::checkpoint();
        let (span, kind) = {
            let expr = self.ast.expr(expr);
            (expr.span, expr.kind.clone())
        };

        let kind = match kind {
            AstExprKind::Lit(literal) => ExprKind::Lit(literal),
            AstExprKind::Path {
                name,
                name_span,
                ctx,
                args,
            } => {
                if let Some(kind) =
                    self.lower_bare_variant_path(name, name_span, ctx, args.as_ref())
                {
                    kind
                } else {
                    match self.resolve_in(name, ctx, span) {
                        Some(res) => {
                            let (expected, owner) = match res {
                                crate::Res::Function(function)
                                | crate::Res::AssociatedFunction { function, .. }
                                | crate::Res::TraitFunction { function, .. }
                                | crate::Res::InferredTraitFunction { function, .. } => {
                                    (self.own_generic_count(function), function)
                                }
                                crate::Res::Const(_)
                                | crate::Res::ConstParam { .. }
                                | crate::Res::AssocConst { .. }
                                | crate::Res::Static(_)
                                | crate::Res::Variant { .. }
                                | crate::Res::Local(_)
                                | crate::Res::Capture { .. } => (0, self.expression_owner()),
                            };
                            let args = self.lower_expr_arguments(owner, args.as_ref(), expected);
                            match res {
                                // A captured value is not a path into a scope: the
                                // environment slot is the only way to reach it.
                                crate::Res::Capture { closure, index } => {
                                    ExprKind::Capture { closure, index }
                                }
                                res => ExprKind::Path {
                                    res,
                                    args,
                                    function_args: None,
                                },
                            }
                        }
                        None => ExprKind::Error,
                    }
                }
            }
            AstExprKind::PathQualified {
                type_name,
                type_span,
                type_args,
                name,
                name_span,
                ctx,
            } => self.lower_qualified_path(
                type_name,
                type_span,
                type_args.as_ref(),
                None,
                name,
                name_span,
                ctx,
            ),
            AstExprKind::QualifiedPath {
                self_ty,
                trait_path,
                name,
                name_span,
                args,
                ..
            } => self.lower_trait_qualified_member(QualifiedMember {
                self_ty,
                trait_path: &trait_path,
                name,
                name_span,
                member_args: args.as_ref(),
                call_args: None,
                call_span: span,
            }),
            AstExprKind::PathMulti {
                root,
                root_span,
                args,
                segments,
            } => self.lower_path_multi(root, root_span, args.as_ref(), &segments),
            AstExprKind::StructMulti {
                root,
                root_span,
                args,
                segments,
                fields,
            } => self.lower_struct_multi(root, root_span, args.as_ref(), &segments, &fields),
            AstExprKind::Unary { op, operand } => ExprKind::Unary {
                op,
                operand: self.lower_expr(operand),
            },
            AstExprKind::Borrow { operand, mutable } => {
                let kind = if mutable {
                    seal_ty::RefKind::Exclusive
                } else {
                    seal_ty::RefKind::Shared
                };
                match self.ast.expr(operand).kind.clone() {
                    AstExprKind::Slice { base, start, end } => ExprKind::SliceRef {
                        base: self.lower_expr(base),
                        start: start.map(|start| self.lower_expr(start)),
                        end: end.map(|end| self.lower_expr(end)),
                        kind,
                    },
                    _ => ExprKind::Borrow {
                        operand: self.lower_expr(operand),
                        kind,
                    },
                }
            }
            AstExprKind::Deref { operand } => ExprKind::Deref {
                operand: self.lower_expr(operand),
            },
            AstExprKind::Field {
                base,
                name,
                name_span,
            } => {
                let base = self.lower_expr(base);
                if self.place(base).is_none() {
                    self.error(codes::E2012, name_span, "field access requires a place")
                        .help("store the value in a `let` binding and access the field through it")
                        .emit();
                    ExprKind::Error
                } else {
                    ExprKind::Field {
                        base,
                        name,
                        name_span,
                    }
                }
            }
            AstExprKind::TupleField {
                base,
                index,
                index_span,
            } => {
                let base = self.lower_expr(base);
                if self.place(base).is_none() {
                    self.error(codes::E2012, index_span, "tuple access requires a place")
                        .help(
                            "store the tuple in a `let` binding and access the element through it",
                        )
                        .emit();
                    ExprKind::Error
                } else {
                    ExprKind::TupleField {
                        base,
                        index,
                        index_span,
                    }
                }
            }
            AstExprKind::Tuple { elements } => ExprKind::Tuple {
                elements: elements
                    .iter()
                    .map(|element| self.lower_expr(*element))
                    .collect(),
            },
            AstExprKind::Struct {
                name,
                name_span,
                ctx,
                type_args,
                fields,
            } => self.lower_struct_literal(name, name_span, ctx, type_args.as_ref(), &fields),
            AstExprKind::Variant {
                type_name,
                type_span,
                type_ctx,
                type_args,
                name,
                name_span,
                name_ctx,
                fields,
            } => self.lower_variant_literal(
                type_name,
                type_span,
                type_ctx,
                type_args.as_ref(),
                name,
                name_span,
                name_ctx,
                &fields,
            ),
            AstExprKind::Array { elements } => ExprKind::Array {
                elements: elements
                    .iter()
                    .map(|element| self.lower_expr(*element))
                    .collect(),
            },
            AstExprKind::ArrayRepeat { value, length, .. } => ExprKind::ArrayRepeat {
                value: self.lower_expr(value),
                length: self.lower_array_length(length, span),
            },
            AstExprKind::Index { base, index } => {
                let base = self.lower_expr(base);
                let index = self.lower_expr(index);
                if self.place(base).is_none() {
                    let span = self.ast.expr(expr).span;
                    self.error(codes::E2013, span, "indexing requires a place")
                        .help("store the array in a `let` binding and index that binding")
                        .emit();
                }
                // Keep the node even when the base is not a place: the checker
                // can still type the array and the index, and every lowered
                // expression stays reachable from its parent.
                ExprKind::Index { base, index }
            }
            AstExprKind::Slice { base, start, end } => {
                let base = self.lower_expr(base);
                let start = start.map(|start| self.lower_expr(start));
                let end = end.map(|end| self.lower_expr(end));
                if self.place(base).is_none() {
                    let span = self.ast.expr(expr).span;
                    self.error(codes::E2013, span, "slicing requires a place")
                        .help("store the array in a `let` binding and slice that binding")
                        .emit();
                }
                ExprKind::Slice { base, start, end }
            }
            AstExprKind::Binary { op, lhs, rhs } => ExprKind::Binary {
                op,
                lhs: self.lower_expr(lhs),
                rhs: self.lower_expr(rhs),
            },
            AstExprKind::Cast {
                operand,
                ty,
                as_span,
            } => {
                let operand = self.lower_expr(operand);
                let target_span = self.ast.ty(ty).span;
                ExprKind::Cast {
                    operand,
                    ty: self.lower_type(ty),
                    as_span,
                    target_span,
                }
            }
            AstExprKind::Try {
                operand,
                question_span,
            } => ExprKind::Try {
                operand: self.lower_expr(operand),
                question_span,
            },
            AstExprKind::Assign { op, target, value } => ExprKind::Assign {
                op,
                target: self.lower_expr(target),
                value: self.lower_expr(value),
            },
            AstExprKind::Update {
                op,
                operand,
                postfix,
            } => ExprKind::Update {
                op,
                target: self.lower_expr(operand),
                postfix,
            },
            AstExprKind::Call { callee, args } => {
                if let AstExprKind::QualifiedPath {
                    self_ty,
                    trait_path,
                    name,
                    name_span,
                    args: member_args,
                    ..
                } = self.ast.expr(callee).kind.clone()
                {
                    self.lower_trait_qualified_member(QualifiedMember {
                        self_ty,
                        trait_path: &trait_path,
                        name,
                        name_span,
                        member_args: member_args.as_ref(),
                        call_args: Some(&args),
                        call_span: span,
                    })
                } else if let Some(kind) = self.lower_variant_call(callee, &args) {
                    kind
                } else if self.is_drop_builtin(callee) {
                    match args.as_slice() {
                        [operand] => ExprKind::Drop {
                            operand: self.lower_expr(*operand),
                        },
                        _ => {
                            self.error(
                                codes::E3008,
                                span,
                                format!(
                                    "`drop` takes exactly one argument, but {} were supplied",
                                    args.len()
                                ),
                            )
                            .help("pass the value to release, as in `drop(value)`")
                            .emit();
                            for arg in &args {
                                self.lower_expr(*arg);
                            }
                            ExprKind::Error
                        }
                    }
                } else if self.is_assert_builtin(callee) {
                    self.lower_assert(&args, span)
                } else if self.is_len_builtin(callee) {
                    match args.as_slice() {
                        [operand] => ExprKind::Len {
                            operand: self.lower_expr(*operand),
                        },
                        _ => {
                            self.error(
                                codes::E2014,
                                span,
                                format!(
                                    "`len` takes exactly one argument, but {} were supplied",
                                    args.len()
                                ),
                            )
                            .help("pass one slice reference, as in `len(values)`")
                            .emit();
                            for arg in &args {
                                self.lower_expr(*arg);
                            }
                            ExprKind::Error
                        }
                    }
                } else if self.is_raw_view_builtin(callee) {
                    self.lower_raw_view_builtin(callee, &args, span)
                } else if self.is_owned_view_builtin(callee) {
                    self.lower_owned_view_builtin(callee, &args, span)
                } else if self.is_private_drop_in_place_builtin(callee) {
                    self.lower_drop_in_place_call(&args, span)
                } else if self.is_private_forget_builtin(callee) {
                    self.lower_forget_call("__forget", &args, span)
                } else if self.is_private_location_builtin(callee) {
                    self.lower_caller_location_call("__location", &args, span, None)
                } else if self.is_private_module_path_builtin(callee) {
                    self.lower_module_path_call("__module_path", &args, span)
                } else if let Some(kind) = self.lower_control_builtin(callee, &args, span) {
                    kind
                } else if let Some(kind) = self.lower_float_from_bits_call(callee, &args) {
                    kind
                } else {
                    let callee = self.lower_expr(callee);
                    if self.is_core_mem_forget_callee(callee) {
                        self.lower_forget_call("mem::forget", &args, span)
                    } else if let Some(kind) = self.lower_core_source_callee(callee, &args, span) {
                        kind
                    } else {
                        ExprKind::Call {
                            callee,
                            args: args.iter().map(|arg| self.lower_expr(*arg)).collect(),
                        }
                    }
                }
            }
            AstExprKind::MethodCall {
                receiver,
                name,
                name_span,
                generic_args,
                args,
            } => {
                let generic_args = self.lower_method_arguments(generic_args.as_ref());
                ExprKind::MethodCall {
                    receiver: self.lower_expr(receiver),
                    name,
                    name_span,
                    generic_args,
                    args: args.iter().map(|arg| self.lower_expr(*arg)).collect(),
                    trait_ref: None,
                }
            }
            AstExprKind::Match { scrutinee, arms } => {
                let scrutinee = self.lower_expr(scrutinee);
                let arms = arms
                    .iter()
                    .map(|arm| {
                        self.scopes.push();
                        let pattern = self.lower_arm_pattern(arm.pattern);
                        let guard = arm.guard.map(|guard| self.lower_expr(guard));
                        let body = self.lower_expr(arm.body);
                        self.scopes.pop();
                        MatchArm {
                            pattern,
                            guard,
                            body,
                            span: arm.span,
                        }
                    })
                    .collect();
                ExprKind::Match { scrutinee, arms }
            }
            AstExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => ExprKind::If {
                condition: self.lower_expr(condition),
                then_branch: self.lower_block(then_branch),
                else_branch: else_branch.map(|branch| self.lower_block(branch)),
            },
            AstExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                let scrutinee = self.lower_expr(scrutinee);
                self.scopes.push();
                let pattern = self.lower_arm_pattern(pattern);
                let then_branch = self.lower_block(then_branch);
                self.scopes.pop();
                ExprKind::IfLet {
                    pattern,
                    scrutinee,
                    then_branch,
                    else_branch: else_branch.map(|branch| self.lower_block(branch)),
                }
            }
            AstExprKind::Block(block) => ExprKind::Block(self.lower_block(block)),
            AstExprKind::Unsafe(block) => ExprKind::Unsafe {
                block: self.lower_block(block),
            },
            AstExprKind::Return(value) => {
                ExprKind::Return(value.map(|value| self.lower_expr(value)))
            }
            AstExprKind::Break => {
                self.check_break_context(span);
                ExprKind::Break
            }
            AstExprKind::Continue => {
                self.check_continue_context(span);
                ExprKind::Continue
            }
            AstExprKind::Paren(inner) => return self.lower_expr(inner),
            AstExprKind::Closure {
                is_move,
                params,
                ret,
                body,
            } => self.lower_closure(span, is_move, &params, ret, body),
            AstExprKind::MacroCall(call) => return self.lower_macro_expr(&call),
            AstExprKind::Error => ExprKind::Error,
        };

        // A macro definition is not a value: it has no run-time body, no
        // address, and no function pointer. The check runs here, on every path
        // that produced a function reference, so a call, an argument, and a
        // coercion all report the same thing at the place the name is written.
        if let ExprKind::Path {
            res: crate::Res::Function(function) | crate::Res::AssociatedFunction { function, .. },
            ..
        } = &kind
        {
            if self.hir.is_supermacro(*function) {
                let name = self
                    .interner
                    .resolve(self.hir.definitions().name(*function));
                self.error(
                    codes::E2314,
                    span,
                    format!("`{name}` is a macro, not a function"),
                )
                .help(format!(
                    "invoke it with `{name}!(...)`, `@{name}(...)`, or `@derive({name})`"
                ))
                .emit();
                return self.push_expr(Expr {
                    kind: ExprKind::Error,
                    span,
                });
            }
        }

        self.push_expr(Expr { kind, span })
    }

    /// Resolves `Type::name` to an associated function declared by the type.
    ///
    /// Inherent functions are tried first, then the traits the type implements,
    /// which is what makes `Type::name()` work for an associated function a
    /// trait declares. A concrete implementation becomes a normal function
    /// path; an omitted default becomes [`crate::Res::TraitFunction`], so calls,
    /// arguments, and code generation share one symbolic path. Instance methods
    /// are rejected in both lookups: they need a receiver and are only reachable
    /// through `.`.
    #[allow(clippy::too_many_arguments)]
    fn lower_qualified_path(
        &mut self,
        type_name: Symbol,
        type_span: Span,
        type_args: Option<&seal_ast::GenericArgs>,
        function_args: Option<&seal_ast::GenericArgs>,
        name: Symbol,
        name_span: Span,
        ctx: seal_symbol::SyntaxContextId,
    ) -> ExprKind {
        self.lower_qualified_path_at(
            type_name,
            type_span,
            type_args,
            function_args,
            name,
            name_span,
            ctx,
            None,
        )
    }

    /// Lowers an associated member of an already resolved nominal type.
    ///
    /// A multi-segment path such as `std::supermacro::Expansion::of` resolves
    /// the module and the type before it reaches the member, so the type is
    /// passed in instead of being looked up again in the caller's scope.
    #[allow(clippy::too_many_arguments)]
    fn lower_qualified_path_at(
        &mut self,
        type_name: Symbol,
        type_span: Span,
        type_args: Option<&seal_ast::GenericArgs>,
        function_args: Option<&seal_ast::GenericArgs>,
        name: Symbol,
        name_span: Span,
        ctx: seal_symbol::SyntaxContextId,
        resolved_type: Option<(
            DefId,
            Option<seal_ty::SubstsId>,
            Option<seal_ty::RegionList>,
        )>,
    ) -> ExprKind {
        let mut resolved_type = resolved_type;
        if resolved_type.is_none() {
            if type_name == self.self_symbol {
                if let Some(args) = type_args {
                    self.reject_self_type_arguments(args);
                    return ExprKind::Error;
                }
                if let Some(resolved) = self.lower_trait_self_member(function_args, name, name_span)
                {
                    return resolved;
                }
                if let Some(self_ty) = self.self_ty {
                    if let Some(primitive) = self.self_ty_primitive(self_ty) {
                        return self.lower_primitive_associated(
                            primitive,
                            type_span,
                            None,
                            function_args,
                            name,
                            name_span,
                        );
                    }
                    if let Some(nominal) = self.concrete_self_nominal_silent() {
                        resolved_type = Some((nominal.definition, nominal.args, nominal.regions));
                    } else if let Some(trait_ref) = self.current_impl_trait {
                        return self.lower_trait_member(trait_ref, function_args, name, name_span);
                    } else {
                        if !matches!(self.hir.ty_ctxt().kind(self_ty), seal_ty::TyKind::Error) {
                            self.concrete_self_nominal(type_span);
                        }
                        return ExprKind::Error;
                    }
                } else {
                    self.concrete_self_nominal(type_span);
                    return ExprKind::Error;
                }
            }
            // A type parameter is not a type definition, but it can still name an
            // associated function through its bounds.
            if let Some(param) = self.generic_scope_param(type_name, ctx) {
                return self.lower_bound_associated(
                    param,
                    type_name,
                    type_span,
                    function_args,
                    name,
                    name_span,
                );
            }
            // Primitive types have no `DefId`; their trait implementations live in
            // the type context and are selected by their canonical `TyId`.
            if let Some(primitive) = PrimitiveType::from_name(self.interner.resolve(type_name)) {
                return self.lower_primitive_associated(
                    primitive,
                    type_span,
                    type_args,
                    function_args,
                    name,
                    name_span,
                );
            }
        }
        let (type_def, type_args, regions) = match resolved_type {
            Some((type_def, type_args, regions)) => {
                self.warn_deprecated(type_def, type_span);
                (type_def, type_args, regions)
            }
            None => {
                let site = self.resolve_site(ctx);
                let resolved = self.with_resolve_site(site, |this| {
                    this.resolve_qualified_root(type_name, type_span, ctx)
                });
                let type_def = match resolved {
                    QualifiedRoot::Module(module) => {
                        return self.lower_module_item_value(
                            module,
                            name,
                            name_span,
                            function_args,
                            None,
                        );
                    }
                    QualifiedRoot::Type(definition) => definition,
                    QualifiedRoot::Missing => return ExprKind::Error,
                };
                self.warn_deprecated(type_def, type_span);
                let Some(nominal) =
                    self.nominal_type_for_path(type_def, type_args, type_span, type_span)
                else {
                    return ExprKind::Error;
                };
                (nominal.definition, nominal.args, nominal.regions)
            }
        };

        if let Some(variant) = self.hir.variant(type_def, name) {
            let adt = self
                .hir
                .adt(type_def)
                .expect("every enum definition reserves an aggregate");
            let definition = self
                .hir
                .ty_ctxt()
                .variant(adt, variant)
                .expect("a registered variant belongs to its enum");
            self.warn_deprecated(definition.def, name_span);
            if !definition.fields.is_empty() {
                let type_name = self.interner.resolve(type_name).to_owned();
                let variant_name = self.interner.resolve(name).to_owned();
                self.error(
                    codes::E2034,
                    name_span,
                    format!("the variant `{type_name}::{variant_name}` has fields"),
                )
                .help(if definition.is_tuple() {
                    format!("construct it with `{type_name}::{variant_name}(...)`")
                } else {
                    format!("construct it with `{type_name}::{variant_name} {{ ... }}`")
                })
                .emit();
                return ExprKind::Error;
            }
            return ExprKind::Variant {
                adt: type_def,
                variant,
                args: type_args,
                regions,
                fields: Vec::new(),
            };
        }

        // A constant and an associated function share the value namespace, so
        // both lookups run: the pair decides whether the name is ambiguous and
        // which of the two the name selects. `self_ty` is the qualifier written
        // by the caller, with its type arguments applied.
        let adt = self
            .hir
            .adt(type_def)
            .expect("every type definition reserves an aggregate");
        // Without written arguments the qualifier denotes the declaration's own
        // parameters, which is the template every impl of the type matches.
        let self_ty = match type_args {
            Some(args) => self.hir.ty_ctxt().adt_ty_with(adt, args),
            None => {
                let params: Vec<seal_ty::GenericArg> = self
                    .hir
                    .generics(type_def)
                    .map(|generics| {
                        generics
                            .params
                            .iter()
                            .filter(|parameter| !parameter.is_self)
                            .map(|parameter| match parameter.kind {
                                seal_ty::GenericParamKind::Type(param) => {
                                    seal_ty::GenericArg::Type(self.hir.ty_ctxt().param_ty(param))
                                }
                                seal_ty::GenericParamKind::Const { param, .. } => {
                                    seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(param))
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let args = self.hir.ty_ctxt().generic_substs(&params);
                self.hir.ty_ctxt().adt_ty_with(adt, args)
            }
        };
        let methods = self.hir.trait_method(type_def, name);
        let constants = self.hir.trait_const_of(type_def, name);

        match self.select_inherent_function(type_def, name, type_args, name_span) {
            InherentLookup::Found(function) => {
                self.warn_deprecated(function, name_span);
                let expected = self.own_generic_count(function);
                let function_args = self.lower_expr_arguments(function, function_args, expected);
                return self.qualified_function(
                    function,
                    function,
                    name,
                    name_span,
                    type_args,
                    function_args,
                    None,
                );
            }
            InherentLookup::Rejected => return ExprKind::Error,
            InherentLookup::Missing => {}
        }

        match self.select_inherent_const(type_def, name, type_args, name_span) {
            InherentLookup::Found(constant) => {
                self.warn_deprecated(constant, name_span);
                return ExprKind::Path {
                    res: crate::Res::AssocConst {
                        constant,
                        self_ty,
                        trait_ref: None,
                    },
                    args: None,
                    function_args: None,
                };
            }
            InherentLookup::Rejected => return ExprKind::Error,
            InherentLookup::Missing => {}
        }

        // An inherent member shadows every trait, so the trait tables are only
        // consulted once neither inherent lookup found the name. Two traits that
        // declare it make the read ambiguous, whatever member each one declares.
        let declaring = declaring_traits(&methods, &constants);
        if declaring.len() > 1 {
            self.report_ambiguous_value(&declaring, name, type_name, name_span);
            return ExprKind::Error;
        }

        match methods {
            TraitMethodLookup::Found {
                trait_def,
                trait_ref,
                function,
            } => {
                if self.hir.trait_impl_count(type_def, trait_def) > 1 {
                    let Some(definition) = self.hir.trait_definition(trait_def) else {
                        return ExprKind::Error;
                    };
                    let Some(method) = definition.method(name).cloned() else {
                        return ExprKind::Error;
                    };
                    let Some(inferred_self) =
                        self.inferred_associated_self(type_def, adt, type_args, type_span)
                    else {
                        return ExprKind::Error;
                    };
                    return self.lower_inferred_trait_associated(
                        trait_def,
                        method,
                        function_args,
                        name,
                        name_span,
                        inferred_self,
                    );
                }
                self.warn_deprecated(function, name_span);
                self.warn_deprecated(trait_def, name_span);
                let expected = self.own_generic_count(function);
                let function_args = self.lower_expr_arguments(function, function_args, expected);
                let qualified = matches!(
                    self.hir.ty_ctxt().kind(trait_ref.self_ty),
                    seal_ty::TyKind::Param(_)
                )
                .then_some(self_ty);
                self.qualified_function(
                    function,
                    trait_def,
                    name,
                    name_span,
                    type_args,
                    function_args,
                    qualified,
                )
            }
            TraitMethodLookup::Default {
                trait_ref,
                function,
            } => {
                if self.hir.trait_impl_count(type_def, trait_ref.trait_def) > 1 {
                    let Some(definition) = self.hir.trait_definition(trait_ref.trait_def) else {
                        return ExprKind::Error;
                    };
                    let Some(method) = definition.method(name).cloned() else {
                        return ExprKind::Error;
                    };
                    let Some(inferred_self) =
                        self.inferred_associated_self(type_def, adt, type_args, type_span)
                    else {
                        return ExprKind::Error;
                    };
                    return self.lower_inferred_trait_associated(
                        trait_ref.trait_def,
                        method,
                        function_args,
                        name,
                        name_span,
                        inferred_self,
                    );
                }
                let Some(trait_ref) = self.instantiate_impl_trait_ref(trait_ref, self_ty) else {
                    self.report_unmatched_impl(trait_ref, name, name_span);
                    return ExprKind::Error;
                };
                let Some(definition) = self.hir.trait_definition(trait_ref.trait_def) else {
                    return ExprKind::Error;
                };
                let Some(method) = definition.method(name) else {
                    return ExprKind::Error;
                };
                if method.receiver.is_some() {
                    self.error(
                        codes::E2019,
                        name_span,
                        format!(
                            "`{}` is a method, not an associated function",
                            self.interner.resolve(name)
                        ),
                    )
                    .help("call it on a value, as in `value.name()`")
                    .emit();
                    return ExprKind::Error;
                }
                if !self.require_visible(trait_ref.trait_def, name_span) {
                    return ExprKind::Error;
                }
                self.warn_deprecated(trait_ref.trait_def, name_span);
                self.warn_deprecated(function, name_span);
                let expected = self.own_generic_count(function);
                let function_args = self.lower_expr_arguments(function, function_args, expected);
                ExprKind::Path {
                    res: crate::Res::TraitFunction {
                        function,
                        trait_ref,
                    },
                    args: None,
                    function_args,
                }
            }
            TraitMethodLookup::Ambiguous(traits) => {
                let traits = traits
                    .iter()
                    .map(|definition| {
                        format!(
                            "`{}`",
                            self.interner
                                .resolve(self.hir.definitions().name(*definition))
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                self.error(
                    codes::E2028,
                    name_span,
                    format!(
                        "`{}` is declared by more than one trait implemented for `{}`",
                        self.interner.resolve(name),
                        self.interner.resolve(type_name)
                    ),
                )
                .help(format!(
                    "the traits are {traits}; rename the method in one of them"
                ))
                .emit();
                ExprKind::Error
            }
            // Only one trait declares the name, so the constant table decides
            // whether this read names a constant instead of a function.
            TraitMethodLookup::Missing => match constants {
                TraitConstLookup::Found {
                    trait_def,
                    trait_ref,
                    constant,
                } => {
                    self.warn_deprecated(constant, name_span);
                    self.warn_deprecated(trait_def, name_span);
                    if !self.require_visible(trait_def, name_span) {
                        return ExprKind::Error;
                    }
                    // The implementation is written over the type's own
                    // parameters, so the written arguments replace them here.
                    // Without this substitution a read of `Pair::<i32>::SIZE`
                    // would carry an empty argument list into monomorphization.
                    let Some(trait_ref) = self.instantiate_impl_trait_ref(trait_ref, self_ty)
                    else {
                        self.report_unmatched_impl(trait_ref, name, name_span);
                        return ExprKind::Error;
                    };
                    ExprKind::Path {
                        res: crate::Res::AssocConst {
                            constant,
                            self_ty,
                            trait_ref: Some(trait_ref),
                        },
                        args: None,
                        function_args: None,
                    }
                }
                TraitConstLookup::Default {
                    trait_ref,
                    constant,
                } => {
                    self.warn_deprecated(constant, name_span);
                    self.warn_deprecated(trait_ref.trait_def, name_span);
                    let Some(trait_ref) = self.instantiate_impl_trait_ref(trait_ref, self_ty)
                    else {
                        self.report_unmatched_impl(trait_ref, name, name_span);
                        return ExprKind::Error;
                    };
                    ExprKind::Path {
                        res: crate::Res::AssocConst {
                            constant,
                            self_ty,
                            trait_ref: Some(trait_ref),
                        },
                        args: None,
                        function_args: None,
                    }
                }
                TraitConstLookup::Ambiguous(traits) => {
                    self.report_ambiguous_value(&traits, name, type_name, name_span);
                    ExprKind::Error
                }
                TraitConstLookup::Missing => {
                    self.error(
                        codes::E2018,
                        name_span,
                        format!(
                            "the type `{}` has no associated constant or function `{}`",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name)
                        ),
                    )
                    .help(
                        "declare it in an `impl` block for the type, or in a trait the type implements",
                    )
                    .emit();
                    ExprKind::Error
                }
            },
        }
    }

    /// Reports a value name several implemented traits declare.
    fn report_ambiguous_value(
        &mut self,
        traits: &[DefId],
        name: Symbol,
        type_name: Symbol,
        name_span: Span,
    ) {
        let traits = traits
            .iter()
            .map(|definition| {
                format!(
                    "`{}`",
                    self.interner
                        .resolve(self.hir.definitions().name(*definition))
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        self.error(
            codes::E2028,
            name_span,
            format!(
                "`{}` is declared by more than one trait implemented for `{}`",
                self.interner.resolve(name),
                self.interner.resolve(type_name)
            ),
        )
        .help(format!(
            "the traits are {traits}; name one explicitly with `<Type as Trait>::{}`",
            self.interner.resolve(name)
        ))
        .emit();
    }

    /// Lowers `<Type as Trait>::name` for a constant, function, or method.
    ///
    /// The written trait decides the member, so the name cannot be ambiguous: it
    /// is looked up in that trait only. A function stays symbolic through
    /// [`crate::Res::TraitFunction`], exactly like `Type::name` through an
    /// implemented trait, and a constant keeps the qualifier type so the value
    /// can be selected once the implementation is known. A method in call
    /// position becomes an ordinary method call with the trait fixed, so the
    /// first argument is the receiver and no implicit autoref is applied.
    fn lower_trait_qualified_member(&mut self, member: QualifiedMember<'_>) -> ExprKind {
        let QualifiedMember {
            self_ty,
            trait_path,
            name,
            name_span,
            member_args,
            call_args,
            call_span,
        } = member;
        let self_ty = self.lower_type(self_ty);
        let Some(lowered) = self.lower_bound_trait_path(trait_path, Some(self_ty)) else {
            return ExprKind::Error;
        };
        let trait_ref = seal_ty::TraitRef::new(lowered.trait_def, self_ty, lowered.args)
            .with_bindings(lowered.bindings)
            .with_regions(lowered.regions);
        let display = self.interner.resolve(name);
        if let Some(constant) = self.hir.trait_const(lowered.trait_def, name) {
            if !self.require_visible(lowered.trait_def, name_span) {
                return ExprKind::Error;
            }
            self.warn_deprecated(constant, name_span);
            if member_args.is_some() {
                let _ = self.lower_expr_arguments(constant, member_args, 0);
            }
            let constant = ExprKind::Path {
                res: crate::Res::AssocConst {
                    constant,
                    self_ty,
                    trait_ref: Some(trait_ref),
                },
                args: None,
                function_args: None,
            };
            return self.lower_qualified_call_result(constant, call_args, call_span);
        }
        let Some(method) = self
            .hir
            .trait_definition(lowered.trait_def)
            .and_then(|definition| definition.method(name).cloned())
        else {
            let trait_name = self
                .interner
                .resolve(self.hir.definitions().name(lowered.trait_def));
            self.error(
                codes::E2018,
                name_span,
                format!(
                    "the trait `{trait_name}` has no associated constant or function `{display}`"
                ),
            )
            .help("declare it in the trait, or check the spelling")
            .emit();
            return ExprKind::Error;
        };
        if !self.require_visible(lowered.trait_def, name_span) {
            return ExprKind::Error;
        }
        self.warn_deprecated(method.def, name_span);

        if method.receiver.is_some() {
            let Some(args) = call_args else {
                self.error(
                    codes::E2019,
                    name_span,
                    format!("`{display}` is a method, not an associated function"),
                )
                .help(format!("call it on a value, as in `value.{display}()`"))
                .emit();
                return ExprKind::Error;
            };
            let Some((receiver, args)) = args.split_first() else {
                self.error(
                    codes::E3008,
                    call_span,
                    format!("the method `{display}` requires a receiver argument"),
                )
                .help(format!(
                    "pass the receiver as the first argument, as in `<Type as Trait>::{display}(value)`"
                ))
                .emit();
                return ExprKind::Error;
            };
            let generic_args = self.lower_method_arguments(member_args);
            return ExprKind::MethodCall {
                receiver: self.lower_expr(*receiver),
                name,
                name_span,
                generic_args,
                args: args.iter().map(|arg| self.lower_expr(*arg)).collect(),
                trait_ref: Some(trait_ref),
            };
        }

        let expected = method.generics.params.len();
        let function_args = self.lower_expr_arguments(method.def, member_args, expected);
        let function = ExprKind::Path {
            res: crate::Res::TraitFunction {
                function: method.def,
                trait_ref,
            },
            args: None,
            function_args,
        };
        self.lower_qualified_call_result(function, call_args, call_span)
    }

    /// Wraps an associated value in a call when the qualified form was written
    /// in call position.
    ///
    /// Type checking rejects a call whose callee is not callable, so lowering
    /// keeps the ordinary `Call` node and leaves that diagnostic to the phase
    /// that knows the callee's type.
    fn lower_qualified_call_result(
        &mut self,
        value: ExprKind,
        call_args: Option<&[AstExprId]>,
        call_span: Span,
    ) -> ExprKind {
        let Some(call_args) = call_args else {
            return value;
        };
        let callee = self.push_expr(Expr {
            kind: value,
            span: call_span,
        });
        ExprKind::Call {
            callee,
            args: call_args.iter().map(|arg| self.lower_expr(*arg)).collect(),
        }
    }

    /// Lowers `Primitive::name(...)` for a built-in scalar, `str`, or a C
    /// scalar alias.
    ///
    /// A primitive has no nominal definition, so the trait implementation is
    /// selected by the canonical `TyId` that the primitive name denotes. The
    /// call stays symbolic: type checking records the trait method, and
    /// monomorphization selects the concrete impl function for that `TyId`.
    fn lower_primitive_associated(
        &mut self,
        primitive: PrimitiveType,
        type_span: Span,
        type_args: Option<&seal_ast::GenericArgs>,
        function_args: Option<&seal_ast::GenericArgs>,
        name: Symbol,
        name_span: Span,
    ) -> ExprKind {
        let type_text = primitive.as_str();
        // A primitive has no generic parameters of its own. Lower the written
        // arguments so their types are checked, then report the arity error.
        if let Some(args) = type_args {
            let owner = self.expression_owner();
            let _ = self.lower_expr_arguments(owner, Some(args), 0);
        }

        let c_abi = self.hir.ty_ctxt().c_abi();
        let self_ty = self
            .hir
            .ty_ctxt_mut()
            .intern(primitive_kind(primitive, c_abi));
        // An inherent member is declared for the primitive itself, so it wins
        // over any implementation a trait supplies, exactly as it does for a
        // declared type.
        if let Some(&member) = self.hir.primitive_members(self_ty, name).first() {
            return match self.hir.definitions().kind(member) {
                seal_def::DefKind::AssocConst => ExprKind::Path {
                    res: crate::Res::AssocConst {
                        constant: member,
                        self_ty,
                        trait_ref: None,
                    },
                    args: None,
                    function_args: None,
                },
                _ => {
                    if self.hir.receiver(member).is_some() {
                        self.error(
                            codes::E2019,
                            name_span,
                            format!(
                                "`{}` is a method, not an associated function",
                                self.interner.resolve(name)
                            ),
                        )
                        .help(format!(
                            "call it on a value, as in `value.{}()`",
                            self.interner.resolve(name)
                        ))
                        .emit();
                        return ExprKind::Error;
                    }
                    let expected = self
                        .hir
                        .generics(member)
                        .map_or(0, |generics| generics.params.len());
                    let function_args = self.lower_expr_arguments(member, function_args, expected);
                    ExprKind::Path {
                        res: crate::Res::Function(member),
                        args: None,
                        function_args,
                    }
                }
            };
        }
        let mut candidates: Vec<(seal_ty::TraitRef, seal_ty::TraitMethodDef)> = Vec::new();
        for implementation in self.hir.ty_ctxt().trait_impls_matching(self_ty) {
            let Some(trait_ref) = self.instantiate_primitive_trait_ref(&implementation, self_ty)
            else {
                continue;
            };
            let Some(definition) = self.hir.trait_definition(trait_ref.trait_def) else {
                continue;
            };
            let Some(method) = definition.method(name).cloned() else {
                continue;
            };
            // An impl supplies the method, or the trait declaration supplies a
            // default body. A required method with no impl is not a candidate.
            if implementation.method(name).is_none() && !method.has_body {
                continue;
            }
            candidates.push((trait_ref, method));
        }

        match candidates.len() {
            0 => {
                if let Some(constant) =
                    self.lower_primitive_const(primitive, self_ty, name, name_span)
                {
                    return constant;
                }
                self.error(
                    codes::E2018,
                    type_span,
                    format!(
                        "the type `{type_text}` has no associated function or constant `{}`",
                        self.interner.resolve(name)
                    ),
                )
                .help("implement it in a trait for the primitive, or check the name")
                .emit();
                ExprKind::Error
            }
            1 => {
                let (trait_ref, method) = candidates
                    .pop()
                    .expect("one primitive candidate was collected");
                if method.receiver.is_some() {
                    self.error(
                        codes::E2019,
                        name_span,
                        format!(
                            "`{}` is a method, not an associated function",
                            self.interner.resolve(name)
                        ),
                    )
                    .help(format!(
                        "call it on a value, as in `value.{}()`",
                        self.interner.resolve(name)
                    ))
                    .emit();
                    return ExprKind::Error;
                }
                if !self.require_visible(trait_ref.trait_def, name_span) {
                    return ExprKind::Error;
                }
                self.warn_deprecated(trait_ref.trait_def, name_span);
                self.warn_deprecated(method.def, name_span);
                let expected = method.generics.params.len();
                let function_args = self.lower_expr_arguments(method.def, function_args, expected);
                ExprKind::Path {
                    res: crate::Res::TraitFunction {
                        function: method.def,
                        trait_ref,
                    },
                    args: None,
                    function_args,
                }
            }
            _ => {
                let mut trait_defs: Vec<seal_def::DefId> = Vec::new();
                for (trait_ref, _) in &candidates {
                    if !trait_defs.contains(&trait_ref.trait_def) {
                        trait_defs.push(trait_ref.trait_def);
                    }
                }
                if trait_defs.len() > 1 {
                    let traits = trait_defs
                        .iter()
                        .map(|trait_def| {
                            format!(
                                "`{}`",
                                self.interner
                                    .resolve(self.hir.definitions().name(*trait_def))
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.error(
                        codes::E2028,
                        name_span,
                        format!(
                            "`{}` is declared by more than one trait implemented for `{type_text}`",
                            self.interner.resolve(name)
                        ),
                    )
                    .help(format!(
                        "the traits are {traits}; rename the method in one of them"
                    ))
                    .emit();
                    return ExprKind::Error;
                }
                let (trait_ref, method) = &candidates[0];
                if method.receiver.is_some() {
                    self.error(
                        codes::E2019,
                        name_span,
                        format!(
                            "`{}` is a method, not an associated function",
                            self.interner.resolve(name)
                        ),
                    )
                    .help(format!(
                        "call it on a value, as in `value.{}()`",
                        self.interner.resolve(name)
                    ))
                    .emit();
                    return ExprKind::Error;
                }
                if !self.require_visible(trait_ref.trait_def, name_span) {
                    return ExprKind::Error;
                }
                self.warn_deprecated(trait_ref.trait_def, name_span);
                self.warn_deprecated(method.def, name_span);
                let expected = method.generics.params.len();
                let function_args = self.lower_expr_arguments(method.def, function_args, expected);
                ExprKind::Path {
                    res: crate::Res::InferredTraitFunction {
                        function: method.def,
                        self_ty,
                    },
                    args: None,
                    function_args,
                }
            }
        }
    }

    /// Lowers `Primitive::NAME` to the constant an implemented trait supplies.
    ///
    /// A primitive owns no declaration, so the constant comes from a trait
    /// implementation written for that primitive or from a blanket
    /// implementation. Returns `None` when no implemented trait declares the
    /// name, leaving the caller to report the missing member.
    fn lower_primitive_const(
        &mut self,
        primitive: PrimitiveType,
        self_ty: seal_ty::TyId,
        name: Symbol,
        name_span: Span,
    ) -> Option<ExprKind> {
        let type_text = primitive.as_str();
        let (trait_ref, constant) = match self.hir.primitive_const_of(self_ty, name) {
            TraitConstLookup::Missing => return None,
            TraitConstLookup::Ambiguous(traits) => {
                let names = traits
                    .iter()
                    .map(|trait_def| {
                        format!(
                            "`{}`",
                            self.interner
                                .resolve(self.hir.definitions().name(*trait_def))
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                self.error(
                    codes::E2028,
                    name_span,
                    format!(
                        "`{}` is declared by more than one trait implemented for `{type_text}`",
                        self.interner.resolve(name)
                    ),
                )
                .help(format!("the traits are {names}"))
                .emit();
                return Some(ExprKind::Error);
            }
            TraitConstLookup::Found {
                trait_def,
                trait_ref,
                constant,
            } => {
                if !self.require_visible(trait_def, name_span) {
                    return Some(ExprKind::Error);
                }
                self.warn_deprecated(trait_def, name_span);
                self.warn_deprecated(constant, name_span);
                (trait_ref, constant)
            }
            TraitConstLookup::Default {
                trait_ref,
                constant,
            } => (trait_ref, constant),
        };
        let Some(trait_ref) = self.instantiate_impl_trait_ref(trait_ref, self_ty) else {
            self.report_unmatched_impl(trait_ref, name, name_span);
            return Some(ExprKind::Error);
        };
        Some(ExprKind::Path {
            res: crate::Res::AssocConst {
                constant,
                self_ty,
                trait_ref: Some(trait_ref),
            },
            args: None,
            function_args: None,
        })
    }

    /// Instantiates one trait impl selected for a primitive self type.
    ///
    /// The impl's self type is matched against the canonical primitive type,
    /// binding every impl parameter that occurs there. A parameter that the
    /// self type does not determine cannot be recovered from `Primitive::name`,
    /// so that impl is not a candidate.
    fn instantiate_primitive_trait_ref(
        &self,
        implementation: &seal_ty::TraitImplDef,
        self_ty: seal_ty::TyId,
    ) -> Option<seal_ty::TraitRef> {
        let tcx = self.hir.ty_ctxt();
        let mut matched = FxHashMap::default();
        if !seal_ty::match_template(tcx, implementation.trait_ref.self_ty, self_ty, &mut matched) {
            return None;
        }
        let mut impl_arguments = Vec::with_capacity(implementation.generics.params.len());
        for parameter in &implementation.generics.params {
            let argument = match parameter.kind {
                seal_ty::GenericParamKind::Type(param) => {
                    seal_ty::GenericArg::Type(*matched.get(&param)?)
                }
                seal_ty::GenericParamKind::Const { param, .. } => {
                    seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(param))
                }
            };
            impl_arguments.push(argument);
        }
        let substs = tcx.generic_substs(&impl_arguments);
        let trait_arguments: Vec<seal_ty::GenericArg> = tcx
            .substs_args(implementation.trait_ref.args)
            .into_iter()
            .map(|argument| tcx.substitute_generic_arg(argument, substs))
            .collect();
        Some(seal_ty::TraitRef::new(
            implementation.trait_ref.trait_def,
            self_ty,
            tcx.generic_substs(&trait_arguments),
        ))
    }

    /// Lowers `Self::name` inside a trait body.
    ///
    /// Both a constant and an associated function stay symbolic: `Self` is the
    /// trait's implicit parameter, so the value and the override are selected per
    /// implementation. Returns `None` outside a trait body, where `Self` names a
    /// concrete type and the ordinary qualified path applies.
    fn lower_trait_self_member(
        &mut self,
        function_args: Option<&seal_ast::GenericArgs>,
        name: Symbol,
        name_span: Span,
    ) -> Option<ExprKind> {
        let function = self.function?;
        let trait_def = self.hir.definitions().get(function).parent?;
        if self.hir.definitions().kind(trait_def) != seal_def::DefKind::Trait
            || self.self_ty.is_some()
        {
            return None;
        }
        let generics = self.hir.generics(trait_def)?;
        let self_param = generics
            .params
            .iter()
            .find(|parameter| parameter.is_self)?
            .ty_param()?;
        let tcx = self.hir.ty_ctxt();
        let self_ty = tcx.param_ty(self_param);
        let trait_arguments: Vec<seal_ty::GenericArg> = generics
            .params
            .iter()
            .filter(|parameter| !parameter.is_self)
            .map(|parameter| match parameter.kind {
                seal_ty::GenericParamKind::Type(param) => {
                    seal_ty::GenericArg::Type(tcx.param_ty(param))
                }
                seal_ty::GenericParamKind::Const { param, .. } => {
                    seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(param))
                }
            })
            .collect();
        let trait_ref =
            seal_ty::TraitRef::new(trait_def, self_ty, tcx.generic_substs(&trait_arguments));
        Some(self.lower_trait_member(trait_ref, function_args, name, name_span))
    }

    /// Lowers `Self::name` against one trait reference.
    ///
    /// The trait reference carries the symbolic or concrete self type the
    /// member is selected for. A missing member keeps `E2018` and a receiver
    /// keeps `E2019`.
    fn lower_trait_member(
        &mut self,
        trait_ref: seal_ty::TraitRef,
        function_args: Option<&seal_ast::GenericArgs>,
        name: Symbol,
        name_span: Span,
    ) -> ExprKind {
        let trait_def = trait_ref.trait_def;
        // A constant and an associated function share the value namespace, so
        // the constant is tried first and any function is the other member.
        if let Some(constant) = self.hir.trait_const(trait_def, name) {
            self.warn_deprecated(constant, name_span);
            return ExprKind::Path {
                res: crate::Res::AssocConst {
                    constant,
                    self_ty: trait_ref.self_ty,
                    trait_ref: Some(trait_ref),
                },
                args: None,
                function_args: None,
            };
        }
        let Some(method) = self
            .hir
            .trait_definition(trait_def)
            .and_then(|definition| definition.method(name).cloned())
        else {
            let trait_name = self
                .interner
                .resolve(self.hir.definitions().name(trait_def));
            self.error(
                codes::E2018,
                name_span,
                format!(
                    "the trait `{trait_name}` has no associated constant or function `{}`",
                    self.interner.resolve(name)
                ),
            )
            .help("declare it in the trait, or check the spelling")
            .emit();
            return ExprKind::Error;
        };
        if method.receiver.is_some() {
            self.error(
                codes::E2019,
                name_span,
                format!(
                    "`{}` is a method, not an associated function",
                    self.interner.resolve(name)
                ),
            )
            .help(format!(
                "call it on a value, as in `value.{}()`",
                self.interner.resolve(name)
            ))
            .emit();
            return ExprKind::Error;
        }
        let expected = method.generics.params.len();
        let function_args = self.lower_expr_arguments(method.def, function_args, expected);
        ExprKind::Path {
            res: crate::Res::TraitFunction {
                function: method.def,
                trait_ref,
            },
            args: None,
            function_args,
        }
    }

    /// Instantiates an impl's trait reference with the type arguments written
    /// before an associated function.
    fn instantiate_impl_trait_ref(
        &self,
        trait_ref: seal_ty::TraitRef,
        self_ty: seal_ty::TyId,
    ) -> Option<seal_ty::TraitRef> {
        let tcx = self.hir.ty_ctxt();
        let mut unifier = seal_ty::TemplateUnifier::new(tcx);
        // The implementation's self type is written over its own parameters, so
        // unifying it with the type the read names yields the arguments that
        // make the member observable for that type. A blanket implementation
        // (`impl<T> Trait for T`) is the case where the self type is a bare
        // parameter, and the same step binds it to the named type.
        if !unifier.unify(trait_ref.self_ty, self_ty) {
            return None;
        }
        let matched = unifier.into_match();
        let implementation = self
            .hir
            .trait_impls()
            .into_iter()
            .find(|implementation| implementation.trait_ref == trait_ref)?;
        let impl_arguments: Vec<seal_ty::GenericArg> = implementation
            .generics
            .params
            .iter()
            .map(|parameter| match parameter.kind {
                seal_ty::GenericParamKind::Type(param) => seal_ty::GenericArg::Type(
                    matched
                        .left()
                        .get(&param)
                        .copied()
                        .unwrap_or_else(|| tcx.param_ty(param)),
                ),
                seal_ty::GenericParamKind::Const { param, .. } => seal_ty::GenericArg::Const(
                    matched
                        .left_consts()
                        .get(&param)
                        .copied()
                        .unwrap_or(seal_ty::ConstArg::Param(param)),
                ),
            })
            .collect();
        let substs = tcx.generic_substs(&impl_arguments);
        let trait_arguments: Vec<seal_ty::GenericArg> = tcx
            .substs_args(trait_ref.args)
            .into_iter()
            .map(|argument| tcx.substitute_generic_arg(argument, substs))
            .collect();
        Some(seal_ty::TraitRef::new(
            trait_ref.trait_def,
            tcx.substitute(trait_ref.self_ty, substs),
            tcx.generic_substs(&trait_arguments),
        ))
    }

    /// Reports a read whose written type arguments do not match the impl header.
    fn report_unmatched_impl(
        &mut self,
        trait_ref: seal_ty::TraitRef,
        name: Symbol,
        name_span: Span,
    ) {
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(trait_ref.trait_def));
        self.error(
            codes::E2018,
            name_span,
            format!(
                "no implementation of `{trait_name}` matches the supplied type arguments for `{}`",
                self.interner.resolve(name)
            ),
        )
        .help("use type arguments that match the impl self type")
        .emit();
    }

    /// Lowers `Enum::Variant(value, ...)` when the qualified name is a variant.
    ///
    /// Parsing keeps every qualified call in the same `Call` node, because the
    /// parser cannot know whether `Type::name` is a variant or an associated
    /// function. Resolution decides here: when `name` is a variant, the call
    /// becomes a positional variant value; otherwise it falls through to the
    /// ordinary function-call path.
    fn lower_variant_call(&mut self, callee: AstExprId, args: &[AstExprId]) -> Option<ExprKind> {
        match self.ast.expr(callee).kind.clone() {
            AstExprKind::Path {
                name,
                name_span,
                ctx,
                args: type_args,
            } => {
                if self.local_defined(name, ctx) {
                    return None;
                }
                let Some(ValueRes::Variant { adt, variant, def }) =
                    self.value_res(name, name_span, ctx)
                else {
                    return None;
                };
                self.warn_deprecated(adt, name_span);
                self.warn_deprecated(def, name_span);
                if let Some(type_args) = type_args {
                    let variant_name = self.interner.resolve(name);
                    self.error(
                        codes::E2109,
                        type_args.span,
                        format!("the variant `{variant_name}` cannot take type arguments here"),
                    )
                    .help(
                        "annotate the binding instead, or use the qualified `Option::<T>::Variant(...)` form",
                    )
                    .emit();
                    for arg in args {
                        self.lower_expr(*arg);
                    }
                    return Some(ExprKind::Error);
                }
                let variant_def = self
                    .variant_definition_at(adt, variant)
                    .expect("a resolved variant belongs to its enum");
                let path = self.interner.resolve(name).to_owned();
                Some(self.lower_variant_arguments(
                    adt,
                    variant,
                    &variant_def,
                    &path,
                    args,
                    name_span,
                    None,
                    None,
                ))
            }
            AstExprKind::PathQualified {
                type_name,
                type_span,
                type_args,
                name,
                name_span,
                ctx,
            } => {
                let nominal = if type_name == self.self_symbol {
                    if let Some(self_args) = type_args.as_ref() {
                        self.reject_self_type_arguments(self_args);
                        for arg in args {
                            self.lower_expr(*arg);
                        }
                        return Some(ExprKind::Error);
                    }
                    self.concrete_self_nominal_silent()?
                } else {
                    let definition = self.with_resolve_site(self.resolve_site(ctx), |this| {
                        this.type_def(type_name, type_span, ctx)
                    })?;
                    if self.hir.definitions().kind(definition) == seal_def::DefKind::TypeAlias {
                        self.warn_deprecated(definition, type_span);
                    }
                    self.nominal_type_for_path(
                        definition,
                        type_args.as_ref(),
                        type_span,
                        type_span,
                    )?
                };
                let definition = nominal.definition;
                let adt = self.hir.adt(definition)?;
                let adt_def = self.hir.ty_ctxt().adt(adt);
                if !adt_def.is_enum() {
                    return None;
                }
                let variant = self.hir.variant(definition, name)?;
                let variant_def = adt_def.variant(variant)?.clone();
                let enum_name = self.interner.resolve(type_name).to_owned();
                let variant_name = self.interner.resolve(name).to_owned();
                let path = format!("{enum_name}::{variant_name}");
                Some(self.lower_variant_arguments(
                    definition,
                    variant,
                    &variant_def,
                    &path,
                    args,
                    name_span,
                    nominal.args,
                    nominal.regions,
                ))
            }
            AstExprKind::PathMulti {
                root,
                root_span,
                segments,
                ..
            } => {
                // A multi-segment call may start at a type (`Layout::new`).
                // Only a module root can name a variant re-export; anything
                // else keeps the ordinary qualified-path resolution.
                let ctx = segments
                    .last()
                    .map_or(seal_symbol::SyntaxContextId::ROOT, |segment| segment.ctx);
                let site = self.resolve_site(ctx);
                if self.interner.resolve(root) != "root"
                    && self
                        .with_resolve_site(site, |this| this.module_named(root, root_span, ctx))
                        .is_none()
                {
                    return None;
                }
                if let Some(member) = self.with_resolve_site(site, |this| {
                    this.resolve_multi_type_member(root, root_span, &segments, ctx)
                }) {
                    let variant = self.hir.variant(member.definition, member.member_name)?;
                    let adt = self
                        .hir
                        .adt(member.definition)
                        .expect("every enum definition reserves an aggregate");
                    let variant_def = self
                        .hir
                        .ty_ctxt()
                        .variant(adt, variant)
                        .expect("a registered variant belongs to its enum")
                        .clone();
                    let path = format!(
                        "{}::{}",
                        self.interner.resolve(member.type_name),
                        self.interner.resolve(member.member_name)
                    );
                    return Some(self.lower_variant_arguments(
                        member.definition,
                        variant,
                        &variant_def,
                        &path,
                        args,
                        member.member_span,
                        member.type_args,
                        member.regions,
                    ));
                }
                let Some((module, Some(last))) =
                    self.resolve_module_path(root, root_span, &segments, ctx)
                else {
                    return Some(ExprKind::Error);
                };
                self.hir.variant_export(module, last.name)?;
                let Some((adt, variant, variant_def)) =
                    self.module_variant(module, last.name, last.name_span)
                else {
                    return Some(ExprKind::Error);
                };
                if let Some(type_args) = last.args.as_ref() {
                    let variant_name = self.interner.resolve(last.name);
                    self.error(
                        codes::E2109,
                        type_args.span,
                        format!("the variant `{variant_name}` cannot take type arguments here"),
                    )
                    .help(
                        "annotate the binding instead, or use the qualified `Option::<T>::Variant(...)` form",
                    )
                    .emit();
                    for arg in args {
                        self.lower_expr(*arg);
                    }
                    return Some(ExprKind::Error);
                }
                let enum_name = self.interner.resolve(self.hir.definitions().get(adt).name);
                let variant_name = self.interner.resolve(last.name);
                let path = format!("{enum_name}::{variant_name}");
                Some(self.lower_variant_arguments(
                    adt,
                    variant,
                    &variant_def,
                    &path,
                    args,
                    last.name_span,
                    None,
                    None,
                ))
            }
            _ => None,
        }
    }

    /// Lowers a bare variant path used as a value instead of a call.
    ///
    /// A local binding with the same name wins, so the ordinary path lowering
    /// still handles shadowing. Only an imported or prelude variant reaches the
    /// construction branch.
    fn lower_bare_variant_path(
        &mut self,
        name: Symbol,
        name_span: Span,
        ctx: seal_symbol::SyntaxContextId,
        type_args: Option<&seal_ast::GenericArgs>,
    ) -> Option<ExprKind> {
        if self.scopes.lookup(name).is_some() {
            return None;
        }
        let ValueRes::Variant { adt, variant, def } = self.value_res(name, name_span, ctx)? else {
            return None;
        };
        self.warn_deprecated(adt, name_span);
        self.warn_deprecated(def, name_span);
        if let Some(type_args) = type_args {
            let variant_name = self.interner.resolve(name);
            self.error(
                codes::E2109,
                type_args.span,
                format!("the variant `{variant_name}` cannot take type arguments here"),
            )
            .help("annotate the binding instead, or use the qualified `Option::<T>::Variant` form")
            .emit();
            for argument in &type_args.args {
                if let seal_ast::GenericArg::Type(ty) = argument {
                    let _ = self.lower_type_inner(*ty, false, false);
                }
            }
            return Some(ExprKind::Error);
        }
        let variant_def = self
            .variant_definition_at(adt, variant)
            .expect("a resolved variant belongs to its enum");
        if !variant_def.is_unit() {
            let variant_name = self.interner.resolve(name);
            let help = if variant_def.is_tuple() {
                format!("call it with `{variant_name}(...)`")
            } else {
                format!("construct it with `{variant_name} {{ ... }}`")
            };
            self.error(
                codes::E2106,
                name_span,
                format!("the variant `{variant_name}` has fields"),
            )
            .help(help)
            .emit();
            return Some(ExprKind::Error);
        }
        Some(ExprKind::Variant {
            adt,
            variant,
            args: None,
            regions: None,
            fields: Vec::new(),
        })
    }

    /// Validates the fields of one variant construction and builds the HIR node.
    ///
    /// Qualified and bare spellings share every check, so their diagnostics and
    /// resulting trees cannot diverge.
    #[allow(clippy::too_many_arguments)]
    fn lower_variant_arguments(
        &mut self,
        adt: DefId,
        variant: seal_ty::VariantIdx,
        variant_def: &seal_ty::VariantDef,
        path: &str,
        args: &[AstExprId],
        name_span: Span,
        type_args: Option<seal_ty::SubstsId>,
        regions: Option<seal_ty::RegionList>,
    ) -> ExprKind {
        if variant_def.is_unit() {
            let code = if args.is_empty() {
                codes::E2039
            } else {
                codes::E2033
            };
            let message = if args.is_empty() {
                format!("the unit variant `{path}` is written without parentheses")
            } else {
                format!("the unit variant `{path}` has no fields")
            };
            self.error(code, name_span, message)
                .help(format!("write `{path}`"))
                .emit();
            for arg in args {
                self.lower_expr(*arg);
            }
            return ExprKind::Error;
        }

        if !variant_def.is_tuple() {
            self.error(
                codes::E2037,
                name_span,
                format!("the variant `{path}` has named fields"),
            )
            .help(format!("construct it with `{path} {{ ... }}`"))
            .emit();
            for arg in args {
                self.lower_expr(*arg);
            }
            return ExprKind::Error;
        }

        if args.len() != variant_def.fields.len() {
            self.error(
                codes::E2038,
                name_span,
                format!(
                    "the variant `{path}` takes {} field(s), but {} were supplied",
                    variant_def.fields.len(),
                    args.len()
                ),
            )
            .help(if args.len() < variant_def.fields.len() {
                "supply the missing values"
            } else {
                "remove the extra values"
            })
            .emit();
            for arg in args {
                self.lower_expr(*arg);
            }
            return ExprKind::Error;
        }

        let fields = variant_def
            .fields
            .iter()
            .zip(args)
            .map(|(field, arg)| (field.def, self.lower_expr(*arg)))
            .collect();
        ExprKind::Variant {
            adt,
            variant,
            args: type_args,
            regions,
            fields,
        }
    }

    /// Returns the qualified nominal type for a symbolic trait call, applying
    /// declared defaults to omitted type arguments.
    fn inferred_associated_self(
        &mut self,
        type_def: DefId,
        adt: seal_ty::AdtId,
        type_args: Option<seal_ty::SubstsId>,
        type_span: Span,
    ) -> Option<seal_ty::TyId> {
        let substs = match type_args {
            Some(substs) => substs,
            None => self.complete_type_arguments(type_def, &[], None, false, type_span)?,
        };
        Some(self.hir.ty_ctxt().adt_ty_with(adt, substs))
    }

    /// Lowers an associated function of a nominal type when the trait has more
    /// than one implementation for the type.
    ///
    /// The argument types select the implementation during type checking, so
    /// the call records the trait method and the qualified type instead of one
    /// implementation fixed by declaration order.
    #[allow(clippy::too_many_arguments)]
    fn lower_inferred_trait_associated(
        &mut self,
        trait_def: DefId,
        method: seal_ty::TraitMethodDef,
        function_args: Option<&seal_ast::GenericArgs>,
        name: Symbol,
        name_span: Span,
        self_ty: seal_ty::TyId,
    ) -> ExprKind {
        if method.receiver.is_some() {
            let function_name = self.interner.resolve(name);
            self.error(
                codes::E2019,
                name_span,
                format!("`{function_name}` is a method, not an associated function"),
            )
            .help(format!(
                "call it on a value, as in `value.{function_name}()`"
            ))
            .emit();
            return ExprKind::Error;
        }
        if !self.require_visible(trait_def, name_span) {
            return ExprKind::Error;
        }
        self.warn_deprecated(trait_def, name_span);
        self.warn_deprecated(method.def, name_span);
        let expected = method.generics.params.len();
        let function_args = self.lower_expr_arguments(method.def, function_args, expected);
        ExprKind::Path {
            res: crate::Res::InferredTraitFunction {
                function: method.def,
                self_ty,
            },
            args: None,
            function_args,
        }
    }

    /// Turns a resolved associated function into a callable path.
    #[allow(clippy::too_many_arguments)]
    fn qualified_function(
        &mut self,
        function: DefId,
        visibility: DefId,
        name: Symbol,
        name_span: Span,
        args: Option<seal_ty::SubstsId>,
        function_args: Option<seal_ty::SubstsId>,
        qualified_self: Option<seal_ty::TyId>,
    ) -> ExprKind {
        if self.hir.receiver(function).is_some() {
            let function_name = self.interner.resolve(name);
            self.error(
                codes::E2019,
                name_span,
                format!("`{function_name}` is a method, not an associated function"),
            )
            .help(format!(
                "call it on a value, as in `value.{function_name}()`"
            ))
            .emit();
            return ExprKind::Error;
        }
        if !self.require_visible(visibility, name_span) {
            return ExprKind::Error;
        }

        let res = match qualified_self {
            Some(self_ty) => crate::Res::AssociatedFunction { function, self_ty },
            None => crate::Res::Function(function),
        };
        ExprKind::Path {
            res,
            args,
            function_args,
        }
    }

    /// Returns the built-in name and explicit type arguments of `callee`.
    ///
    /// A user function or binding with the same name shadows the built-in, so
    /// the caller keeps control over every intrinsic name. The returned name is
    /// owned because lowering the type arguments borrows the lowering state.
    fn builtin_path(&self, callee: AstExprId) -> Option<(String, Option<seal_ast::GenericArgs>)> {
        let AstExprKind::Path { name, args, .. } = self.ast.expr(callee).kind.clone() else {
            return None;
        };
        if self.value_exists(name) || self.scopes.lookup(name).is_some() {
            return None;
        }
        Some((self.interner.resolve(name).to_owned(), args))
    }

    /// Lowers the control-flow and introspection built-ins.
    ///
    /// Returns `None` when `callee` is not one of them, in which case the
    /// ordinary call path resolves the name.
    fn lower_control_builtin(
        &mut self,
        callee: AstExprId,
        args: &[AstExprId],
        span: Span,
    ) -> Option<ExprKind> {
        let (name, type_args) = self.builtin_path(callee)?;
        match name.as_str() {
            "panic" => Some(self.lower_panic_builtin(&type_args, args, span)),
            "exit" => Some(self.lower_exit_builtin(&type_args, args, span)),
            "assert_eq" => Some(self.lower_equality_assert(&type_args, args, span, true)),
            "assert_ne" => Some(self.lower_equality_assert(&type_args, args, span, false)),
            "type_name" => Some(self.lower_type_name_builtin(&type_args, args, span)),
            "type_of" => Some(self.lower_type_of_builtin(&type_args, args, span)),
            "size_of" => Some(self.lower_type_layout_builtin(&type_args, args, span, true)),
            "align_of" => Some(self.lower_type_layout_builtin(&type_args, args, span, false)),
            "size_of_val" => Some(self.lower_value_layout_builtin(&type_args, args, span, true)),
            "align_of_val" => Some(self.lower_value_layout_builtin(&type_args, args, span, false)),
            "needs_drop" => Some(self.lower_needs_drop_builtin(&type_args, args, span)),
            "offset_of" => Some(self.lower_offset_of_builtin(&type_args, args, span)),
            _ => None,
        }
    }

    /// Lowers `panic(message)`.
    fn lower_panic_builtin(
        &mut self,
        type_args: &Option<seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
    ) -> ExprKind {
        self.reject_type_arguments(type_args.as_ref(), "panic");
        let Some(message) =
            self.single_argument("panic", args, span, "pass the *str message to report")
        else {
            return ExprKind::Error;
        };
        ExprKind::Panic {
            message: self.lower_expr(message),
        }
    }

    /// Lowers `exit(code)`.
    fn lower_exit_builtin(
        &mut self,
        type_args: &Option<seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
    ) -> ExprKind {
        self.reject_type_arguments(type_args.as_ref(), "exit");
        let Some(code) = self.single_argument("exit", args, span, "pass the i32 process status")
        else {
            return ExprKind::Error;
        };
        ExprKind::Exit {
            code: self.lower_expr(code),
        }
    }

    /// Lowers `assert_eq(left, right[, message])` and `assert_ne`.
    fn lower_equality_assert(
        &mut self,
        type_args: &Option<seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
        equal: bool,
    ) -> ExprKind {
        let name = if equal { "assert_eq" } else { "assert_ne" };
        self.reject_type_arguments(type_args.as_ref(), name);
        let test = self.hir.package(self.current_package).cfg.test;
        let bench = self.hir.package(self.current_package).cfg.bench;
        if !test && !bench {
            self.error(
                codes::E8105,
                span,
                format!("`{name}` is available only in test and benchmark builds"),
            )
            .help("enable `cfg(test)` or `cfg(bench)`, or use a regular `if`")
            .emit();
        }
        let (lhs, rhs, message) = match args {
            [lhs, rhs] => (*lhs, *rhs, None),
            [lhs, rhs, message] => {
                let message = self.assertion_message(*message, name);
                (*lhs, *rhs, message)
            }
            _ => {
                self.error(
                    codes::E3008,
                    span,
                    format!(
                        "`{name}` takes two or three arguments, but {} were supplied",
                        args.len()
                    ),
                )
                .help(format!(
                    "write `{name}(left, right)` or `{name}(left, right, \"message\")`"
                ))
                .emit();
                for arg in args {
                    self.lower_expr(*arg);
                }
                return ExprKind::Error;
            }
        };
        ExprKind::AssertEq {
            lhs: self.lower_expr(lhs),
            rhs: self.lower_expr(rhs),
            equal,
            message,
        }
    }

    /// Lowers `type_name::<T>()`.
    fn lower_type_name_builtin(
        &mut self,
        type_args: &Option<seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
    ) -> ExprKind {
        if let Some(ty) = self.introspection_type("type_name", type_args.as_ref(), args, span) {
            ExprKind::TypeName { ty }
        } else {
            ExprKind::Error
        }
    }

    /// Lowers `type_of(value)`.
    fn lower_type_of_builtin(
        &mut self,
        type_args: &Option<seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
    ) -> ExprKind {
        self.reject_type_arguments(type_args.as_ref(), "type_of");
        let Some(operand) = self.single_argument(
            "type_of",
            args,
            span,
            "pass the value whose static type is reported",
        ) else {
            return ExprKind::Error;
        };
        ExprKind::TypeOf {
            operand: self.lower_expr(operand),
        }
    }

    /// Lowers `size_of::<T>()` or `align_of::<T>()`.
    fn lower_type_layout_builtin(
        &mut self,
        type_args: &Option<seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
        size: bool,
    ) -> ExprKind {
        let name = if size { "size_of" } else { "align_of" };
        let Some(ty) = self.introspection_type(name, type_args.as_ref(), args, span) else {
            return ExprKind::Error;
        };
        if size {
            ExprKind::SizeOf { ty }
        } else {
            ExprKind::AlignOf { ty }
        }
    }

    /// Lowers `size_of_val(value)` or `align_of_val(value)`.
    fn lower_value_layout_builtin(
        &mut self,
        type_args: &Option<seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
        size: bool,
    ) -> ExprKind {
        let name = if size { "size_of_val" } else { "align_of_val" };
        self.reject_type_arguments(type_args.as_ref(), name);
        let Some(operand) = self.single_argument(
            name,
            args,
            span,
            "pass a reference or raw pointer to the value",
        ) else {
            return ExprKind::Error;
        };
        let operand = self.lower_expr(operand);
        if size {
            ExprKind::SizeOfVal { operand }
        } else {
            ExprKind::AlignOfVal { operand }
        }
    }

    /// Lowers `needs_drop::<T>()`.
    fn lower_needs_drop_builtin(
        &mut self,
        type_args: &Option<seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
    ) -> ExprKind {
        if let Some(ty) = self.introspection_type("needs_drop", type_args.as_ref(), args, span) {
            ExprKind::NeedsDrop { ty }
        } else {
            ExprKind::Error
        }
    }

    /// Lowers `offset_of::<T>(field.path)`.
    ///
    /// The value argument is a field path, not an expression: it names fields
    /// of the queried type and is resolved entirely by type checking. Array
    /// indices and value expressions are rejected because they have no
    /// compile-time field path.
    fn lower_offset_of_builtin(
        &mut self,
        type_args: &Option<seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
    ) -> ExprKind {
        let Some(ty) = self.single_type_argument(type_args.as_ref(), span) else {
            return ExprKind::Error;
        };
        let Some(selector) = (match args {
            [selector] => Some(*selector),
            _ => {
                self.error(
                    codes::E3008,
                    span,
                    format!(
                        "`offset_of` takes exactly one field path, but {} were supplied",
                        args.len()
                    ),
                )
                .help("name one field, as in `offset_of::<Point>(x)`")
                .emit();
                None
            }
        }) else {
            return ExprKind::Error;
        };
        let Some(path) = self.offset_selector(selector) else {
            return ExprKind::Error;
        };
        ExprKind::OffsetOf { ty, path }
    }

    /// Reads one field path from the selector expression of `offset_of`.
    ///
    /// The path is syntactic: `inner.value` and `pair.0` are accepted, while an
    /// array index, a call, or another computed expression is rejected. A bare
    /// integer names a tuple element, so `offset_of::<(u8, u16)>(1)` works.
    fn offset_selector(&mut self, selector: AstExprId) -> Option<Vec<OffsetSelector>> {
        let mut path = Vec::new();
        let mut current = selector;
        loop {
            let expr = self.ast.expr(current);
            let span = expr.span;
            match expr.kind.clone() {
                AstExprKind::Paren(inner) => current = inner,
                AstExprKind::Field {
                    base,
                    name,
                    name_span,
                } => {
                    path.push(OffsetSelector::Named {
                        name,
                        span: name_span,
                    });
                    current = base;
                }
                AstExprKind::TupleField {
                    base,
                    index,
                    index_span,
                } => {
                    path.push(OffsetSelector::Tuple {
                        index: index as usize,
                        span: index_span,
                    });
                    current = base;
                }
                AstExprKind::Path {
                    name,
                    name_span,
                    ctx: _,
                    args: None,
                } => {
                    path.push(OffsetSelector::Named {
                        name,
                        span: name_span,
                    });
                    break;
                }
                AstExprKind::Path { args: Some(_), .. } => {
                    self.invalid_offset_selector(
                        span,
                        "a field name in `offset_of` cannot have type arguments",
                    );
                    return None;
                }
                AstExprKind::Lit(seal_ast::Literal::Int {
                    value,
                    suffix: None,
                    ..
                }) => {
                    let Ok(index) = usize::try_from(value) else {
                        self.error(
                            codes::E3036,
                            span,
                            "the tuple index does not fit the target address space",
                        )
                        .help("use a smaller tuple index")
                        .emit();
                        return None;
                    };
                    path.push(OffsetSelector::Tuple { index, span });
                    break;
                }
                AstExprKind::Lit(seal_ast::Literal::Int { .. }) => {
                    self.invalid_offset_selector(
                        span,
                        "a tuple index in `offset_of` cannot have a type suffix",
                    );
                    return None;
                }
                AstExprKind::Index { .. } => {
                    self.invalid_offset_selector(
                        span,
                        "`offset_of` does not support array indices; select a named or tuple field",
                    );
                    return None;
                }
                _ => {
                    self.invalid_offset_selector(
                        span,
                        "`offset_of` expects a field path, such as `x` or `inner.value`",
                    );
                    return None;
                }
            }
        }
        path.reverse();
        Some(path)
    }

    /// Reports a selector that is not a field path.
    fn invalid_offset_selector(&mut self, span: Span, message: &str) {
        self.error(codes::E3117, span, message)
            .help("write the field path directly, as in `offset_of::<Point>(x)`")
            .emit();
    }

    /// Lowers the single type argument of an introspection built-in.
    ///
    /// Value arguments are rejected with the call-arity diagnostic, while a
    /// missing or malformed type list is reported by the generic lowering path.
    fn introspection_type(
        &mut self,
        name: &str,
        type_args: Option<&seal_ast::GenericArgs>,
        args: &[AstExprId],
        span: Span,
    ) -> Option<seal_ty::TyId> {
        let ty = self.single_type_argument(type_args, span);
        if !args.is_empty() {
            self.error(
                codes::E3008,
                span,
                format!(
                    "`{name}` takes no value arguments, but {} were supplied",
                    args.len()
                ),
            )
            .help(format!("name the type with `{name}::<T>()`"))
            .emit();
            for arg in args {
                self.lower_expr(*arg);
            }
            return None;
        }
        ty
    }

    /// Lowers the sole type argument of a built-in that takes no value
    /// arguments.
    fn single_type_argument(
        &mut self,
        type_args: Option<&seal_ast::GenericArgs>,
        span: Span,
    ) -> Option<seal_ty::TyId> {
        self.lower_type_arguments(type_args, 1, false, span)
            .and_then(|args| self.hir.ty_ctxt().type_args(args).first().copied())
    }

    /// Rejects explicit type arguments on a non-generic built-in.
    fn reject_type_arguments(&mut self, type_args: Option<&seal_ast::GenericArgs>, name: &str) {
        if let Some(type_args) = type_args {
            self.error(
                codes::E2053,
                type_args.span,
                format!("`{name}` is not generic, but type arguments were supplied"),
            )
            .help("remove the type argument list")
            .emit();
            for argument in &type_args.args {
                if let seal_ast::GenericArg::Type(ty) = argument {
                    let _ = self.lower_type_inner(*ty, false, false);
                }
            }
        }
    }

    /// Returns the sole argument of a built-in, reporting arity on failure.
    fn single_argument(
        &mut self,
        name: &str,
        args: &[AstExprId],
        span: Span,
        help: &str,
    ) -> Option<AstExprId> {
        if let [argument] = args {
            return Some(*argument);
        }
        self.error(
            codes::E3008,
            span,
            format!(
                "`{name}` takes exactly one argument, but {} were supplied",
                args.len()
            ),
        )
        .help(help)
        .emit();
        for arg in args {
            self.lower_expr(*arg);
        }
        None
    }

    /// Returns `true` when `callee` is the built-in `len` rather than a user item.
    ///
    /// A user function or binding named `len` shadows the intrinsic, so existing
    /// and future programs keep control over the name.
    fn is_len_builtin(&self, callee: AstExprId) -> bool {
        let AstExprKind::Path { name, .. } = self.ast.expr(callee).kind else {
            return false;
        };
        self.interner.resolve(name) == "len"
            && !self.value_exists(name)
            && self.scopes.lookup(name).is_none()
    }

    /// Lowers `raw_view(pointer)`.
    ///
    /// The argument is lowered exactly once. Type checking decides whether it
    /// is a raw pointer and whether its pointee has a viewable representation;
    /// on an arity error every supplied argument stays reachable for later
    /// phases, matching `owned_view`.
    fn lower_raw_view_builtin(
        &mut self,
        callee: AstExprId,
        args: &[AstExprId],
        span: Span,
    ) -> ExprKind {
        let type_args = match self.ast.expr(callee).kind.clone() {
            AstExprKind::Path { args, .. } => args,
            _ => None,
        };
        self.reject_type_arguments(type_args.as_ref(), "raw_view");
        let Some(source) = self.single_argument(
            "raw_view",
            args,
            span,
            "pass one raw pointer, as in `raw_view(pointer)`",
        ) else {
            return ExprKind::Error;
        };
        ExprKind::RawView {
            source: self.lower_expr(source),
        }
    }

    /// Returns `true` when `callee` is the built-in `raw_view`.
    ///
    /// A user function or binding named `raw_view` shadows the intrinsic,
    /// exactly like `owned_view`, `len`, and `drop`.
    fn is_raw_view_builtin(&self, callee: AstExprId) -> bool {
        let AstExprKind::Path { name, .. } = self.ast.expr(callee).kind else {
            return false;
        };
        self.interner.resolve(name) == "raw_view"
            && !self.value_exists(name)
            && self.scopes.lookup(name).is_none()
    }

    /// Lowers `owned_view(owner, source)`.
    ///
    /// Both arguments are lowered exactly once. Type checking decides whether
    /// the owner denotes storage and whether the source is a compatible raw
    /// pointer; the HIR keeps both expressions reachable on error.
    fn lower_owned_view_builtin(
        &mut self,
        callee: AstExprId,
        args: &[AstExprId],
        span: Span,
    ) -> ExprKind {
        let type_args = match self.ast.expr(callee).kind.clone() {
            AstExprKind::Path { args, .. } => args,
            _ => None,
        };
        self.reject_type_arguments(type_args.as_ref(), "owned_view");
        match args {
            [owner, source] => ExprKind::OwnedView {
                owner: self.lower_expr(*owner),
                source: self.lower_expr(*source),
            },
            _ => {
                self.error(
                    codes::E3008,
                    span,
                    format!(
                        "`owned_view` takes exactly two arguments, but {} were supplied",
                        args.len()
                    ),
                )
                .help("pass an owner place and a raw pointer, as in `owned_view(buffer, pointer)`")
                .emit();
                for arg in args {
                    self.lower_expr(*arg);
                }
                ExprKind::Error
            }
        }
    }

    /// Returns `true` when `callee` is the built-in `owned_view`.
    ///
    /// A user function or binding named `owned_view` shadows the intrinsic,
    /// exactly like `len` and `drop`.
    fn is_owned_view_builtin(&self, callee: AstExprId) -> bool {
        let AstExprKind::Path { name, .. } = self.ast.expr(callee).kind else {
            return false;
        };
        self.interner.resolve(name) == "owned_view"
            && !self.value_exists(name)
            && self.scopes.lookup(name).is_none()
    }

    /// Lowers the `assert` intrinsic.
    ///
    /// The first argument is the condition and the optional second argument
    /// must be a string literal. A test build reports a failure through the
    /// ordinary panic path, so the runner observes a non-zero exit status and
    /// the message carries the source location.
    fn lower_assert(&mut self, args: &[AstExprId], span: Span) -> ExprKind {
        let test = self.hir.package(self.current_package).cfg.test;
        let bench = self.hir.package(self.current_package).cfg.bench;
        if !test && !bench {
            self.error(
                codes::E8105,
                span,
                "`assert` is available only in test and benchmark builds",
            )
            .help("enable `cfg(test)` or `cfg(bench)`, or use a regular `if`")
            .emit();
        }
        match args {
            [condition] => ExprKind::Assert {
                condition: self.lower_expr(*condition),
                message: None,
            },
            [condition, message] => {
                let value = self.assertion_message(*message, "assert");
                ExprKind::Assert {
                    condition: self.lower_expr(*condition),
                    message: value,
                }
            }
            _ => {
                self.error(
                    codes::E3008,
                    span,
                    format!(
                        "`assert` takes one or two arguments, but {} were supplied",
                        args.len()
                    ),
                )
                .help("pass a condition and an optional message, as in `assert(ok, \"message\")`")
                .emit();
                for arg in args {
                    self.lower_expr(*arg);
                }
                ExprKind::Error
            }
        }
    }

    /// Lowers the optional compile-time message of an assertion built-in.
    ///
    /// A non-literal message is reported and still lowered, so every expression
    /// in the call remains reachable for later checks.
    fn assertion_message(&mut self, message: AstExprId, name: &str) -> Option<String> {
        match self.ast.expr(message).kind {
            AstExprKind::Lit(seal_ast::Literal::Str(text)) => {
                Some(self.interner.resolve(text).to_owned())
            }
            _ => {
                let example = if name == "assert" {
                    "assert(ok, \"value is valid\")"
                } else {
                    "assert_eq(left, right, \"values differ\")"
                };
                self.error(
                    codes::E8106,
                    self.ast.expr(message).span,
                    format!("the `{name}` message must be a string literal"),
                )
                .help(format!("write the message directly, as in `{example}`"))
                .emit();
                self.lower_expr(message);
                None
            }
        }
    }

    /// Returns `true` when `callee` is the built-in `assert` rather than a user
    /// item.
    fn is_assert_builtin(&self, callee: AstExprId) -> bool {
        let AstExprKind::Path { name, .. } = self.ast.expr(callee).kind else {
            return false;
        };
        self.interner.resolve(name) == "assert"
            && !self.value_exists(name)
            && self.scopes.lookup(name).is_none()
    }

    /// Returns `true` when `callee` is the built-in `drop` rather than a user
    /// item.
    ///
    /// A user function or binding named `drop` shadows the built-in, exactly as
    /// with `len`, so the name stays available to programs.
    fn is_drop_builtin(&self, callee: AstExprId) -> bool {
        let AstExprKind::Path { name, .. } = self.ast.expr(callee).kind else {
            return false;
        };
        self.interner.resolve(name) == "drop"
            && !self.value_exists(name)
            && self.scopes.lookup(name).is_none()
    }

    /// Returns `true` when `callee` is the core-private `__drop_in_place`
    /// builtin.
    ///
    /// Like `__forget`, the name exists only while lowering the `core`
    /// package. The public `core::ptr::drop_in_place` wrapper calls it, and no
    /// user package can reach it: outside `core` the name is an ordinary
    /// unresolved function name.
    fn is_private_drop_in_place_builtin(&self, callee: AstExprId) -> bool {
        let AstExprKind::Path {
            name, args: None, ..
        } = self.ast.expr(callee).kind
        else {
            return false;
        };
        self.is_core_package()
            && self.interner.resolve(name) == "__drop_in_place"
            && !self.value_exists(name)
            && self.scopes.lookup(name).is_none()
    }

    /// Lowers the one pointer argument of `__drop_in_place`.
    fn lower_drop_in_place_call(&mut self, args: &[AstExprId], span: Span) -> ExprKind {
        match args {
            [pointer] => ExprKind::DropInPlace {
                pointer: self.lower_expr(*pointer),
            },
            _ => {
                self.error(
                    codes::E3008,
                    span,
                    format!(
                        "`__drop_in_place` takes exactly one argument, but {} were supplied",
                        args.len()
                    ),
                )
                .help("pass the pointer whose pointee is dropped")
                .emit();
                for arg in args {
                    self.lower_expr(*arg);
                }
                ExprKind::Error
            }
        }
    }

    /// Returns `true` when `callee` is the core-private `__forget` builtin.
    ///
    /// The name exists only while lowering the `core` package. The public
    /// `core::mem::forget` wrapper calls it, and no user package can reach it:
    /// outside `core` the name is an ordinary unresolved function name.
    fn is_private_forget_builtin(&self, callee: AstExprId) -> bool {
        let AstExprKind::Path {
            name, args: None, ..
        } = self.ast.expr(callee).kind
        else {
            return false;
        };
        self.is_core_package()
            && self.interner.resolve(name) == "__forget"
            && !self.value_exists(name)
            && self.scopes.lookup(name).is_none()
    }

    /// Returns `true` when the lowered callee names the canonical
    /// `core::mem::forget` function.
    ///
    /// A call with explicit type arguments stays an ordinary call: the public
    /// function body supplies the semantics, and the type arguments are
    /// checked instead of being silently discarded.
    fn is_core_mem_forget_callee(&self, callee: HirExprId) -> bool {
        let ExprKind::Path {
            res: Res::Function(function),
            args: None,
            function_args: None,
        } = self.expr(callee).kind
        else {
            return false;
        };
        self.hir.builtin_function(function, &self.interner) == Some(BuiltinFunction::Forget)
    }

    /// Returns `true` when `callee` is the core-private `__location` builtin.
    ///
    /// The name exists only while lowering the `core` package. The public
    /// `core::source::location` wrapper calls it, and no user package can reach
    /// it: outside `core` the name is an ordinary unresolved function name.
    fn is_private_location_builtin(&self, callee: AstExprId) -> bool {
        self.is_private_core_name(callee, "__location")
    }

    /// Returns `true` when `callee` is the core-private `__module_path` builtin.
    fn is_private_module_path_builtin(&self, callee: AstExprId) -> bool {
        self.is_private_core_name(callee, "__module_path")
    }

    /// Returns whether `callee` is a bare call to `name` inside the `core`
    /// package, where the name is not a declared or bound value.
    fn is_private_core_name(&self, callee: AstExprId, name: &str) -> bool {
        let AstExprKind::Path {
            name: callee_name,
            args: None,
            ..
        } = self.ast.expr(callee).kind
        else {
            return false;
        };
        self.is_core_package()
            && self.interner.resolve(callee_name) == name
            && !self.value_exists(callee_name)
            && self.scopes.lookup(callee_name).is_none()
    }

    /// Lowers `f32::from_bits(bits)` and `f64::from_bits(bits)`.
    ///
    /// The width comes from the type qualifier, while the method checker, MIR,
    /// code generation, constant evaluation, and the VM share one method
    /// implementation. The receiver only selects the width, so a typed zero
    /// stands in for it and is never observed.
    fn lower_float_from_bits_call(
        &mut self,
        callee: AstExprId,
        args: &[AstExprId],
    ) -> Option<ExprKind> {
        let AstExprKind::PathQualified {
            type_name,
            type_span,
            type_args: None,
            name,
            name_span,
            ..
        } = self.ast.expr(callee).kind
        else {
            return None;
        };
        let primitive = PrimitiveType::from_name(self.interner.resolve(type_name))?;
        if !matches!(primitive, PrimitiveType::F32 | PrimitiveType::F64)
            || self.interner.resolve(name) != "from_bits"
        {
            return None;
        }
        let suffix = self.interner.intern(primitive.as_str());
        let receiver = self.push_expr(Expr {
            kind: ExprKind::Lit(Literal::Float {
                value: 0.0,
                suffix: Some(suffix),
            }),
            span: type_span,
        });
        Some(ExprKind::MethodCall {
            receiver,
            name,
            name_span,
            generic_args: None,
            args: args.iter().map(|arg| self.lower_expr(*arg)).collect(),
            trait_ref: None,
        })
    }

    /// Lowers a direct call to a canonical `core::source` function.
    ///
    /// The callee is already lowered and its path is canonical, so explicit
    /// type arguments are rejected here instead of reaching a wrapper body that
    /// cannot use them. A call without type arguments is replaced by the
    /// invocation's resolved position or module path.
    fn lower_core_source_callee(
        &mut self,
        callee: HirExprId,
        args: &[AstExprId],
        span: Span,
    ) -> Option<ExprKind> {
        let ExprKind::Path {
            res: Res::Function(function),
            args: type_args,
            function_args,
        } = self.expr(callee).kind
        else {
            return None;
        };
        let builtin = self.hir.builtin_function(function, &self.interner)?;
        let name = match builtin {
            BuiltinFunction::Location => "location",
            BuiltinFunction::ModulePath => "module_path",
            BuiltinFunction::Forget => return None,
        };
        if type_args.is_some() || function_args.is_some() {
            self.error(
                codes::E2053,
                span,
                format!("`{name}` is not generic, but type arguments were supplied"),
            )
            .help("remove the type argument list")
            .emit();
            for arg in args {
                self.lower_expr(*arg);
            }
            return Some(ExprKind::Error);
        }
        Some(match builtin {
            BuiltinFunction::Location => {
                let location_ty = self
                    .hir
                    .declared_signature(function)
                    .and_then(|signature| signature.ret);
                self.lower_caller_location_call(name, args, span, location_ty)
            }
            BuiltinFunction::ModulePath => self.lower_module_path_call(name, args, span),
            BuiltinFunction::Forget => unreachable!("forget was handled above"),
        })
    }

    /// Lowers a nullary source-location builtin and records the invocation.
    fn lower_caller_location_call(
        &mut self,
        name: &str,
        args: &[AstExprId],
        span: Span,
        location_ty: Option<seal_ty::TyId>,
    ) -> ExprKind {
        if !self.reject_source_arguments(name, args, span) {
            return ExprKind::Error;
        }
        // A macro that writes the call names its own source, so the position
        // the caller asked for is the invocation: the outermost call the caller
        // wrote keeps a record's `file`, `line`, and `column` on the statement
        // that logged, which is the only position the reader can act on. A call
        // the caller passed *through* the macro keeps the caller's tokens and
        // therefore the caller's span, in the caller's own file, and that span
        // is already the position of a statement the reader can act on, so it
        // wins over the invocation.
        let written_by_definition = self.self_macro.is_some_and(|definition| {
            let template = self.hir.macro_def(definition).is_some_and(|macro_def| {
                macro_def
                    .definition
                    .rules
                    .iter()
                    .any(|rule| rule.span.contains_span(span))
            });
            // A supermacro builds its output from the body it runs, which may
            // live in another module; a token outside the caller's file cannot
            // be one the caller wrote.
            let elsewhere = self
                .expansion_call_sites
                .first()
                .is_some_and(|call_site| call_site.file() != span.file());
            template || elsewhere
        });
        let span = if written_by_definition {
            self.expansion_call_sites.first().copied().unwrap_or(span)
        } else {
            span
        };
        let (file, line, column) = self.dcx.source_position(span);
        ExprKind::CallerLocation {
            file,
            line,
            column,
            location_ty,
        }
    }

    /// Lowers a nullary module-path builtin and records the invocation.
    fn lower_module_path_call(&mut self, name: &str, args: &[AstExprId], span: Span) -> ExprKind {
        if !self.reject_source_arguments(name, args, span) {
            return ExprKind::Error;
        }
        ExprKind::ModulePath {
            path: self.current_module_path(),
        }
    }

    /// Reports value arguments supplied to a nullary source builtin.
    fn reject_source_arguments(&mut self, name: &str, args: &[AstExprId], span: Span) -> bool {
        if args.is_empty() {
            return true;
        }
        self.error(
            codes::E3008,
            span,
            format!(
                "`{name}` takes no arguments, but {} were supplied",
                args.len()
            ),
        )
        .help("call it without arguments")
        .emit();
        for arg in args {
            self.lower_expr(*arg);
        }
        false
    }

    /// Returns the invocation's canonical package and module path.
    fn current_module_path(&self) -> String {
        let package = self
            .interner
            .resolve(self.hir.package(self.current_package).name);
        let module = self.hir.module(self.current_module);
        if module.path.is_root() {
            package.to_owned()
        } else {
            let path = module.path.display(&self.interner);
            format!("{package}::{path}")
        }
    }

    /// Returns whether the current file belongs to the `core` package.
    fn is_core_package(&self) -> bool {
        self.interner
            .resolve(self.hir.package(self.current_package).name)
            == "core"
    }

    /// Lowers one `forget` argument and reports the intrinsic arity contract.
    fn lower_forget_call(&mut self, name: &str, args: &[AstExprId], span: Span) -> ExprKind {
        match args {
            [operand] => ExprKind::Forget {
                operand: self.lower_expr(*operand),
            },
            _ => {
                self.error(
                    codes::E3008,
                    span,
                    format!(
                        "`{name}` takes exactly one argument, but {} were supplied",
                        args.len()
                    ),
                )
                .help("pass the value to forget, as in `mem::forget(value)`")
                .emit();
                for arg in args {
                    self.lower_expr(*arg);
                }
                ExprKind::Error
            }
        }
    }

    /// Resolves `a::b::Type::member` to the nominal type and the member.
    ///
    /// The module prefix is resolved from the root, then the segment before the
    /// member names a type in that module. Only a direct module root can start
    /// this form: a bare `Type::member` path is handled by the single-segment
    /// branch, and a missing module is reported by the ordinary path lowering.
    pub(super) fn resolve_multi_type_member(
        &mut self,
        root: Symbol,
        root_span: Span,
        segments: &[seal_ast::PathSegment],
        ctx: seal_symbol::SyntaxContextId,
    ) -> Option<ResolvedTypeMember> {
        let (member, rest) = segments.split_last()?;
        let (type_segment, module_segments) = rest.split_last()?;
        if self.interner.resolve(root) != "root"
            && self.module_named(root, root_span, ctx).is_none()
        {
            return None;
        }
        let mut current = self.resolve_root_module(root, root_span, ctx)?;
        for segment in module_segments {
            let child = self.hir.child_module(current, segment.name)?;
            let export = self.hir.module_export(current, segment.name).copied();
            if !self.export_reachable(export, segment.name_span) {
                return None;
            }
            if !self.module_reachable(child, segment.name_span) {
                return None;
            }
            current = child;
        }
        let (definition, export) =
            self.module_item(current, type_segment.name, crate::module::Namespace::Type)?;
        if !self.export_reachable(export, type_segment.name_span) {
            return None;
        }
        if !self.require_visible(definition, type_segment.name_span) {
            return None;
        }
        let nominal = self.nominal_type_for_path(
            definition,
            type_segment.args.as_ref(),
            type_segment.name_span,
            type_segment.name_span,
        )?;
        Some(ResolvedTypeMember {
            definition: nominal.definition,
            type_name: type_segment.name,
            type_span: type_segment.name_span,
            type_args: nominal.args,
            regions: nominal.regions,
            member_name: member.name,
            member_span: member.name_span,
            member_args: member.args.clone(),
        })
    }

    /// Lowers a module-qualified value path such as `a::b::run`.
    fn lower_path_multi(
        &mut self,
        root: Symbol,
        root_span: Span,
        args: Option<&seal_ast::GenericArgs>,
        segments: &[seal_ast::PathSegment],
    ) -> ExprKind {
        let ctx = segments
            .last()
            .map_or(seal_symbol::SyntaxContextId::ROOT, |segment| segment.ctx);
        let site = self.resolve_site(ctx);
        if let Some(member) = self.with_resolve_site(site, |this| {
            this.resolve_multi_type_member(root, root_span, segments, ctx)
        }) {
            self.reject_expression_region_arguments(member.member_args.as_ref());
            return self.lower_qualified_path_at(
                member.type_name,
                member.type_span,
                None,
                member.member_args.as_ref(),
                member.member_name,
                member.member_span,
                ctx,
                Some((member.definition, member.type_args, member.regions)),
            );
        }
        if let [last] = segments {
            let (module, is_type, is_parameter) = self.with_resolve_site(site, |this| {
                (
                    this.module_named(root, root_span, ctx),
                    this.type_def(root, root_span, ctx).is_some(),
                    this.generic_scope_param(root, ctx).is_some(),
                )
            });
            if is_type && module.is_some() {
                self.error(
                    codes::E2074,
                    root_span,
                    format!(
                        "`{}` names both a type and a module",
                        self.interner.resolve(root)
                    ),
                )
                .help("qualify the path with `root` to select the module")
                .emit();
                return ExprKind::Error;
            }
            if is_type || is_parameter {
                return self.lower_qualified_path(
                    root,
                    root_span,
                    args,
                    last.args.as_ref(),
                    last.name,
                    last.name_span,
                    ctx,
                );
            }
        }

        let Some((module, Some(last))) = self.with_resolve_site(site, |this| {
            this.resolve_module_path(root, root_span, segments, ctx)
        }) else {
            return ExprKind::Error;
        };
        self.lower_module_item_value(module, last.name, last.name_span, last.args.as_ref(), args)
    }

    /// Resolves a variant reached through a canonical variant re-export.
    ///
    /// The alias contributes only its reachability and visibility: construction
    /// always uses the canonical enum and variant, like the qualified spelling.
    pub(super) fn module_variant(
        &mut self,
        module: ModuleId,
        name: Symbol,
        name_span: Span,
    ) -> Option<(DefId, seal_ty::VariantIdx, seal_ty::VariantDef)> {
        let (enum_module, enum_name, variant_name) = self.hir.variant_export(module, name)?;
        let export = self.hir.module_export(module, name).copied();
        if !self.export_reachable(export, name_span) {
            return None;
        }
        let enum_def = self.module_name(enum_module, crate::module::Namespace::Type, enum_name)?;
        if !self.require_visible(enum_def, name_span) {
            return None;
        }
        self.warn_deprecated(enum_def, name_span);
        let (variant, variant_def) = self.variant_definition(enum_def, variant_name)?;
        self.warn_deprecated(variant_def.def, name_span);
        Some((enum_def, variant, variant_def))
    }

    /// Lowers an item reached through a module-qualified path.
    fn lower_module_item_value(
        &mut self,
        module: ModuleId,
        name: Symbol,
        name_span: Span,
        function_args: Option<&seal_ast::GenericArgs>,
        root_args: Option<&seal_ast::GenericArgs>,
    ) -> ExprKind {
        if self.hir.variant_export(module, name).is_some() {
            let Some((adt, variant, variant_def)) = self.module_variant(module, name, name_span)
            else {
                return ExprKind::Error;
            };
            if !variant_def.is_unit() {
                let variant_name = self.interner.resolve(name);
                let help = if variant_def.is_tuple() {
                    format!("call it with `{variant_name}(...)`")
                } else {
                    format!("construct it with `{variant_name} {{ ... }}`")
                };
                self.error(
                    codes::E2106,
                    name_span,
                    format!("the variant `{variant_name}` has fields"),
                )
                .help(help)
                .emit();
                return ExprKind::Error;
            }
            return ExprKind::Variant {
                adt,
                variant,
                args: None,
                regions: None,
                fields: Vec::new(),
            };
        }

        if let Some((definition, export)) =
            self.module_item(module, name, crate::module::Namespace::Value)
        {
            if !self.export_reachable(export, name_span) {
                return ExprKind::Error;
            }
            if !self.require_visible(definition, name_span) {
                return ExprKind::Error;
            }
            self.warn_deprecated(definition, name_span);
            let res = match self.hir.definitions().kind(definition) {
                seal_def::DefKind::Const => crate::Res::Const(definition),
                seal_def::DefKind::Static | seal_def::DefKind::ExternStatic => {
                    crate::Res::Static(definition)
                }
                _ => crate::Res::Function(definition),
            };
            let (expected, owner) = match res {
                crate::Res::Function(function)
                | crate::Res::AssociatedFunction { function, .. } => {
                    (self.own_generic_count(function), function)
                }
                _ => (0, self.expression_owner()),
            };
            let generic = function_args.or(root_args);
            let args = self.lower_expr_arguments(owner, generic, expected);
            return ExprKind::Path {
                res,
                args,
                function_args: None,
            };
        }

        let display = self.interner.resolve(name);
        if self
            .module_item(module, name, crate::module::Namespace::Type)
            .is_some()
        {
            self.error(
                codes::E2010,
                name_span,
                format!("`{display}` is a type, not a value"),
            )
            .help("construct it with a struct literal, or name a function")
            .emit();
        } else if self
            .module_item(module, name, crate::module::Namespace::Trait)
            .is_some()
        {
            self.error(
                codes::E2027,
                name_span,
                format!("`{display}` is a trait, not a value"),
            )
            .help("call one of its methods on a value of an implementing type")
            .emit();
        } else if self.hir.child_module(module, name).is_some() {
            self.error(
                codes::E2086,
                name_span,
                format!("`{display}` is a module, not a value"),
            )
            .help("name an item inside the module")
            .emit();
        } else {
            self.error(
                codes::E2002,
                name_span,
                format!("cannot find `{display}` in this module"),
            )
            .help("check the path, or declare the item in the module")
            .emit();
        }
        ExprKind::Error
    }

    /// Lowers a module-qualified struct literal such as `a::b::Point { .. }`.
    fn lower_struct_multi(
        &mut self,
        root: Symbol,
        root_span: Span,
        args: Option<&seal_ast::GenericArgs>,
        segments: &[seal_ast::PathSegment],
        fields: &[seal_ast::FieldInit],
    ) -> ExprKind {
        let initializers = self.lower_initializers(fields);
        let ctx = segments
            .last()
            .map_or(seal_symbol::SyntaxContextId::ROOT, |segment| segment.ctx);
        let site = self.resolve_site(ctx);
        self.with_resolve_site(site, |this| {
            let Some((module, Some(last))) =
                this.resolve_module_path(root, root_span, segments, ctx)
            else {
                return ExprKind::Error;
            };
            this.lower_module_struct_value(
                module,
                last.name,
                last.name_span,
                last.args.as_ref().or(args),
                initializers,
            )
        })
    }

    /// Lowers a struct literal reached through a module-qualified path.
    fn lower_module_struct_value(
        &mut self,
        module: ModuleId,
        name: Symbol,
        name_span: Span,
        type_args: Option<&seal_ast::GenericArgs>,
        initializers: Vec<(Symbol, Span, HirExprId)>,
    ) -> ExprKind {
        let Some((definition, export)) =
            self.module_item(module, name, crate::module::Namespace::Type)
        else {
            let display = self.interner.resolve(name);
            if self
                .module_item(module, name, crate::module::Namespace::Trait)
                .is_some()
            {
                self.error(
                    codes::E2027,
                    name_span,
                    format!("`{display}` is a trait, not a struct"),
                )
                .help("build a value of a struct that implements it")
                .emit();
            } else if self
                .module_item(module, name, crate::module::Namespace::Value)
                .is_some()
            {
                self.error(
                    codes::E2011,
                    name_span,
                    format!("`{display}` is a value, not a struct"),
                )
                .help("a struct literal starts with a struct name")
                .emit();
            } else {
                self.error(
                    codes::E2002,
                    name_span,
                    format!("cannot find type `{display}` in this module"),
                )
                .help("declare it with `struct`, or check the path")
                .emit();
            }
            return ExprKind::Error;
        };
        if !self.export_reachable(export, name_span) || !self.require_visible(definition, name_span)
        {
            return ExprKind::Error;
        }
        if self.hir.definitions().kind(definition) == seal_def::DefKind::TypeAlias {
            self.warn_deprecated(definition, name_span);
        }
        let Some(nominal) = self.nominal_type_for_path(definition, type_args, name_span, name_span)
        else {
            return ExprKind::Error;
        };
        self.lower_struct_value(
            nominal.definition,
            name,
            name_span,
            nominal.args,
            nominal.regions,
            initializers,
        )
    }

    fn lower_struct_literal(
        &mut self,
        name: seal_symbol::Symbol,
        name_span: seal_span::Span,
        ctx: seal_symbol::SyntaxContextId,
        type_args: Option<&seal_ast::GenericArgs>,
        fields: &[seal_ast::FieldInit],
    ) -> ExprKind {
        let initializers = self.lower_initializers(fields);
        if name == self.self_symbol {
            if let Some(args) = type_args {
                self.reject_self_type_arguments(args);
                return ExprKind::Error;
            }
            let Some(nominal) = self.concrete_self_nominal(name_span) else {
                return ExprKind::Error;
            };
            return self.lower_struct_value(
                nominal.definition,
                name,
                name_span,
                nominal.args,
                nominal.regions,
                initializers,
            );
        }

        let site = self.resolve_site(ctx);
        let Some(definition) =
            self.with_resolve_site(site, |this| this.type_def(name, name_span, ctx))
        else {
            if self.import_failed(name, ctx) {
                return ExprKind::Error;
            }
            let struct_name = self.interner.resolve(name);
            if self.trait_exists(name) {
                self.error(
                    codes::E2027,
                    name_span,
                    format!("`{struct_name}` is a trait, not a struct"),
                )
                .help("build a value of a struct that implements it")
                .emit();
                return ExprKind::Error;
            }
            if self.value_exists(name) {
                self.error(
                    codes::E2011,
                    name_span,
                    format!("`{struct_name}` is a value, not a struct"),
                )
                .help("a struct literal starts with a struct name")
                .emit();
            } else {
                self.error(
                    codes::E2002,
                    name_span,
                    format!("cannot find type `{struct_name}` in this scope"),
                )
                .help("declare it with `struct` or `enum`")
                .emit();
            }
            return ExprKind::Error;
        };

        if self.hir.definitions().kind(definition) == seal_def::DefKind::TypeAlias {
            self.warn_deprecated(definition, name_span);
        }
        let Some(nominal) = self.nominal_type_for_path(definition, type_args, name_span, name_span)
        else {
            return ExprKind::Error;
        };
        self.lower_struct_value(
            nominal.definition,
            name,
            name_span,
            nominal.args,
            nominal.regions,
            initializers,
        )
    }

    /// Lowers a struct literal whose type already resolved to `definition`.
    fn lower_struct_value(
        &mut self,
        definition: seal_def::DefId,
        name: Symbol,
        name_span: Span,
        type_args: Option<seal_ty::SubstsId>,
        regions: Option<seal_ty::RegionList>,
        initializers: Vec<(Symbol, Span, HirExprId)>,
    ) -> ExprKind {
        self.warn_deprecated(definition, name_span);
        let adt = self
            .hir
            .adt(definition)
            .expect("every type definition reserves an aggregate");
        let adt_def = self.hir.ty_ctxt().adt(adt);
        if adt_def.is_enum() {
            let type_name = self.interner.resolve(name).to_owned();
            self.error(
                codes::E2035,
                name_span,
                format!("`{type_name}` is an enum, not a struct"),
            )
            .help(format!(
                "construct a variant with `{type_name}::Variant {{ ... }}`"
            ))
            .emit();
            return ExprKind::Error;
        }

        if adt_def.is_union() {
            let type_name = self.interner.resolve(name).to_owned();
            let what = format!("the union `{type_name}`");
            let resolved = self.resolve_union_field(
                initializers,
                &adt_def.fields,
                &what,
                &type_name,
                name_span,
            );
            return ExprKind::Struct {
                adt: definition,
                args: type_args,
                regions,
                fields: resolved,
            };
        }

        let what = format!("the struct `{}`", self.interner.resolve(name));
        let resolved = self.resolve_named_fields(
            initializers,
            &adt_def.fields,
            &what,
            name_span,
            "this struct literal is missing fields",
        );

        ExprKind::Struct {
            adt: definition,
            args: type_args,
            regions,
            fields: resolved,
        }
    }

    /// Resolves the single initializer of a union literal.
    ///
    /// A union literal initializes exactly one field. Every written name is
    /// still resolved first, so an unknown or repeated field reports its own
    /// diagnostic instead of being hidden by the field-count error.
    fn resolve_union_field(
        &mut self,
        initializers: Vec<(Symbol, Span, HirExprId)>,
        fields: &[seal_ty::FieldDef],
        what: &str,
        type_name: &str,
        span: Span,
    ) -> Vec<(DefId, HirExprId)> {
        let mut seen = FxHashSet::default();
        let mut resolved = Vec::new();

        for (field_name, field_span, value) in initializers {
            match fields.iter().find(|field| field.name == Some(field_name)) {
                Some(field) => {
                    if !seen.insert(field.def) {
                        self.error(
                            codes::E2008,
                            field_span,
                            format!(
                                "the field `{}` is specified twice",
                                self.interner.resolve(field_name)
                            ),
                        )
                        .help("write each field exactly once")
                        .emit();
                    } else {
                        self.warn_deprecated(field.def, field_span);
                        resolved.push((field.def, value));
                    }
                }
                None => {
                    self.error(
                        codes::E2007,
                        field_span,
                        format!(
                            "{what} has no field `{}`",
                            self.interner.resolve(field_name)
                        ),
                    )
                    .help("check the field name against the declaration")
                    .emit();
                }
            }
        }

        if seen.len() != 1 {
            self.error(
                codes::E2111,
                span,
                format!(
                    "the union literal for `{type_name}` initializes {} field(s), but a union literal initializes exactly one",
                    seen.len()
                ),
            )
            .help("name exactly one field inside the braces")
            .emit();
        }
        resolved
    }

    /// Lowers the initializers of a struct or variant literal.
    ///
    /// Initializers are evaluated in the order they are written, even when a
    /// name is invalid or repeated, so later resolution never reorders side
    /// effects.
    fn lower_initializers(
        &mut self,
        fields: &[seal_ast::FieldInit],
    ) -> Vec<(Symbol, Span, HirExprId)> {
        let mut initializers = Vec::with_capacity(fields.len());
        for field in fields {
            initializers.push((field.name, field.name_span, self.lower_expr(field.value)));
        }
        initializers
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_variant_literal(
        &mut self,
        type_name: Symbol,
        type_span: Span,
        type_ctx: seal_symbol::SyntaxContextId,
        type_args: Option<&seal_ast::GenericArgs>,
        name: Symbol,
        name_span: Span,
        name_ctx: seal_symbol::SyntaxContextId,
        fields: &[seal_ast::FieldInit],
    ) -> ExprKind {
        let _ = name_ctx;
        let initializers = self.lower_initializers(fields);
        let (definition, type_args, regions) = if type_name == self.self_symbol {
            if let Some(args) = type_args {
                self.reject_self_type_arguments(args);
                return ExprKind::Error;
            }
            let Some(nominal) = self.concrete_self_nominal(type_span) else {
                return ExprKind::Error;
            };
            (nominal.definition, nominal.args, nominal.regions)
        } else {
            let site = self.resolve_site(type_ctx);
            let resolved = self.with_resolve_site(site, |this| {
                if this.type_def(type_name, type_span, type_ctx).is_none()
                    && let Some(module) = this.module_named(type_name, type_span, type_ctx)
                {
                    return Result::<Option<DefId>, ModuleId>::Err(module);
                }
                let Some(definition) = this.type_def(type_name, type_span, type_ctx) else {
                    if this.import_failed(type_name, type_ctx) {
                        return Result::Ok(None);
                    }
                    let missing = this.interner.resolve(type_name);
                    if this.trait_exists(type_name) {
                        this.error(
                            codes::E2027,
                            type_span,
                            format!("`{missing}` is a trait, not a type"),
                        )
                        .help("construct a variant of an enum")
                        .emit();
                    } else if this.value_exists(type_name) {
                        this.error(
                            codes::E2015,
                            type_span,
                            format!("`{missing}` is a value, not a type"),
                        )
                        .help("a variant literal starts with an enum name")
                        .emit();
                    } else {
                        this.error(
                            codes::E2002,
                            type_span,
                            format!("cannot find type `{missing}` in this scope"),
                        )
                        .help("declare it with `enum`, or check the spelling")
                        .emit();
                    }
                    return Result::Ok(None);
                };
                Result::Ok(Some(definition))
            });
            let definition = match resolved {
                Result::Ok(Some(definition)) => definition,
                Result::Ok(None) => return ExprKind::Error,
                Result::Err(module) => {
                    return self.lower_module_struct_value(
                        module,
                        name,
                        name_span,
                        type_args,
                        initializers,
                    );
                }
            };
            self.warn_deprecated(definition, type_span);
            let Some(nominal) =
                self.nominal_type_for_path(definition, type_args, type_span, type_span)
            else {
                return ExprKind::Error;
            };
            (nominal.definition, nominal.args, nominal.regions)
        };
        if type_name == self.self_symbol {
            self.warn_deprecated(definition, type_span);
        }
        let adt = self
            .hir
            .adt(definition)
            .expect("a nominal path resolves to an aggregate");
        let adt_def = self.hir.ty_ctxt().adt(adt);
        if !adt_def.is_enum() {
            let type_name = self.interner.resolve(type_name).to_owned();
            self.error(
                codes::E2031,
                type_span,
                format!("`{type_name}` is a struct, not an enum"),
            )
            .help(format!("construct the struct with `{type_name} {{ ... }}`"))
            .emit();
            return ExprKind::Error;
        }

        let Some(variant) = self.hir.variant(definition, name) else {
            let type_name = self.interner.resolve(type_name).to_owned();
            let variant_name = self.interner.resolve(name).to_owned();
            let declared: Vec<String> = adt_def
                .variants
                .iter()
                .map(|variant| format!("`{}`", self.interner.resolve(variant.name)))
                .collect();
            let help = if declared.is_empty() {
                "this enum declares no variants".to_owned()
            } else {
                format!("the enum declares {}", declared.join(", "))
            };
            self.error(
                codes::E2032,
                name_span,
                format!("the enum `{type_name}` has no variant `{variant_name}`"),
            )
            .help(help)
            .emit();
            return ExprKind::Error;
        };
        let variant_def = adt_def
            .variant(variant)
            .expect("a registered variant belongs to its enum")
            .clone();
        self.warn_deprecated(variant_def.def, name_span);

        if variant_def.is_tuple() {
            let enum_type = self.interner.resolve(type_name).to_owned();
            let variant_name = self.interner.resolve(name).to_owned();
            self.error(
                codes::E2036,
                name_span,
                format!("the variant `{enum_type}::{variant_name}` has positional fields"),
            )
            .help(format!(
                "construct it with `{enum_type}::{variant_name}(...)`"
            ))
            .emit();
            return ExprKind::Error;
        }

        if variant_def.is_unit() {
            if initializers.is_empty() {
                return ExprKind::Variant {
                    adt: definition,
                    variant,
                    args: type_args,
                    regions,
                    fields: Vec::new(),
                };
            }
            let enum_type = self.interner.resolve(type_name).to_owned();
            let variant_name = self.interner.resolve(name).to_owned();
            self.error(
                codes::E2033,
                name_span,
                format!("the unit variant `{enum_type}::{variant_name}` has no fields"),
            )
            .help(format!(
                "write `{enum_type}::{variant_name}` without braces"
            ))
            .emit();
            return ExprKind::Error;
        }

        let what = format!(
            "the variant `{}::{}`",
            self.interner.resolve(type_name),
            self.interner.resolve(name)
        );
        let resolved = self.resolve_named_fields(
            initializers,
            &variant_def.fields,
            &what,
            name_span,
            "this variant literal is missing fields",
        );
        ExprKind::Variant {
            adt: definition,
            variant,
            args: type_args,
            regions,
            fields: resolved,
        }
    }

    /// Resolves named initializers against a field list.
    fn resolve_named_fields(
        &mut self,
        initializers: Vec<(Symbol, Span, HirExprId)>,
        fields: &[seal_ty::FieldDef],
        what: &str,
        span: Span,
        missing_message: &str,
    ) -> Vec<(DefId, HirExprId)> {
        let mut seen = FxHashSet::default();
        let mut resolved = Vec::new();

        for (field_name, field_span, value) in initializers {
            match fields.iter().find(|field| field.name == Some(field_name)) {
                Some(field) => {
                    if !seen.insert(field.def) {
                        self.error(
                            codes::E2008,
                            field_span,
                            format!(
                                "the field `{}` is specified twice",
                                self.interner.resolve(field_name)
                            ),
                        )
                        .help("write each field exactly once")
                        .emit();
                    } else {
                        self.warn_deprecated(field.def, field_span);
                        resolved.push((field.def, value));
                    }
                }
                None => {
                    self.error(
                        codes::E2007,
                        field_span,
                        format!(
                            "{what} has no field `{}`",
                            self.interner.resolve(field_name)
                        ),
                    )
                    .help("check the field name against the declaration")
                    .emit();
                }
            }
        }

        let missing: Vec<String> = fields
            .iter()
            .filter(|field| field.name.is_some() && !seen.contains(&field.def))
            .filter_map(|field| {
                field
                    .name
                    .map(|name| format!("`{}`", self.interner.resolve(name)))
            })
            .collect();
        if !missing.is_empty() {
            self.error(codes::E2009, span, missing_message)
                .help(format!("add {}", missing.join(", ")))
                .emit();
        }
        resolved
    }

    /// Chooses the inherent associated function named by `Type::name`.
    ///
    /// Several impl blocks for one generic type may declare the same name for
    /// disjoint instances. Written type arguments select the block whose self
    /// type they match; without them, more than one candidate is ambiguous.
    fn select_inherent_function(
        &mut self,
        type_def: DefId,
        name: Symbol,
        type_args: Option<seal_ty::SubstsId>,
        name_span: Span,
    ) -> InherentLookup {
        let candidates = self.hir.methods(type_def, name).to_vec();
        self.select_inherent_member(type_def, name, type_args, name_span, candidates, "function")
    }

    /// Chooses the inherent associated constant named by `Type::name`.
    ///
    /// Constants and functions are selected the same way: written type
    /// arguments pick the impl block whose self type they match, and several
    /// candidates without arguments are ambiguous.
    fn select_inherent_const(
        &mut self,
        type_def: DefId,
        name: Symbol,
        type_args: Option<seal_ty::SubstsId>,
        name_span: Span,
    ) -> InherentLookup {
        let candidates = self.hir.inherent_consts(type_def, name).to_vec();
        self.select_inherent_member(type_def, name, type_args, name_span, candidates, "constant")
    }

    /// Chooses one inherent member among the candidates of one name.
    ///
    /// `noun` names the member kind in the diagnostics, so a constant is not
    /// reported as a function.
    fn select_inherent_member(
        &mut self,
        type_def: DefId,
        name: Symbol,
        type_args: Option<seal_ty::SubstsId>,
        name_span: Span,
        candidates: Vec<DefId>,
        noun: &str,
    ) -> InherentLookup {
        let Some(&first) = candidates.first() else {
            return InherentLookup::Missing;
        };
        let Some(type_args) = type_args else {
            if candidates.len() == 1 {
                return InherentLookup::Found(first);
            }
            self.report_ambiguous_associated(type_def, name, name_span, noun);
            return InherentLookup::Rejected;
        };
        let adt = self
            .hir
            .adt(type_def)
            .expect("every type definition reserves an aggregate");
        let actual = self.hir.ty_ctxt().adt_ty_with(adt, type_args);
        let matches: Vec<DefId> = candidates
            .into_iter()
            .filter(|function| {
                self.impl_self_ty_of_member
                    .get(function)
                    .is_some_and(|self_ty| {
                        seal_ty::match_template(
                            self.hir.ty_ctxt(),
                            *self_ty,
                            actual,
                            &mut FxHashMap::default(),
                        )
                    })
            })
            .collect();
        match matches.len() {
            1 => InherentLookup::Found(matches[0]),
            0 => {
                let type_name = self.interner.resolve(self.type_name(type_def));
                let function = self.interner.resolve(name);
                self.error(
                    codes::E2018,
                    name_span,
                    format!(
                        "no impl of `{type_name}` matching these type arguments declares `{function}`"
                    ),
                )
                .help("use type arguments that match an impl self type")
                .emit();
                InherentLookup::Rejected
            }
            _ => {
                self.report_ambiguous_associated(type_def, name, name_span, noun);
                InherentLookup::Rejected
            }
        }
    }

    fn report_ambiguous_associated(&self, type_def: DefId, name: Symbol, span: Span, noun: &str) {
        let type_name = self.interner.resolve(self.type_name(type_def));
        let member = self.interner.resolve(name);
        self.error(
            codes::E2063,
            span,
            format!(
                "the associated {noun} `{member}` is declared by more than one impl of `{type_name}`"
            ),
        )
        .help(format!(
            "write the type arguments on the aggregate, as in `{type_name}::<...>::{member}`"
        ))
        .emit();
    }

    fn type_name(&self, type_def: DefId) -> Symbol {
        self.hir.definitions().name(type_def)
    }

    /// Lowers `T::name` where `T` is a type parameter.
    ///
    /// Both a constant and an associated function stay symbolic until
    /// monomorphization: the read records the declaration, and type checking
    /// resolves the trait from the parameter's bounds.
    fn lower_bound_associated(
        &mut self,
        param: seal_ty::ParamTyId,
        type_name: Symbol,
        type_span: Span,
        function_args: Option<&seal_ast::GenericArgs>,
        name: Symbol,
        name_span: Span,
    ) -> ExprKind {
        let Some(function) = self.function else {
            return ExprKind::Error;
        };
        let environment = self.hir.param_env(function);
        let mut candidates: Vec<(seal_ty::TraitRef, seal_ty::TraitMethodDef)> = Vec::new();
        let mut constants: Vec<(seal_ty::TraitRef, DefId)> = Vec::new();
        let mut seen_traits = FxHashSet::default();
        for bound in environment.bounds(param) {
            let seal_ty::Bound::Trait(trait_ref) = bound else {
                continue;
            };
            self.collect_bound_members(
                *trait_ref,
                name,
                &mut seen_traits,
                &mut candidates,
                &mut constants,
            );
        }
        let mut seen_methods = FxHashSet::default();
        candidates.retain(|(_, method)| seen_methods.insert(method.def));
        let mut seen_constants = FxHashSet::default();
        constants.retain(|(_, constant)| seen_constants.insert(*constant));
        let parameter = self.interner.resolve(type_name);
        let function_name = self.interner.resolve(name);

        // One bound declaring the name as a constant makes the read a
        // projection; a second declaration in any bound makes it ambiguous.
        if !constants.is_empty() {
            let declaring: Vec<DefId> = constants
                .iter()
                .map(|(trait_ref, _)| trait_ref.trait_def)
                .chain(
                    candidates
                        .iter()
                        .filter_map(|(_, method)| self.hir.definitions().get(method.def).parent),
                )
                .collect();
            if declaring.len() > 1 {
                self.report_ambiguous_bounds(&declaring, name, parameter, name_span);
                return ExprKind::Error;
            }
            let (trait_ref, constant) = constants[0];
            self.warn_deprecated(constant, name_span);
            let self_ty = self.hir.ty_ctxt().param_ty(param);
            return ExprKind::Path {
                res: crate::Res::AssocConst {
                    constant,
                    self_ty,
                    trait_ref: Some(trait_ref),
                },
                args: None,
                function_args: None,
            };
        }

        match candidates.len() {
            1 => {
                let (trait_ref, method) = &candidates[0];
                if method.receiver.is_some() {
                    self.error(
                        codes::E2019,
                        name_span,
                        format!("`{function_name}` is a method, not an associated function"),
                    )
                    .help(format!(
                        "call it on a value of type `{parameter}`, as in `value.{function_name}()`"
                    ))
                    .emit();
                    return ExprKind::Error;
                }
                let expected = method.generics.params.len();
                let function_args = self.lower_expr_arguments(method.def, function_args, expected);
                // The bound, not an implementation, is what declares the
                // function: the call is symbolic until monomorphization selects
                // the instantiation, and naming the bound keeps that decision
                // here instead of leaving the call to search every parameter.
                ExprKind::Path {
                    res: crate::Res::TraitFunction {
                        function: method.def,
                        trait_ref: *trait_ref,
                    },
                    args: None,
                    function_args,
                }
            }
            0 => {
                self.error(
                    codes::E2018,
                    type_span,
                    format!(
                        "the bounds of `{parameter}` do not declare an associated function `{function_name}`"
                    ),
                )
                .help("add a bound whose trait declares it, or call it on a concrete type")
                .emit();
                ExprKind::Error
            }
            _ => {
                let traits: Vec<String> = candidates
                    .iter()
                    .filter_map(|(_, method)| self.hir.definitions().get(method.def).parent)
                    .map(|trait_def| {
                        format!(
                            "`{}`",
                            self.interner
                                .resolve(self.hir.definitions().name(trait_def))
                        )
                    })
                    .collect();
                self.error(
                    codes::E2028,
                    name_span,
                    format!(
                        "`{function_name}` is declared by more than one trait visible on `{parameter}`"
                    ),
                )
                .help(format!(
                    "the traits are {}; rename the method in one of them",
                    traits.join(", ")
                ))
                .emit();
                ExprKind::Error
            }
        }
    }

    /// Reports a name several bounds declare.
    fn report_ambiguous_bounds(
        &mut self,
        traits: &[DefId],
        name: Symbol,
        parameter: &str,
        name_span: Span,
    ) {
        let traits = traits
            .iter()
            .map(|trait_def| {
                format!(
                    "`{}`",
                    self.interner
                        .resolve(self.hir.definitions().name(*trait_def))
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let name = self.interner.resolve(name);
        self.error(
            codes::E2028,
            name_span,
            format!("`{name}` is declared by more than one trait visible on `{parameter}`"),
        )
        .help(format!(
            "the traits are {traits}; name one explicitly with `<{parameter} as Trait>::{name}`"
        ))
        .emit();
    }

    /// Adds the value members named `name` visible through `trait_ref`.
    ///
    /// A constant and an associated function share the namespace, so one call
    /// collects both and the caller decides which one the name selects.
    fn collect_bound_members(
        &self,
        trait_ref: seal_ty::TraitRef,
        name: Symbol,
        seen: &mut FxHashSet<DefId>,
        methods: &mut Vec<(seal_ty::TraitRef, seal_ty::TraitMethodDef)>,
        constants: &mut Vec<(seal_ty::TraitRef, DefId)>,
    ) {
        if !seen.insert(trait_ref.trait_def) {
            return;
        }
        let Some(declaration) = self.hir.trait_definition(trait_ref.trait_def) else {
            return;
        };
        if let Some(constant) = self.hir.trait_const(trait_ref.trait_def, name) {
            constants.push((trait_ref, constant));
        }
        if let Some(method) = declaration.method(name) {
            methods.push((trait_ref, method.clone()));
        }
        for supertrait in &declaration.supertraits {
            self.collect_bound_members(*supertrait, name, seen, methods, constants);
        }
    }
}

/// The traits that declare `name` as any value member, in discovery order.
///
/// A constant and an associated function live in one namespace, so a name two
/// traits declare is ambiguous even when one declares it as a constant and the
/// other as a function.
fn declaring_traits(methods: &TraitMethodLookup, constants: &TraitConstLookup) -> Vec<DefId> {
    let mut traits: Vec<DefId> = Vec::new();
    match methods {
        TraitMethodLookup::Found { trait_def, .. } => traits.push(*trait_def),
        TraitMethodLookup::Default { trait_ref, .. } => traits.push(trait_ref.trait_def),
        TraitMethodLookup::Ambiguous(list) => traits.extend(list.iter().copied()),
        TraitMethodLookup::Missing => {}
    }
    match constants {
        TraitConstLookup::Found { trait_def, .. } => traits.push(*trait_def),
        TraitConstLookup::Default { trait_ref, .. } => traits.push(trait_ref.trait_def),
        TraitConstLookup::Ambiguous(list) => traits.extend(list.iter().copied()),
        TraitConstLookup::Missing => {}
    }
    let mut seen = FxHashSet::default();
    traits.retain(|trait_def| seen.insert(*trait_def));
    traits
}

/// The outcome of resolving one `Type::name` qualified path.
enum InherentLookup {
    /// Exactly one impl declares the function for the written type.
    Found(DefId),
    /// The type declares no such function, so trait lookup continues.
    Missing,
    /// An error was reported and the path cannot be resolved.
    Rejected,
}
