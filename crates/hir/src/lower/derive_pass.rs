//! Running derive groups after the attribute pass.
//!
//! A derive group binds to the declaration it was written on by span: the item
//! pass keeps the group registered with that span, and whichever item carries it
//! when the pass reaches it — the source declaration, or the one an attribute
//! produced in its place — runs the group. An attribute that removes the
//! declaration, rebuilds it from parts, or emits it twice leaves no single
//! target, and the group reports `E2334` instead of silently disappearing.
//!
//! Helpers are resolved once per group: the union of every derive's declaration,
//! split by position, validates the target's attributes, removes the claimed
//! ones from the macro's view, and exposes them by member through `DeriveInput`.

use std::sync::Arc;

use seal_ast::{AttributePath, ItemKind};
use seal_attributes::{AttributeKind, HelperDeclaration, MacroForm};
use seal_def::DefId;
use seal_error_codes as codes;
use seal_hash::Fingerprint;
use seal_symbol::Symbol;

use super::item_calls::GeneratedUnit;
use super::{DeriveGroup, ItemRef, Lowering};

/// One item's derive group, described and ready to run.
pub(super) struct DerivePending {
    /// The item the group annotates.
    item: ItemRef,
    /// The context of the group's name tokens.
    caller_ctx: seal_symbol::SyntaxContextId,
    /// One entry per derive, in the order the group wrote them.
    plans: Vec<(DefId, super::macros::ItemPlan)>,
}

impl DerivePending {
    /// Returns how many derives the group holds.
    pub(super) fn len(&self) -> usize {
        self.plans.len()
    }
}

/// One helper declaration a group's derives claim.
#[derive(Clone, Copy)]
pub(super) struct HelperClaim {
    /// The derive that declared it.
    owner: DefId,
    /// The declaration, with its name and span.
    declaration: HelperDeclaration,
}

impl Lowering<'_> {
    /// Registers every derive group the header pass validated.
    ///
    /// Registration is keyed by the item, so a group enters the pass once even
    /// though the item is visited again in later rounds.
    pub(super) fn register_derive_groups(&mut self) {
        let mut pending: Vec<(
            (usize, seal_ast::ItemId),
            Vec<AttributePath>,
            seal_span::Span,
        )> = Vec::new();
        for ((unit, id), attributes) in &self.item_attributes {
            if self.derive_registered.contains(&(*unit, *id)) {
                continue;
            }
            if let Some(attribute) = attributes
                .iter()
                .find(|attribute| matches!(attribute.kind, AttributeKind::Derive(_)))
                && let AttributeKind::Derive(paths) = &attribute.kind
            {
                pending.push(((*unit, *id), paths.clone(), attribute.span));
            }
        }
        pending.sort_by_key(|((unit, id), _, _)| (*unit, id.index()));
        for ((unit, id), paths, span) in pending {
            self.derive_registered.insert((unit, id));
            if !self.item_visible(unit, id) {
                continue;
            }
            let item = ItemRef { unit, id };
            let target = self.ast_of(item).item(id).span;
            self.derive_groups.push(DeriveGroup {
                span,
                target,
                paths,
                matches: 0,
                done: false,
            });
        }
    }

    /// Returns the group bound to `target`, when it has not run yet.
    ///
    /// A second item carrying the same span means the attribute emitted the
    /// declaration more than once: no single item is the target, so the group is
    /// reported and none of its derives runs.
    pub(super) fn derive_group_for(&mut self, target: seal_span::Span) -> Option<usize> {
        let index = self
            .derive_groups
            .iter()
            .position(|group| !group.done && group.target == target)?;
        self.derive_groups[index].matches += 1;
        if self.derive_groups[index].matches > 1 {
            let span = self.derive_groups[index].span;
            self.derive_groups[index].done = true;
            self.error(codes::E2334, span, "the derive group has no single target")
                .note("the attribute emitted the declaration it annotated more than once")
                .help("emit the target exactly once, or remove the derive group")
                .emit();
            return None;
        }
        Some(index)
    }

    /// Reports groups no item claimed after the pass finished.
    ///
    /// The attribute removed the declaration, or rebuilt it from parts into a new
    /// span. Either way the derives have no type to extend, and dropping them
    /// quietly would hide the mismatch.
    pub(super) fn report_lost_derive_groups(&mut self) {
        for index in 0..self.derive_groups.len() {
            if self.derive_groups[index].done {
                continue;
            }
            if self.derive_groups[index].matches == 0 {
                self.derive_groups[index].done = true;
                let span = self.derive_groups[index].span;
                self.error(codes::E2334, span, "the derive group has no target")
                    .note("the attribute removed the declaration it annotated, or rebuilt it into a new span")
                    .help("re-emit the declaration unchanged, or remove the derive group with it")
                    .emit();
            }
        }
    }

    /// Runs the group bound to `item`.
    pub(super) fn describe_derive_group(
        &mut self,
        item: ItemRef,
        ast: &super::ast_ref::AstRef<'_>,
        index: usize,
    ) -> Option<(DerivePending, Vec<super::queue::Job<'static>>)> {
        let paths = self.derive_groups[index].paths.clone();
        let group_span = self.derive_groups[index].span;
        self.derive_groups[index].done = true;
        let kind = ast.item(item.id).kind.clone();
        if !matches!(
            kind,
            ItemKind::Struct(_) | ItemKind::Enum(_) | ItemKind::Union(_)
        ) {
            self.error(
                codes::E2317,
                group_span,
                format!("`@derive` cannot annotate {}", item_kind_name(&kind)),
            )
            .help("write `@derive(...)` on a struct, enum, or union")
            .emit();
            return None;
        }

        let derives = self.resolve_derives(item, &paths)?;
        let owners: Vec<DefId> = derives.iter().map(|(definition, _)| *definition).collect();
        let claims = self.claim_helpers(item, &owners)?;
        let helpers = self.collect_helpers(item, ast, &claims)?;
        let target = self.attribute_target(item.id, ast);
        let caller_ctx = self.files[item.unit].ctx;
        let module = self.files[item.unit].module;
        let generated_trees: Option<Arc<[seal_ast::TokenTree]>> =
            self.generated_item_trees(item).map(Arc::from);
        let derive_group_index = ast
            .item(item.id)
            .attributes
            .iter()
            .position(|attribute| self.interner.resolve(attribute.name) == "derive");
        let mut plans = Vec::with_capacity(derives.len());
        let mut jobs = Vec::with_capacity(derives.len());
        for (definition, path) in &derives {
            let Some(segment) = path.segments.last() else {
                continue;
            };
            let generated = generated_trees
                .as_ref()
                .map(|trees| crate::GeneratedSource {
                    trees: Arc::clone(trees),
                    attribute_index: None,
                    derive_group_index,
                    derive_name: Some(segment.name),
                });
            let invocation = crate::DeriveInvocation {
                target,
                item: ast.item(item.id).span,
                group: group_span,
                name: segment.name_span,
                helpers: helpers.clone(),
                generated,
            };
            let Some((plan, job)) = self.describe_supermacro_item(
                *definition,
                None,
                Some(invocation),
                caller_ctx,
                module,
            ) else {
                continue;
            };
            plans.push((*definition, plan));
            jobs.push(job);
        }
        Some((
            DerivePending {
                item,
                caller_ctx,
                plans,
            },
            jobs,
        ))
    }

    /// Applies one described derive group.
    ///
    /// A derive that refused the item has no expansion: its diagnostic is
    /// already reported, and the rest of the group still runs in the order the
    /// group wrote it.
    pub(super) fn apply_derive_group(
        &mut self,
        pending: DerivePending,
        expansions: Vec<Option<crate::Expansion>>,
    ) {
        let DerivePending {
            item,
            caller_ctx,
            plans,
        } = pending;
        self.enter_unit(item.unit);
        for ((definition, plan), expansion) in plans.into_iter().zip(expansions) {
            let Some(expansion) = expansion else {
                continue;
            };
            let Some(expansion) =
                self.finish_supermacro_item(plan.definition, plan.call, plan.ctx, expansion)
            else {
                continue;
            };
            self.expansion_stack.pop();
            let generated = expansion.fragment;
            let tokens = expansion.tokens;
            if let Some(span) = self.generated_module(&generated.ast) {
                self.error(codes::E2331, span, "a macro cannot generate a module")
                    .help("declare the module in source; emit items instead")
                    .emit();
                continue;
            }
            if let Some(span) = self.generated_supermacro(&generated.ast) {
                self.error(
                    codes::E2331,
                    span,
                    "a macro cannot generate a `@supermacro` declaration",
                )
                .help("declare the macro in source, before the derive that uses it")
                .emit();
                continue;
            }
            let record = self.hir.supermacro_expansions().len().saturating_sub(1);
            self.append_generated_unit(
                item,
                GeneratedUnit {
                    ast: generated.ast,
                    tokens,
                    definition,
                    arguments: Fingerprint::ZERO,
                    ctx: self.supermacro_ctx,
                    trace: None,
                    host: Some(super::HostUnit { record, caller_ctx }),
                },
            );
        }
    }

    /// Resolves every path in the group, or reports why none can run.
    ///
    /// A group is one unit: an unknown or misplaced name leaves the target
    /// untouched and runs no derive, so the item never half-applies.
    fn resolve_derives(
        &mut self,
        item: ItemRef,
        paths: &[AttributePath],
    ) -> Option<Vec<(DefId, AttributePath)>> {
        let mut derives = Vec::with_capacity(paths.len());
        let mut failed = false;
        for path in paths {
            let Some(segment) = path.segments.last() else {
                continue;
            };
            let name = self.interner.resolve(segment.name).to_owned();
            let Some(definition) =
                self.resolve_attribute_macro(item.unit, segment.name, segment.name_span)
            else {
                self.error(codes::E2119, path.span, format!("unknown derive `{name}`"))
                    .help("declare it with `@supermacro(form = derive)`")
                    .emit();
                failed = true;
                continue;
            };
            let Some(spec) = self.hir.supermacro_spec(definition) else {
                self.error(
                    codes::E2316,
                    segment.name_span,
                    format!("`{name}` is not a derive macro"),
                )
                .help("declare it with `form = derive`")
                .emit();
                failed = true;
                continue;
            };
            if spec.form != MacroForm::Derive {
                self.error(
                    codes::E2316,
                    segment.name_span,
                    format!(
                        "`{name}` is declared with the `{}` form, so it is not listed in `@derive(...)`",
                        spec.form.name()
                    ),
                )
                .help("declare it with `form = derive`, or invoke it the way its declaration names")
                .emit();
                failed = true;
                continue;
            }
            derives.push((definition, path.clone()));
        }
        (!failed).then_some(derives)
    }

    /// Unions the helpers every macro in `owners` declares.
    ///
    /// A helper named after a macro in scope is `E2302` at its declaration: the
    /// target could never tell the two apart. A derive group passes every
    /// definition in the group; an attribute passes its one definition. The
    /// claim path is shared, so the two forms cannot drift.
    pub(super) fn claim_helpers(
        &mut self,
        item: ItemRef,
        owners: &[DefId],
    ) -> Option<Vec<HelperClaim>> {
        let mut claims = Vec::new();
        let mut failed = false;
        for definition in owners {
            let declarations = self
                .hir
                .supermacro_spec(*definition)
                .map(|spec| spec.helpers.declarations.clone())
                .unwrap_or_default();
            for declaration in &declarations {
                let written = self.interner.resolve(declaration.name);
                if self
                    .resolve_attribute_macro(item.unit, declaration.name, declaration.span)
                    .is_some()
                {
                    self.error(
                        codes::E2302,
                        declaration.span,
                        format!("the helper `{written}` is also a macro in scope"),
                    )
                    .help("rename the helper, or rename the macro it collides with")
                    .emit();
                    failed = true;
                }
                claims.push(HelperClaim {
                    owner: *definition,
                    declaration: *declaration,
                });
            }
        }
        (!failed).then_some(claims)
    }

    /// Validates the target's attributes against the group's union.
    ///
    /// A claimed helper leaves the macro's view and becomes one `HelperMember` at
    /// its position. A helper written where its declaration does not cover it is
    /// `E2319`; a name nobody claims stays unknown for the attribute pass.
    pub(super) fn collect_helpers(
        &mut self,
        item: ItemRef,
        ast: &super::ast_ref::AstRef<'_>,
        claims: &[HelperClaim],
    ) -> Option<Vec<crate::HelperMember>> {
        let item_level: Vec<Symbol> = claims
            .iter()
            .filter(|claim| claim.declaration.item_level)
            .map(|claim| claim.declaration.name)
            .collect();
        let member_level: Vec<Symbol> = claims
            .iter()
            .filter(|claim| !claim.declaration.item_level)
            .map(|claim| claim.declaration.name)
            .collect();
        let mut helpers = Vec::new();
        let mut failed = false;

        let attributes = ast.item(item.id).attributes.clone();
        self.claim_attributes(
            &attributes,
            crate::HelperMemberKind::Item,
            &item_level,
            &member_level,
            claims,
            &mut helpers,
            &mut failed,
        );

        match &ast.item(item.id).kind {
            ItemKind::Struct(declaration) => {
                for (index, field) in declaration.fields.iter().enumerate() {
                    let attributes = ast.field(*field).attributes.clone();
                    self.claim_attributes(
                        &attributes,
                        crate::HelperMemberKind::Field(index as u32),
                        &item_level,
                        &member_level,
                        claims,
                        &mut helpers,
                        &mut failed,
                    );
                }
            }
            ItemKind::Union(declaration) => {
                for (index, field) in declaration.fields.iter().enumerate() {
                    let attributes = ast.field(*field).attributes.clone();
                    self.claim_attributes(
                        &attributes,
                        crate::HelperMemberKind::Field(index as u32),
                        &item_level,
                        &member_level,
                        claims,
                        &mut helpers,
                        &mut failed,
                    );
                }
            }
            ItemKind::Enum(declaration) => {
                for (index, variant) in declaration.variants.iter().enumerate() {
                    let attributes = ast.variant(*variant).attributes.clone();
                    self.claim_attributes(
                        &attributes,
                        crate::HelperMemberKind::Variant(index as u32),
                        &item_level,
                        &member_level,
                        claims,
                        &mut helpers,
                        &mut failed,
                    );
                }
            }
            _ => {}
        }

        if failed {
            return None;
        }
        Some(helpers)
    }

    /// Claims the helper attributes of one position.
    #[allow(clippy::too_many_arguments)]
    fn claim_attributes(
        &mut self,
        attributes: &[seal_ast::Attribute],
        position: crate::HelperMemberKind,
        item_level: &[Symbol],
        member_level: &[Symbol],
        claims: &[HelperClaim],
        helpers: &mut Vec<crate::HelperMember>,
        failed: &mut bool,
    ) {
        let item_position = matches!(position, crate::HelperMemberKind::Item);
        for attribute in attributes {
            if seal_attributes::lookup(self.interner.resolve(attribute.name)).is_some() {
                continue;
            }
            let claimed = if item_position {
                item_level.contains(&attribute.name)
            } else {
                member_level.contains(&attribute.name)
            };
            if claimed {
                helpers.push(crate::HelperMember {
                    member: position,
                    span: attribute.span,
                    name: attribute.name_span,
                    symbol: attribute.name,
                    arguments: attribute.args.as_ref().map(|args| args.span),
                });
                self.used_helpers.extend(
                    claims
                        .iter()
                        .filter(|claim| claim.declaration.name == attribute.name)
                        .map(|claim| (claim.owner, attribute.name)),
                );
                self.pending_attributes
                    .retain(|pending| pending.span != attribute.span);
                continue;
            }
            let misplaced = if item_position {
                member_level.contains(&attribute.name)
            } else {
                item_level.contains(&attribute.name)
            };
            if misplaced {
                let name = self.interner.resolve(attribute.name).to_owned();
                let (written, expected) = if item_position {
                    ("the annotated type", "a member")
                } else {
                    ("a member", "the annotated type")
                };
                self.error(
                    codes::E2319,
                    attribute.span,
                    format!("the helper `@{name}` decorates {expected}, not {written}"),
                )
                .help("write the helper where its declaration covers it")
                .emit();
                // The name is a declared helper, so it is not also an unknown
                // attribute: the positional error is the only report.
                self.pending_attributes
                    .retain(|pending| pending.span != attribute.span);
                *failed = true;
            }
        }
    }

    /// Reports every declared helper nothing in the package claimed.
    ///
    /// The warning is emitted once per `(macro, helper)` pair, at the declaration,
    /// because a helper that nothing writes is a promise the macro's surface does
    /// not keep.
    pub(super) fn report_unused_helpers(&mut self) {
        let mut reported = super::FxHashSet::default();
        // Every function owner in the package, not the compiled-definition
        // list: that list is cleared once each body has run.
        let mut definitions: Vec<DefId> = self
            .function_items
            .iter()
            .map(|(_, owner)| *owner)
            .filter(|owner| self.is_macro_definition(*owner))
            .collect();
        definitions.sort();
        definitions.dedup();
        for definition in definitions {
            // A public macro is part of the package's API: its helpers are for
            // downstream callers, so a package that exports one need not use
            // every helper itself. Only local macros can be proven unused here.
            if self.hir.is_public_api(definition) {
                continue;
            }
            let Some(spec) = self.hir.supermacro_spec(definition) else {
                continue;
            };
            if !matches!(spec.form, MacroForm::Derive | MacroForm::Attribute) {
                continue;
            }
            for declaration in &spec.helpers.declarations {
                if self.used_helpers.contains(&(definition, declaration.name))
                    || !reported.insert((definition, declaration.name))
                {
                    continue;
                }
                self.dcx
                    .warning(format!(
                        "the helper `{}` is declared but never used",
                        self.interner.resolve(declaration.name)
                    ))
                    .lint(seal_diagnostics::UNUSED_HELPER)
                    .primary(declaration.span, "this helper is never claimed")
                    .help("write it on a target of a derive group that declares it, or remove it")
                    .emit();
            }
        }
    }
}

/// Returns a short description of an item kind, for `E2317`.
fn item_kind_name(kind: &ItemKind) -> &'static str {
    match kind {
        ItemKind::Module(_) => "a module declaration",
        ItemKind::Use(_) => "an import",
        ItemKind::Func(_) => "a function",
        ItemKind::Const(_) => "a constant",
        ItemKind::Static(_) => "a static",
        ItemKind::Struct(_) => "a struct",
        ItemKind::Union(_) => "a union",
        ItemKind::OpaqueType(_) => "an opaque type",
        ItemKind::TypeAlias(_) => "a type alias",
        ItemKind::Enum(_) => "an enum",
        ItemKind::Impl(_) => "an implementation",
        ItemKind::Trait(_) => "a trait",
        ItemKind::TraitMethod(_) => "a trait method",
        ItemKind::AssocTypeDecl(_) => "an associated type",
        ItemKind::AssocConst(_) => "an associated constant",
        ItemKind::Macro(_) => "a macro definition",
        ItemKind::MacroCall(_) => "a macro call",
        ItemKind::ExternBlock(_) => "an extern block",
        ItemKind::ExternFunc(_) => "an extern function",
        ItemKind::ExternStatic(_) => "an extern static",
        ItemKind::Error => "this declaration",
    }
}
