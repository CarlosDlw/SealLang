//! Macro resolution and expansion.
//!
//! A macro is an item in its own namespace: `macro name -> kind { rules }`
//! declares it, and `name!(...)` calls it. A call expands before lowering sees
//! it: the engine produces tokens, the parser turns them into a fragment, and
//! lowering lowers that fragment in place, with the fragment's own tree as the
//! current one.
//!
//! The expanded tokens carry the definition site's context, so a name written in
//! the template refers to what the definition could see, while a capture carries
//! the caller's context and refers to what the call site could see.

use std::sync::Arc;

use seal_ast::{MacroCall, MacroKind, MacroPath, TokenTree};
use seal_def::DefId;
use seal_lexer::Token;

use crate::ModuleId;
use crate::module::Namespace;
use seal_error_codes::ErrorCode;
use seal_parser::{
    FragmentKind, FragmentRoot, StopSet, parse_fragment, try_parse_fragment,
    try_parse_item_fragment,
};
use seal_span::Span;
use seal_symbol::SyntaxContextId;

use super::Lowering;
use super::ast_ref::AstRef;
use crate::expr::Expr;

/// The code for a macro path that names no macro in scope.
pub(super) const UNKNOWN_MACRO: ErrorCode = seal_error_codes::E2220;

/// The code for a call in a position its macro does not produce.
pub(super) const WRONG_POSITION: ErrorCode = seal_error_codes::E2221;

impl<'a> Lowering<'a> {
    /// Reports that a macro call names no macro.
    ///
    /// The message spells the path as written, so the call site is identifiable
    /// without the source. The helper exists so every position (expression,
    /// type, pattern, statement) reports one wording.
    ///
    /// An unqualified call also gets the names it could have used, because the
    /// usual mistake here is a misspelling or a missing `use`: nothing else in
    /// the file renames a macro.
    pub(super) fn report_unresolved_macro(&mut self, span: Span, path: &MacroPath) {
        let spelling = self.render_macro_path(path);
        let mut diagnostic = self
            .error(UNKNOWN_MACRO, span, format!("unknown macro `{spelling}`"))
            .help("declare it with `macro name -> expr { ... }` or import it with `use`");
        if path.segments.is_empty() {
            let ctx = path.root.ctx;
            let names = self.macros_in_scope(ctx);
            diagnostic = diagnostic.note(self.scope_note(&names));
        }
        diagnostic.emit();
    }

    /// Renders the note that lists the macro names a call site can use.
    ///
    /// A short list stays on one line; a long one is cut, because the note is a
    /// hint and not an inventory of the module.
    fn scope_note(&self, names: &[String]) -> String {
        const LISTED: usize = 8;
        if names.is_empty() {
            return "no macro is declared or imported in this module".to_owned();
        }
        let listed: Vec<String> = names
            .iter()
            .take(LISTED)
            .map(|name| format!("`{name}`"))
            .collect();
        let mut note = format!("the macros in scope here are {}", listed.join(", "));
        if names.len() > LISTED {
            note.push_str(&format!(", and {} more", names.len() - LISTED));
        }
        note
    }

    /// Returns the macro names an unqualified call can use, sorted.
    ///
    /// The macros declared in the current module and the ones its imports bind
    /// are both callable by their bare name, so the list is the union of the two
    /// in name order.
    fn macros_in_scope(&self, ctx: SyntaxContextId) -> Vec<String> {
        let mut names: Vec<String> = self
            .module_scopes
            .get(&self.current_module)
            .map(|scope| {
                scope
                    .names(Namespace::Macro)
                    .map(|(name, _)| self.interner.resolve(name).to_owned())
                    .collect()
            })
            .unwrap_or_default();
        for (_, table, _) in self.import_tables(ctx) {
            for (name, binding) in table.iter() {
                if matches!(
                    binding.target,
                    crate::module::ImportTarget::Item {
                        namespace: Namespace::Macro,
                        ..
                    }
                ) {
                    names.push(self.interner.resolve(name).to_owned());
                }
            }
        }
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Reports an invocation that closes a cycle through the unit being compiled.
    ///
    /// The two ends are named: the definition whose unit reaches this body, and
    /// the body that invokes it. Moving the helper out of the code the definition
    /// calls breaks the cycle (design D11).
    fn report_definition_cycle(&mut self, definition: DefId, call: &MacroCall) {
        let name = self
            .interner
            .resolve(self.hir.definitions().name(definition))
            .to_owned();
        let helper = self
            .function
            .map(|owner| {
                self.interner
                    .resolve(self.hir.definitions().name(owner))
                    .to_owned()
            })
            .unwrap_or_default();
        // The path is every definition on the compile stack from the one that
        // is being reached, so a three-definition chain is reported as one path
        // instead of a pair that hides the middle.
        let mut chain: Vec<String> = self
            .compiling_definitions
            .iter()
            .skip_while(|owner| **owner != definition)
            .map(|owner| {
                self.interner
                    .resolve(self.hir.definitions().name(*owner))
                    .to_owned()
            })
            .collect();
        chain.push(name.clone());
        self.error(
            seal_error_codes::E2360,
            call.path.span,
            format!("`{helper}` invokes `{name}` while `{name}` is being compiled"),
        )
        .note(format!(
            "`{name}` is compiled together with the code it calls, and `{helper}` is one of those bodies"
        ))
        .note(format!("the cycle: {}", chain.join(" -> ")))
        .help("move the helper out of the code the macro calls, or pass the value in instead of expanding")
        .emit();
    }

    /// Reports a call in a position its macro does not produce.
    ///
    /// Both positions are named because either side may be the mistake: the
    /// macro may have been declared with another kind, or the call may be in the
    /// wrong place. One helper serves the expression, type, pattern, statement,
    /// and item paths.
    pub(super) fn report_wrong_position(
        &mut self,
        span: Span,
        declared: MacroKind,
        used: MacroKind,
    ) {
        self.error(
            WRONG_POSITION,
            span,
            format!(
                "a `{}` macro cannot be used as {}",
                declared.as_str(),
                position_name(used)
            ),
        )
        .help(format!(
            "this position needs a `{}` macro; declare it with `-> {}`",
            used.as_str(),
            used.as_str()
        ))
        .emit();
    }

    /// Renders a macro path as written.
    pub(super) fn render_macro_path(&self, path: &MacroPath) -> String {
        let mut text = String::new();
        for (index, segment) in path.iter().enumerate() {
            if index > 0 {
                text.push_str("::");
            }
            text.push_str(self.interner.resolve(segment.name));
        }
        text
    }

    /// Resolves the macro a call names, reporting an unknown name.
    ///
    /// An unqualified call follows the ordinary name rules for the macro
    /// namespace: the current module, then the file's imports, its globs, and the
    /// package prelude. A qualified call resolves its module prefix the same way
    /// a module path is resolved, then looks the last segment up in that module,
    /// including the module's public re-exports.
    fn resolve_macro(&mut self, call: &MacroCall) -> Option<DefId> {
        let resolved = self.macro_binding(call, true);
        if resolved.is_none() {
            self.report_unresolved_macro(call.bang_span, &call.path);
        }
        resolved
    }

    /// Resolves the macro a call names, optionally reporting a missing module
    /// prefix.
    ///
    /// Item expansion resolves quietly because a name that does not exist yet
    /// may be produced by a later round; the fixed point reports at the end.
    pub(super) fn macro_binding(&mut self, call: &MacroCall, report: bool) -> Option<DefId> {
        let path = &call.path;
        let ctx = path.segments.last().unwrap_or(&path.root).ctx;
        let site = self.resolve_site(ctx);
        self.with_resolve_site(site, |this| {
            if path.segments.is_empty() {
                return this.macro_def_lookup(path.root.name, path.root.name_span, report, ctx);
            }
            let segments: Vec<_> = path.iter().collect();
            // The prefix names modules; the last segment names the macro.
            let (first, rest) = segments.split_first()?;
            let (last, prefix) = rest.split_last()?;
            // The first segment names a module, a package alias, or an
            // imported module; the rest name child modules of it.
            let mut module = if report {
                this.resolve_root_module(first.name, first.name_span, ctx)
            } else {
                this.quiet_root_module(first.name, ctx)
            };
            for segment in prefix {
                module = module.and_then(|module| this.hir.child_module(module, segment.name));
            }
            module.and_then(|module| {
                this.module_item(module, last.name, Namespace::Macro)
                    .map(|(definition, _)| definition)
            })
        })
    }

    /// Expands `call` and returns the parsed fragment together with the trace
    /// its body is lowered under.
    ///
    /// Every kind mismatch is reported here, before any token is parsed, so a
    /// type call cannot reach an expression lowering and a statement call can
    /// only be lowered where statements exist.
    fn expand(&mut self, call: &MacroCall, expected: MacroKind) -> Option<ExpandedFragment> {
        let definition = self.resolve_macro(call)?;
        // A supermacro is run by the driver through the host, not by this
        // engine. A call that repeats a definition already on the syntactic
        // ancestor chain would never terminate, so it is reported here, before
        // anything runs (PD13); every other call is handed to the host.
        if self.hir.is_supermacro(definition) {
            if self.macro_chain.contains(&definition) {
                self.error(
                    seal_error_codes::E2315,
                    call.path.span,
                    format!(
                        "the macro `{}` expands to a call to itself",
                        self.interner.resolve(self.hir.definitions().name(definition))
                    ),
                )
                .help("make the recursive call consume part of its input, so each expansion is smaller")
                .emit();
                return None;
            }
            return self.expand_supermacro(definition, call, expected);
        }
        let macro_def = self.hir.macro_def(definition)?.clone();
        if macro_def.kind != expected {
            self.report_wrong_position(call.bang_span, macro_def.kind, expected);
            return None;
        }
        let arguments: &[TokenTree] = match &call.args {
            TokenTree::Group { tokens, .. } => tokens,
            single => std::slice::from_ref(single),
        };
        let caller_ctx = call.path.segments.last().unwrap_or(&call.path.root).ctx;
        let fingerprint = argument_fingerprint(arguments);
        if let Some(chain) = self.expansion_cycle(definition, fingerprint) {
            self.report_expansion_cycle(&chain, call.path.span);
            return None;
        }
        let limit = seal_expand::Limits::LANGUAGE.expansion_depth;
        if self.expansion_stack.len() >= limit {
            self.report_expand_error(&seal_expand::ExpandError::Budget {
                span: call.path.span,
                kind: seal_expand::LimitKind::ExpansionDepth,
                limit,
                chain: Vec::new(),
            });
            return None;
        }
        self.warn_deprecated(definition, call.path.span);
        // A call written inside a generated unit is contained by the call that
        // wrote that unit, even though no body expansion is running: the unit
        // records its own origin, and the trace table knows the call site.
        let parent = self
            .expansion_traces
            .last()
            .copied()
            .or_else(|| self.item_call_trace(self.current_unit));
        if self.expansion_stack.is_empty() {
            // A failed top-level expansion can leave its budget behind; a new
            // top-level expansion starts with a fresh one.
            self.expansion_budget = None;
        }
        if self.expansion_budget.is_none() {
            self.expansion_budget = Some(seal_expand::Budget::new(seal_expand::Limits::LANGUAGE));
        }
        let mut budget = self
            .expansion_budget
            .take()
            .expect("the budget is installed just above");
        let expansion = self.expander.expand(
            &macro_def.definition,
            arguments,
            caller_ctx,
            call.span,
            parent,
            &mut budget,
        );
        self.expansion_budget = Some(budget);
        let expansion = match expansion {
            Ok(expansion) => expansion,
            Err(error) => {
                self.report_expand_error(&error);
                return None;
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
            kind: expected,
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
        let fragment = parse_fragment(
            FragmentKind::of_macro(expected),
            &expansion.tokens,
            &self.dcx,
            &self.interner,
        );
        self.expansion_stack.push((definition, fingerprint));
        Some(ExpandedFragment {
            fragment,
            tokens: expansion.tokens,
            trace: Some(expansion.trace),
            definition,
            caller_module: self.current_module,
            call_site: call.span,
        })
    }

    /// Expands one bang invocation of a supermacro definition.
    ///
    /// The front end resolves the definition, guards the syntactic chain, and
    /// hands the invocation to the host, which owns the execution, the position
    /// and form checks, the chain budget, and the outcome protocol. The tokens
    /// that come back are parsed here, in the position's grammar, so a malformed
    /// expansion is `E2330` at the token that broke it and never reaches
    /// lowering.
    ///
    /// The definition's handle is what makes a call runnable: a definition whose
    /// contract was rejected has none, and its diagnostic is the report already,
    /// so the call becomes an error expression without a second message.
    pub(super) fn expand_supermacro(
        &mut self,
        definition: DefId,
        call: &MacroCall,
        expected: MacroKind,
    ) -> Option<ExpandedFragment> {
        // A body reached by a unit that invokes the definition being compiled is
        // a cycle: the definition needs the body, and the body needs the
        // expansion (design D11).
        if self.compiling_definitions.contains(&definition) {
            self.report_definition_cycle(definition, call);
            return None;
        }
        // A definition this pass has not compiled yet is compiled now, before the
        // body that invokes it: a macro body may use another macro declared
        // anywhere in the package (design D40).
        let id = self.supermacro_id(definition)?;
        // Every invocation allocates one context over the definition's site: a
        // template literal carries it, so a generated name is invisible to the
        // caller and a generated reference resolves at the macro.
        let site = self.hir.supermacro_site(definition)?;
        let ctx = self.expander.hygiene_mut().fresh(site).0;
        let (arguments, arguments_span): (&[TokenTree], Span) = match &call.args {
            // The opening delimiter is where the call's own trivia starts: the
            // comments between `(` and the first token belong to the call.
            TokenTree::Group { open, tokens, .. } => (tokens, open.span),
            single => (std::slice::from_ref(single), single.span()),
        };
        let fingerprint = argument_fingerprint(arguments);
        if let Some(chain) = self.expansion_cycle(definition, fingerprint) {
            self.report_expansion_cycle(&chain, call.path.span);
            return None;
        }
        // The nesting limit is checked before anything runs: a chain that cannot
        // grow keeps its budget for the diagnostic. The host checks the same
        // bound on the chain budget, which is what a nested invocation shares.
        let limit = seal_expand::Limits::LANGUAGE.expansion_depth;
        if self.expansion_stack.len() >= limit {
            self.report_expand_error(&seal_expand::ExpandError::Budget {
                span: call.path.span,
                kind: seal_expand::LimitKind::ExpansionDepth,
                limit,
                chain: Vec::new(),
            });
            return None;
        }
        let flat = seal_expand::flatten(arguments);
        let caller_ctx = call.path.segments.last().unwrap_or(&call.path.root).ctx;
        let chain: Vec<DefId> = self
            .expansion_stack
            .iter()
            .map(|(definition, _)| *definition)
            .collect();
        // The invocation is one job of the queue, which owns the host: the pass
        // describes what to run and the queue runs it, so no call site borrows
        // the host out of the pass.
        let job = super::queue::Job {
            attribute: None,
            target: Vec::new(),
            target_tree: Vec::new(),
            attribute_arguments: Vec::new(),
            attribute_argument_tokens: Vec::new(),
            derive: None,
            id,
            owner: definition,
            position: invocation_position(expected),
            arguments: flat,
            tree: arguments,
            arguments_span,
            call_span: call.span,
            call_path: call.path.span,
            module: self.current_module,
            caller_owner: self.function,
            caller_ctx,
            ctx,
            chain,
        };
        let expansion = self.run_jobs(vec![job]).pop().flatten()?;
        let crate::Expansion { tokens, record } = expansion;
        let failed = record.failed;
        let tokens = with_invocation_context(tokens, &record.provenance, ctx);
        self.hir_mut().push_supermacro_expansion(record);
        // A refused invocation expands to nothing; its diagnostic was already
        // reported, and its record is kept for the tools. Parsing the empty
        // stream would replace that diagnostic with a parse error.
        if failed {
            return None;
        }
        let fragment_kind = if expected == MacroKind::Item {
            self.hir
                .supermacro_mode(definition)
                .map(|mode| self.interner.resolve(mode))
                .and_then(|mode| match mode {
                    "Item" => Some(FragmentKind::Item),
                    "Items" => Some(FragmentKind::Items),
                    _ => None,
                })
                .unwrap_or_else(|| FragmentKind::of_macro(expected))
        } else {
            FragmentKind::of_macro(expected)
        };
        let parsed = if fragment_kind == FragmentKind::Item {
            try_parse_item_fragment(&tokens, &self.interner)
        } else {
            try_parse_fragment(fragment_kind, &tokens, StopSet::new(), &self.interner)
        };
        let fragment = match parsed {
            Ok(fragment) => fragment,
            Err(error) => {
                let name = self
                    .interner
                    .resolve(self.hir.definitions().name(definition))
                    .to_owned();
                self.error(
                    seal_error_codes::E2330,
                    error.span,
                    format!(
                        "the tokens `{name}` produced do not parse here: {}",
                        error.message
                    ),
                )
                .help("emit tokens that parse in the grammar the macro's mode declares")
                .emit();
                return None;
            }
        };
        let fragment = if fragment_kind == FragmentKind::Item {
            match try_parse_fragment(FragmentKind::Items, &tokens, StopSet::new(), &self.interner) {
                Ok(fragment) => fragment,
                Err(_) => return None,
            }
        } else {
            fragment
        };
        self.supermacro_ctx = ctx;
        self.expansion_stack.push((definition, fingerprint));
        Some(ExpandedFragment {
            fragment,
            tokens: tokens.to_vec(),
            trace: None,
            definition,
            caller_module: self.current_module,
            call_site: call.span,
        })
    }

    /// Compiles a definition on demand and returns its handle.
    ///
    /// A macro body may use another macro declared anywhere in the package, so
    /// the first invocation of a definition compiles it before the body that
    /// calls it runs (design D40).
    pub(super) fn supermacro_id(&mut self, definition: DefId) -> Option<crate::MacroDefId> {
        if self.hir.supermacro_def(definition).is_none() {
            // The first thing to reach a definition compiles the plan, not just
            // the one definition it names: a macro body may resolve a name at
            // run time (`resolve_macro`) and expand it, so every definition the
            // package declares must be runnable before the first run starts. A
            // package that reaches no definition never pays for any of them.
            self.compile_macro_plan();
            let plan = self
                .macro_definitions
                .iter()
                .find(|(_, _, owner)| *owner == definition)
                .copied()
                .or_else(|| {
                    let owners: Vec<(crate::MacroDefId, super::ItemRef, DefId)> = self
                        .function_items
                        .iter()
                        .copied()
                        .filter(|(_, owner)| self.is_macro_definition(*owner))
                        .enumerate()
                        .map(|(index, (item, owner))| {
                            (crate::MacroDefId::new(index as u32), item, owner)
                        })
                        .collect();
                    owners
                        .into_iter()
                        .find(|(_, _, owner)| *owner == definition)
                });
            if let Some((id, item, owner)) = plan
                && !self.compile_definition(id, item, owner)
            {
                return None;
            }
        }
        self.hir.supermacro_def(definition)
    }

    /// Expands one attribute or derive invocation.
    ///
    /// An attribute or a derive has no bang call to carry its spans: the item
    /// pass supplies the invocation and target ranges, and the driver rebuilds
    /// the tokens from the source it owns. The definition is compiled on demand
    /// just like a bang call, so a macro declared later in the package is
    /// usable.
    pub(super) fn expand_supermacro_item(
        &mut self,
        definition: DefId,
        attribute: Option<crate::AttributeInvocation>,
        derive: Option<crate::DeriveInvocation>,
        caller_ctx: SyntaxContextId,
        module: ModuleId,
    ) -> Option<ExpandedFragment> {
        let (plan, job) =
            self.describe_supermacro_item(definition, attribute, derive, caller_ctx, module)?;
        let expansion = self.run_jobs(vec![job]).pop().flatten()?;
        self.finish_supermacro_item(plan.definition, plan.call, plan.ctx, expansion)
    }

    /// Describes one attribute or derive invocation without running it.
    ///
    /// The description holds everything the run reads and nothing the run
    /// produces, so a round of items can describe its calls, run them in one
    /// drain, and finish them in the order the source wrote them.
    pub(super) fn describe_supermacro_item(
        &mut self,
        definition: DefId,
        attribute: Option<crate::AttributeInvocation>,
        derive: Option<crate::DeriveInvocation>,
        caller_ctx: SyntaxContextId,
        module: ModuleId,
    ) -> Option<(ItemPlan, super::queue::Job<'static>)> {
        let name = attribute
            .as_ref()
            .map(|invocation| invocation.name)
            .or_else(|| derive.as_ref().map(|invocation| invocation.name))?;
        let call = attribute
            .as_ref()
            .map(|invocation| invocation.attribute)
            .or_else(|| derive.as_ref().map(|invocation| invocation.group))?;
        if self.compiling_definitions.contains(&definition) {
            self.report_item_definition_cycle(definition, name);
            return None;
        }
        let id = self.supermacro_id(definition)?;
        let site = self.hir.supermacro_site(definition)?;
        let ctx = self.expander.hygiene_mut().fresh(site).0;
        let limit = seal_expand::Limits::LANGUAGE.expansion_depth;
        if self.expansion_stack.len() >= limit {
            self.report_expand_error(&seal_expand::ExpandError::Budget {
                span: name,
                kind: seal_expand::LimitKind::ExpansionDepth,
                limit,
                chain: Vec::new(),
            });
            return None;
        }
        let chain: Vec<DefId> = self
            .expansion_stack
            .iter()
            .map(|(definition, _)| *definition)
            .collect();
        let job = super::queue::Job {
            attribute,
            target: Vec::new(),
            target_tree: Vec::new(),
            attribute_arguments: Vec::new(),
            attribute_argument_tokens: Vec::new(),
            derive,
            id,
            owner: definition,
            position: crate::InvocationPosition::Item,
            arguments: Vec::new(),
            tree: &[],
            arguments_span: call,
            call_span: call,
            call_path: name,
            module,
            caller_owner: self.function,
            caller_ctx,
            ctx,
            chain,
        };
        Some((
            ItemPlan {
                definition,
                call,
                ctx,
            },
            job,
        ))
    }

    /// Finishes an invocation whose job already ran.
    ///
    /// The record, the context and the parse are the invocation's own; nothing
    /// here reads the module, so a value a worker produced finishes exactly as
    /// the value the queue's drain produced inline.
    pub(super) fn finish_supermacro_item(
        &mut self,
        definition: DefId,
        call: Span,
        ctx: SyntaxContextId,
        expansion: crate::Expansion,
    ) -> Option<ExpandedFragment> {
        let crate::Expansion { tokens, record } = expansion;
        let failed = record.failed;
        let tokens = with_invocation_context(tokens, &record.provenance, ctx);
        self.hir_mut().push_supermacro_expansion(record);
        if failed {
            return None;
        }
        let parsed =
            try_parse_fragment(FragmentKind::Items, &tokens, StopSet::new(), &self.interner);
        let fragment = match parsed {
            Ok(fragment) => fragment,
            Err(error) => {
                let name = self
                    .interner
                    .resolve(self.hir.definitions().name(definition))
                    .to_owned();
                self.error(
                    seal_error_codes::E2330,
                    error.span,
                    format!(
                        "the tokens `{name}` produced do not parse here: {}",
                        error.message
                    ),
                )
                .help("emit tokens that parse as one or more items")
                .emit();
                return None;
            }
        };
        self.supermacro_ctx = ctx;
        self.expansion_stack
            .push((definition, seal_hash::Fingerprint::ZERO));
        Some(ExpandedFragment {
            fragment,
            tokens: tokens.to_vec(),
            trace: None,
            definition,
            caller_module: self.current_module,
            call_site: call,
        })
    }

    /// Reports an attribute or derive that reaches a definition being compiled.
    fn report_item_definition_cycle(&mut self, definition: DefId, span: Span) {
        let name = self
            .interner
            .resolve(self.hir.definitions().name(definition))
            .to_owned();
        self.error(
            seal_error_codes::E2360,
            span,
            format!("`{name}` is expanded while it is being compiled"),
        )
        .note("the attribute reaches a body that belongs to the definition's own unit")
        .help("move the helper out of the code the macro calls")
        .emit();
    }

    /// Returns the active expansions that repeat `definition` with the same
    /// arguments, ending with `definition`, when the call is a cycle.
    fn expansion_cycle(
        &self,
        definition: DefId,
        fingerprint: seal_hash::Fingerprint,
    ) -> Option<Vec<DefId>> {
        let start = self
            .expansion_stack
            .iter()
            .position(|(def, arguments)| *def == definition && *arguments == fingerprint)?;
        let mut chain: Vec<DefId> = self.expansion_stack[start..]
            .iter()
            .map(|(def, _)| *def)
            .collect();
        chain.push(definition);
        Some(chain)
    }

    /// Reports `E2226` with the call order of the cycle.
    pub(super) fn report_expansion_cycle(&mut self, chain: &[DefId], span: Span) {
        let names: Vec<String> = chain
            .iter()
            .map(|def| {
                let name = self.hir.definitions().name(*def);
                self.interner.resolve(name).to_owned()
            })
            .collect();
        self.error(
            seal_error_codes::E2226,
            span,
            format!(
                "the macro expansion does not terminate: {}",
                names.join(" -> ")
            ),
        )
        .help("make the recursive call use different arguments, or stop it with another rule")
        .emit();
    }

    /// Lowers one expansion's fragment as the current tree.
    ///
    /// The trace becomes the parent of every call the body makes, and the cycle
    /// frame stays active until the body finishes. The budget is dropped when
    /// the outermost expansion ends.
    fn with_expansion_body<R>(
        &mut self,
        expansion: ExpandedFragment,
        lower: impl FnOnce(&mut Self, FragmentRoot) -> R,
    ) -> R {
        let ExpandedFragment {
            fragment,
            trace,
            definition,
            caller_module,
            call_site,
            tokens: _,
        } = expansion;
        let traced = trace.is_some();
        // The body is now inside `definition`: a call that spells its name is a
        // recursive call, and a token of its template may reach the siblings of
        // the unit that declared it. The previous values are restored on every
        // return path, including after a nested expansion.
        let saved_macro = self.self_macro;
        let saved_scope = self.fragment_scope;
        self.self_macro = Some(definition);
        let group = self
            .hir
            .macro_def(definition)
            .and_then(|macro_def| macro_def.group);
        self.fragment_scope = group.map(|group| {
            let unit = &self.files[group];
            super::FragmentScope {
                module: unit.module,
                package: unit.package,
                file: unit.file_index,
                ctx: unit.ctx,
            }
        });
        if let Some(trace) = trace {
            self.expansion_traces.push(trace);
        }
        self.expansion_callers.push(caller_module);
        self.expansion_call_sites.push(call_site);
        let previous = std::mem::replace(&mut self.ast, AstRef::owned(fragment.ast));
        let result = lower(self, fragment.root);
        self.ast = previous;
        self.self_macro = saved_macro;
        self.fragment_scope = saved_scope;
        if traced {
            self.expansion_traces.pop();
        }
        self.expansion_callers.pop();
        self.expansion_call_sites.pop();
        self.expansion_stack.pop();
        if self.expansion_stack.is_empty() {
            self.expansion_budget = None;
        }
        result
    }

    /// Lowers an expression-position call.
    pub(super) fn lower_macro_expr(&mut self, call: &MacroCall) -> crate::HirExprId {
        // `quote!` is a builtin of a macro body, not a macro to expand. The call
        // names no macro when it reaches here, and outside a body it has no
        // expansion to build into.
        if self.is_quote_builtin(call) {
            // A body is being lowered exactly while the chain is non-empty. The
            // guard asks that, not whether a unit is compiling: a definition's
            // body is lowered before anything compiles it, and a template
            // written in it is as valid then as it is during the run.
            if self.macro_chain.is_empty() {
                self.report_quote_outside_body(call);
                return self.push_expr(crate::Expr {
                    kind: crate::ExprKind::Error,
                    span: call.span,
                });
            }
            // The template is built while the macro runs, and an initializer is
            // evaluated before it does.
            if !self.quote_can_run() {
                self.report_quote_in_initializer(call);
                return self.push_expr(crate::Expr {
                    kind: crate::ExprKind::Error,
                    span: call.span,
                });
            }
            return self.lower_quote(call);
        }
        let Some(expansion) = self.expand(call, MacroKind::Expr) else {
            return self.push_expr(Expr {
                kind: crate::ExprKind::Error,
                span: call.span,
            });
        };
        self.with_expansion_body(expansion, |this, root| {
            let FragmentRoot::Expr(expr) = root else {
                unreachable!("an expression macro expands to an expression fragment")
            };
            let lowered = this.lower_expr(expr);
            this.record_production(call.span, crate::Produced::Expr(lowered));
            lowered
        })
    }

    /// Lowers a type-position call.
    pub(super) fn lower_macro_type(&mut self, call: &MacroCall) -> seal_ty::TyId {
        let Some(expansion) = self.expand(call, MacroKind::Ty) else {
            return self.hir.ty_ctxt_mut().error_ty();
        };
        self.with_expansion_body(expansion, |this, root| {
            let FragmentRoot::Type(ty) = root else {
                unreachable!("a type macro expands to a type fragment")
            };
            let lowered = this.lower_type(ty);
            this.record_production(call.span, crate::Produced::Ty(lowered));
            lowered
        })
    }

    /// Lowers a pattern-position call.
    ///
    /// A pattern has no id until the arm's bindings are known, so the produced
    /// tree comes back unmarked and the caller wraps it, which is where the
    /// body learns what the call produced.
    pub(super) fn lower_macro_pattern(
        &mut self,
        call: &MacroCall,
    ) -> Option<super::patterns::RawPattern> {
        let expansion = self.expand(call, MacroKind::Pat)?;
        Some(self.with_expansion_body(expansion, |this, root| {
            let FragmentRoot::Pattern(pattern) = root else {
                unreachable!("a pattern macro expands to a pattern fragment")
            };
            this.build_raw_pattern(pattern)
        }))
    }

    /// Lowers a statement-position call into the statements it produces.
    ///
    /// A statement macro expands to a statement list, not to one statement, so
    /// the caller splices the list into the enclosing block. Every produced
    /// statement is lowered in the block's scope, which is what makes a binding
    /// written by the macro visible to the rest of the block.
    pub(super) fn lower_macro_statements(
        &mut self,
        call: &MacroCall,
    ) -> Option<Vec<crate::HirStmtId>> {
        let expansion = self.expand(call, MacroKind::Stmt)?;
        let statements: Vec<crate::HirStmtId> =
            self.with_expansion_body(expansion, |this, root| {
                let FragmentRoot::Stmts(statements) = root else {
                    unreachable!("a statement macro expands to a statement fragment")
                };
                statements
                    .into_iter()
                    .map(|statement| this.lower_stmt(statement))
                    .collect()
            });
        // An expansion that wrote no statement produced no node, so there is
        // nothing to link; the call still succeeded and is not an error.
        if let Some(first) = statements.first().copied()
            && let Ok(count) = u32::try_from(statements.len())
        {
            self.record_production(call.span, crate::Produced::Statements { first, count });
        }
        Some(statements)
    }
}

/// One attribute or derive invocation, described and ready to run.
pub(super) struct ItemPlan {
    /// The definition being invoked.
    pub(super) definition: DefId,
    /// The attribute or derive the call was written as.
    pub(super) call: Span,
    /// The context the expansion's tokens carry.
    pub(super) ctx: SyntaxContextId,
}

/// What one successful expansion hands to the body lowering.
pub(super) struct ExpandedFragment {
    /// The parsed tokens, in the declared output grammar.
    pub(super) fragment: seal_parser::Fragment,
    /// The flat tokens the expansion produced, before parsing.
    pub(super) tokens: Vec<seal_lexer::Token>,
    /// The trace every call inside the body names as its parent.
    ///
    /// A declarative expansion records one; a supermacro run is recorded by the
    /// driver, so its body has no trace of this kind and inherits the enclosing
    /// one.
    trace: Option<seal_expand::TraceId>,
    /// The macro whose template the body is.
    definition: DefId,
    /// The module that made the call.
    ///
    /// A body path resolves beside the definition, so this is only used to say
    /// that a name exists at the call site but not at the definition.
    caller_module: crate::ModuleId,
    /// The span the caller wrote for the call.
    ///
    /// A generated token carries the template's span, so this is what a body
    /// reads to report the call site rather than the template line.
    call_site: Span,
}

/// Fingerprints the tokens a call passes, ignoring spans and contexts.
///
/// The engine records the same fingerprint on its trace, so cycle detection and
/// the trace agree on what "the same arguments" means.
pub(super) fn argument_fingerprint(arguments: &[TokenTree]) -> seal_hash::Fingerprint {
    let tokens = seal_expand::flatten(arguments);
    seal_expand::argument_fingerprint(&seal_expand::Input::new(tokens))
}

/// Names the position a kind is used in, for the wrong-position diagnostic.
fn position_name(kind: MacroKind) -> &'static str {
    match kind {
        MacroKind::Expr => "an expression",
        MacroKind::Ty => "a type",
        MacroKind::Pat => "a pattern",
        MacroKind::Stmt => "a statement",
        MacroKind::Item => "an item",
    }
}

/// Returns the host's name for the position a call occupies.
fn invocation_position(kind: MacroKind) -> crate::InvocationPosition {
    match kind {
        MacroKind::Expr => crate::InvocationPosition::Expr,
        MacroKind::Ty => crate::InvocationPosition::Ty,
        MacroKind::Pat => crate::InvocationPosition::Pat,
        MacroKind::Stmt => crate::InvocationPosition::Stmt,
        MacroKind::Item => crate::InvocationPosition::Item,
    }
}

/// Gives every generated token the invocation's context.
///
/// A token the macro generated carries the invocation's context, so a name
/// written in the body cannot be spelled by the caller. A token the macro passed
/// through keeps the caller's context and stays visible, and a token it emitted
/// with a context of its own keeps that context too.
///
/// The stream is shared with the memo entry, so the rewrite copies it once, and
/// an expansion that generated no token is lowered from the shared buffer.
fn with_invocation_context(
    tokens: Arc<[Token]>,
    provenance: &[crate::Provenance],
    ctx: SyntaxContextId,
) -> Arc<[Token]> {
    if !provenance
        .iter()
        .any(|entry| matches!(entry.origin, crate::ExpansionOrigin::Expanded { .. }))
    {
        return tokens;
    }
    let mut tokens = tokens;
    let buffer = Arc::make_mut(&mut tokens);
    for entry in provenance {
        if matches!(entry.origin, crate::ExpansionOrigin::Expanded { .. })
            && let Some(token) = buffer.get_mut(entry.token as usize)
        {
            token.ctx = ctx;
        }
    }
    tokens
}
