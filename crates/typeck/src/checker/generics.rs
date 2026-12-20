//! Generic signature instantiation, inference, and bound checking.

use seal_def::{DefId, DefKind};
use seal_error_codes as codes;
use seal_hash::{FxHashMap, FxHashSet};
use seal_span::Span;
use seal_ty::{
    AdtId, Bound, ConstArg, ConstParamId, GenericArg, GenericParamDef, GenericParamKind, Instance,
    ParamTyId, Sizedness, SubstsId, TraitRef, TyId, TyKind,
};

use super::Checker;
use super::trait_solver::Proof;

/// A signature with fresh or pre-matched arguments substituted.
pub(super) struct Instantiated {
    /// One argument per flattened generic parameter.
    pub(super) args: Vec<GenericArg>,
    /// The flattened generic parameter declarations.
    pub(super) generics: Vec<GenericParamDef>,
    /// Parameter types after substitution.
    pub(super) params: Vec<TyId>,
    /// The return type after substitution and normalization.
    pub(super) ret: TyId,
}

/// The result of evaluating one generic bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoundOutcome {
    /// The argument satisfies the bound.
    Satisfied,
    /// The argument is not sized and the bound requires `Sized`.
    NotSized,
    /// The argument does not satisfy a `Copy` bound.
    NotCopy,
    /// No implementation proves a trait bound.
    TraitMissing,
    /// More than one implementation could prove a trait bound.
    TraitAmbiguous,
    /// Proving a trait bound exceeded the recursion limit.
    TraitRecursive,
}

impl Checker<'_> {
    /// Checks the own type arguments of every declared trait reference.
    ///
    /// Bounds and impl headers are declarations, not values, so `storage_ty`
    /// never sees their arguments. A trait parameter is sized by default: an
    /// unsized argument is rejected unless the trait declares that parameter
    /// with `?Sized`. Relaxed parameters admit views such as `str`, `[T]`, and
    /// `dyn Trait`, which the trait can lend through references.
    pub(super) fn validate_bound_arguments(&mut self) {
        for (definition, data) in self.hir.definitions().iter_enumerated() {
            let Some(generics) = self.hir.generics(definition) else {
                continue;
            };
            for parameter in generics.params {
                for bound in &parameter.bounds {
                    let Bound::Trait(trait_ref) = bound else {
                        continue;
                    };
                    self.validate_trait_argument_sizes(*trait_ref, data.span);
                }
            }
        }
        for implementation in self.hir.trait_impls() {
            let span = self.hir.definitions().get(implementation.def).span;
            self.validate_trait_argument_sizes(implementation.trait_ref, span);
        }
        for (definition, data) in self.hir.definitions().iter_enumerated() {
            if data.kind != DefKind::Trait {
                continue;
            }
            let Some(trait_definition) = self.hir.trait_definition(definition) else {
                continue;
            };
            for supertrait in &trait_definition.supertraits {
                self.validate_trait_argument_sizes(*supertrait, data.span);
            }
        }
    }

    /// Normalizes every implementation header, evaluating closed const
    /// expressions before header validation or trait selection reads it.
    pub(super) fn normalize_impl_headers(&mut self) {
        let implementations = self.hir.trait_impls();
        let tcx = self.hir.ty_ctxt();
        for implementation in implementations {
            let env = self.hir.param_env(implementation.def);
            let mut trait_ref = implementation.trait_ref;
            let self_ty = tcx
                .normalize_with_const(trait_ref.self_ty, &env, self.evaluator)
                .ty;
            let arguments = tcx.substs_args(trait_ref.args);
            let mut changed = self_ty != trait_ref.self_ty;
            let normalized: Vec<GenericArg> = arguments
                .into_iter()
                .map(|argument| match argument {
                    GenericArg::Type(ty) => {
                        let normalized = tcx.normalize_with_const(ty, &env, self.evaluator).ty;
                        changed |= normalized != ty;
                        GenericArg::Type(normalized)
                    }
                    GenericArg::Const(value) => {
                        let normalized = tcx.normalize_const_arg(value, &env, self.evaluator);
                        changed |= normalized != value;
                        GenericArg::Const(normalized)
                    }
                })
                .collect();
            if changed {
                trait_ref.self_ty = self_ty;
                trait_ref.args = tcx.generic_substs(&normalized);
            }
            let bindings = tcx.bindings_entries(trait_ref.bindings);
            let normalized_bindings: Vec<(DefId, TyId)> = bindings
                .iter()
                .map(|(assoc, ty)| {
                    let normalized = tcx.normalize_with_const(*ty, &env, self.evaluator).ty;
                    changed |= normalized != *ty;
                    (*assoc, normalized)
                })
                .collect();
            if normalized_bindings != bindings {
                trait_ref.bindings = tcx.bindings(&normalized_bindings);
            }
            if changed {
                tcx.set_trait_impl_header(implementation.def, trait_ref);
            }
        }
    }

    /// Rejects const expressions in implementation headers.
    ///
    /// An impl pattern selects candidates before generic bodies are checked.
    /// Its const arguments must therefore be concrete values or bare const
    /// parameters declared by the impl itself. A compound expression, a
    /// projection, or a parameter from another owner would make overlap
    /// checking depend on symbolic arithmetic.
    pub(super) fn validate_impl_const_args(&mut self) {
        let implementations = self.hir.trait_impls();
        for implementation in implementations {
            let span = self.hir.definitions().get(implementation.def).span;
            self.validate_impl_const_type(
                implementation.trait_ref.self_ty,
                implementation.def,
                span,
            );
            let args = self
                .hir
                .ty_ctxt()
                .substs_args(implementation.trait_ref.args);
            for arg in args {
                if let GenericArg::Const(const_arg) = arg {
                    self.validate_impl_const_arg(const_arg, implementation.def, span);
                } else if let GenericArg::Type(ty) = arg {
                    self.validate_impl_const_type(ty, implementation.def, span);
                }
            }
            let bounded = self.impl_bound_const_params(
                implementation.trait_ref.self_ty,
                Some(implementation.trait_ref.args),
            );
            self.validate_impl_const_parameters(&implementation.generics, &bounded);
        }
        let inherent: Vec<_> = self
            .hir
            .inherent_impls()
            .iter()
            .map(|implementation| (implementation.self_ty, implementation.generics.clone()))
            .collect();
        for (self_ty, generics) in inherent {
            let bounded = self.impl_bound_const_params(self_ty, None);
            self.validate_impl_const_parameters(&generics, &bounded);
        }
    }

    /// Returns every const parameter determined by an implementation header.
    fn impl_bound_const_params(
        &self,
        self_ty: TyId,
        trait_args: Option<seal_ty::SubstsId>,
    ) -> FxHashSet<seal_ty::ConstParamId> {
        let tcx = self.hir.ty_ctxt();
        let mut params: FxHashSet<seal_ty::ConstParamId> =
            tcx.free_const_params(self_ty).into_iter().collect();
        if let Some(args) = trait_args {
            params.extend(tcx.free_const_params_in_args(args));
        }
        params
    }

    /// Rejects an implementation const parameter that its header does not name.
    ///
    /// The header is the only input that selects an implementation. A const
    /// parameter that appears in neither the self type nor the trait arguments
    /// has no value at selection time, so the implementation could never be
    /// chosen or overlap-checked coherently.
    fn validate_impl_const_parameters(
        &mut self,
        generics: &seal_ty::Generics,
        bounded: &FxHashSet<seal_ty::ConstParamId>,
    ) {
        for parameter in &generics.params {
            let seal_ty::GenericParamKind::Const { param, .. } = parameter.kind else {
                continue;
            };
            if bounded.contains(&param) {
                continue;
            }
            let span = self.hir.definitions().get(parameter.def).name_span;
            let name = self.interner.resolve(parameter.name);
            self.error(
                codes::E3159,
                span,
                format!(
                    "the const parameter `{name}` is not determined by the header of this implementation"
                ),
            )
            .help(format!(
                "use `{name}` in the self type or trait arguments of this implementation, or remove it"
            ))
            .emit();
        }
    }

    /// Walks a type written in an implementation header looking for symbolic
    /// const arguments.
    fn validate_impl_const_type(&mut self, ty: TyId, impl_def: DefId, span: Span) {
        if self.is_error(ty) {
            return;
        }
        let tcx = self.hir.ty_ctxt();
        match tcx.kind(ty) {
            TyKind::Array { element, length } => {
                self.validate_impl_const_type(element, impl_def, span);
                self.validate_impl_const_arg(length, impl_def, span);
            }
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                self.validate_impl_const_type(pointee, impl_def, span);
            }
            TyKind::Slice { element } => {
                self.validate_impl_const_type(element, impl_def, span);
            }
            TyKind::Tuple(tuple) => {
                let elements = tcx.tuple_elements(tuple);
                for element in elements {
                    self.validate_impl_const_type(element, impl_def, span);
                }
            }
            TyKind::Adt { args, .. } | TyKind::Dyn { args, .. } => {
                let args = tcx.substs_args(args);
                for arg in args {
                    match arg {
                        GenericArg::Type(inner) => {
                            self.validate_impl_const_type(inner, impl_def, span);
                        }
                        GenericArg::Const(const_arg) => {
                            self.validate_impl_const_arg(const_arg, impl_def, span);
                        }
                    }
                }
            }
            TyKind::Projection { self_ty, args, .. } => {
                self.validate_impl_const_type(self_ty, impl_def, span);
                let args = tcx.substs_args(args);
                for arg in args {
                    match arg {
                        GenericArg::Type(inner) => {
                            self.validate_impl_const_type(inner, impl_def, span);
                        }
                        GenericArg::Const(const_arg) => {
                            self.validate_impl_const_arg(const_arg, impl_def, span);
                        }
                    }
                }
            }
            TyKind::FnPtr(_) => {
                if let Some(definition) = tcx.fn_ptr_parts(ty) {
                    for param in definition.params {
                        self.validate_impl_const_type(param, impl_def, span);
                    }
                    self.validate_impl_const_type(definition.ret, impl_def, span);
                }
            }
            TyKind::FnSig(id) => {
                let definition = tcx.fn_sig(id);
                for param in definition.params {
                    self.validate_impl_const_type(param, impl_def, span);
                }
                self.validate_impl_const_type(definition.ret, impl_def, span);
            }
            _ => {}
        }
    }

    /// Validates one const argument written in an implementation header.
    fn validate_impl_const_arg(&mut self, arg: ConstArg, impl_def: DefId, span: Span) {
        match arg {
            ConstArg::Param(id) => {
                let owner = self.hir.ty_ctxt().const_param_data(id).owner;
                if owner != impl_def {
                    self.error(
                        codes::E3159,
                        span,
                        "the const argument in an implementation header must be a concrete value or a parameter of this implementation",
                    )
                    .help("use a literal value or a const parameter declared by this impl")
                    .emit();
                }
            }
            ConstArg::Unevaluated { def, args } => {
                if self.impl_const_expr_is_closed(args) {
                    return;
                }
                let expr_span = self.hir.definitions().get(def).span;
                self.error(
                    codes::E3160,
                    expr_span,
                    "a const expression is not allowed in an implementation header",
                )
                .help("write a concrete value or a bare const parameter in the header")
                .emit();
            }
            ConstArg::Hole { .. } | ConstArg::Infer(_) => {
                self.error(
                    codes::E3159,
                    span,
                    "a const argument in an implementation header needs a concrete value",
                )
                .help("write a literal value or a const parameter declared by this impl")
                .emit();
            }
            ConstArg::Value { .. } | ConstArg::Error => {}
        }
    }

    /// Returns `true` when every argument visible to a header expression is a
    /// concrete value, so an evaluator would normalize the expression to a
    /// scalar instead of leaving it dependent on a generic parameter.
    fn impl_const_expr_is_closed(&self, args: SubstsId) -> bool {
        let tcx = self.hir.ty_ctxt();
        tcx.substs_args(args).iter().all(|argument| match argument {
            GenericArg::Type(ty) => !tcx.contains_param(*ty) && !self.type_depends_on_const(*ty),
            GenericArg::Const(ConstArg::Value { ty, .. }) => {
                !tcx.contains_param(*ty) && !self.type_depends_on_const(*ty)
            }
            GenericArg::Const(ConstArg::Error) => true,
            GenericArg::Const(
                ConstArg::Param(_)
                | ConstArg::Unevaluated { .. }
                | ConstArg::Hole { .. }
                | ConstArg::Infer(_),
            ) => false,
        })
    }

    /// Checks that every implementation also implements the supertraits of
    /// its trait for the same instantiated self type.
    ///
    /// A supertrait is a promise the implementation makes: proving `T: Ord`
    /// also proves `T: Eq` and `T: PartialOrd`, so an `Ord` implementation
    /// without the supertraits would make the proof unsound. Each impl is
    /// checked under its own parameter environment, so conditional bounds on
    /// its parameters can discharge a conditional supertrait implementation.
    pub(super) fn validate_impl_supertraits(&mut self) {
        let implementations = self.hir.trait_impls();
        for implementation in implementations {
            let Some(declaration) = self
                .hir
                .trait_definition(implementation.trait_ref.trait_def)
            else {
                continue;
            };
            if declaration.supertraits.is_empty() {
                continue;
            }
            let saved_env =
                std::mem::replace(&mut self.env, self.hir.param_env(implementation.def));
            let saved_cache = std::mem::take(&mut self.proof_cache);
            let span = self.hir.definitions().get(implementation.def).span;
            let trait_name = self
                .interner
                .resolve(
                    self.hir
                        .definitions()
                        .name(implementation.trait_ref.trait_def),
                )
                .to_owned();
            let type_name = self.ty_text(implementation.trait_ref.self_ty);
            for supertrait in &declaration.supertraits {
                let Some(goal) = self
                    .hir
                    .ty_ctxt()
                    .instantiate_supertrait(*supertrait, implementation.trait_ref)
                else {
                    continue;
                };
                if self.is_error(goal.self_ty) {
                    continue;
                }
                match self.prove_trait(goal) {
                    Proof::Proven => {}
                    Proof::Missing => {
                        let required = self.display_trait_ref(goal);
                        self.error(
                            codes::E3153,
                            span,
                            format!(
                                "the implementation of `{trait_name}` for `{type_name}` requires `{required}`, which `{type_name}` does not implement"
                            ),
                        )
                        .help(format!(
                            "implement `{required}` for `{type_name}`, or remove this implementation"
                        ))
                        .emit();
                    }
                    Proof::Ambiguous => {
                        let required = self.display_trait_ref(goal);
                        self.error(
                            codes::E3153,
                            span,
                            format!("the supertrait `{required}` is ambiguous for `{type_name}`"),
                        )
                        .help("remove one of the overlapping implementations")
                        .emit();
                    }
                    Proof::Recursive => {
                        let required = self.display_trait_ref(goal);
                        self.error(
                            codes::E3153,
                            span,
                            format!(
                                "proving the supertrait `{required}` for `{type_name}` exceeded the recursion limit"
                            ),
                        )
                        .help("break the cycle in the conditional implementations")
                        .emit();
                    }
                }
            }
            self.env = saved_env;
            self.proof_cache = saved_cache;
        }
    }

    fn validate_trait_argument_sizes(&mut self, trait_ref: TraitRef, span: Span) {
        if !self.validated_trait_arguments.insert(trait_ref) {
            return;
        }
        // Function traits validate their own shape during lowering: the first
        // argument is a tuple and the result is checked for `Sized` there.
        if self.hir.is_fn_trait(trait_ref.trait_def) {
            return;
        }
        // A trait argument is positional in the trait's own parameters after
        // `Self`. A parameter declared with `?Sized` accepts an unsized type;
        // a sized parameter keeps the default `Sized` requirement.
        let parameters: Vec<GenericParamDef> = self
            .hir
            .trait_definition(trait_ref.trait_def)
            .map(|definition| {
                definition
                    .generics
                    .params
                    .iter()
                    .filter(|parameter| !parameter.is_self)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        for (index, argument) in self
            .hir
            .ty_ctxt()
            .substs_args(trait_ref.args)
            .into_iter()
            .enumerate()
        {
            let GenericArg::Type(argument) = argument else {
                continue;
            };
            if self.is_error(argument) {
                continue;
            }
            let relaxed = parameters
                .get(index)
                .and_then(GenericParamDef::ty_param)
                .is_some_and(|param| {
                    self.hir.ty_ctxt().param_sizedness(param) == Sizedness::MaybeUnsized
                });
            if !relaxed && !self.is_sized(argument) {
                self.report_unsized(span, argument, "trait argument");
            }
        }
    }

    /// Creates one type argument for each visible parameter.
    ///
    /// Parameters already bound by an impl header use the matched type.
    /// Explicit method arguments fill the method's own parameters. Everything
    /// else becomes a fresh inference variable.
    ///
    /// An explicit list is always complete: HIR fills trailing defaults before
    /// recording a substitution, so this layer never sees a partial list.
    pub(super) fn instantiate_arguments(
        &mut self,
        generics: &[GenericParamDef],
        seed: &FxHashMap<ParamTyId, TyId>,
        const_seed: &FxHashMap<ConstParamId, ConstArg>,
        explicit_own: Option<&[GenericArg]>,
        own_start: usize,
    ) -> Vec<GenericArg> {
        let mut args = Vec::with_capacity(generics.len());
        for (index, parameter) in generics.iter().enumerate() {
            let explicit = if index >= own_start {
                explicit_own.and_then(|explicit| explicit.get(index - own_start).copied())
            } else {
                None
            };
            let argument = match parameter.kind {
                GenericParamKind::Type(param) => {
                    if let Some(argument) = seed.get(&param).copied() {
                        GenericArg::Type(argument)
                    } else {
                        match explicit {
                            Some(GenericArg::Type(argument)) => GenericArg::Type(argument),
                            Some(GenericArg::Const(ConstArg::Error)) | None => {
                                GenericArg::Type(self.infer.fresh_ty_var(self.hir.ty_ctxt()))
                            }
                            Some(GenericArg::Const(_)) => {
                                self.report_argument_kind_mismatch(parameter);
                                GenericArg::Type(self.error_ty())
                            }
                        }
                    }
                }
                GenericParamKind::Const { param, .. } => {
                    if let Some(argument) = const_seed.get(&param).copied() {
                        GenericArg::Const(argument)
                    } else {
                        match explicit {
                            Some(GenericArg::Const(ConstArg::Hole { .. })) => {
                                GenericArg::Const(self.infer.fresh_const_var())
                            }
                            Some(GenericArg::Const(argument)) => GenericArg::Const(argument),
                            Some(GenericArg::Type(_)) => {
                                self.report_argument_kind_mismatch(parameter);
                                GenericArg::Const(ConstArg::Error)
                            }
                            None => GenericArg::Const(self.infer.fresh_const_var()),
                        }
                    }
                }
            };
            args.push(argument);
        }
        args
    }

    /// Reports an explicit argument whose kind does not match its parameter.
    fn report_argument_kind_mismatch(&mut self, parameter: &GenericParamDef) {
        let span = self.hir.definitions().get(parameter.def).name_span;
        let name = self.interner.resolve(parameter.name).to_owned();
        let (found, expected) = match parameter.kind {
            GenericParamKind::Type(_) => ("a const argument", "a type argument"),
            GenericParamKind::Const { .. } => ("a type argument", "a const argument"),
        };
        self.error(
            codes::E3157,
            span,
            format!("`{name}` takes {expected}, but {found} was supplied"),
        )
        .help(format!("supply {expected} for `{name}`"))
        .emit();
    }

    /// Reports a call to a function whose signature was never built.
    ///
    /// Every declaration records its signature with the headers, so this means
    /// a compiler invariant broke, not a program error. Reporting it through the
    /// diagnostic context keeps the reason and the definition visible instead of
    /// aborting with a bare panic.
    fn bug_missing_signature(&self, function: DefId) -> ! {
        let definition = self.hir.definitions().get(function);
        self.dcx.bug(format!(
            "`{}` (kind {:?}, body: {}, parent: {:?}) is used before its signature was built",
            self.interner.resolve(definition.name),
            definition.kind,
            self.hir.body_id_of(function).is_some(),
            definition.parent
        ))
    }

    /// Instantiates a function's declared signature.
    pub(super) fn instantiate_function(
        &mut self,
        function: DefId,
        seed: &FxHashMap<ParamTyId, TyId>,
        explicit_own: Option<&[GenericArg]>,
        expected: Option<TyId>,
    ) -> Instantiated {
        self.instantiate_function_with_consts(
            function,
            seed,
            &FxHashMap::default(),
            explicit_own,
            expected,
        )
    }

    /// Instantiates a function with pre-matched const arguments as well.
    pub(super) fn instantiate_function_with_consts(
        &mut self,
        function: DefId,
        seed: &FxHashMap<ParamTyId, TyId>,
        const_seed: &FxHashMap<ConstParamId, ConstArg>,
        explicit_own: Option<&[GenericArg]>,
        expected: Option<TyId>,
    ) -> Instantiated {
        let signature = match self.signature(function) {
            Some(signature) => signature.clone(),
            None => self.bug_missing_signature(function),
        };
        let own_count = self
            .hir
            .generics(function)
            .map(|generics| generics.params.len())
            .unwrap_or(0);
        let own_start = signature.generics.len().saturating_sub(own_count);
        let args = self.instantiate_arguments(
            &signature.generics,
            seed,
            const_seed,
            explicit_own,
            own_start,
        );
        self.register_argument_bounds(&signature.generics, &args);
        let substs = self.hir.ty_ctxt().generic_substs(&args);
        let params: Vec<TyId> = signature
            .params
            .iter()
            .map(|parameter| {
                let substituted = self.hir.ty_ctxt().substitute(*parameter, substs);
                self.normalize(substituted)
            })
            .collect();
        let substituted_ret = self.hir.ty_ctxt().substitute(signature.ret, substs);
        let ret = self.normalize(substituted_ret);
        if let Some(expected) = expected {
            let _ = self.infer.unify(self.hir.ty_ctxt(), expected, ret);
        }
        Instantiated {
            args,
            generics: signature.generics,
            params,
            ret,
        }
    }

    /// Instantiates a trait method through a concrete trait reference.
    pub(super) fn instantiate_trait_method(
        &mut self,
        trait_ref: TraitRef,
        method: &seal_ty::TraitMethodDef,
        explicit_own: Option<&[GenericArg]>,
        expected: Option<TyId>,
    ) -> Option<Instantiated> {
        let declaration = self.hir.trait_definition(trait_ref.trait_def)?;
        let mut generics = declaration.generics.params.clone();
        generics.extend(method.generics.params.iter().cloned());
        let mut seed = FxHashMap::default();
        let self_param = generics.first().and_then(GenericParamDef::ty_param)?;
        seed.insert(self_param, trait_ref.self_ty);
        let trait_args = self.hir.ty_ctxt().substs_args(trait_ref.args);
        let mut const_seed = FxHashMap::default();
        let own_start = declaration.generics.params.len();
        for (parameter, argument) in declaration.generics.params.iter().skip(1).zip(trait_args) {
            match parameter.kind {
                GenericParamKind::Type(param) => match argument {
                    GenericArg::Type(ty) => {
                        seed.insert(param, ty);
                    }
                    GenericArg::Const(_) => {}
                },
                GenericParamKind::Const { param, .. } => match argument {
                    GenericArg::Const(value) => {
                        const_seed.insert(param, value);
                    }
                    GenericArg::Type(_) => {}
                },
            }
        }
        let args =
            self.instantiate_arguments(&generics, &seed, &const_seed, explicit_own, own_start);
        self.register_argument_bounds(&generics, &args);
        let substs = self.hir.ty_ctxt().generic_substs(&args);
        // The substituted signature may name `Self::Name`. Instantiating the
        // method replaced `Self` with the receiver's type, so the projection is
        // resolvable here, and every caller expects the chosen type.
        let params: Vec<TyId> = method
            .signature
            .params
            .iter()
            .map(|parameter| {
                let substituted = self.hir.ty_ctxt().substitute(*parameter, substs);
                self.normalize(substituted)
            })
            .collect();
        let substituted_ret = self.hir.ty_ctxt().substitute(method.signature.ret, substs);
        let ret = self.normalize(substituted_ret);
        if let Some(expected) = expected {
            let _ = self.infer.unify(self.hir.ty_ctxt(), expected, ret);
        }
        Some(Instantiated {
            args,
            generics,
            params,
            ret,
        })
    }

    /// Resolves, checks, and records one complete function instantiation.
    ///
    /// Returns the instantiated parameter and return types plus the complete
    /// substitution. `None` means a diagnostic made the call unusable.
    pub(super) fn finish_function_instantiation(
        &mut self,
        expr: seal_hir::HirExprId,
        function: DefId,
        instantiated: Instantiated,
        span: Span,
    ) -> Option<(Vec<TyId>, TyId, SubstsId)> {
        let args = self.finish_arguments(&instantiated.generics, &instantiated.args, span)?;
        let substs = self.hir.ty_ctxt().generic_substs(&args);
        let signature = match self.signature(function) {
            Some(signature) => signature.clone(),
            None => self.bug_missing_signature(function),
        };
        // A call's parameter and result types are what the caller sees. A
        // projection the signature declared for a parameter is resolved through
        // the instantiation, so the call is checked against the chosen type.
        let params: Vec<TyId> = signature
            .params
            .iter()
            .map(|parameter| {
                let substituted = self.hir.ty_ctxt().substitute(*parameter, substs);
                self.normalize(substituted)
            })
            .collect();
        let substituted_ret = self.hir.ty_ctxt().substitute(signature.ret, substs);
        let ret = self.normalize(substituted_ret);
        self.record_instantiation(expr, Instance::new(function, substs));
        Some((params, ret, substs))
    }

    /// Resolves arguments, reports unbound parameters, and checks bounds.
    ///
    /// `None` means at least one diagnostic was emitted. A complete list is
    /// expected: HIR has already filled every trailing default.
    pub(super) fn finish_arguments(
        &mut self,
        generics: &[GenericParamDef],
        args: &[GenericArg],
        span: Span,
    ) -> Option<Vec<GenericArg>> {
        // An argument may be an associated type the caller named; its bounds are
        // checked against the type it resolves to, so normalization happens before
        // the proof and before the argument is recorded.
        let resolved: Vec<GenericArg> = args
            .iter()
            .map(|argument| match *argument {
                GenericArg::Type(ty) => GenericArg::Type(self.normalize_deep(ty)),
                GenericArg::Const(value) => GenericArg::Const(self.normalize_const_arg(value)),
            })
            .collect();
        let unresolved: Vec<&GenericParamDef> = generics
            .iter()
            .zip(&resolved)
            .filter_map(|(parameter, argument)| {
                let unresolved = match argument {
                    GenericArg::Type(ty) => self.contains_infer(*ty),
                    GenericArg::Const(value) => self.const_arg_contains_infer(*value),
                };
                unresolved.then_some(parameter)
            })
            .collect();
        if !unresolved.is_empty() {
            self.report_unresolved(&unresolved, span);
            return None;
        }
        let substs = self.hir.ty_ctxt().generic_substs(&resolved);
        let mut valid = true;
        for (parameter, argument) in generics.iter().zip(&resolved) {
            match argument {
                GenericArg::Type(argument) => {
                    let argument = *argument;
                    if self.is_error(argument) {
                        continue;
                    }
                    // A trait's implicit `Self` may be a trait object: the object type
                    // is unsized by construction and dispatch never stores it by value.
                    let Some(param) = parameter.ty_param() else {
                        continue;
                    };
                    let relaxed =
                        self.hir.ty_ctxt().param_sizedness(param) == Sizedness::MaybeUnsized;
                    if !parameter.is_self && !relaxed && !self.is_sized(argument) {
                        self.report_unsized(span, argument, "type argument");
                        valid = false;
                        continue;
                    }
                    for bound in &parameter.bounds {
                        if !self.check_bound(parameter, argument, bound, substs, span) {
                            valid = false;
                        }
                    }
                }
                GenericArg::Const(argument) => {
                    let GenericParamKind::Const { ty: expected, .. } = parameter.kind else {
                        self.report_argument_kind_mismatch(parameter);
                        valid = false;
                        continue;
                    };
                    let actual = match argument {
                        ConstArg::Value { ty, .. } => *ty,
                        ConstArg::Param(param) => self.hir.ty_ctxt().const_param_data(*param).ty,
                        ConstArg::Unevaluated { def, .. } => {
                            self.hir.body_ret(*def).unwrap_or(expected)
                        }
                        ConstArg::Error | ConstArg::Infer(_) | ConstArg::Hole { .. } => continue,
                    };
                    if !self.hir.ty_ctxt().same_type(expected, actual) {
                        self.error(
                            codes::E3155,
                            span,
                            format!(
                                "the const argument has type `{}`, expected `{}`",
                                self.ty_text(actual),
                                self.ty_text(expected)
                            ),
                        )
                        .emit();
                        valid = false;
                    }
                }
            }
        }
        valid.then_some(resolved)
    }

    /// Resolves and records one generic aggregate literal.
    pub(super) fn finish_aggregate_instantiation(
        &mut self,
        expr: seal_hir::HirExprId,
        definition: DefId,
        generics: &[GenericParamDef],
        args: &[GenericArg],
        span: Span,
    ) -> Option<Vec<GenericArg>> {
        let args = self.finish_arguments(generics, args, span)?;
        let substs = self.hir.ty_ctxt().generic_substs(&args);
        self.record_instantiation(expr, Instance::new(definition, substs));
        Some(args)
    }

    /// Chooses the type arguments of an aggregate literal.
    ///
    /// Explicit arguments win. Otherwise an expected instantiation of the same
    /// aggregate supplies every argument, and the remaining parameters become
    /// fresh variables inferred from the fields. An explicit list is complete:
    /// HIR fills trailing defaults before this selection runs.
    pub(super) fn aggregate_arguments(
        &mut self,
        adt: AdtId,
        generics: &[GenericParamDef],
        explicit: Option<SubstsId>,
        expected: Option<TyId>,
    ) -> Vec<GenericArg> {
        if let Some(explicit) = explicit {
            let args = self.hir.ty_ctxt().substs_args(explicit);
            if args.len() == generics.len() {
                self.register_argument_bounds(generics, &args);
                return args;
            }
        }
        if let Some(expected) = expected
            && let TyKind::Adt {
                adt: expected_adt,
                args,
                ..
            } = self.hir.ty_ctxt().kind(expected)
            && expected_adt == adt
        {
            let args = self.hir.ty_ctxt().substs_args(args);
            if args.len() == generics.len() {
                self.register_argument_bounds(generics, &args);
                return args;
            }
        }
        let args = self.instantiate_arguments(
            generics,
            &FxHashMap::default(),
            &FxHashMap::default(),
            None,
            generics.len(),
        );
        self.register_argument_bounds(generics, &args);
        args
    }

    /// Returns the generic parameter list of an aggregate declaration.
    pub(super) fn aggregate_generics(&self, definition: DefId) -> Vec<GenericParamDef> {
        self.hir.flattened_generics(definition)
    }

    /// Checks one bound against a declared default type argument.
    ///
    /// The owner's `ParamEnv` is active, so a default may be another bounded
    /// parameter (`struct Wrapper<T: Copy, U = T>`). A trait default that
    /// mentions `Self` defers only `Sized`: the concrete self type is unknown
    /// at the declaration, and the use site validates it. An invalid default is
    /// reported as `E3120` at the parameter declaration.
    pub(super) fn validate_generic_defaults(&mut self) {
        for (definition, data) in self.hir.definitions().iter_enumerated() {
            if !matches!(
                data.kind,
                DefKind::Struct
                    | DefKind::Enum
                    | DefKind::Union
                    | DefKind::Trait
                    | DefKind::TypeAlias
            ) {
                continue;
            }
            let Some(generics) = self.hir.generics(definition) else {
                continue;
            };
            let self_param = generics
                .params
                .iter()
                .find(|parameter| parameter.is_self)
                .and_then(GenericParamDef::ty_param);
            let saved = self.env.clone();
            self.env = self.hir.param_env(definition);
            for parameter in generics.explicit_params() {
                let Some(default) = parameter.default else {
                    continue;
                };
                let default = match default {
                    GenericArg::Type(ty) if !self.is_error(ty) => ty,
                    GenericArg::Type(_) | GenericArg::Const(ConstArg::Error) => continue,
                    GenericArg::Const(_) => continue,
                };
                let Some(param) = parameter.ty_param() else {
                    continue;
                };
                let span = self.hir.definitions().get(parameter.def).name_span;
                let mentions_self = self
                    .hir
                    .ty_ctxt()
                    .free_params(default)
                    .iter()
                    .any(|param| Some(*param) == self_param);
                let relaxed = self.hir.ty_ctxt().param_sizedness(param) == Sizedness::MaybeUnsized;
                let has_sized_bound = parameter
                    .bounds
                    .iter()
                    .any(|bound| matches!(bound, Bound::Copy | Bound::Sized { relaxed: false }));
                if !relaxed && !mentions_self && !has_sized_bound && !self.is_sized(default) {
                    self.report_default_bound(
                        parameter,
                        default,
                        &Bound::Sized { relaxed: false },
                        span,
                        BoundOutcome::NotSized,
                    );
                }
                // The bound is already written in the owner's scope. An
                // identity substitution keeps its parameters unchanged instead
                // of asking `substitute` to index an empty argument list.
                let mut identity: Vec<GenericArg> = generics
                    .params
                    .iter()
                    .map(|parameter| match parameter.kind {
                        GenericParamKind::Type(param) => {
                            GenericArg::Type(self.hir.ty_ctxt().param_ty(param))
                        }
                        GenericParamKind::Const { param, .. } => {
                            GenericArg::Const(ConstArg::Param(param))
                        }
                    })
                    .collect();
                // Replace the checked parameter with its default, so a trait
                // bound's `self_ty` becomes the default argument instead of the
                // parameter. Earlier parameters stay identity-mapped.
                identity[parameter.index as usize] = GenericArg::Type(default);
                let substs = self.hir.ty_ctxt().generic_substs(&identity);
                for bound in &parameter.bounds {
                    if mentions_self && matches!(bound, Bound::Sized { relaxed: false }) {
                        continue;
                    }
                    let outcome = self.evaluate_bound(default, bound, substs);
                    if outcome != BoundOutcome::Satisfied {
                        self.report_default_bound(parameter, default, bound, span, outcome);
                    }
                }
            }
            self.env = saved;
        }
    }

    /// Checks one copied or trait bound against a concrete argument.
    pub(super) fn check_bound(
        &mut self,
        parameter: &GenericParamDef,
        argument: TyId,
        bound: &Bound,
        substs: SubstsId,
        span: Span,
    ) -> bool {
        let outcome = self.evaluate_bound(argument, bound, substs);
        if outcome == BoundOutcome::Satisfied {
            return true;
        }
        self.report_bound_use(parameter, argument, bound, span, outcome);
        false
    }

    /// Evaluates one bound without emitting a diagnostic.
    fn evaluate_bound(&mut self, argument: TyId, bound: &Bound, substs: SubstsId) -> BoundOutcome {
        match bound {
            Bound::Sized { relaxed: false } => {
                if self.is_sized(argument) {
                    BoundOutcome::Satisfied
                } else {
                    BoundOutcome::NotSized
                }
            }
            Bound::Sized { relaxed: true } => BoundOutcome::Satisfied,
            Bound::Copy => {
                if self.is_copy_with(argument, &self.env) {
                    BoundOutcome::Satisfied
                } else {
                    BoundOutcome::NotCopy
                }
            }
            Bound::Trait(trait_ref) => {
                let goal = self.substitute_trait_ref(*trait_ref, substs);
                match self.prove_trait(goal) {
                    Proof::Proven => BoundOutcome::Satisfied,
                    Proof::Missing => BoundOutcome::TraitMissing,
                    Proof::Ambiguous => BoundOutcome::TraitAmbiguous,
                    Proof::Recursive => BoundOutcome::TraitRecursive,
                }
            }
        }
    }

    /// Reports a failed bound at a use site.
    fn report_bound_use(
        &mut self,
        parameter: &GenericParamDef,
        argument: TyId,
        bound: &Bound,
        span: Span,
        outcome: BoundOutcome,
    ) {
        let name = self.interner.resolve(parameter.name).to_owned();
        match outcome {
            BoundOutcome::Satisfied => {}
            BoundOutcome::NotSized => self.report_unsized(span, argument, "type argument"),
            BoundOutcome::NotCopy => {
                self.error(
                    codes::E3043,
                    span,
                    format!(
                        "the type argument `{}` does not satisfy the `Copy` bound of `{name}`",
                        self.ty_text(argument)
                    ),
                )
                .help("pass a type that can be copied bitwise, or remove the `Copy` bound")
                .emit();
            }
            BoundOutcome::TraitMissing => {
                self.error(
                    codes::E3039,
                    span,
                    format!(
                        "the trait bound `{}` is not satisfied by `{}`",
                        self.display_bound(parameter, *bound),
                        self.ty_text(argument)
                    ),
                )
                .help("implement the trait for this type, or change the type argument")
                .emit();
            }
            BoundOutcome::TraitAmbiguous => {
                self.error(
                    codes::E3040,
                    span,
                    format!(
                        "the trait bound `{}` is ambiguous for `{}`",
                        self.display_bound(parameter, *bound),
                        self.ty_text(argument)
                    ),
                )
                .help("remove one of the overlapping implementations")
                .emit();
            }
            BoundOutcome::TraitRecursive => {
                self.error(
                    codes::E3042,
                    span,
                    format!(
                        "proving `{}` for `{}` exceeded the recursion limit",
                        self.display_bound(parameter, *bound),
                        self.ty_text(argument)
                    ),
                )
                .help("break the cycle in the conditional implementations")
                .emit();
            }
        }
    }

    /// Reports a failed bound on a declared default at the parameter.
    fn report_default_bound(
        &mut self,
        parameter: &GenericParamDef,
        argument: TyId,
        bound: &Bound,
        span: Span,
        outcome: BoundOutcome,
    ) {
        let name = self.interner.resolve(parameter.name).to_owned();
        let display = self.ty_text(argument);
        let (message, help) = match outcome {
            BoundOutcome::Satisfied => return,
            BoundOutcome::NotSized => (
                format!("the default type `{display}` for `{name}` is not sized"),
                "use a sized default type, or declare the parameter `?Sized`".to_owned(),
            ),
            BoundOutcome::NotCopy => (
                format!(
                    "the default type `{display}` for `{name}` does not satisfy the `Copy` bound"
                ),
                "use a type that can be copied bitwise, or remove the `Copy` bound".to_owned(),
            ),
            BoundOutcome::TraitMissing => {
                let trait_bound = match bound {
                    Bound::Trait(trait_ref) => self.display_trait_ref(*trait_ref),
                    _ => self.display_bound(parameter, *bound),
                };
                (
                    format!(
                        "the default type `{display}` for `{name}` does not implement \
                         `{trait_bound}`"
                    ),
                    "use a type that implements the trait, or remove the bound".to_owned(),
                )
            }
            BoundOutcome::TraitAmbiguous => {
                let trait_bound = match bound {
                    Bound::Trait(trait_ref) => self.display_trait_ref(*trait_ref),
                    _ => self.display_bound(parameter, *bound),
                };
                (
                    format!(
                        "the trait bound `{trait_bound}` is ambiguous for the default type \
                         `{display}`"
                    ),
                    "remove one of the overlapping implementations".to_owned(),
                )
            }
            BoundOutcome::TraitRecursive => {
                let trait_bound = match bound {
                    Bound::Trait(trait_ref) => self.display_trait_ref(*trait_ref),
                    _ => self.display_bound(parameter, *bound),
                };
                (
                    format!(
                        "proving `{trait_bound}` for the default type `{display}` exceeded the \
                         recursion limit"
                    ),
                    "break the cycle in the conditional implementations".to_owned(),
                )
            }
        };
        self.error(codes::E3120, span, message).help(help).emit();
    }

    pub(super) fn substitute_trait_ref(&self, trait_ref: TraitRef, substs: SubstsId) -> TraitRef {
        let self_ty = self.hir.ty_ctxt().substitute(trait_ref.self_ty, substs);
        let args: Vec<GenericArg> = self
            .hir
            .ty_ctxt()
            .substs_args(trait_ref.args)
            .into_iter()
            .map(|argument| self.hir.ty_ctxt().substitute_generic_arg(argument, substs))
            .collect();
        // A bound may bind an associated type (`T: Trait<Name = Type>`). The
        // binding is part of what the bound requires, so it survives substitution.
        TraitRef::new(
            trait_ref.trait_def,
            self_ty,
            self.hir.ty_ctxt().generic_substs(&args),
        )
        .with_bindings(trait_ref.bindings)
    }

    /// Renders a trait reference without a parameter prefix.
    fn display_trait_ref(&self, trait_ref: TraitRef) -> String {
        let name = self.hir.definitions().name(trait_ref.trait_def);
        let name = self.interner.resolve(name);
        let args = self.hir.ty_ctxt().substs_args(trait_ref.args);
        if args.is_empty() {
            name.to_owned()
        } else {
            let args = args
                .iter()
                .map(|argument| self.display_generic_arg(*argument))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{name}<{args}>")
        }
    }

    /// Renders one generic argument for diagnostics.
    pub(super) fn display_generic_arg(&self, argument: GenericArg) -> String {
        match argument {
            GenericArg::Type(ty) => self.ty_text(ty),
            GenericArg::Const(ConstArg::Value { ty, value }) => {
                self.display_const_scalar(ty, value)
            }
            GenericArg::Const(ConstArg::Param(param)) => {
                let data = self.hir.ty_ctxt().const_param_data(param);
                self.interner.resolve(data.name).to_owned()
            }
            GenericArg::Const(ConstArg::Infer(_) | ConstArg::Hole { .. }) => "_".to_owned(),
            GenericArg::Const(ConstArg::Unevaluated { .. }) => "{const}".to_owned(),
            GenericArg::Const(ConstArg::Error) => "{const error}".to_owned(),
        }
    }

    /// Renders a scalar const value as its source-like literal.
    pub(super) fn display_const_scalar(&self, ty: TyId, value: seal_ty::ConstScalar) -> String {
        let _ = ty;
        match value {
            seal_ty::ConstScalar::Bool(value) => value.to_string(),
            seal_ty::ConstScalar::Char(value) => format!("'{value}'"),
            seal_ty::ConstScalar::Int(bits) => bits.to_string(),
        }
    }

    fn display_bound(&self, parameter: &GenericParamDef, bound: Bound) -> String {
        let name = self.interner.resolve(parameter.name);
        match bound {
            Bound::Copy => format!("{name}: Copy"),
            Bound::Sized { relaxed: true } => format!("{name}: ?Sized"),
            Bound::Sized { relaxed: false } => format!("{name}: Sized"),
            Bound::Trait(trait_ref) => {
                let trait_name = self.hir.definitions().name(trait_ref.trait_def);
                let trait_name = self.interner.resolve(trait_name);
                let args = self.hir.ty_ctxt().substs_args(trait_ref.args);
                if args.is_empty() {
                    format!("{name}: {trait_name}")
                } else {
                    let args = args
                        .iter()
                        .map(|argument| self.display_generic_arg(*argument))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{name}: {trait_name}<{args}>")
                }
            }
        }
    }

    fn report_unresolved(&self, parameters: &[&GenericParamDef], span: Span) {
        let names = parameters
            .iter()
            .map(|parameter| format!("`{}`", self.interner.resolve(parameter.name)))
            .collect::<Vec<_>>()
            .join(", ");
        let noun = if parameters.len() == 1 {
            "parameter"
        } else {
            "parameters"
        };
        let const_count = parameters
            .iter()
            .filter(|parameter| parameter.is_const())
            .count();
        let kind = if const_count == parameters.len() {
            "const "
        } else if const_count > 0 {
            "generic "
        } else {
            "type "
        };
        let call_site = self.expansion_call_site(span);
        let mut diagnostic = self.error(
            codes::E3038,
            call_site.unwrap_or(span),
            format!("cannot infer {kind}{noun} {names}"),
        );
        if call_site.is_some() {
            diagnostic =
                diagnostic.note("the inference failure happens inside the macro expansion");
        }
        let help = if const_count == parameters.len() {
            "annotate the value, pass a const argument, or supply an argument that determines it"
        } else {
            "annotate the value, pass a generic argument, or supply an argument that determines it"
        };
        diagnostic.help(help).emit();
    }

    /// Returns the call site when `span` belongs to a macro expansion.
    ///
    /// A template can mention a generic call whose arguments only the caller
    /// determines, such as the empty `vec![]` arm. Its span lives in the macro
    /// definition's file, which an editor does not have, so the diagnostic is
    /// anchored at the unique call in the body instead of disappearing. When
    /// the call cannot be identified, the original span is kept.
    fn expansion_call_site(&self, span: Span) -> Option<Span> {
        let body = self.body?;
        let file = self.hir.definitions().file(body.owner)?;
        if span.file() == file {
            return None;
        }
        let mut matches = self.hir.expansions().iter().filter(|record| {
            self.hir
                .macro_def(record.definition)
                .and_then(|definition| definition.file)
                == Some(span.file())
                && record.call_span.file() == file
        });
        let found = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(found.call_span)
    }

    /// Returns the impl definition that owns `function`, when it is a method.
    pub(super) fn impl_of_function(&self, function: DefId) -> Option<DefId> {
        self.hir
            .generics(function)
            .and_then(|generics| generics.parent)
            .filter(|parent| self.hir.definitions().get(*parent).kind == DefKind::Impl)
    }

    /// Returns the self type declared by an impl block.
    pub(super) fn impl_self_ty(&self, impl_def: DefId) -> Option<TyId> {
        self.hir
            .inherent_impls()
            .iter()
            .find(|implementation| implementation.def == impl_def)
            .map(|implementation| implementation.self_ty)
            .or_else(|| {
                self.hir
                    .trait_impls()
                    .into_iter()
                    .find(|implementation| implementation.def == impl_def)
                    .map(|implementation| implementation.trait_ref.self_ty)
            })
    }

    /// Derives impl arguments from `Type::<args>::function` syntax.
    ///
    /// The explicit list belongs to the aggregate in the type namespace, not to
    /// the function. Matching the impl self type maps those aggregate arguments
    /// back to the impl's own parameters. The list is complete; HIR fills any
    /// trailing default before lowering the path. A blanket implementation has
    /// a parameter as its self type; the qualified self type recorded by HIR is
    /// matched against it instead.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn associated_seed(
        &mut self,
        function: DefId,
        explicit: Option<&[GenericArg]>,
        expected: Option<TyId>,
        qualified_self: Option<TyId>,
        span: Span,
    ) -> Option<(
        FxHashMap<ParamTyId, TyId>,
        FxHashMap<ConstParamId, ConstArg>,
    )> {
        let Some(impl_def) = self.impl_of_function(function) else {
            return Some((FxHashMap::default(), FxHashMap::default()));
        };
        let Some(self_ty) = self.impl_self_ty(impl_def) else {
            return Some((FxHashMap::default(), FxHashMap::default()));
        };
        let ctxt = self.hir.ty_ctxt();
        let kind = ctxt.kind(self_ty);
        let blanket = matches!(kind, TyKind::Param(_));
        let actual = match kind {
            TyKind::Adt { adt, .. } => {
                if let Some(explicit) = explicit {
                    Some(ctxt.adt_ty_with(adt, ctxt.generic_substs(explicit)))
                } else if let Some(qualified) =
                    qualified_self.filter(|ty| !ctxt.contains_param(*ty))
                    && let TyKind::Adt {
                        adt: qualified_adt, ..
                    } = ctxt.kind(qualified)
                    && qualified_adt == adt
                {
                    Some(qualified)
                } else if let Some(expected) = expected
                    && let TyKind::Adt {
                        adt: expected_adt, ..
                    } = ctxt.kind(expected)
                    && expected_adt == adt
                {
                    Some(expected)
                } else {
                    None
                }
            }
            TyKind::Param(_) => qualified_self
                .filter(|ty| !ctxt.contains_param(*ty))
                .or_else(|| expected.filter(|ty| !ctxt.contains_param(*ty))),
            _ => {
                // An inherent impl on a primitive or `str` has no aggregate type
                // arguments to seed. Its associated functions take their arguments
                // from the call itself, so the seed is empty.
                let simple_inherent = self.hir.inherent_impls().iter().any(|implementation| {
                    implementation.def == impl_def && implementation.generics.is_empty()
                });
                if simple_inherent {
                    return Some((FxHashMap::default(), FxHashMap::default()));
                }
                self.error(
                    codes::E3045,
                    span,
                    "this associated function is not reachable through an aggregate type",
                )
                .emit();
                return None;
            }
        };
        let Some(actual) = actual else {
            if blanket {
                self.error(
                    codes::E3045,
                    span,
                    "the self type of this associated function could not be inferred",
                )
                .help("write type arguments before `::`, as in `Type::<T>::function`")
                .emit();
                return None;
            }
            return Some((FxHashMap::default(), FxHashMap::default()));
        };
        let mut mapping = FxHashMap::default();
        let mut const_mapping = FxHashMap::default();
        if seal_ty::match_template_with_consts(
            ctxt,
            self_ty,
            actual,
            &mut mapping,
            &mut const_mapping,
        ) {
            Some((mapping, const_mapping))
        } else if explicit.is_some() || blanket {
            let name = self.def_name(function);
            self.error(
                codes::E3045,
                span,
                format!("no impl of `{}` matches the supplied type arguments", name),
            )
            .help("use type arguments that match the impl self type")
            .emit();
            None
        } else {
            Some((FxHashMap::default(), FxHashMap::default()))
        }
    }
}
