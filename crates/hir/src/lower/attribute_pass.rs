//! Running custom attribute macros on source items.
//!
//! The header pass collects the declarations before a macro runtime exists, so
//! this pass runs later, when the host is installed. It resolves every unknown
//! attribute against the macro namespace, expands the one that claims the item,
//! and replaces the item with the units the macro produced.
//!
//! Replacement is a graph operation, not an AST mutation: the source item is
//! hidden from [`Lowering::item_visible`], its header name is taken back out of
//! the module graph, and the output is appended as a generated unit whose origin
//! is the source item. `top_level_items` then inserts the unit exactly where the
//! item stood.

use std::sync::Arc;

use seal_ast::{ItemId, ItemKind};
use seal_error_codes as codes;
use seal_expand::Limits;
use seal_hash::Fingerprint;

use super::item_calls::GeneratedUnit;
use super::{ItemRef, Lowering, PendingAttribute};

impl Lowering<'_> {
    /// Expands every item whose prefix names an attribute macro.
    ///
    /// The pass is idempotent: an item whose pass finished is never visited
    /// again, including one that was refused or removed. A generated item joins
    /// the next round, so an attribute that emits another attributed item is
    /// expanded once more, under the language's round limit.
    pub(super) fn expand_attribute_macros(&mut self) {
        if !self.has_attribute_candidates {
            return;
        }
        let limit = Limits::LANGUAGE.rounds;
        let mut round = 1;
        loop {
            self.register_derive_groups();
            let items = self.top_level_items();
            let mut progress = false;
            // The round's derive groups, described in source order and run in
            // one drain after the loop.
            let mut pending: Vec<super::derive_pass::DerivePending> = Vec::new();
            let mut jobs = Vec::new();
            for item in items {
                if self.attribute_passes.contains(&(item.unit, item.id)) {
                    continue;
                }
                self.enter_unit(item.unit);
                if !self.item_visible(item.unit, item.id) {
                    self.attribute_passes.insert((item.unit, item.id));
                    continue;
                }
                let ast = self.ast_of(item);
                let replaceable = !matches!(
                    ast.item(item.id).kind,
                    ItemKind::Macro(_) | ItemKind::Module(_) | ItemKind::Use(_) | ItemKind::Error
                );
                let replaced = replaceable && self.expand_attribute_item(item, &ast);
                // A group runs on the item the attribute pass left behind. When
                // the attribute replaced the item, the output carries the same
                // span in a generated unit, and the next round finds the group
                // there.
                //
                // The group is described now and run with the round's other
                // groups: describing reads nothing an expansion produces, so the
                // round's runs are independent, and the results are applied in
                // source order below.
                if !replaced && let Some(group) = self.derive_group_for(ast.item(item.id).span) {
                    if let Some((described, described_jobs)) =
                        self.describe_derive_group(item, &ast, group)
                    {
                        pending.push(described);
                        jobs.extend(described_jobs);
                    }
                }
                progress = progress || replaced;
                self.attribute_passes.insert((item.unit, item.id));
            }
            if !pending.is_empty() {
                let mut results = self.run_jobs(jobs).into_iter();
                for described in pending {
                    let count = described.len();
                    let expansions: Vec<Option<crate::Expansion>> =
                        results.by_ref().take(count).collect();
                    self.apply_derive_group(described, expansions);
                    progress = true;
                }
            }
            if !progress {
                break;
            }
            if round >= limit {
                if let Some(item) = self
                    .top_level_items()
                    .into_iter()
                    .find(|item| !self.attribute_passes.contains(&(item.unit, item.id)))
                {
                    let span = self.ast_of(item).item(item.id).span;
                    self.error(
                        codes::E2226,
                        span,
                        "the attribute expansion does not terminate",
                    )
                    .help("make each generated item consume a different part of the input")
                    .emit();
                }
                break;
            }
            round += 1;
        }
        self.report_lost_derive_groups();
        self.report_unclaimed_attributes();
        self.report_unused_helpers();
        let scopes = self.module_scopes.clone();
        self.hir_mut().install_module_scopes(scopes);
    }

    /// Expands one item's custom attribute, when it has exactly one.
    ///
    /// Returns whether the item was replaced. A refusal reports its diagnostic
    /// and leaves the item in place, so the rest of the build still sees the
    /// declaration the user wrote.
    fn expand_attribute_item(&mut self, item: ItemRef, ast: &super::ast_ref::AstRef<'_>) -> bool {
        let attributes = ast.item(item.id).attributes.clone();
        let mut custom = Vec::new();
        for (attribute_index, attribute) in attributes.into_iter().enumerate() {
            if seal_attributes::lookup(self.interner.resolve(attribute.name)).is_some() {
                continue;
            }
            let Some(definition) =
                self.resolve_attribute_macro(item.unit, attribute.name, attribute.name_span)
            else {
                continue;
            };
            // The name names a macro, so the pending record is this pass's to
            // report: from here on it must not surface again as an unknown one.
            self.pending_attributes
                .retain(|pending| pending.span != attribute.span);
            let Some(spec) = self.hir.supermacro_spec(definition) else {
                self.error(
                    codes::E2316,
                    attribute.name_span,
                    format!(
                        "`{}` is not an attribute macro",
                        self.interner.resolve(attribute.name)
                    ),
                )
                .help("invoke it with the form its declaration names")
                .emit();
                self.keep_original_item(item);
                return false;
            };
            if spec.form != seal_attributes::MacroForm::Attribute {
                self.error(
                    codes::E2316,
                    attribute.name_span,
                    format!(
                        "`{}` is declared with the `{}` form, so it is not invoked as an attribute",
                        self.interner.resolve(attribute.name),
                        spec.form.name()
                    ),
                )
                .help(if spec.form == seal_attributes::MacroForm::Derive {
                    "write `@derive(Name)` on the type whose code it generates"
                } else {
                    "invoke it with `name!(...)`, the form its declaration names"
                })
                .emit();
                self.keep_original_item(item);
                return false;
            }
            custom.push((attribute_index, attribute, definition));
        }
        if custom.is_empty() {
            return false;
        }
        if custom.len() > 1 {
            let second = custom[1].1.span;
            self.error(
                codes::E2318,
                second,
                "more than one custom attribute annotates this item",
            )
            .note("only one attribute may own the replacement")
            .help("combine the behaviors, or use a derive group that appends")
            .emit();
            self.keep_original_item(item);
            return false;
        }
        let (attribute_index, attribute, definition) = &custom[0];
        // The target is handed over as its tokens in the source file. A unit a
        // declarative macro produced mixes the definition's spans with the
        // captures', so those tokens have no single range to read back; the
        // macro would receive text that is not the declaration it annotates.
        if self.declarative_generated(item.unit) {
            self.error(
                codes::E2317,
                attribute.name_span,
                format!(
                    "`@{}` cannot annotate a declaration another macro produced",
                    self.interner.resolve(attribute.name)
                ),
            )
            .help("write the attribute on the declaration in source")
            .note("a declarative macro re-emits the caller's tokens, so the declaration has no source range of its own")
            .emit();
            self.keep_original_item(item);
            return false;
        }
        let Some(claims) = self.claim_helpers(item, &[*definition]) else {
            self.keep_original_item(item);
            return false;
        };
        let Some(helpers) = self.collect_helpers(item, ast, &claims) else {
            self.keep_original_item(item);
            return false;
        };
        let target = self.attribute_target(item.id, ast);
        let derive_group = self.derive_group_span(item);
        let generated = self.generated_item_trees(item).map(|trees| {
            let derive_group_index = derive_group.and_then(|_| {
                ast.item(item.id)
                    .attributes
                    .iter()
                    .position(|attribute| self.interner.resolve(attribute.name) == "derive")
            });
            crate::GeneratedSource {
                trees: Arc::from(trees),
                attribute_index: Some(*attribute_index),
                derive_group_index,
                derive_name: None,
            }
        });
        let invocation = crate::AttributeInvocation {
            target,
            item: ast.item(item.id).span,
            arguments: attribute.args.as_ref().map(|args| args.span),
            attribute: attribute.span,
            name: attribute.name_span,
            derive_group,
            helpers,
            generated,
        };
        let caller_ctx = self.files[item.unit].ctx;
        let module = self.files[item.unit].module;
        let Some(expansion) =
            self.expand_supermacro_item(*definition, Some(invocation), None, caller_ctx, module)
        else {
            // The macro refused the item, or its run failed. The build already
            // carries the diagnostic; keeping the declaration means the rest
            // of the package still resolves the names the user wrote.
            self.keep_original_item(item);
            return false;
        };
        self.expansion_stack.pop();
        let mut generated = expansion.fragment;
        let generated_tokens = expansion.tokens;
        // The documentation describes the declaration the user wrote, and the
        // replacement takes its place. A macro that writes its own docs wins;
        // otherwise the annotated item's doc range moves to the first emitted
        // declaration, so the text is still the user's own comment.
        self.carry_docs(ast.item(item.id).docs, &mut generated.ast);
        if let Some(span) = self.generated_module(&generated.ast) {
            self.error(codes::E2331, span, "a macro cannot generate a module")
                .help("declare the module in source; emit items instead")
                .emit();
            self.keep_original_item(item);
            return false;
        }
        if let Some(span) = self.generated_supermacro(&generated.ast) {
            self.error(
                codes::E2331,
                span,
                "a macro cannot generate a `@supermacro` declaration",
            )
            .help("declare the macro in source, before the attribute that uses it")
            .emit();
            self.keep_original_item(item);
            return false;
        }
        self.replaced_items.insert((item.unit, item.id));
        let record = self.hir.supermacro_expansions().len().saturating_sub(1);
        self.append_generated_unit(
            item,
            GeneratedUnit {
                ast: generated.ast,
                tokens: generated_tokens,
                definition: *definition,
                arguments: Fingerprint::ZERO,
                ctx: self.supermacro_ctx,
                trace: None,
                host: Some(super::HostUnit { record, caller_ctx }),
            },
        );
        true
    }

    /// Returns the `@derive(...)` span written on `item`, when there is one.
    ///
    /// The group is not part of an attribute's input: the derive pass consumes
    /// it after the replacement, and an attribute that re-emitted it would run
    /// the group twice.
    pub(super) fn derive_group_span(&self, item: ItemRef) -> Option<seal_span::Span> {
        self.item_attributes
            .get(&(item.unit, item.id))
            .and_then(|attributes| {
                attributes.iter().find_map(|attribute| {
                    matches!(attribute.kind, seal_attributes::AttributeKind::Derive(_))
                        .then_some(attribute.span)
                })
            })
    }

    /// Returns whether a declarative macro produced the unit.
    ///
    /// A supermacro's output is a token stream the kernel lexed into its own
    /// file, so its declarations do have a readable range; a declarative engine
    /// re-emits the caller's tokens with their original spans.
    fn declarative_generated(&self, unit: usize) -> bool {
        let source = &self.files[unit];
        source.origin.is_some() && source.host.is_none()
    }

    /// Returns the target span, starting at the item's documentation.
    pub(super) fn attribute_target(
        &self,
        id: ItemId,
        ast: &super::ast_ref::AstRef<'_>,
    ) -> seal_span::Span {
        let item = ast.item(id);
        item.docs.map_or(item.span, |docs| docs.cover(item.span))
    }

    /// Moves the annotated item's documentation to its replacement.
    ///
    /// Only the first emitted declaration receives it: an attribute that emits
    /// several items annotated one declaration, and that declaration's docs
    /// belong on the declaration that stands in its place.
    fn carry_docs(&self, docs: Option<seal_span::Span>, generated: &mut seal_ast::Ast) {
        let Some(docs) = docs else {
            return;
        };
        let Some(&first) = generated.program().items().first() else {
            return;
        };
        if generated.item(first).docs.is_none() {
            generated.item_mut(first).docs = Some(docs);
        }
    }

    /// Collects an item whose attribute did not replace it.
    ///
    /// The header pass skipped every attributed item, because a successful
    /// replacement must be the only declaration collected. A refusal or a
    /// failed run leaves the item the user wrote in place, so it is collected
    /// here, exactly once, with the attributes lowering ignores.
    fn keep_original_item(&mut self, item: ItemRef) {
        if !self.kept_items.insert((item.unit, item.id)) {
            return;
        }
        self.enter_unit(item.unit);
        self.collect_items_of(&[item]);
    }

    /// Resolves one attribute name to a macro in the unit's scope.
    pub(super) fn resolve_attribute_macro(
        &mut self,
        unit: usize,
        name: seal_symbol::Symbol,
        span: seal_span::Span,
    ) -> Option<seal_def::DefId> {
        let ctx = self.files[unit].ctx;
        let site = self.resolve_site(ctx);
        self.with_resolve_site(site, |this| this.macro_def_lookup(name, span, true, ctx))
    }

    /// Reports unknown attributes that no macro claimed.
    ///
    /// A custom attribute written on a field, variant, parameter, statement, or
    /// macro definition is not a declaration the pass can replace. Resolving the
    /// name first keeps it from being reported as unknown when the macro exists.
    fn report_unclaimed_attributes(&mut self) {
        let pending: Vec<PendingAttribute> = std::mem::take(&mut self.pending_attributes);
        for attribute in pending {
            if self
                .resolve_attribute_macro(attribute.unit, attribute.name, attribute.span)
                .is_some()
            {
                // A macro on a declaration the build removed (a `cfg` that is
                // false, or a test outside the test configuration) is not a
                // misplaced attribute: the whole declaration is gone.
                if attribute
                    .item
                    .is_some_and(|id| !self.item_visible(attribute.unit, id))
                {
                    continue;
                }
                self.error(
                    codes::E2317,
                    attribute.span,
                    format!(
                        "`@{}` cannot annotate {}",
                        self.interner.resolve(attribute.name),
                        target_name(attribute.target)
                    ),
                )
                .help("write the attribute on an item the macro can replace")
                .emit();
            } else {
                self.report_unknown_attribute(attribute.name, attribute.span);
            }
            // An unknown attribute on a collected item is the only report: the
            // declaration stays in the tree, so its name still resolves.
            if let Some(id) = attribute.item
                && self.item_visible(attribute.unit, id)
            {
                self.keep_original_item(ItemRef {
                    unit: attribute.unit,
                    id,
                });
            }
        }
        self.has_attribute_candidates = false;
    }
}

/// Returns a short description of an attribute target for a diagnostic.
fn target_name(target: seal_attributes::AttributeTarget) -> &'static str {
    match target {
        seal_attributes::AttributeTarget::Field => "a field",
        seal_attributes::AttributeTarget::Variant => "an enum variant",
        seal_attributes::AttributeTarget::Macro => "a macro definition",
        seal_attributes::AttributeTarget::MacroCall => "a macro call",
        seal_attributes::AttributeTarget::Module => "a module declaration",
        seal_attributes::AttributeTarget::Import => "an import",
        _ => "this declaration",
    }
}
