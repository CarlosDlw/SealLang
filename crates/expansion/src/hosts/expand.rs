//! Answering a macro body's programmatic expansion from the driver.
//!
//! A body asks for a name to be resolved and for the macro behind it to run.
//! Resolution is the live pass's, so the answer is the scope the caller wrote
//! the invocation in. The run is the same driver path a written call takes:
//! parameter binding, the kernel, the chain budget, and the diagnostics are
//! shared, which is what makes a nested expansion cost what it should and fail
//! the way it would have.
//!
//! The host keeps a reference into the same lowering pass the enclosing
//! invocation is using. A query cannot start an expansion, so the pass is only
//! borrowed between kernel calls and never across a nested run.

use std::cell::RefCell;
use std::rc::Rc;

use crate::context::EngineContext;
use seal_ast::TokenTree;
use seal_def::DefId;
use seal_diagnostics::{Diagnostic, LabelStyle, Level};
use seal_hir::{AttributeInvocation, DeriveInvocation, Hir, InvocationPosition, TypeQueries};
use seal_lexer::Token;
use seal_span::Span;
use seal_supermacro::{
    ChainEnterError, DiagnosticState, Engine, ExpandFailure, ExpansionRun, Expansions, Form,
    MacroFacts, Mode, ResolveOutcome, Severity,
};
use seal_symbol::SyntaxContextId;

use crate::engine;
use crate::item_source::InvocationSource;
use crate::policy::MacroPolicy;
use crate::query_cache;
use crate::runtime::Runtime;

/// The compiler behind one invocation's programmatic expansions.
pub struct ExpansionHost<'a> {
    /// The live pass, shared with the enclosing invocation's type host.
    pass: Rc<RefCell<&'a mut dyn TypeQueries>>,
    hir: Rc<Hir>,
    context: EngineContext<'a>,
    mir: &'a seal_mir::Mir,
    runtime: Rc<Runtime>,
    /// The invoking package's policy, the same one the enclosing run uses.
    policy: &'a MacroPolicy,
    /// The module the enclosing call was written in.
    module: seal_def::ModuleId,
    /// The definition being run, and the context its tokens carry.
    owner: DefId,
    ctx: SyntaxContextId,
    /// The enclosing call's site, which every nested diagnostic points at.
    call_span: Span,
    /// The enclosing call's syntactic position, inherited by a `Tokens` run.
    position: InvocationPosition,
    /// The definitions already expanding, outermost first.
    chain: Vec<DefId>,
    /// The build's measurement sink, shared with the enclosing run so a nested
    /// invocation is timed like a written one.
    timings: &'a crate::timings::MacroTimings,
}

impl<'a> ExpansionHost<'a> {
    /// Builds the provider for one invocation.
    ///
    /// Every argument belongs to that invocation: the pass, the unit's program,
    /// the session, the body table, the chain and the site the nested call is
    /// attributed to. Nothing is shared between two invocations but the memo.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pass: Rc<RefCell<&'a mut dyn TypeQueries>>,
        hir: Rc<Hir>,
        context: EngineContext<'a>,
        mir: &'a seal_mir::Mir,
        runtime: Rc<Runtime>,
        policy: &'a MacroPolicy,
        module: seal_def::ModuleId,
        owner: DefId,
        ctx: SyntaxContextId,
        call_span: Span,
        position: InvocationPosition,
        chain: Vec<DefId>,
        timings: &'a crate::timings::MacroTimings,
    ) -> Self {
        Self {
            pass,
            hir,
            context,
            mir,
            runtime,
            policy,
            module,
            owner,
            ctx,
            call_span,
            position,
            chain,
            timings,
        }
    }

    /// Returns the facts of one definition.
    fn facts(&self, definition: DefId, reference: u64) -> Option<MacroFacts> {
        let name = self
            .context
            .interner()
            .resolve(self.hir.definitions().name(definition))
            .to_owned();
        let span = self.hir.definitions().get(definition).name_span;
        // A definition compiles when something reaches it, so the question is
        // answered by the pass: it compiles the unit if this is the first look
        // and answers with the handle, or says the name is not a supermacro.
        let handle = match self.hir.supermacro_def(definition) {
            Some(id) => Some(id),
            None => self.pass.borrow_mut().supermacro_handle(definition),
        };
        let Some(id) = handle else {
            let mode = self
                .hir
                .macro_def(definition)
                .map(|definition| match definition.kind {
                    seal_ast::MacroKind::Expr => Mode::Expr,
                    seal_ast::MacroKind::Ty => Mode::Ty,
                    seal_ast::MacroKind::Pat => Mode::Pat,
                    seal_ast::MacroKind::Stmt => Mode::Stmt,
                    seal_ast::MacroKind::Item => Mode::Item,
                })?;
            return Some(MacroFacts {
                engine: Engine::Declarative,
                name,
                form: Form::Bang,
                mode,
                api: 0,
                capabilities: Vec::new(),
                helpers: Vec::new(),
                budget_steps: 0,
                budget_heap: 0,
                span,
            });
        };
        let _ = reference;
        let definition = self
            .runtime
            .compiled(seal_supermacro::MacroDefId::new(id.index()))?;
        let spec = self
            .hir
            .supermacro_spec(self.runtime.definition(reference)?)?;
        let capabilities = spec
            .capabilities
            .iter()
            .map(|capability| capability.name().to_owned())
            .collect();
        let helpers = spec
            .helpers
            .declarations
            .iter()
            .map(|helper| self.context.interner().resolve(helper.name).to_owned())
            .collect();
        Some(MacroFacts {
            engine: Engine::Supermacro,
            name,
            form: definition.form,
            mode: definition.mode,
            api: definition.api,
            capabilities,
            helpers,
            budget_steps: definition.limits.steps,
            budget_heap: definition.limits.heap_bytes,
            span,
        })
    }

    /// Runs one declarative macro and returns its tokens.
    fn expand_declarative(
        &mut self,
        definition: DefId,
        arguments: &[Token],
    ) -> Result<ExpansionRun, ExpandFailure> {
        let name = self
            .context
            .interner()
            .resolve(self.hir.definitions().name(definition))
            .to_owned();
        let arguments_fingerprint = engine::tokens_fingerprint(arguments);
        let _frame = match self
            .runtime
            .enter_frame(definition, arguments_fingerprint, &name)
        {
            Ok(frame) => frame,
            Err(ChainEnterError::Cycle(path)) => {
                let message = crate::runtime::cycle_message(&path);
                crate::engine::error(
                    self.context.diag(),
                    self.call_span,
                    seal_error_codes::E2315,
                    message.clone(),
                )
                .help("make the recursive call consume part of its input, so each expansion is smaller")
                .emit();
                return Err(ExpandFailure::Cycle(message));
            }
            Err(ChainEnterError::Budget(exhausted)) => {
                crate::engine::report_budget(
                    self.context.diag(),
                    self.call_span,
                    &name,
                    &exhausted,
                    Some(&self.runtime.chain().path()),
                );
                return Err(ExpandFailure::Limit(format!(
                    "the chain has no room for `{name}`"
                )));
            }
        };
        let expanded =
            self.pass
                .borrow_mut()
                .expand_declarative(definition, arguments, self.call_span);
        let tokens = expanded.map_err(|error| ExpandFailure::Limit(error.message))?;
        Ok(ExpansionRun {
            tokens: tokens.into(),
            diagnostics: Vec::new(),
        })
    }
}

impl Expansions for ExpansionHost<'_> {
    fn resolve(&mut self, tokens: &[Token], span: Span) -> ResolveOutcome {
        match self
            .pass
            .borrow_mut()
            .resolve_macro(self.module, tokens, span)
        {
            Ok(definition) => {
                let reference = self.runtime.register(definition);
                ResolveOutcome::Resolved(reference)
            }
            Err(error) => match error.kind {
                seal_hir::TypeQueryKind::Ambiguous => ResolveOutcome::Ambiguous(error.message),
                _ => ResolveOutcome::NotFound(error.message),
            },
        }
    }

    fn info(&mut self, reference: u64) -> Option<MacroFacts> {
        let definition = self.runtime.definition(reference)?;
        self.facts(definition, reference)
    }

    fn expand(
        &mut self,
        reference: u64,
        arguments: &[Token],
        attachment: Option<&[Token]>,
    ) -> Result<ExpansionRun, ExpandFailure> {
        let Some(definition) = self.runtime.definition(reference) else {
            return Err(ExpandFailure::NotFound);
        };
        // The pass compiles the definition when this is the first thing to
        // reach it: a programmatic run may name a macro no written call uses.
        let handle = match self.hir.supermacro_def(definition) {
            Some(id) => Some(id),
            None => self.pass.borrow_mut().supermacro_handle(definition),
        };
        let Some(id) = handle else {
            if attachment.is_some() {
                return Err(ExpandFailure::WrongForm(Form::Bang));
            }
            return self.expand_declarative(definition, arguments);
        };
        let Some(macro_def) = self
            .runtime
            .compiled(seal_supermacro::MacroDefId::new(id.index()))
        else {
            return Err(ExpandFailure::NotFound);
        };
        match (attachment.is_some(), macro_def.form.is_item()) {
            (true, false) => {
                let form = Form::Bang;
                report_wrong_form(self.context.diag(), self.call_span, &macro_def.name, form);
                return Err(ExpandFailure::WrongForm(form));
            }
            (false, true) => {
                report_wrong_form(
                    self.context.diag(),
                    self.call_span,
                    &macro_def.name,
                    macro_def.form,
                );
                return Err(ExpandFailure::WrongForm(macro_def.form));
            }
            _ => {}
        }
        if let Some((capability, _)) = self.policy.denial(&macro_def.capabilities) {
            let message = format!(
                "the invoking package denies the `{capability}` capability that `{}` needs",
                macro_def.name
            );
            crate::engine::error(
                self.context.diag(),
                self.call_span,
                seal_error_codes::E2350,
                message.clone(),
            )
            .emit();
            return Err(ExpandFailure::Denied(message));
        }
        let arguments_fingerprint = engine::tokens_fingerprint(arguments);
        let budget = self.runtime.budget();
        let spent = engine::cost(budget, self.runtime.chain());
        let _frame = match self.runtime.enter_frame(
            definition,
            arguments_fingerprint,
            &macro_def.name,
        ) {
            Ok(frame) => frame,
            Err(ChainEnterError::Cycle(path)) => {
                let message = crate::runtime::cycle_message(&path);
                crate::engine::error(
                    self.context.diag(),
                    self.call_span,
                    seal_error_codes::E2315,
                    message.clone(),
                )
                .help("make the recursive call consume part of its input, so each expansion is smaller")
                .emit();
                return Err(ExpandFailure::Cycle(message));
            }
            Err(ChainEnterError::Budget(exhausted)) => {
                crate::engine::report_budget(
                    self.context.diag(),
                    self.call_span,
                    &macro_def.name,
                    &exhausted,
                    Some(&self.runtime.chain().path()),
                );
                return Err(ExpandFailure::Limit(format!(
                    "the chain has no room for `{}`",
                    macro_def.name
                )));
            }
        };
        self.run(macro_def, definition, arguments, attachment, spent)
    }
}

impl ExpansionHost<'_> {
    fn run(
        &self,
        macro_def: &seal_supermacro::MacroDef,
        definition: DefId,
        arguments: &[Token],
        attachment: Option<&[Token]>,
        spent: seal_hir::ExpansionCost,
    ) -> Result<ExpansionRun, ExpandFailure> {
        let budget = self.runtime.budget();
        let Some(ctx) = self.pass.borrow_mut().fresh_expansion_context(definition) else {
            return Err(ExpandFailure::NotFound);
        };
        let trees = attachment
            .map(seal_expand::build)
            .transpose()
            .map_err(|error| ExpandFailure::Limit(error.message()))?;
        let argument_trees =
            seal_expand::build(arguments).map_err(|error| ExpandFailure::Limit(error.message()))?;
        let attribute = (macro_def.form == Form::Attribute).then_some(AttributeInvocation {
            target: self.call_span,
            item: self.call_span,
            arguments: None,
            attribute: self.call_span,
            name: self.call_span,
            derive_group: None,
            helpers: Vec::new(),
            generated: None,
        });
        let derive = (macro_def.form == Form::Derive).then(|| DeriveInvocation {
            target: self.call_span,
            item: self.call_span,
            group: self.call_span,
            name: self.call_span,
            helpers: Vec::new(),
            generated: None,
        });
        // A derive's input carries the name the group wrote for it. The
        // programmatic run has no group, so the name is the callee's own: a
        // body that reads it reads the derive it is, not a capture from the
        // target. The declaration's name span is what makes the identifier's
        // text the declared name.
        let name = if macro_def.form == Form::Derive {
            vec![TokenTree::Token(Token::new(
                seal_lexer::TokenKind::Ident(self.hir.definitions().name(definition)),
                self.hir.definitions().get(definition).name_span,
                false,
            ))]
        } else {
            Vec::new()
        };
        let rebuilt = InvocationSource {
            target: trees.clone().unwrap_or_else(|| argument_trees.clone()),
            name,
            arguments: argument_trees.clone(),
            helpers: Vec::new(),
            span: self.call_span,
        };
        let target_trees: &[TokenTree] = rebuilt.target.as_slice();
        let flat_target = seal_expand::flatten(target_trees);
        let position = match macro_def.mode {
            Mode::Expr => InvocationPosition::Expr,
            Mode::Ty => InvocationPosition::Ty,
            Mode::Pat => InvocationPosition::Pat,
            Mode::Stmt => InvocationPosition::Stmt,
            Mode::Item | Mode::Items => InvocationPosition::Item,
            Mode::Tokens => self.position,
        };
        let context = self.context;
        let hir = Rc::clone(&self.hir);
        let runtime = Rc::clone(&self.runtime);
        let mir = self.mir;
        let module = self.module;
        let owner = self.owner;
        let ctx_outer = self.ctx;
        let call_span = self.call_span;
        let chain = self.chain.clone();
        let pass = Rc::clone(&self.pass);
        let attribute_arguments = &argument_trees;
        let plan = engine::Plan {
            policy: self.policy,
            build: engine::build_facts(&hir, module),
            surface: crate::input::surface(&hir, context.interner()),
            signature: hir
                .supermacro_spec(definition)
                .and_then(|spec| spec.signature.clone()),
            owner: definition,
            position,
            call_span,
            call_path: call_span,
            module,
            ctx,
            chain: &chain,
            arguments,
            tree: attribute_arguments,
            target: &flat_target,
            arguments_span: call_span,
            attribute,
            derive,
            attribute_arguments,
            attribute_argument_tokens: arguments,
        };
        let (expansion, diagnostics) = query_cache::with_diagnostics(context, |dcx| {
            let mut pass = pass.borrow_mut();
            let live = engine::Live {
                hir: Rc::clone(&hir),
                mir,
                queries: &mut **pass,
                caller_owner: Some(owner),
                caller_ctx: ctx_outer,
            };
            engine::run(
                context,
                dcx,
                &seal_vm::Program::new(&hir, mir, context.interner()),
                engine::Invocation {
                    definition: macro_def,
                    rebuilt: Some(&rebuilt),
                    runtime: Some(runtime),
                    spent,
                    timings: self.timings,
                },
                &plan,
                Some(live),
                budget,
            )
        });
        let diagnostics: Vec<DiagnosticState> = diagnostics.iter().map(forward).collect();
        if expansion.record.failed {
            return Err(ExpandFailure::Failed(diagnostics));
        }
        Ok(ExpansionRun {
            tokens: expansion.tokens,
            diagnostics,
        })
    }
}

/// Reports an attachment that does not match the callee's form.
fn report_wrong_form(dcx: &seal_diagnostics::DiagCtxt, span: Span, name: &str, form: Form) {
    let attachment = if form.is_item() {
        "an attachment is missing"
    } else {
        "this macro takes no attachment"
    };
    crate::engine::error(
        dcx,
        span,
        seal_error_codes::E2316,
        format!(
            "`{name}` is declared with the `{}` form, but {attachment}",
            form.name()
        ),
    )
    .emit();
}

/// Turns a compiler diagnostic into the value a failing expansion carries.
fn forward(diagnostic: &Diagnostic) -> DiagnosticState {
    let severity = match diagnostic.level() {
        Level::Bug | Level::Fatal | Level::Error => Severity::Error,
        Level::Warning => Severity::Warning,
        Level::Note => Severity::Note,
        Level::Help => Severity::Help,
    };
    let mut state = DiagnosticState {
        severity,
        message: diagnostic.message().to_owned(),
        labels: Vec::new(),
        notes: diagnostic.notes().to_vec(),
        helps: diagnostic.helps().to_vec(),
        suggestion: None,
    };
    for label in diagnostic.labels() {
        state.label(
            Some(label.span),
            label.message.clone(),
            matches!(label.style, LabelStyle::Primary),
        );
    }
    state
}
