//! Item-position macro calls and the fixed point that appends their units.
//!
//! A call in item position is not an expression: it produces declarations that
//! belong to the invoking module, after the call itself. Expansion therefore
//! runs before any body is lowered and never mutates the source trees. Each
//! successful call appends one unit to [`Lowering::files`], the unit's own
//! declarations are collected immediately, and a round only ends when no
//! call made progress. A call that names a macro which does not exist yet stays
//! pending, because a later call in the same round may generate that macro.
//!
//! The order of units is append order, and [`Lowering::top_level_items`]
//! interleaves a unit's items after the call that produced it. That keeps the
//! item order stable across rounds: a call's declarations never move once
//! appended.

use seal_ast::{Ast, ItemKind, MacroCall, MacroKind};
use seal_def::DefId;
use seal_error_codes as codes;
use seal_expand::{Limits, TraceId};
use seal_hash::Fingerprint;

use super::ast_ref::AstRef;
use super::{AstUnit, ItemRef, Lowering};

/// What happened to one item call in the current round.
enum Outcome {
    /// The call produced a unit, a diagnostic, or was skipped for good.
    Done,
    /// The call names no macro yet and may resolve after another call.
    Deferred,
}

/// One generated unit, as the call that wrote it describes it.
pub(super) struct GeneratedUnit {
    pub(super) ast: Ast,
    pub(super) tokens: Vec<seal_lexer::Token>,
    pub(super) definition: DefId,
    pub(super) arguments: Fingerprint,
    pub(super) ctx: seal_symbol::SyntaxContextId,
    pub(super) trace: Option<TraceId>,
    pub(super) host: Option<super::HostUnit>,
}

impl Lowering<'_> {
    /// Appends the units item calls produce, and lower their declarations.
    ///
    /// The item fixed point runs here rather than in the header phase because
    /// a supermacro call needs the host, and the host is installed only for the
    /// definition and body phases. The generated units then need the header
    /// passes that source units already ran, so the passes that can run twice
    /// skip the source declarations they filled before.
    pub(super) fn lower_deferred_item_calls(&mut self) {
        if !self.has_item_calls && !self.has_attribute_candidates {
            return;
        }
        // A macro body compiled for the fixed point sees the signatures and
        // structural types of the package, exactly as it does in the normal
        // definition phase. The generated declarations are not here yet; the
        // passes below run again for them.
        self.lower_host_declarations();
        self.lower_pending_const_types();
        self.lower_pending_defaults();
        self.lower_pending_bounds();
        self.lower_signatures_for_expansion();
        self.lower_type_aliases();
        self.lower_structs();
        self.lower_unions();
        self.lower_opaque_types();
        self.lower_enums();
        let units_before = self.files.len();
        if self.has_attribute_candidates {
            self.expand_attribute_macros();
        }
        self.expand_item_calls();
        // An item call can emit an item whose prefix names an attribute macro.
        // Run the attribute pass once more so that output reaches its final
        // shape before the header collectors see it.
        if self.has_attribute_candidates {
            self.expand_attribute_macros();
        }
        // A kept original was collected after the body requests were built, so
        // its body needs a request even when no unit was appended.
        if self.files.len() == units_before
            && self.replaced_items.is_empty()
            && self.kept_items.is_empty()
        {
            return;
        }
        self.deferred_item_calls = true;
        self.finish_generated_reexports();
        self.lower_pending_const_types();
        self.lower_pending_defaults();
        self.collect_impls();
        self.lower_pending_const_types();
        self.lower_pending_defaults();
        self.lower_pending_bounds();
        self.lower_type_aliases();
        self.lower_structs();
        self.lower_unions();
        self.lower_opaque_types();
        self.lower_enums();
        self.lower_impl_assoc_types();
        self.lower_host_declarations();
        self.collect_extern_items();
        self.lower_extern_declarations();
        // Generated declarations need the same validation as source ones. The
        // passes that record state keep a validated set, and the ones that only
        // report diagnostics are idempotent through diagnostic deduplication.
        self.validate_aggregates();
        self.validate_supertraits();
        self.validate_coherence();
        self.validate_try_impls();
        self.validate_trait_impls();
        self.validate_coerce_unsized_impls();
        self.validate_copy_impls();
        self.validate_drop_impls();
        self.validate_union_field_drops();
    }

    /// Expands every item-position call to a fixed point.
    ///
    /// Calls are visited in item order, once each. A round that expands nothing
    /// ends the loop: the pending calls are reported as unknown macros, because
    /// no later round can name a macro they name. The round limit is the outer
    /// guard against a chain that keeps generating new calls without repeating
    /// a step, which is `E2226`.
    pub(super) fn expand_item_calls(&mut self) {
        self.expanding_item_calls = true;
        let limit = Limits::LANGUAGE.rounds;
        let mut round = 1;
        loop {
            seal_cancel::checkpoint();
            let calls = self.unexpanded_item_calls();
            if calls.is_empty() {
                break;
            }
            let mut progress = false;
            let mut deferred = Vec::new();
            // The header phase has no host, so the first host call and every
            // call after it wait for the deferred pass. Expanding a later
            // declarative call here would append its unit first and reverse
            // source order across the two engines.
            let mut blocked = false;
            for call in calls {
                seal_cancel::checkpoint();
                if blocked {
                    self.deferred_header_calls.insert((call.unit, call.id));
                    continue;
                }
                match self.expand_item_call(call) {
                    Outcome::Done => progress = true,
                    Outcome::Deferred => {
                        // Only a host call opens the deferred region. An
                        // unknown macro stays pending without holding back a
                        // later declarative call that may generate its name.
                        blocked = self.defer_host_item_calls
                            && self.deferred_header_calls.contains(&(call.unit, call.id));
                        deferred.push(call);
                    }
                }
            }
            if !progress {
                if !self.defer_host_item_calls {
                    for call in deferred {
                        self.report_pending_item_call(call);
                    }
                }
                break;
            }
            if round >= limit {
                if let Some(call) = self.unexpanded_item_calls().first().copied() {
                    self.report_round_limit(call, limit);
                }
                break;
            }
            round += 1;
        }
        self.expanding_item_calls = false;
    }

    /// Returns the calls that have no final outcome yet, in item order.
    fn unexpanded_item_calls(&self) -> Vec<ItemRef> {
        self.top_level_items()
            .into_iter()
            .filter(|item| self.is_item_call(*item))
            .filter(|item| !self.expanded_item_calls.contains(&(item.unit, item.id)))
            .filter(|item| {
                !self.defer_host_item_calls
                    || !self.deferred_header_calls.contains(&(item.unit, item.id))
            })
            .collect()
    }

    /// Returns whether the item is a macro call in item position.
    fn is_item_call(&self, item: ItemRef) -> bool {
        let ast = self.files[item.unit].ast.clone();
        matches!(ast.item(item.id).kind, ItemKind::MacroCall(_))
    }

    /// Expands one item call, or leaves it pending for the next round.
    fn expand_item_call(&mut self, item: ItemRef) -> Outcome {
        self.enter_unit(item.unit);
        let ast = self.files[item.unit].ast.clone();
        let ItemKind::MacroCall(call) = &ast.item(item.id).kind else {
            return Outcome::Done;
        };
        let call = call.clone();
        if !self.item_enabled(item.id) {
            // A disabled call is not expanded and does not defer: the `cfg`
            // decision is final for this build.
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        }
        let Some(definition) = self.macro_binding(&call, false) else {
            return Outcome::Deferred;
        };
        if self.hir.is_supermacro(definition) {
            if self.defer_host_item_calls {
                self.deferred_header_calls.insert((item.unit, item.id));
                return Outcome::Deferred;
            }
            return self.expand_host_item(item, definition, &call);
        }
        let Some(macro_def) = self.hir.macro_def(definition).cloned() else {
            // The declaration failed to compile and already reported why. The
            // call does not repeat that diagnostic.
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        };
        if macro_def.kind != MacroKind::Item {
            self.report_wrong_position(call.bang_span, macro_def.kind, MacroKind::Item);
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        }
        let arguments: &[seal_ast::TokenTree] = match &call.args {
            seal_ast::TokenTree::Group { tokens, .. } => tokens,
            single => std::slice::from_ref(single),
        };
        let fingerprint = super::macros::argument_fingerprint(arguments);
        let chain = self.item_call_chain(item.unit);
        if let Some(start) = chain
            .iter()
            .position(|(def, arguments)| *def == definition && *arguments == fingerprint)
        {
            let mut cycle: Vec<DefId> = chain[start..].iter().map(|(def, _)| *def).collect();
            cycle.push(definition);
            self.report_expansion_cycle(&cycle, call.path.span);
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        }
        if chain.len() >= Limits::LANGUAGE.expansion_depth {
            self.report_item_depth_limit(call.path.span, Limits::LANGUAGE.expansion_depth);
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        }
        self.warn_deprecated(definition, call.path.span);
        let parent = self.item_call_trace(item.unit);
        let mut budget = seal_expand::Budget::new(Limits::LANGUAGE);
        let caller_ctx = call.path.segments.last().unwrap_or(&call.path.root).ctx;
        let expansion = self.expander.expand(
            &macro_def.definition,
            arguments,
            caller_ctx,
            call.span,
            parent,
            &mut budget,
        );
        let expansion = match expansion {
            Ok(expansion) => expansion,
            Err(error) => {
                self.report_expand_error(&error);
                self.expanded_item_calls.insert((item.unit, item.id));
                return Outcome::Done;
            }
        };
        let trace = self.expander.traces().get(expansion.trace);
        let interner = &*self.interner;
        let record = crate::ExpansionRecord {
            definition,
            call_span: call.span,
            call_path: call.path.span,
            ctx: expansion.ctx,
            mark: expansion.mark,
            trace: expansion.trace,
            rule_index: trace.map_or(0, |trace| trace.rule_index),
            parent: trace
                .and_then(|trace| trace.parent)
                .map(seal_expand::TraceId::as_u32),
            kind: MacroKind::Item,
            arguments: fingerprint,
            captures: expansion
                .captures
                .iter()
                .map(|capture| crate::MacroCapture {
                    name: capture.name,
                    kind: capture.kind.as_str(),
                    span: capture.span,
                    extent: match (capture.tokens.first(), capture.tokens.last()) {
                        (Some(first), Some(last)) => first.span.cover(last.span),
                        _ => capture.span,
                    },
                    tokens: seal_expand::print_tokens(&capture.tokens, interner),
                })
                .collect(),
            printed: seal_expand::print_tokens(&expansion.tokens, interner),
        };
        self.hir_mut().push_expansion(record);
        let fragment = seal_parser::parse_fragment(
            seal_parser::FragmentKind::Items,
            &expansion.tokens,
            &self.dcx,
            &self.interner,
        );
        if let Some(module) = self.generated_module(&fragment.ast) {
            self.error(codes::E2243, module, "a macro cannot generate a module")
                .help(
                    "declare the module in source; an item macro may generate items, \
                 implementations, and macros inside the invoking module",
                )
                .emit();
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        }
        self.append_generated_unit(
            item,
            GeneratedUnit {
                ast: fragment.ast,
                tokens: expansion.tokens,
                definition,
                arguments: fingerprint,
                ctx: expansion.ctx,
                trace: Some(expansion.trace),
                host: None,
            },
        );
        Outcome::Done
    }

    /// Expands one host supermacro in item position.
    fn expand_host_item(&mut self, item: ItemRef, definition: DefId, call: &MacroCall) -> Outcome {
        let arguments: &[seal_ast::TokenTree] = match &call.args {
            seal_ast::TokenTree::Group { tokens, .. } => tokens,
            single => std::slice::from_ref(single),
        };
        let fingerprint = super::macros::argument_fingerprint(arguments);
        let chain = self.item_call_chain(item.unit);
        if let Some(start) = chain
            .iter()
            .position(|(def, arguments)| *def == definition && *arguments == fingerprint)
        {
            let mut cycle: Vec<DefId> = chain[start..].iter().map(|(def, _)| *def).collect();
            cycle.push(definition);
            self.report_expansion_cycle(&cycle, call.path.span);
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        }
        if chain.len() >= Limits::LANGUAGE.expansion_depth {
            self.report_item_depth_limit(call.path.span, Limits::LANGUAGE.expansion_depth);
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        }
        self.warn_deprecated(definition, call.path.span);
        let caller_ctx = call.path.segments.last().unwrap_or(&call.path.root).ctx;
        let Some(expansion) = self.expand_supermacro(definition, call, MacroKind::Item) else {
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        };
        self.expansion_stack.pop();
        let fragment = expansion.fragment;
        let tokens = expansion.tokens;
        if let Some(span) = self.generated_module(&fragment.ast) {
            self.error(codes::E2331, span, "a macro cannot generate a module")
                .help(
                    "declare the module in source; an item macro may generate items, \
                     implementations, and macros inside the invoking module",
                )
                .emit();
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        }
        if let Some(span) = self.generated_supermacro(&fragment.ast) {
            self.error(
                codes::E2331,
                span,
                "a macro cannot generate a `@supermacro` declaration",
            )
            .help("declare the macro in source, before the call that uses it")
            .emit();
            self.expanded_item_calls.insert((item.unit, item.id));
            return Outcome::Done;
        }
        let record = self.hir.supermacro_expansions().len() - 1;
        let ctx = self.supermacro_ctx;
        self.append_generated_unit(
            item,
            GeneratedUnit {
                ast: fragment.ast,
                tokens,
                definition,
                arguments: fingerprint,
                ctx,
                trace: None,
                host: Some(super::HostUnit { record, caller_ctx }),
            },
        );
        Outcome::Done
    }

    /// Returns the span of a generated `@supermacro` declaration, if any.
    pub(super) fn generated_supermacro(&self, ast: &Ast) -> Option<seal_span::Span> {
        ast.program()
            .items()
            .iter()
            .flat_map(|item| ast.item(*item).attributes.iter())
            .find(|attribute| self.interner.resolve(attribute.name) == "supermacro")
            .map(|attribute| attribute.name_span)
    }

    /// Returns the span of a module declaration in a generated fragment.
    ///
    /// The module tree is built once from source, so a generated `module` has
    /// no id to join and would silently change the meaning of every path that
    /// names it. It is rejected instead of half-supported.
    pub(super) fn generated_module(&self, ast: &Ast) -> Option<seal_span::Span> {
        ast.program()
            .items()
            .iter()
            .find(|id| matches!(ast.item(**id).kind, ItemKind::Module(_)))
            .map(|id| ast.item(*id).span)
    }

    /// Appends the unit one call produced and collects its declarations.
    pub(super) fn append_generated_unit(&mut self, item: ItemRef, generated: GeneratedUnit) {
        let GeneratedUnit {
            ast,
            tokens,
            definition,
            arguments,
            ctx,
            trace,
            host,
        } = generated;
        let item_ids = ast.program().items().to_vec();
        let item_tokens = Self::item_token_ranges(&tokens, &self.interner, item_ids.len());
        let def_site = self.expander.hygiene().def_site_of(ctx);
        let invocation = &self.files[item.unit];
        let (file_index, file, module, package, instance) = (
            invocation.file_index,
            invocation.file,
            invocation.module,
            invocation.package,
            invocation.instance,
        );
        let index = self
            .files
            .iter()
            .filter(|unit| {
                unit.origin
                    .is_some_and(|origin| origin.0 == item.unit && origin.1 == item.id)
            })
            .count();
        let unit = self.files.len();
        self.files.push(AstUnit {
            file_index,
            file,
            ast: AstRef::owned(ast),
            module,
            package,
            instance,
            origin: Some((item.unit, item.id, index)),
            ctx,
            def_site: Some(def_site),
            host,
        });
        for (id, range) in item_ids.into_iter().zip(item_tokens) {
            self.generated_item_tokens
                .insert((unit, id), tokens[range].to_vec());
        }
        self.item_call_expansions.insert(
            (item.unit, item.id),
            super::ItemExpansion {
                definition,
                arguments,
                trace,
                record: host.map(|host| host.record),
            },
        );
        self.expanded_item_calls.insert((item.unit, item.id));
        // The unit's attributes are validated before its items are filtered by
        // `cfg`, so a generated `@test` or `@cfg` behaves like a source one.
        self.lower_unit_attributes(unit);
        let generated = self.files[unit].ast.clone();
        let cfg = self.hir.package(package).cfg.clone();
        self.graph
            .collect_item_names(module, &generated, &cfg, &self.interner);
        // The unit's `use` declarations join the table of the expansion that
        // wrote them, so the items collected next and the next round resolve
        // them like any other name at that context.
        self.bind_unit_imports(unit);
        self.bind_unit_reexports(unit);
        // A generated item whose prefix names an attribute macro has no final
        // shape yet, exactly like a source one: the attribute pass collects its
        // replacement, or collects the original when the macro does not run.
        let items: Vec<ItemRef> = self
            .unit_items(unit)
            .into_iter()
            .filter(|item| !self.item_awaits_attribute(*item))
            .collect();
        self.collect_items_of(&items);
    }

    /// Returns the resolved expansions that produced `unit`, outermost first.
    ///
    /// A unit records the call it came from, so the chain is the parent chain of
    /// the expansion that is about to run. A repeated `(macro, arguments)` pair
    /// on it is recursion that would never end.
    pub(super) fn item_call_chain(&self, unit: usize) -> Vec<(DefId, Fingerprint)> {
        let mut frames = Vec::new();
        let mut current = self.files[unit]
            .origin
            .map(|(parent, item, _)| (parent, item));
        while let Some((parent, item)) = current {
            let Some(expansion) = self.item_call_expansions.get(&(parent, item)) else {
                break;
            };
            frames.push((expansion.definition, expansion.arguments));
            current = self.files[parent]
                .origin
                .map(|(ancestor, item, _)| (ancestor, item));
        }
        frames.reverse();
        frames
    }

    /// Returns the expansion that produced the unit being lowered.
    ///
    /// A generated unit's declarations carry the call that wrote them, so a
    /// diagnostic about one of them can point at that call.
    pub(super) fn unit_expansion(&self) -> Option<seal_diagnostics::ExpansionInfo> {
        let expansion = self.item_call_expansions.get(&(
            self.files[self.current_unit].origin?.0,
            self.files[self.current_unit].origin?.1,
        ))?;
        if let Some(record) = expansion.record {
            let record = self.hir.supermacro_expansions().get(record)?;
            return Some(seal_diagnostics::ExpansionInfo {
                rule: 0,
                mark: 0,
                parent: None,
                call_site: record.call_span,
            });
        }
        let trace = expansion.trace?;
        let record = self
            .hir
            .expansions()
            .iter()
            .find(|record| record.trace == trace)?;
        Some(seal_diagnostics::ExpansionInfo {
            rule: record.rule_index,
            mark: record.mark.as_u32(),
            parent: record.parent,
            call_site: record.call_span,
        })
    }

    /// Returns the trace of the expansion that produced `unit`.
    pub(super) fn item_call_trace(&self, unit: usize) -> Option<TraceId> {
        let (parent, item, _) = self.files[unit].origin?;
        self.item_call_expansions.get(&(parent, item))?.trace
    }

    /// Reports a call that no round could resolve.
    fn report_pending_item_call(&mut self, item: ItemRef) {
        self.enter_unit(item.unit);
        let ast = self.files[item.unit].ast.clone();
        let ItemKind::MacroCall(call) = &ast.item(item.id).kind else {
            return;
        };
        let call: MacroCall = call.clone();
        self.report_unresolved_macro(call.bang_span, &call.path);
    }

    /// Binds the imports one generated unit declares.
    ///
    /// Each `use` names its expansion's context, and the names it binds are
    /// visible only to that context, so the table is created per context and
    /// never merges with the file's source table. Re-export declarations are
    /// handled with the generated re-exports, because they expose a name to
    /// every reader instead of binding one for the expansion.
    fn bind_unit_imports(&mut self, unit: usize) {
        let (file_index, module, package, ast) = {
            let entry = &self.files[unit];
            (
                entry.file_index,
                entry.module,
                entry.package,
                entry.ast.clone(),
            )
        };
        let _ = file_index;
        let cfg = self.hir.package(package).cfg.clone();
        let declarations: Vec<(seal_ast::UsePath, seal_symbol::SyntaxContextId)> = ast
            .program()
            .items()
            .iter()
            .filter(|item| {
                ast.item_cfg(**item)
                    .is_none_or(|condition| cfg.evaluate(&ast, condition, &self.interner))
            })
            .filter_map(|item| match &ast.item(*item).kind {
                ItemKind::Use(declaration) if declaration.visibility.is_none() => {
                    Some((declaration.path.clone(), declaration.ctx))
                }
                _ => None,
            })
            .collect();
        for (path, ctx) in declarations {
            let table = self.marked_imports.entry(ctx).or_default();
            super::imports::resolve_declaration(
                &self.graph,
                table,
                package,
                module,
                &path,
                &self.dcx,
                &self.interner,
            );
        }
    }

    /// Collects and attempts the re-exports one generated unit declares.
    ///
    /// The leaves are collected once, because collection is where a malformed
    /// declaration is reported, and then attempted quietly. A target that a
    /// later round generates resolves in the final pass, which is also where a
    /// re-export that never resolves is diagnosed.
    fn bind_unit_reexports(&mut self, unit: usize) {
        let (file, ast, package, module) = {
            let entry = &self.files[unit];
            (entry.file, entry.ast.clone(), entry.package, entry.module)
        };
        let pending = super::reexports::collect(
            &self.graph,
            &[super::reexports::ReexportUnit {
                ast: &ast,
                file,
                package,
                module,
            }],
            &self.dcx,
            &self.interner,
        );
        if pending.is_empty() {
            return;
        }
        super::reexports::resolve_pending(
            &mut self.graph,
            pending.clone(),
            &self.dcx,
            &self.interner,
            false,
        );
        self.generated_reexports.extend(pending);
    }

    /// Returns the token trees of an item an expansion produced.
    ///
    /// The item's tokens carry template spans, so rebuilding it from the
    /// source map would read the macro definition instead of the declaration.
    /// The generated unit stores the original token slice for exactly this
    /// case.
    pub(super) fn generated_item_trees(&self, item: ItemRef) -> Option<Vec<seal_ast::TokenTree>> {
        let tokens = self.generated_item_tokens.get(&(item.unit, item.id))?;
        let source: Vec<seal_lexer::Token> = tokens
            .iter()
            .map(|token| token.with_ctx(seal_symbol::SyntaxContextId::ROOT))
            .collect();
        seal_expand::build(&source).ok()
    }

    /// Reports that the item-call ancestor chain reached the nesting limit.
    ///
    /// The logical chain of generated units is bounded like any other
    /// expansion chain. A cycle is `E2226`; a chain that is merely too long is
    /// the chain-limit code, so a reader can tell a loop from a deep program.
    fn report_item_depth_limit(&mut self, span: seal_span::Span, limit: usize) {
        self.error(
            codes::E2326,
            span,
            format!("item macro expansion is nested more than {limit} levels deep"),
        )
        .help("make the nested calls produce less code, or stop the chain with a `cfg` or a rule")
        .emit();
    }

    /// Splits flat expansion tokens into one range per parsed item.
    ///
    /// The parser accepted the whole expansion, so parsing one item at a time
    /// yields exactly the item boundaries. A trailing EOF token is not part of any
    /// item and ends the scan.
    fn item_token_ranges(
        tokens: &[seal_lexer::Token],
        interner: &seal_symbol::Interner,
        expected: usize,
    ) -> Vec<std::ops::Range<usize>> {
        let mut ranges = Vec::with_capacity(expected);
        let mut start = 0;
        while ranges.len() < expected && start < tokens.len() {
            if tokens[start].kind == seal_lexer::TokenKind::Eof {
                break;
            }
            let Ok(fragment) = seal_parser::try_parse_fragment(
                seal_parser::FragmentKind::Item,
                &tokens[start..],
                seal_parser::StopSet::new(),
                interner,
            ) else {
                break;
            };
            if fragment.consumed == 0 {
                break;
            }
            let end = start + fragment.consumed;
            ranges.push(start..end);
            start = end;
        }
        ranges
    }

    /// Reports that the fixed point did not settle within the round limit.
    fn report_round_limit(&mut self, item: ItemRef, limit: usize) {
        self.enter_unit(item.unit);
        let ast = self.files[item.unit].ast.clone();
        let ItemKind::MacroCall(call) = &ast.item(item.id).kind else {
            return;
        };
        self.error(
            codes::E2226,
            call.bang_span,
            format!("item macro expansion did not settle after {limit} rounds"),
        )
        .help("make each call generate a different item, or stop the chain with a `cfg` or a rule")
        .emit();
    }
}
