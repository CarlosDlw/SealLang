//! Normalization of associated-type projections at the checker's boundaries.
//!
//! Inference is syntactic: [`InferCtxt`](seal_ty::InferCtxt) unifies a
//! projection only with an identical projection, so the checker is where a
//! projection becomes the type an implementation, a bound, or a trait object
//! chooses. Every boundary that compares or records a type normalizes first:
//! signatures, call results, coercions, and trait-object targets.
//!
//! Normalization itself reports nothing. A projection that stays unresolved is
//! either rigid (the self type is a parameter whose bounds do not bind it, which
//! is a valid type) or a real error the author must fix. This module proves the
//! trait goal behind every projection it meets and reports `E3039` when the goal
//! does not hold, so a projection is never silently treated as an opaque value.

use seal_def::DefKind;
use seal_error_codes as codes;
use seal_span::Span;
use seal_ty::{
    ConstArg, FieldDef, GenericArg, GenericParamDef, GenericParamKind, TraitRef, TyId, TyKind,
    VariantDef,
};

use super::Checker;
use super::trait_solver::Proof;

impl Checker<'_> {
    /// Normalizes every declared aggregate field, evaluating closed const
    /// expressions before layout or monomorphization reads it.
    ///
    /// Fields are declared once as templates in the type context. Unlike
    /// signatures and implementation headers, no body check normalizes them
    /// again, so a closed length such as `[usize; { N }]` with a file-scope
    /// `const N` would keep its unevaluated form and reach layout and
    /// monomorphization as a symbolic length.
    pub(super) fn normalize_aggregate_fields(&mut self) {
        let definitions: Vec<seal_def::DefId> = self
            .hir
            .definitions()
            .iter_enumerated()
            .filter(|(_, data)| {
                matches!(data.kind, DefKind::Struct | DefKind::Union | DefKind::Enum)
            })
            .map(|(definition, _)| definition)
            .collect();
        let tcx = self.hir.ty_ctxt();
        for definition in definitions {
            let Some(adt) = self.hir.adt(definition) else {
                continue;
            };
            let definition_data = tcx.adt(adt);
            let env = self.hir.param_env(definition);
            let normalize = |ty| tcx.normalize_with_const(ty, &env, self.evaluator).ty;
            let fields = definition_data
                .fields
                .iter()
                .map(|field| FieldDef {
                    def: field.def,
                    name: field.name,
                    ty: normalize(field.ty),
                })
                .collect();
            let variants = definition_data
                .variants
                .iter()
                .map(|variant| VariantDef {
                    def: variant.def,
                    name: variant.name,
                    fields: variant
                        .fields
                        .iter()
                        .map(|field| FieldDef {
                            def: field.def,
                            name: field.name,
                            ty: normalize(field.ty),
                        })
                        .collect(),
                })
                .collect();
            tcx.fill_adt(adt, fields);
            tcx.fill_variants(adt, variants);
        }
    }

    /// Rewrites every projection in `ty` under the current environment.
    ///
    /// A type without projections comes back as the same `TyId`, so this is free
    /// on the common path.
    pub(super) fn normalize(&mut self, ty: TyId) -> TyId {
        let resolved = self.resolve_deep(ty);
        self.hir
            .ty_ctxt()
            .normalize_with_const(resolved, &self.env, self.evaluator)
            .ty
    }

    /// Resolves inference variables and normalizes one const argument,
    /// evaluating it when the evaluator is available.
    pub(super) fn normalize_const_arg(&mut self, argument: ConstArg) -> ConstArg {
        let resolved = self
            .infer
            .resolve_const_deep_in(self.hir.ty_ctxt(), argument);
        self.hir
            .ty_ctxt()
            .normalize_const_arg(resolved, &self.env, self.evaluator)
    }

    /// Resolves inference variables inside `ty` and then normalizes it.
    ///
    /// Recorded types always go through this, so a body never stores a type the
    /// rest of the pipeline would have to resolve again.
    pub(super) fn normalize_deep(&mut self, ty: TyId) -> TyId {
        let resolved = self.resolve_deep(ty);
        let normalized =
            self.hir
                .ty_ctxt()
                .normalize_with_const(resolved, &self.env, self.evaluator);
        if normalized.ty == resolved {
            resolved
        } else {
            // A normalized type can still contain a variable the first pass
            // reached through a definition; resolve it once more so the result is
            // closed under both substitutions.
            self.resolve_deep(normalized.ty)
        }
    }

    /// Normalizes `ty` and reports a projection whose trait goal does not hold.
    ///
    /// The goal of a projection is `SelfTy: Trait<Args>` with every binding the
    /// projection carries. Proving it is a separate obligation from computing the
    /// type: an implementation selected for a type whose bounds fail still names a
    /// definition, and the program is wrong only because the goal is false.
    ///
    /// An unresolved goal returns the error type so one bad projection does not
    /// cascade into every expression that mentions it.
    pub(super) fn normalize_and_check(&mut self, ty: TyId, span: Span) -> TyId {
        let resolved = self.resolve_deep(ty);
        let mut projections = Vec::new();
        self.collect_projections(resolved, &mut projections);
        for (parent, assoc, self_ty, args, bindings) in projections {
            let goal = TraitRef::new(parent, self_ty, args)
                .with_bindings(bindings.unwrap_or_else(|| self.hir.ty_ctxt().empty_bindings()));
            match self.prove_trait(goal) {
                Proof::Proven => {
                    self.verify_projection_bindings(assoc, parent, self_ty, args, bindings, span);
                }
                Proof::Missing => {
                    let text = self.ty_text(resolved);
                    let self_text = self.ty_text(self_ty);
                    let trait_name = self.def_name(parent).to_owned();
                    self.error(
                        codes::E3039,
                        span,
                        format!(
                            "the associated type in `{text}` needs `{self_text}: {trait_name}`"
                        ),
                    )
                    .help(format!(
                        "implement `{trait_name}` for `{self_text}`, or constrain the type with a matching bound"
                    ))
                    .emit();
                    return self.error_ty();
                }
                Proof::Ambiguous => {
                    self.error(
                        codes::E3040,
                        span,
                        format!(
                            "more than one implementation could resolve the associated type in `{}`",
                            self.ty_text(resolved)
                        ),
                    )
                    .help("remove the overlapping implementation, or make the type more specific")
                    .emit();
                    return self.error_ty();
                }
                Proof::Recursive => {
                    self.error(
                        codes::E3042,
                        span,
                        format!(
                            "the bound that resolves the associated type in `{}` depends on itself",
                            self.ty_text(resolved)
                        ),
                    )
                    .help("remove the recursive bound")
                    .emit();
                    return self.error_ty();
                }
            }
        }
        let normalized =
            self.hir
                .ty_ctxt()
                .normalize_with_const(resolved, &self.env, self.evaluator);
        self.resolve_deep(normalized.ty)
    }

    /// Reports a binding the selected implementation does not satisfy.
    ///
    /// A `Name = Type` binding is a promise about the implementation. The goal
    /// above proves the implementation exists; this proves it chooses `Type` for
    /// `Name`, which is what makes `dyn Trait<Name = Type>` sound.
    fn verify_projection_bindings(
        &mut self,
        assoc: seal_def::DefId,
        parent: seal_def::DefId,
        self_ty: TyId,
        args: seal_ty::SubstsId,
        bindings: Option<seal_ty::BindingsId>,
        span: Span,
    ) {
        let Some(bindings) = bindings else {
            return;
        };
        let projection = self.hir.ty_ctxt().projection_ty(assoc, self_ty, args);
        let selected = self
            .hir
            .ty_ctxt()
            .normalize_with_const(projection, &self.env, self.evaluator)
            .ty;
        let Some(expected) = self.hir.ty_ctxt().binding_of(bindings, assoc) else {
            return;
        };
        let expected = self
            .hir
            .ty_ctxt()
            .normalize_with_const(expected, &self.env, self.evaluator)
            .ty;
        if selected == expected {
            return;
        }
        let trait_name = self.def_name(parent).to_owned();
        let assoc_name = self
            .hir
            .ty_ctxt()
            .assoc_type_def(assoc)
            .map(|declaration| self.def_name(declaration.def).to_owned())
            .unwrap_or_else(|| "the associated type".to_owned());
        let selected_text = self.ty_text(selected);
        let expected_text = self.ty_text(expected);
        self.error(
            codes::E3131,
            span,
            format!(
                "`{trait_name}::{assoc_name}` is `{selected_text}` for `{}`, but the binding requires `{expected_text}`",
                self.ty_text(self_ty)
            ),
        )
        .help("bind the type the implementation chooses, or change the implementation")
        .emit();
    }

    /// Collects every projection in `ty` with its trait goal.
    ///
    /// The walk visits each structural child, because a projection nested inside
    /// a parameter type has the same well-formedness obligation as a top-level
    /// one.
    #[allow(clippy::type_complexity)]
    fn collect_projections(
        &self,
        ty: TyId,
        out: &mut Vec<(
            seal_def::DefId,
            seal_def::DefId,
            TyId,
            seal_ty::SubstsId,
            Option<seal_ty::BindingsId>,
        )>,
    ) {
        let tcx = self.hir.ty_ctxt();
        match tcx.kind(ty) {
            TyKind::Projection {
                assoc,
                self_ty,
                args,
            } => {
                if let Some(parent) = tcx.assoc_type_trait(assoc) {
                    out.push((parent, assoc, self_ty, args, None));
                }
                self.collect_projections(self_ty, out);
                for argument in tcx.type_args(args) {
                    self.collect_projections(argument, out);
                }
            }
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                self.collect_projections(pointee, out);
            }
            TyKind::Array { element, .. } | TyKind::Slice { element } => {
                self.collect_projections(element, out);
            }
            TyKind::Tuple(tuple) => {
                for element in tcx.tuple_elements(tuple) {
                    self.collect_projections(element, out);
                }
            }
            TyKind::Adt { args, .. } => {
                for argument in tcx.type_args(args) {
                    self.collect_projections(argument, out);
                }
            }
            TyKind::Dyn { args, bindings, .. } => {
                for argument in tcx.type_args(args) {
                    self.collect_projections(argument, out);
                }
                for (_, binding) in tcx.bindings_entries(bindings) {
                    self.collect_projections(binding, out);
                }
            }
            TyKind::FnPtr(id) => {
                let definition = tcx.fn_ptr_def(id);
                for parameter in &definition.params {
                    self.collect_projections(*parameter, out);
                }
                self.collect_projections(definition.ret, out);
            }
            TyKind::FnSig(id) => {
                let signature = tcx.fn_sig(id);
                for parameter in &signature.params {
                    self.collect_projections(*parameter, out);
                }
                self.collect_projections(signature.ret, out);
            }
            _ => {}
        }
    }

    /// Proves the declared bounds of every associated type of every impl.
    ///
    /// The trait declares what a definition must satisfy, and the implementation
    /// supplies the type. This pass is the only place that compares the two, so it
    /// runs once per compilation, before any body is checked.
    pub(super) fn check_impl_assoc_types(&mut self) {
        let implementations = self.hir.ty_ctxt().trait_impls();
        let saved = self.env.clone();
        for implementation in implementations {
            if implementation.assoc_types.is_empty() {
                continue;
            }
            let Some(declaration) = self
                .hir
                .trait_definition(implementation.trait_ref.trait_def)
            else {
                continue;
            };
            self.env = self.hir.param_env(implementation.def);
            let arguments = self.assoc_definition_arguments(&implementation, &declaration);
            let substs = self.hir.ty_ctxt().generic_substs(&arguments);
            for assoc in &declaration.assoc_types {
                let Some(definition) = implementation.assoc_ty(assoc.def) else {
                    continue;
                };
                self.check_assoc_definition(assoc, definition, substs, implementation.def);
            }
        }
        self.env = saved;
    }

    /// Builds the substitution that maps the trait's declared parameters to the
    /// implementation's self type and arguments.
    fn assoc_definition_arguments(
        &self,
        implementation: &seal_ty::TraitImplDef,
        declaration: &seal_ty::TraitDef,
    ) -> Vec<GenericArg> {
        let tcx = self.hir.ty_ctxt();
        let mut arguments = Vec::with_capacity(declaration.generics.params.len());
        arguments.push(GenericArg::Type(implementation.trait_ref.self_ty));
        arguments.extend(tcx.substs_args(implementation.trait_ref.args));
        let mut complete = Vec::with_capacity(declaration.generics.params.len());
        for (index, parameter) in declaration.generics.params.iter().enumerate() {
            if let Some(argument) = arguments.get(index).copied() {
                complete.push(argument);
                continue;
            }
            complete.push(identity_argument(tcx, parameter));
        }
        complete
    }

    /// Reports a definition that does not satisfy one declared bound.
    fn check_assoc_definition(
        &mut self,
        assoc: &seal_ty::AssocTypeDef,
        definition: TyId,
        substs: seal_ty::SubstsId,
        impl_def: seal_def::DefId,
    ) {
        let span = self.hir.definitions().get(impl_def).span;
        let tcx = self.hir.ty_ctxt();
        let assoc_name = self.def_name(assoc.def).to_owned();
        let trait_name = self
            .hir
            .ty_ctxt()
            .assoc_type_trait(assoc.def)
            .map(|trait_def| self.def_name(trait_def).to_owned())
            .unwrap_or_else(|| "the trait".to_owned());
        for bound in &assoc.bounds {
            match bound {
                seal_ty::Bound::Sized { relaxed: false } => {
                    if !tcx.is_sized(definition) {
                        self.report_assoc_bound(
                            span,
                            &trait_name,
                            &assoc_name,
                            "`Sized`",
                            definition,
                        );
                        return;
                    }
                }
                seal_ty::Bound::Sized { relaxed: true } => {}
                seal_ty::Bound::Copy => {
                    if !self.is_copy_with(definition, &self.env) {
                        self.report_assoc_bound(
                            span,
                            &trait_name,
                            &assoc_name,
                            "`Copy`",
                            definition,
                        );
                        return;
                    }
                }
                seal_ty::Bound::Trait(bound_ref) => {
                    let self_ty = tcx
                        .normalize_with_const(
                            tcx.substitute(bound_ref.self_ty, substs),
                            &self.env,
                            self.evaluator,
                        )
                        .ty;
                    let args: Vec<GenericArg> = tcx
                        .substs_args(bound_ref.args)
                        .into_iter()
                        .map(|argument| match argument {
                            GenericArg::Type(ty) => GenericArg::Type(
                                tcx.normalize_with_const(
                                    tcx.substitute(ty, substs),
                                    &self.env,
                                    self.evaluator,
                                )
                                .ty,
                            ),
                            GenericArg::Const(value) => {
                                let substituted = tcx.substitute_const(value, substs);
                                let inferred = self.infer.resolve_const_deep_in(tcx, substituted);
                                GenericArg::Const(tcx.normalize_const_arg(
                                    inferred,
                                    &self.env,
                                    self.evaluator,
                                ))
                            }
                        })
                        .collect();
                    let bindings: Vec<(seal_def::DefId, TyId)> = tcx
                        .bindings_entries(bound_ref.bindings)
                        .into_iter()
                        .map(|(assoc, ty)| {
                            (
                                assoc,
                                tcx.normalize_with_const(
                                    tcx.substitute(ty, substs),
                                    &self.env,
                                    self.evaluator,
                                )
                                .ty,
                            )
                        })
                        .collect();
                    let goal =
                        TraitRef::new(bound_ref.trait_def, self_ty, tcx.generic_substs(&args))
                            .with_bindings(tcx.bindings(&bindings));
                    if self.prove_trait(goal) != Proof::Proven {
                        let bound_name = self.def_name(bound_ref.trait_def).to_owned();
                        self.report_assoc_bound(
                            span,
                            &trait_name,
                            &assoc_name,
                            &format!("`{bound_name}`"),
                            definition,
                        );
                        return;
                    }
                }
            }
        }
    }

    fn report_assoc_bound(
        &mut self,
        span: Span,
        trait_name: &str,
        assoc_name: &str,
        bound: &str,
        definition: TyId,
    ) {
        let definition_text = self.ty_text(definition);
        self.error(
            codes::E3128,
            span,
            format!(
                "the definition `{definition_text}` of `{trait_name}::{assoc_name}` does not satisfy {bound}"
            ),
        )
        .help("choose a type that satisfies the declared bound, or relax the bound in the trait")
        .emit();
    }
}

/// Returns the declared parameter's own identity argument.
fn identity_argument(tcx: &seal_ty::TyCtxt, parameter: &GenericParamDef) -> GenericArg {
    match parameter.kind {
        GenericParamKind::Type(param) => GenericArg::Type(tcx.param_ty(param)),
        GenericParamKind::Const { param, .. } => GenericArg::Const(ConstArg::Param(param)),
    }
}
