//! Call checking and generic instantiation.

use seal_def::{DefId, DefKind};
use seal_error_codes as codes;
use seal_hir::{ExprKind, HirExprId, Res};
use seal_span::Span;
use seal_ty::{GenericArg, GenericParamKind, Instance, TraitMethodDef, TraitRef, TyId};

use super::Checker;
use super::flow::Flow;

/// The checked pieces of one call to a trait function through a bound.
struct TraitFunctionCall<'a> {
    expr: HirExprId,
    function: DefId,
    trait_ref: Option<TraitRef>,
    inferred_self: Option<TyId>,
    args: &'a [HirExprId],
    explicit: Option<&'a [seal_ty::GenericArg]>,
    expected: Option<TyId>,
    span: Span,
}

impl Checker<'_> {
    pub(super) fn check_call(
        &mut self,
        expr: HirExprId,
        callee: HirExprId,
        args: &[HirExprId],
        expected: Option<TyId>,
        flow: &mut Flow,
        span: Span,
    ) -> TyId {
        let (function, supplied_trait_ref, inferred_self) = match self
            .body()
            .expr(callee)
            .kind
            .clone()
        {
            ExprKind::Path {
                res:
                    Res::Function(definition)
                    | Res::AssociatedFunction {
                        function: definition,
                        ..
                    },
                ..
            } => (Some(definition), None, None),
            ExprKind::Path {
                res:
                    Res::TraitFunction {
                        function,
                        trait_ref,
                    },
                ..
            } => (Some(function), Some(trait_ref), None),
            ExprKind::Path {
                res: Res::InferredTraitFunction { function, self_ty },
                ..
            } => (Some(function), None, Some(self_ty)),
            _ => {
                let ty = self.infer_expr(callee, None, flow);
                let ty = self.resolve_deep(ty);
                if let Some(closure) = self.closure_of_ty(ty) {
                    return self.check_closure_call(expr, callee, closure, args, flow, span);
                }
                if let Some(result) =
                    self.check_fn_trait_param_call(expr, callee, ty, args, flow, span)
                {
                    return result;
                }
                if let Some(result) = self.check_indirect_call(ty, args, flow, span) {
                    return result;
                }
                if !self.is_error(ty) {
                    self.error(
                        codes::E3006,
                        self.body().expr(callee).span,
                        "this expression is not callable",
                    )
                    .help(
                        "call a function item, or call through a `func(...)` or `*raw extern \"c\" func(...)` pointer",
                    )
                    .emit();
                }
                (None, None, None)
            }
        };

        let Some(function) = function else {
            for arg in args {
                self.infer_expr(*arg, None, flow);
            }
            return self.error_ty();
        };

        if self.hir.is_host_function(function) {
            self.check_host_call(function, span);
        }
        if self.hir.is_macro_helper(function) {
            self.check_macro_helper_call(function, span);
        }

        if self.hir.definitions().kind(function) != DefKind::TraitMethod {
            let is_unsafe = self
                .signature(function)
                .is_some_and(|signature| signature.is_unsafe);
            let name = self.hir.definitions().name(function);
            if self.hir.extern_function(function).is_some() {
                self.require_unsafe_extern_call(span, is_unsafe, name);
            } else {
                self.require_unsafe_call(span, is_unsafe, name);
            }
        }

        let explicit = self
            .body()
            .expr_args(callee)
            .map(|substs| self.hir.ty_ctxt().substs_args(substs));
        let explicit_function = self
            .body()
            .expr_function_args(callee)
            .map(|substs| self.hir.ty_ctxt().substs_args(substs));
        if self.hir.definitions().kind(function) == DefKind::TraitMethod {
            return self.check_symbolic_trait_call(
                TraitFunctionCall {
                    expr,
                    function,
                    trait_ref: supplied_trait_ref,
                    inferred_self,
                    args,
                    explicit: explicit_function.as_deref(),
                    expected,
                    span,
                },
                flow,
            );
        }
        let from_impl = self.impl_of_function(function).is_some();
        let associated_self = self.body().expr_associated_self(callee);
        let (seed, const_seed) = if from_impl {
            match self.associated_seed(
                function,
                explicit.as_deref(),
                expected,
                associated_self,
                span,
            ) {
                Some(seed) => seed,
                None => {
                    for arg in args {
                        self.infer_expr(*arg, None, flow);
                    }
                    return self.error_ty();
                }
            }
        } else {
            Default::default()
        };
        let explicit_own = explicit_function
            .as_deref()
            .or_else(|| (!from_impl).then_some(explicit.as_deref()).flatten());
        let instantiated = self.instantiate_function_with_consts(
            function,
            &seed,
            &const_seed,
            explicit_own,
            expected,
        );

        let variadic = self
            .hir
            .extern_function(function)
            .is_some_and(|declaration| declaration.variadic);
        let fixed = instantiated.params.len();
        if variadic {
            if args.len() < fixed {
                self.error(
                    codes::E3008,
                    span,
                    format!(
                        "this variadic function requires at least {fixed} argument(s) but {} were supplied",
                        args.len()
                    ),
                )
                .help("pass every fixed parameter, then any number of variadic arguments")
                .emit();
            }
        } else if fixed != args.len() {
            self.error(
                codes::E3008,
                span,
                format!(
                    "this function takes {fixed} argument(s) but {} were supplied",
                    args.len()
                ),
            )
            .help("pass exactly one argument for each parameter")
            .emit();
        }

        for (index, arg) in args.iter().enumerate() {
            match instantiated.params.get(index) {
                Some(expected) => self.check_expr(*arg, *expected, flow),
                None => {
                    let ty = self.infer_expr(*arg, None, flow);
                    if variadic
                        && !self.is_error(ty)
                        && self.hir.ty_ctxt().variadic_promotion(ty).is_none()
                    {
                        let text = self.ty_text(ty);
                        self.error(
                            codes::E3088,
                            self.body().expr(*arg).span,
                            format!("`{text}` cannot be passed through `...`"),
                        )
                        .help(
                            "pass an integer, `f64`, or a thin raw pointer; C applies the default argument promotions",
                        )
                        .emit();
                    }
                }
            }
        }

        match self.finish_function_instantiation(expr, function, instantiated, span) {
            Some((_, ret, _)) => ret,
            None => self.error_ty(),
        }
    }

    /// Checks a call through a raw C function pointer.
    ///
    /// Returns `None` when `callee_ty` is not a raw pointer to a C function
    /// signature, so the caller can report the ordinary not-callable error.
    /// A match returns `Ok` with the call's result type, or `Err` after the
    /// arguments were checked and a diagnostic was emitted.
    /// Rejects a host operation called from an ordinary body.
    ///
    /// A host operation exists only while a macro body runs: it is dispatched by
    /// the compiler against the invocation's tables and authority. A call from
    /// any other body would have no invocation to dispatch into, so it is
    /// reported where it is written instead of failing at run time.
    fn check_host_call(&mut self, function: DefId, span: Span) {
        let owner = self.body().owner;
        if self.hir.supermacro_spec(owner).is_some() || self.hir.is_macro_helper(owner) {
            return;
        }
        let name = self.hir.definitions().name(function);
        let op = self
            .hir
            .host_function(function)
            .map(|declaration| self.interner.resolve(declaration.op).to_owned())
            .unwrap_or_else(|| self.interner.resolve(name).to_owned());
        self.error(
            codes::E2308,
            span,
            format!("the host operation `{op}` is only callable from a macro body"),
        )
        .help("call it from a `@supermacro` function, or use the standard library helper that wraps it")
        .emit();
    }

    /// Rejects a macro helper called from an ordinary body.
    ///
    /// A helper exists to wrap host operations for macro authors. Calling it
    /// outside a macro body would have no invocation to dispatch into, so the
    /// call is reported where it is written; another helper is allowed because
    /// its own callers are checked the same way.
    pub(super) fn check_macro_helper_call(&mut self, function: DefId, span: Span) {
        let owner = self.body().owner;
        if self.hir.supermacro_spec(owner).is_some() || self.hir.is_macro_helper(owner) {
            return;
        }
        let name = self.hir.definitions().name(function);
        self.error(
            codes::E2308,
            span,
            format!(
                "the macro helper `{}` is only callable from a macro body",
                self.interner.resolve(name)
            ),
        )
        .help("call it from a `@supermacro` function, or mark the caller `@macro_helper`")
        .emit();
    }

    fn check_indirect_call(
        &mut self,
        callee_ty: TyId,
        args: &[HirExprId],
        flow: &mut Flow,
        span: Span,
    ) -> Option<TyId> {
        if let Some(definition) = self.hir.ty_ctxt().fn_ptr_parts(callee_ty) {
            if definition.is_unsafe && self.unsafe_depth == 0 {
                self.error(
                    codes::E3070,
                    span,
                    "calling an `unsafe func(...)` pointer requires an `unsafe` block",
                )
                .help("wrap the call in `unsafe { ... }` and establish its preconditions")
                .emit();
            }
            if definition.params.len() != args.len() {
                self.error(
                    codes::E3008,
                    span,
                    format!(
                        "this function pointer takes {} argument(s) but {} were supplied",
                        definition.params.len(),
                        args.len()
                    ),
                )
                .help("pass exactly one argument for each parameter")
                .emit();
            }
            for (index, arg) in args.iter().enumerate() {
                match definition.params.get(index) {
                    Some(expected) => self.check_expr(*arg, *expected, flow),
                    None => {
                        self.infer_expr(*arg, None, flow);
                    }
                }
            }
            return Some(definition.ret);
        }

        let (pointer_kind, signature) = self.hir.ty_ctxt().c_fn_ptr_parts(callee_ty)?;
        if pointer_kind.is_mut() {
            self.error(
                codes::E3089,
                span,
                "a C function pointer cannot be called through a mutable pointer",
            )
            .help("use `*raw extern \"c\" func(...)`; function pointers are read-only")
            .emit();
            for arg in args {
                self.infer_expr(*arg, None, flow);
            }
            return Some(self.error_ty());
        }
        self.require_unsafe_function_pointer(span);

        let fixed = signature.params.len();
        if signature.variadic {
            if args.len() < fixed {
                self.error(
                    codes::E3008,
                    span,
                    format!(
                        "this C function pointer requires at least {fixed} argument(s) but {} were supplied",
                        args.len()
                    ),
                )
                .help("pass every fixed parameter, then any number of variadic arguments")
                .emit();
            }
        } else if fixed != args.len() {
            self.error(
                codes::E3008,
                span,
                format!(
                    "this C function pointer takes {fixed} argument(s) but {} were supplied",
                    args.len()
                ),
            )
            .help("pass exactly one argument for each parameter")
            .emit();
        }

        for (index, arg) in args.iter().enumerate() {
            if let Some(expected) = signature.params.get(index) {
                self.check_expr(*arg, *expected, flow);
                continue;
            }
            let ty = self.infer_expr(*arg, None, flow);
            if signature.variadic
                && !self.is_error(ty)
                && self.hir.ty_ctxt().variadic_promotion(ty).is_none()
            {
                let text = self.ty_text(ty);
                self.error(
                    codes::E3088,
                    self.body().expr(*arg).span,
                    format!("`{text}` cannot be passed through `...`"),
                )
                .help(
                    "pass an integer, `f64`, or a thin raw pointer; C applies the default argument promotions",
                )
                .emit();
            }
        }
        Some(signature.ret)
    }

    /// Checks `T::function(...)` where the function is declared by a bound.
    ///
    /// The implementation is unknown until monomorphization, so the call
    /// records the trait method and its complete substitution instead of a
    /// concrete function.
    fn check_symbolic_trait_call(&mut self, call: TraitFunctionCall<'_>, flow: &mut Flow) -> TyId {
        let TraitFunctionCall {
            expr,
            function,
            trait_ref: supplied_trait_ref,
            inferred_self,
            args,
            explicit,
            expected,
            span,
        } = call;
        let Some(trait_def) = self.hir.definitions().get(function).parent else {
            self.error(
                codes::E2018,
                span,
                "this trait method has no declaring trait",
            )
            .emit();
            return self.error_ty();
        };
        let Some(declaration) = self.hir.trait_definition(trait_def) else {
            return self.error_ty();
        };
        let Some(method) = declaration
            .methods
            .iter()
            .find(|method| method.def == function)
            .cloned()
        else {
            return self.error_ty();
        };
        self.require_unsafe_call(span, method.is_unsafe, method.name);
        let inferred_ref = inferred_self.map(|self_ty| {
            let args: Vec<GenericArg> = declaration
                .generics
                .params
                .iter()
                .skip(1)
                .map(|parameter| match parameter.kind {
                    GenericParamKind::Type(_) => {
                        GenericArg::Type(self.infer.fresh_ty_var(self.hir.ty_ctxt()))
                    }
                    GenericParamKind::Const { .. } => {
                        GenericArg::Const(self.infer.fresh_const_var())
                    }
                })
                .collect();
            TraitRef::new(trait_def, self_ty, self.hir.ty_ctxt().generic_substs(&args))
        });
        let Some(trait_ref) = inferred_ref
            .or(supplied_trait_ref)
            .or_else(|| self.visible_trait_ref(trait_def))
        else {
            for arg in args {
                self.infer_expr(*arg, None, flow);
            }
            return self.error_ty();
        };
        let Some(instantiated) =
            self.instantiate_trait_method(trait_ref, &method, explicit, expected)
        else {
            for arg in args {
                self.infer_expr(*arg, None, flow);
            }
            return self.error_ty();
        };
        match self.finish_trait_method_call(expr, instantiated, &method, args, flow, span) {
            Some((_, ret, _)) => ret,
            None => self.error_ty(),
        }
    }

    /// Finds the one visible bound that provides `trait_def`.
    ///
    /// A call through a type parameter is only meaningful when a single bound
    /// fixes the implementing type. Two bounds for the same trait leave the
    /// self type undecided, so the call is ambiguous.
    fn visible_trait_ref(&mut self, trait_def: DefId) -> Option<TraitRef> {
        let owner = self.owner?;
        let mut found: Vec<TraitRef> = Vec::new();
        for parameter in self.hir.flattened_generics(owner) {
            let Some(param) = parameter.ty_param() else {
                continue;
            };
            for trait_ref in self.visible_traits(param) {
                if trait_ref.trait_def == trait_def && !found.contains(&trait_ref) {
                    found.push(trait_ref);
                }
            }
        }
        match found.len() {
            1 => found.pop(),
            0 => {
                let name = self
                    .interner
                    .resolve(self.hir.definitions().name(trait_def));
                self.error(
                    codes::E3039,
                    self.hir.definitions().get(owner).span,
                    format!("the trait `{name}` is not visible in this body"),
                )
                .help("add the trait to the type parameter's bounds")
                .emit();
                None
            }
            _ => {
                let name = self
                    .interner
                    .resolve(self.hir.definitions().name(trait_def));
                self.error(
                    codes::E3040,
                    self.hir.definitions().get(owner).span,
                    format!("more than one bound provides the trait `{name}`"),
                )
                .help("remove one of the bounds, or call the function on a concrete type")
                .emit();
                None
            }
        }
    }

    /// Checks arguments and assembles one trait method call.
    ///
    /// `method.signature` excludes the receiver, so `params` are the trait and
    /// method parameters in declaration order. The complete substitution is
    /// recorded on `expr` for monomorphization.
    pub(super) fn finish_trait_method_call(
        &mut self,
        expr: HirExprId,
        instantiated: super::generics::Instantiated,
        method: &TraitMethodDef,
        args: &[HirExprId],
        flow: &mut Flow,
        span: Span,
    ) -> Option<(Vec<TyId>, TyId, seal_ty::SubstsId)> {
        if instantiated.params.len() != args.len() {
            self.error(
                codes::E3028,
                span,
                format!(
                    "method `{}` takes {} argument(s) but {} were supplied",
                    self.interner.resolve(method.name),
                    instantiated.params.len(),
                    args.len()
                ),
            )
            .help("pass exactly one argument for each parameter after the receiver")
            .emit();
        }
        for (index, arg) in args.iter().enumerate() {
            match instantiated.params.get(index) {
                Some(expected) => self.check_expr(*arg, *expected, flow),
                None => {
                    self.infer_expr(*arg, None, flow);
                }
            }
        }
        let args_ty = self.finish_arguments(&instantiated.generics, &instantiated.args, span)?;
        let substs = self.hir.ty_ctxt().generic_substs(&args_ty);
        // The substituted signature may name `Self::Name`; normalize every
        // parameter and the result so the call records the chosen types, not a
        // projection that monomorphization or borrow checking cannot resolve.
        let params: Vec<TyId> = method
            .signature
            .params
            .iter()
            .map(|parameter| {
                let substituted = self.substitute(*parameter, substs);
                self.normalize(substituted)
            })
            .collect();
        let substituted_ret = self.substitute(method.signature.ret, substs);
        let ret = self.normalize(substituted_ret);
        self.record_instantiation(expr, Instance::new(method.def, substs));
        Some((params, ret, substs))
    }
}
