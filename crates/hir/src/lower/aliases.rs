//! Transparent type-alias lowering.
//!
//! An alias has no type identity: using one substitutes its arguments into the
//! target and returns the resulting [`TyId`]. Targets are lowered lazily because
//! an alias may name a declaration that appears later or in another file. The
//! expansion stack turns a cycle into a diagnostic instead of non-termination.

use seal_ast::{GenericArgs, ItemKind};
use seal_def::{DefId, DefKind};
use seal_error_codes as codes;
use seal_span::Span;
use seal_ty::{RegionList, SubstsId, TyId, TyKind};

use super::{ItemRef, Lowering};

/// A path that names one nominal aggregate, with the arguments it wrote.
///
/// The region arguments travel beside the type arguments because a literal must
/// name the instance's regions before its fields are checked: `Held<'a> { ... }`
/// declares a contract, and an omitted list leaves the regions to be inferred.
pub(super) struct NominalPath {
    /// The aggregate the path names, after alias expansion.
    pub(super) definition: DefId,
    /// The written type arguments, or `None` for inference.
    pub(super) args: Option<SubstsId>,
    /// The written region arguments, or `None` when the source wrote none.
    pub(super) regions: Option<RegionList>,
}

impl Lowering<'_> {
    /// Lowers every declared alias target once, in source order.
    ///
    /// Recursive targets may already have finished through another alias, so
    /// this is deliberately idempotent. A failed target stores the error type
    /// and later uses recover without producing a cascade.
    pub(super) fn lower_type_aliases(&mut self) {
        let items = self.type_alias_items.clone();
        for (item, definition) in items {
            if !self.lowered_types.insert(definition) {
                continue;
            }
            self.enter_unit(item.unit);
            let span = self.ast.item(item.id).span;
            let _ = self.ensure_type_alias_target(definition, span);
        }
    }

    /// Returns the lowered target of `definition`, lowering it on first use.
    ///
    /// A reference back to an alias already on the expansion stack is a cycle:
    /// the alias has no finite expansion, so the call reports `E2095` and
    /// returns the error type.
    pub(super) fn ensure_type_alias_target(&mut self, definition: DefId, use_span: Span) -> TyId {
        if let Some(target) = self.hir.type_alias_target(definition) {
            return target;
        }
        if let Some(position) = self
            .type_alias_stack
            .iter()
            .position(|active| *active == definition)
        {
            let mut names: Vec<String> = self.type_alias_stack[position..]
                .iter()
                .map(|active| {
                    format!(
                        "`{}`",
                        self.interner.resolve(self.hir.definitions().name(*active))
                    )
                })
                .collect();
            names.push(format!(
                "`{}`",
                self.interner
                    .resolve(self.hir.definitions().name(definition))
            ));
            let name = self
                .interner
                .resolve(self.hir.definitions().name(definition));
            self.error(
                codes::E2095,
                use_span,
                format!("the type alias `{name}` expands recursively"),
            )
            .help(format!("the cycle is {}", names.join(" -> ")))
            .help("use a struct or enum with a pointer field for recursive data")
            .emit();
            return self.hir.ty_ctxt_mut().error_ty();
        }
        let Some(item) = self.type_alias_decl.get(&definition).copied() else {
            return self.hir.ty_ctxt_mut().error_ty();
        };
        self.ensure_type_alias_declaration(item, definition, use_span)
    }

    fn ensure_type_alias_declaration(
        &mut self,
        item: ItemRef,
        definition: DefId,
        use_span: Span,
    ) -> TyId {
        // The alias may be lowered on demand from a fragment tree, such as a
        // macro type query, so the whole lowering position is restored rather
        // than only the unit index.
        let saved = self.saved_unit();
        self.enter_unit(item.unit);
        let declaration = match &self.ast.item(item.id).kind {
            ItemKind::TypeAlias(declaration) => declaration.clone(),
            _ => {
                self.restore_unit(saved);
                return self.hir.ty_ctxt_mut().error_ty();
            }
        };
        self.type_alias_stack.push(definition);
        let levels = self.push_generic_scope(definition);
        let target = self.lower_type(declaration.ty);
        self.check_region_parameters_used(definition, &[target]);
        self.pop_generic_scope(levels);
        self.type_alias_stack.pop();
        self.restore_unit(saved);
        self.hir.insert_type_alias(definition, target);
        let _ = use_span;
        target
    }

    /// Lowers an alias use in a type position.
    ///
    /// The target is substituted with the supplied arguments. Missing or extra
    /// arguments are diagnosed by the shared type-argument lowering path.
    pub(super) fn lower_type_alias_use(
        &mut self,
        definition: DefId,
        args: Option<&GenericArgs>,
        name_span: Span,
        use_span: Span,
    ) -> TyId {
        let regions = self.instance_region_arguments(definition, args, name_span);
        let target = self.ensure_type_alias_target(definition, use_span);
        let Some(substs) = self.complete_type_arguments(definition, &[], args, false, name_span)
        else {
            return self.hir.ty_ctxt_mut().error_ty();
        };
        let substituted = self.hir.ty_ctxt().substitute(target, substs);
        self.hir
            .ty_ctxt()
            .apply_region_list(definition, substituted, regions)
    }

    /// Resolves a path that must name one nominal struct or enum.
    ///
    /// Type aliases are expanded first. When an expression omits the arguments
    /// of a generic alias, the underlying nominal definition is returned with
    /// no substitution so the existing literal and associated-function paths can
    /// infer them from fields or the call context.
    pub(super) fn nominal_type_for_path(
        &mut self,
        definition: DefId,
        args: Option<&GenericArgs>,
        name_span: Span,
        use_span: Span,
    ) -> Option<NominalPath> {
        if self.hir.definitions().kind(definition) != DefKind::TypeAlias {
            let regions = self.lower_region_arguments(definition, args, name_span);
            let args = self.complete_expr_arguments(definition, args, name_span);
            return Some(NominalPath {
                definition,
                args,
                regions,
            });
        }

        if let Some(args) = args {
            let target = self.lower_type_alias_use(definition, Some(args), name_span, use_span);
            return self.nominal_parts(target, definition);
        }

        let target = self.ensure_type_alias_target(definition, use_span);
        match self.hir.ty_ctxt().kind(target) {
            TyKind::Adt { adt, .. } => Some(NominalPath {
                definition: self.hir.ty_ctxt().adt(adt).def,
                args: None,
                regions: None,
            }),
            TyKind::Error => None,
            _ => {
                self.report_non_nominal_alias(definition, use_span);
                None
            }
        }
    }

    fn nominal_parts(&mut self, target: TyId, alias: DefId) -> Option<NominalPath> {
        match self.hir.ty_ctxt().kind(target) {
            TyKind::Adt { adt, args, regions } => Some(NominalPath {
                definition: self.hir.ty_ctxt().adt(adt).def,
                args: Some(args),
                // The alias expansion already applied the list, so the literal
                // names concrete regions rather than the alias's parameters.
                regions: (self.hir.ty_ctxt().region_list_len(regions) > 0).then_some(regions),
            }),
            TyKind::Error => None,
            _ => {
                self.report_non_nominal_alias(alias, self.hir.definitions().get(alias).span);
                None
            }
        }
    }

    fn report_non_nominal_alias(&mut self, alias: DefId, span: Span) {
        let name = self.interner.resolve(self.hir.definitions().name(alias));
        self.error(
            codes::E2097,
            span,
            format!("the type alias `{name}` does not name a struct or enum"),
        )
        .help("use the underlying nominal type, or use the alias only in a type position")
        .emit();
    }
}
