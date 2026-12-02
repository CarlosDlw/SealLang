//! Checking the associated-constant contract between a trait and its impls.
//!
//! A declaration and its definition live in two places, and the compiler has to
//! prove they agree before any value is read: the implementation repeats the
//! declared type, and that type means the same thing only after `Self` and the
//! trait's arguments are substituted with what the impl header supplies. The
//! presence of the names, their duplicates, and definitions the trait never
//! declares are settled while lowering, where the symbols are collected; this
//! pass compares the types, which need every declaration to be lowered first.

use seal_def::DefId;
use seal_hash::FxHashMap;
use seal_hir::HirExprId;
use seal_span::Span;
use seal_ty::{AssocConstDef, ConstRef, SubstsId, TraitDef, TraitImplDef, TraitRef, TyId, TyKind};

use super::Checker;

impl Checker<'_> {
    /// Types one read of an associated constant and records what it selects.
    ///
    /// The type is the declaration's declared type, substituted with the trait
    /// reference the read carries: every implementation repeats exactly that
    /// type, so the declaration alone answers it. An inherent constant has no
    /// declaration, so its own type is substituted with the implementation's
    /// arguments instead.
    ///
    /// The read is still rejected with `E3144`: the name and its type are known,
    /// but the value is produced by evaluation, which no phase before
    /// monomorphization performs. Typing the read rather than reporting an
    /// unknown type keeps every surrounding check meaningful and keeps the
    /// reference ready for the phase that evaluates it.
    pub(super) fn check_assoc_const_read(
        &mut self,
        expr: HirExprId,
        constant: DefId,
        self_ty: TyId,
        trait_ref: Option<TraitRef>,
        span: Span,
    ) -> TyId {
        // No value exists for an erased self type, whatever the trait declares.
        if matches!(self.hir.ty_ctxt().kind(self_ty), TyKind::Dyn { .. }) {
            self.error(
                seal_error_codes::E3143,
                span,
                format!(
                    "`{}` cannot be read through a trait object",
                    self.def_name(constant)
                ),
            )
            .help(
                "read it through a concrete type, or through a type parameter bounded by the trait",
            )
            .emit();
            return self.error_ty();
        }

        let Some((ty, reference)) = self.assoc_const_target(constant, self_ty, trait_ref) else {
            return self.error_ty();
        };
        self.record_assoc_const(expr, reference);
        self.error(
            seal_error_codes::E3144,
            span,
            format!(
                "the value of the associated constant `{}` is not available",
                self.def_name(constant)
            ),
        )
        .help("compute the value in the expression, or use a module-scope `const`")
        .emit();
        ty
    }

    /// Returns the read's type and the reference that selects its value.
    fn assoc_const_target(
        &self,
        constant: DefId,
        self_ty: TyId,
        trait_ref: Option<TraitRef>,
    ) -> Option<(TyId, ConstRef)> {
        let tcx = self.hir.ty_ctxt();
        if let Some(trait_ref) = trait_ref {
            let name = self.hir.definitions().name(constant);
            let declaration = tcx.trait_def(trait_ref.trait_def)?.assoc_const(name)?.def;
            let declared = tcx.assoc_const_def(declaration)?.ty;
            let substs = self.trait_ref_substs(trait_ref);
            return Some((
                tcx.substitute(declared, substs),
                ConstRef::Projection {
                    constant: declaration,
                    trait_ref,
                },
            ));
        }
        let declared = self.hir.body_of(constant)?.ret?;
        let substs = self.inherent_const_substs(constant, self_ty);
        Some((
            tcx.substitute(declared, substs),
            ConstRef::Def {
                def: constant,
                substs,
            },
        ))
    }

    /// Substitutes a trait's parameters with the reference's self type.
    ///
    /// A declaration is written over `Self` followed by the trait's own
    /// parameters, which is exactly the order a reference supplies: the self type
    /// first, then the trait's arguments.
    fn trait_ref_substs(&self, trait_ref: TraitRef) -> SubstsId {
        let tcx = self.hir.ty_ctxt();
        let Some(definition) = tcx.trait_def(trait_ref.trait_def) else {
            return tcx.empty_substs();
        };
        let mut arguments = vec![trait_ref.self_ty];
        arguments.extend(tcx.substs_args(trait_ref.args));
        let substituted: Vec<TyId> = definition
            .generics
            .params
            .iter()
            .enumerate()
            .map(|(index, parameter)| {
                arguments
                    .get(index)
                    .copied()
                    .unwrap_or_else(|| tcx.param_ty(parameter.param))
            })
            .collect();
        tcx.substs(&substituted)
    }

    /// Substitutes an inherent constant's implementation parameters.
    ///
    /// The read names the type with zero or more arguments; matching the impl's
    /// self type against them recovers the arguments the implementation was
    /// written with. A read that names no argument keeps every parameter in
    /// place, which is the template form the body was lowered with.
    fn inherent_const_substs(&self, constant: DefId, self_ty: TyId) -> SubstsId {
        let tcx = self.hir.ty_ctxt();
        let Some(impl_def) = self.impl_of_function(constant) else {
            return tcx.empty_substs();
        };
        let Some(generics) = self.hir.generics(impl_def) else {
            return tcx.empty_substs();
        };
        let args: Vec<TyId> = match self.impl_self_ty(impl_def) {
            Some(pattern) => {
                let mut mapping = FxHashMap::default();
                if super::trait_solver::match_type(self.hir, pattern, self_ty, &mut mapping) {
                    generics
                        .params
                        .iter()
                        .map(|parameter| {
                            mapping
                                .get(&parameter.param)
                                .copied()
                                .unwrap_or_else(|| tcx.param_ty(parameter.param))
                        })
                        .collect()
                } else {
                    generics
                        .params
                        .iter()
                        .map(|parameter| tcx.param_ty(parameter.param))
                        .collect()
                }
            }
            None => generics
                .params
                .iter()
                .map(|parameter| tcx.param_ty(parameter.param))
                .collect(),
        };
        tcx.substs(&args)
    }

    /// Compares every implemented associated constant with its declaration.
    ///
    /// The comparison is the ordinary type equality: no coercion and no
    /// inference, so `i32` and `i64` disagree exactly as they do anywhere else.
    /// An implementation that omits a declaration inherits the trait's default
    /// and has no type of its own to compare.
    pub(super) fn check_impl_assoc_consts(&mut self) {
        let implementations = self.hir.ty_ctxt().trait_impls();
        let saved = self.env.clone();
        for implementation in implementations {
            if implementation.assoc_consts.is_empty() {
                continue;
            }
            let Some(declaration) = self
                .hir
                .trait_definition(implementation.trait_ref.trait_def)
            else {
                continue;
            };
            self.env = self.hir.param_env(implementation.def);
            let substs = self.declaration_substs(&implementation, &declaration);
            for assoc in &declaration.assoc_consts {
                let Some(definition) = implementation.assoc_const(assoc.def) else {
                    continue;
                };
                self.check_assoc_const_definition(&implementation, assoc, definition, substs);
            }
        }
        self.env = saved;
    }

    /// Expresses the declaration over the implementation's own parameters.
    ///
    /// The declaration is written over `Self` followed by the trait's own
    /// parameters; the implementation names a self type and its own arguments for
    /// them. A parameter the header does not supply keeps its own parameter type,
    /// which is what a template implementation passes on unchanged.
    fn declaration_substs(
        &self,
        implementation: &TraitImplDef,
        declaration: &TraitDef,
    ) -> SubstsId {
        let tcx = self.hir.ty_ctxt();
        let mut arguments = vec![implementation.trait_ref.self_ty];
        arguments.extend(tcx.substs_args(implementation.trait_ref.args));
        let substituted: Vec<TyId> = declaration
            .generics
            .params
            .iter()
            .enumerate()
            .map(|(index, parameter)| {
                arguments
                    .get(index)
                    .copied()
                    .unwrap_or_else(|| tcx.param_ty(parameter.param))
            })
            .collect();
        tcx.substs(&substituted)
    }

    /// Reports a definition whose type differs from its declaration.
    fn check_assoc_const_definition(
        &mut self,
        implementation: &TraitImplDef,
        declaration: &AssocConstDef,
        definition: DefId,
        substs: SubstsId,
    ) {
        let tcx = self.hir.ty_ctxt();
        let declared = tcx.substitute(declaration.ty, substs);
        let Some(definition_ty) = self.hir.body_of(definition).and_then(|body| body.ret) else {
            return;
        };
        // Projections normalize on both sides, exactly as they do for every
        // other declared type; no coercion applies after that.
        let declared = tcx.normalize(declared, &self.env).ty;
        let definition_ty = tcx.normalize(definition_ty, &self.env).ty;
        if self.is_compatible(declared, definition_ty) {
            return;
        }
        let span = self.hir.definitions().get(definition).span;
        let name = self.def_name(declaration.def).to_owned();
        let trait_name = self.def_name(implementation.trait_ref.trait_def).to_owned();
        self.error(
            seal_error_codes::E3140,
            span,
            format!("the associated constant `{name}` has the wrong type"),
        )
        .help(format!(
            "the trait `{trait_name}` declares `{name}` as `{}`; repeat that type in the implementation",
            self.ty_text(declared)
        ))
        .emit();
    }
}
