//! Running one invocation of a supermacro.
//!
//! Everything between "the front end found a call" and "the tokens came back"
//! lives here: the shape checks that must pass before anything runs, the binding
//! of the caller's tokens to the definition's parameter, the run in the MIR
//! interpreter, the chain's budget, and the outcome protocol.
//!
//! The protocol is the compiler's half of the standard library's surface. A bang
//! definition takes the invocation's token stream as its only parameter and
//! returns an outcome:
//!
//! - `Ok(stream)` — the expansion; the front end parses it in the position the
//!   call occupies.
//! - `Failed(diagnostic)` — the macro refused the invocation; the diagnostic is
//!   reported with its own labels and the expansion produces nothing.
//! - `Partial(stream, diagnostic)` — the expansion, with the diagnostic reported
//!   alongside it.
//!
//! A diagnostic is a kernel handle, because it carries a variable number of
//! labels, notes, helps, and one suggestion, and a const value cannot carry a
//! list. The macro may also emit diagnostics and then return `Ok`; those are
//! reported before the outcome's own, in the order the macro emitted them.
//!
//! The driver recognizes the outcome by variant name, because the enum is
//! declared in the standard library (`std::supermacro::Outcome`) and compiled by
//! the same front end as any other type; a fixture that declares the same enum
//! is the same contract. The stream is the integer handle the kernel handed to
//! the macro.

use std::mem::size_of;
use std::rc::Rc;
use std::sync::Arc;

use crate::context::EngineContext;
use seal_def::DefId;
use seal_diagnostics::{
    Applicability as RenderedApplicability, DiagCtxt, Diagnostic as RenderedDiagnostic, LabelStyle,
    Level, Suggestion as RenderedSuggestion,
};
use seal_hir::{
    Expansion, ExpansionCost, ExpansionForm, ExpansionMode, ExpansionOrigin, HelperMemberKind, Hir,
    InvocationPosition, Provenance, SupermacroExpansion,
};
use seal_interp::ConstValue;
use seal_lexer::Token;
use seal_span::Span;
use seal_supermacro::Origin as HostOrigin;
use seal_supermacro::{
    Applicability, BudgetExhausted, BudgetHandle, BudgetKind, ChainHandle, ChainPath,
    DiagnosticState, Form, HostValue, Kernel, MacroDef, Position, Severity,
};
use seal_symbol::SyntaxContextId;
use seal_vm::{Limits, Vm};

/// The macro one invocation runs, with the rebuilt source the driver produced
/// for it.
///
/// The rebuilt tokens belong to the invocation, not to the request: the HIR
/// describes the call, and the driver owns its source reconstruction.
pub struct Invocation<'a> {
    /// The definition the run executes.
    pub definition: &'a MacroDef,
    /// The annotated item the driver rebuilt, for the attribute and derive
    /// forms that receive one.
    pub rebuilt: Option<&'a crate::item_source::InvocationSource>,
    /// The chain the invocation belongs to, when a body may expand another
    /// macro. `None` is a run without programmatic expansion: the kernel's
    /// expansion operations refuse instead of resolving nothing.
    pub runtime: Option<Rc<crate::runtime::Runtime>>,
    /// What the chain had spent before this invocation's frame was entered.
    ///
    /// The difference between this snapshot and the chain afterwards is the
    /// record's cost, the invocation itself included.
    pub spent: ExpansionCost,
    /// The build's macro measurement sink.
    ///
    /// The run records its own duration and the cost its record charges, so the
    /// report cannot disagree with the document: both read the same numbers.
    pub timings: &'a crate::timings::MacroTimings,
}

/// One invocation's facts, without the live pass.
///
/// Everything here is a value or a borrow of data that does not change while
/// the run executes: the call site, the tokens it was written with, the package
/// policy, the build facts, the macro surface and the signature the call
/// declares. A run on another thread builds the same plan from the queue it was
/// given, so the body executes with exactly what the live node would have handed
/// it.
pub struct Plan<'a> {
    /// The invoking package's policy.
    pub policy: &'a crate::policy::MacroPolicy,
    /// The invoking package's build facts.
    pub build: seal_supermacro::BuildFacts,
    /// The standard library's binding surface.
    pub surface: Option<crate::input::Surface>,
    /// The signature the definition's declaration makes the call keep.
    pub signature: Option<seal_attributes::Signature>,
    /// The definition being invoked.
    pub owner: DefId,
    /// Where the call was written.
    pub position: InvocationPosition,
    /// The call's span.
    pub call_span: Span,
    /// The span a chain path note points at.
    pub call_path: Span,
    /// The module the call was written in.
    pub module: seal_def::ModuleId,
    /// The context the invocation's own tokens carry.
    pub ctx: SyntaxContextId,
    /// The definitions already expanding, outermost first.
    pub chain: &'a [DefId],
    /// The tokens written between the delimiters.
    pub arguments: &'a [Token],
    /// Those tokens as one tree.
    pub tree: &'a [seal_ast::TokenTree],
    /// The annotated item's tokens, for the attribute and derive forms.
    pub target: &'a [Token],
    /// The span the arguments were written at.
    pub arguments_span: Span,
    /// The attribute invocation, when the call is one.
    pub attribute: Option<seal_hir::AttributeInvocation>,
    /// The derive invocation, when the call is one.
    pub derive: Option<seal_hir::DeriveInvocation>,
    /// The attribute's argument trees.
    pub attribute_arguments: &'a [seal_ast::TokenTree],
    /// The attribute's argument tokens.
    pub attribute_argument_tokens: &'a [Token],
}

/// The live pass a run borrows, when there is one.
///
/// A definition whose unit needs no live pass runs with `None`: its body cannot
/// ask the front end a question, so a worker hands it none. The providers are
/// installed only when this is `Some`, and a kernel with no provider refuses the
/// operation instead of answering it from a table nobody froze.
pub struct Live<'a> {
    /// The unit's program, which the providers read.
    pub hir: Rc<Hir>,
    /// The unit's bodies, which a nested run reads.
    pub mir: &'a seal_mir::Mir,
    /// The lowering pass, which answers the front end's questions.
    pub queries: &'a mut dyn seal_hir::TypeQueries,
    /// The definition the call was written inside, when there is one.
    pub caller_owner: Option<DefId>,
    /// The context the calling tokens carry.
    pub caller_ctx: SyntaxContextId,
}

/// The local index the invocation's tokens are bound to.
///
/// Local zero is the return place, so the first parameter is local one. The
/// contract pass validates the parameter list, so a definition that reaches this
/// point has exactly one.
const INVOCATION_PARAMETER: u32 = 1;

/// Runs `definition` for `request` and returns what it produced.
///
/// The record always comes back, including for an invocation that refused the
/// call: a build that failed still has to say which invocation failed and what
/// it cost. `tokens` is empty when the invocation failed, and the front end
/// turns the call into an error expression, so a failed expansion never leaves
/// half of its output in the tree.
pub fn run<'a>(
    context: EngineContext<'a>,
    dcx: &'a DiagCtxt,
    env: &'a dyn seal_vm::Env,
    invocation: Invocation<'a>,
    plan: &'a Plan<'a>,
    live: Option<Live<'a>>,
    budget: &'a BudgetHandle,
) -> Expansion {
    let Invocation {
        definition,
        rebuilt,
        runtime,
        spent,
        timings,
    } = invocation;
    let started = timings.start();
    let chain = runtime.as_ref().map(|runtime| runtime.chain());
    let errors_before = dcx.error_count();
    let policy = plan.policy;
    // The allowance was fixed when the chain was created; this is the same value
    // every nested run of the chain observes.
    let limits = policy.limits_for(&definition.limits);
    let physical_cap = context.options().macro_memory_bytes;
    let invoked = if plan.derive.is_some() {
        Form::Derive
    } else if plan.attribute.is_some() {
        Form::Attribute
    } else {
        Form::Bang
    };
    let produced = if !check_form(dcx, definition, plan.call_span, invoked)
        || !check_position(dcx, definition, plan)
        || !check_signature(dcx, context, definition, invoked, plan)
    {
        None
    } else if let Some((capability, policy_line)) = policy.denial(&definition.capabilities) {
        error(
            dcx,
            plan.call_span,
            seal_error_codes::E2350,
            format!(
                "the invoking package denies the `{capability}` capability that `{}` needs",
                definition.name
            ),
        )
        .note(policy_line)
        .help(format!(
            "add `{capability}` to `[macro-policy.{}] allow` in the invoking package's `seal.toml`",
            policy.definition_package()
        ))
        .emit();
        None
    } else if let Err(live) = crate::admission::admit(limits.heap_bytes, physical_cap) {
        // A chain whose declared heap can never fit is refused before it runs:
        // running it would spend a budget and then fail on the machine instead of
        // telling the author that the tool cannot provide the memory.
        report_physical(dcx, plan.call_span, definition, live, physical_cap);
        None
    } else {
        let produced = execute(
            context,
            dcx,
            env,
            live,
            Authority {
                definition,
                rebuilt,
                runtime: runtime.clone(),
                timings,
            },
            plan,
            budget,
        );
        match produced {
            None => None,
            Some(produced) => {
                // The logical live set is the run's arena high-water mark plus
                // the tokens the chain keeps. Reading the peak here, rather than
                // a running sum, is what keeps allocate-then-release from
                // accumulating against the chain.
                let live = produced
                    .heap_peak
                    .saturating_add(retained_bytes(produced.tokens.len()));
                if let Err(exhausted) = budget.observe_heap(live) {
                    report_budget(
                        dcx,
                        plan.call_span,
                        &definition.name,
                        &exhausted,
                        chain.map(ChainHandle::path).as_ref(),
                    );
                    None
                } else if let Err(live) = crate::admission::admit(live, physical_cap) {
                    report_physical(dcx, plan.call_span, definition, live, physical_cap);
                    None
                } else {
                    Some((produced.tokens, produced.query_fingerprint))
                }
            }
        }
    };
    let failed = produced.is_none();
    let (produced, query_fingerprint) =
        produced.unwrap_or_else(|| (Vec::new(), seal_hash::Fingerprint::ZERO));
    let tokens: Arc<[Token]> = produced.iter().map(|(token, _)| *token).collect();
    let record = SupermacroExpansion {
        definition: plan.owner,
        form: form_of(definition.form),
        mode: mode_of(definition.mode),
        position: plan.position,
        call_span: plan.call_span,
        call_path: plan.call_path,
        module: plan.module,
        context: plan.ctx,
        arguments: tokens_fingerprint(if plan.attribute.is_some() {
            plan.attribute_argument_tokens
        } else {
            plan.arguments
        }),
        target: tokens_fingerprint(plan.target),
        output: tokens_fingerprint(&tokens),
        query_fingerprint,
        grants: policy.grants(&definition.capabilities).names(),
        api: definition.api,
        step_limit: limits.steps,
        heap_limit: limits.heap_bytes,
        reads: policy.reads(),
        depth: u32::try_from(plan.chain.len()).unwrap_or(u32::MAX),
        // The record names the chain that produced it, which is the only way a
        // report can tell two top-level calls apart from one another. A run
        // without a chain (a driver that expands no macros programmatically)
        // records zero, which groups it with the first chain and never prints.
        chain: chain.map_or(0, |chain| chain.id().get()),
        cost: cost_since(spent, budget, chain),
        diagnostics: dcx
            .error_count()
            .saturating_sub(errors_before)
            .try_into()
            .unwrap_or(u32::MAX),
        tokens: Arc::clone(&tokens),
        provenance: provenance_of(&produced),
        parallel_safe: definition.parallel_safe,
        failed,
    };
    // The measurement is taken from the record, so an invocation that failed
    // still reports the steps it spent before it stopped: a build that refuses a
    // call is as expensive as the work that refused it.
    timings.invocation(started, record.cost, retained_bytes(tokens.len()));
    Expansion {
        tokens,
        record: Arc::new(record),
    }
}

/// Maps the kernel's origins onto the record's, in stream order.
///
/// The origins are shared with the record and read by both the front end and the
/// report, so they are collected once, into one allocation.
fn provenance_of(produced: &[(Token, HostOrigin)]) -> Arc<[Provenance]> {
    produced
        .iter()
        .enumerate()
        .map(|(index, (_, origin))| Provenance {
            token: index.try_into().unwrap_or(u32::MAX),
            origin: match *origin {
                HostOrigin::Source(span) => ExpansionOrigin::Source(span),
                HostOrigin::Expanded { site, span } => ExpansionOrigin::Expanded { site, span },
                HostOrigin::Contextual { site, span } => ExpansionOrigin::Contextual { site, span },
            },
        })
        .collect()
}

/// Returns what the chain has spent so far.
///
/// The caller reads this before entering the frame, so the record of a run
/// includes the invocation itself: entering is what counts it.
pub fn cost(budget: &BudgetHandle, chain: &ChainHandle) -> ExpansionCost {
    cost_with(budget, Some(chain))
}

fn cost_with(budget: &BudgetHandle, chain: Option<&ChainHandle>) -> ExpansionCost {
    ExpansionCost {
        steps: budget.steps_used(),
        tokens: budget.tokens_emitted(),
        host_calls: budget.host_calls(),
        expansions: chain.map_or(0, |chain| u64::from(chain.expansions())),
    }
}

/// Returns what the invocation spent, as the difference from `spent`.
fn cost_since(
    spent: ExpansionCost,
    budget: &BudgetHandle,
    chain: Option<&ChainHandle>,
) -> ExpansionCost {
    let now = cost_with(budget, chain);
    ExpansionCost {
        steps: now.steps.saturating_sub(spent.steps),
        tokens: now.tokens.saturating_sub(spent.tokens),
        host_calls: now.host_calls.saturating_sub(spent.host_calls),
        expansions: now.expansions.saturating_sub(spent.expansions),
    }
}

/// Returns the bytes an output stream of `tokens` keeps alive.
///
/// The tokens and their provenance are what the chain retains after a run: the
/// arena is dropped, but the expansion lives on until the front end parses it.
/// Every produced token has exactly one provenance entry, so the count of tokens
/// sizes both allocations. A memo entry weighs what its run retained: the
/// streams are shared with the front end instead of copied into it, and the
/// printout a report would build is not part of the entry at all.
pub fn retained_bytes(tokens: usize) -> u64 {
    let per_token = size_of::<Token>().saturating_add(size_of::<Provenance>());
    (tokens as u64).saturating_mul(per_token as u64)
}

/// Returns the fingerprint of `tokens`, ignoring spans and contexts.
///
/// Two calls that pass the same tokens are the same step of a chain; where they
/// were written does not change what the macro sees.
pub fn tokens_fingerprint(tokens: &[Token]) -> seal_hash::Fingerprint {
    seal_expand::argument_fingerprint(&seal_expand::Input::new(tokens.to_vec()))
}

/// Returns the fingerprint of the syntax contexts one invocation receives.
///
/// The spelling of a token is not all a macro reads. `token_context` returns the
/// context it carries, `context_join` and `context_strip` build new ones from
/// it, and a spliced token keeps its own context in the output. Two calls that
/// spell the same names but receive them from different expansions therefore run
/// different programs, and the answer embeds the contexts the body built, which
/// are private to one invocation.
///
/// A memo that compared only the spelling would answer the second call with the
/// first call's names, and a name only the first invocation may see (`E2002`)
/// would be reported for the second. The caller's own context is part of the
/// input for the same reason: it is what `context_call_site` hands the body.
///
/// A context is hashed through its stable key, not its table handle. Handles are
/// interned per session and depend on allocation order, so hashing them makes
/// the identity of a call change between builds — and a persistent cache entry
/// written under one build can then answer a different call in the next. A
/// context the caller cannot name keeps the invocation out of the persistent
/// cache: its handle still separates calls inside one session, but it cannot
/// name the same invocation across sessions.
pub fn contexts_fingerprint(
    tokens: &[Token],
    caller: SyntaxContextId,
    key: &dyn Fn(SyntaxContextId) -> Option<seal_expand::ContextKey>,
) -> ContextFingerprint {
    let mut hasher = seal_hash::StableHasher::new();
    let mut cacheable = hash_context(&mut hasher, caller, key);
    for token in tokens {
        cacheable &= hash_context(&mut hasher, token.ctx, key);
    }
    ContextFingerprint {
        fingerprint: hasher.finish(),
        cacheable,
    }
}

/// The fingerprint of one invocation's syntax contexts and whether it can be
/// named across sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextFingerprint {
    fingerprint: seal_hash::Fingerprint,
    cacheable: bool,
}

impl ContextFingerprint {
    /// Returns the fingerprint value.
    pub fn fingerprint(self) -> seal_hash::Fingerprint {
        self.fingerprint
    }

    /// Returns whether every context has a stable key for the persistent cache.
    pub fn cacheable(self) -> bool {
        self.cacheable
    }
}

/// Hashes one context through its stable key, or its handle when it has none.
fn hash_context(
    hasher: &mut seal_hash::StableHasher,
    ctx: SyntaxContextId,
    key: &dyn Fn(SyntaxContextId) -> Option<seal_expand::ContextKey>,
) -> bool {
    match key(ctx) {
        Some(key) => {
            hasher.write_u8(1);
            hasher.write_u32(key.site.package);
            hasher.write_u32(key.site.instance);
            hasher.write_u32(key.site.module);
            hasher.write_u32(key.site.file);
            hasher.write_u32(key.mark);
            true
        }
        None => {
            hasher.write_u8(0);
            hasher.write_u32(ctx.index() as u32);
            false
        }
    }
}

/// Maps the engine's form onto the front end's vocabulary.
pub fn form_of(form: Form) -> ExpansionForm {
    match form {
        Form::Bang => ExpansionForm::Bang,
        Form::Attribute => ExpansionForm::Attribute,
        Form::Derive => ExpansionForm::Derive,
    }
}

/// Maps the engine's mode onto the front end's vocabulary.
pub fn mode_of(mode: seal_supermacro::Mode) -> ExpansionMode {
    match mode {
        seal_supermacro::Mode::Expr => ExpansionMode::Expr,
        seal_supermacro::Mode::Ty => ExpansionMode::Ty,
        seal_supermacro::Mode::Pat => ExpansionMode::Pat,
        seal_supermacro::Mode::Stmt => ExpansionMode::Stmt,
        seal_supermacro::Mode::Item => ExpansionMode::Item,
        seal_supermacro::Mode::Items => ExpansionMode::Items,
        seal_supermacro::Mode::Tokens => ExpansionMode::Tokens,
    }
}

/// Checks that the definition is called with the syntax its form declares.
///
/// Each form builds a different input, so calling a macro through another form
/// would hand it data it never declared. The check comes first because it needs
/// nothing but the declaration, so a misplaced call costs no execution.
fn check_form(dcx: &DiagCtxt, definition: &MacroDef, call_span: Span, invoked: Form) -> bool {
    if definition.form == invoked {
        return true;
    }
    let (written, help) = match (invoked, definition.form) {
        // A derive is listed in `@derive(...)`; writing it as a bare attribute
        // would mean a different invocation, so the help names the one that
        // matches the declaration.
        (Form::Attribute, Form::Derive) => (
            "an attribute",
            "list it in `@derive(Name)` on the type whose code it generates",
        ),
        (Form::Attribute, Form::Bang) => (
            "an attribute",
            "invoke it with `name!(...)`, the form its declaration names",
        ),
        (Form::Derive, Form::Attribute) => (
            "`@derive(...)`",
            "declare it with `form = derive`, or invoke it with an attribute",
        ),
        (Form::Derive, Form::Bang) => (
            "`@derive(...)`",
            "declare it with `form = derive`, or invoke it with `name!(...)`",
        ),
        (Form::Bang, Form::Attribute) => {
            ("`!`", "invoke it with an attribute, where its form applies")
        }
        (Form::Bang, Form::Derive) => (
            "`!`",
            "invoke it from `@derive(...)` on the type whose code it generates",
        ),
        (Form::Bang, Form::Bang) | (Form::Attribute, Form::Attribute) => ("", ""),
        (Form::Derive, Form::Derive) => ("", ""),
    };
    error(
        dcx,
        call_span,
        seal_error_codes::E2316,
        format!(
            "`{}` is declared with the `{}` form, so it is not called with {written}",
            definition.name,
            definition.form.name()
        ),
    )
    .help(help)
    .emit();
    false
}

/// Checks that the position the call occupies is the one the mode produces.
///
/// This is `E2311`: the invocation never runs, so a macro declared to produce
/// items cannot run as an expression and then be refused after its effects.
fn check_position(dcx: &DiagCtxt, definition: &MacroDef, plan: &Plan<'_>) -> bool {
    let position = position_of(plan.position);
    if definition.mode.accepts(position) {
        return true;
    }
    error(
        dcx,
        plan.call_span,
        seal_error_codes::E2311,
        format!(
            "`{}` produces `{}`, but a call here needs {}",
            definition.name,
            definition.mode.name(),
            position.name()
        ),
    )
    .note(format!(
        "`{}` is declared `@supermacro(mode = \"{}\")`",
        definition.name,
        definition.mode.name()
    ))
    .help("call it where its mode applies, or change the mode its declaration promises")
    .emit();
    false
}

/// What a successful run produced besides its diagnostics.
struct Produced {
    /// The tokens and their origins, in stream order.
    tokens: Vec<(Token, HostOrigin)>,
    /// The fingerprint of the semantic questions the run asked.
    query_fingerprint: seal_hash::Fingerprint,
    /// The arena's high-water mark during the run.
    heap_peak: u64,
}

/// Runs the macro body and reads its outcome.
/// The macro one invocation runs and the authority its package grants it.
pub struct Authority<'a> {
    definition: &'a MacroDef,
    rebuilt: Option<&'a crate::item_source::InvocationSource>,
    /// The chain the run belongs to, when a body may expand another macro.
    runtime: Option<Rc<crate::runtime::Runtime>>,
    /// The measurement sink a nested run records through.
    timings: &'a crate::timings::MacroTimings,
}

fn execute<'a, 'b>(
    context: EngineContext<'b>,
    dcx: &'b DiagCtxt,
    env: &'a dyn seal_vm::Env,
    live: Option<Live<'b>>,
    authority: Authority<'b>,
    plan: &'b Plan<'b>,
    budget: &'b BudgetHandle,
) -> Option<Produced>
where
    'a: 'b,
{
    let definition = authority.definition;
    let policy = plan.policy;
    let rebuilt = authority.rebuilt;
    let runtime = authority.runtime.as_ref();
    let timings = authority.timings;
    let chain = runtime.map(|runtime| runtime.chain());
    // The front end allocated one context over the definition's site for this
    // invocation; a quoted literal takes it, so its names resolve at the macro
    // and never capture the caller's.
    let mut kernel = Kernel::new(
        Arc::clone(context.source_map()),
        context.interner(),
        policy.grants(&definition.capabilities),
    )
    .with_quote_context(plan.ctx)
    .with_call_span(plan.call_span)
    .with_target(target_facts(context, plan.build))
    .with_budget(remaining_budget(budget))
    .with_reads(policy.reads_handle());
    let call_span = plan.call_span;
    let owner = plan.owner;
    let tree = plan.tree;
    let arguments_span = plan.arguments_span;
    // The borrow is named so it can be the short lifetime of everything the
    // invocation lends: the pass, the sources, and the policy all live for this
    // run, and the kernel's providers do not outlive it. A run with no live pass
    // installs none: its definition's unit cannot ask one, and a kernel that is
    // asked anyway refuses the operation instead of answering from a table.
    let mut type_host = None;
    let mut scope_host = None;
    let mut expansion_host = None;
    if let Some(live) = live {
        let pass = Rc::new(std::cell::RefCell::new(live.queries));
        type_host = Some(crate::hosts::query::TypeHost::new(
            Rc::clone(&pass),
            Rc::clone(&live.hir),
            context.source_map(),
            live.caller_owner,
            context.interner(),
            context.target().pointer_width(),
            policy,
        ));
        scope_host = Some(crate::hosts::scope::ScopeHost::new(
            Rc::clone(&pass),
            live.caller_ctx,
            plan.ctx,
        ));
        // The host borrows `pass` like the other two providers do, so it is
        // built before the kernel takes it and lives for the whole invocation:
        // the kernel holds a reference, not a box, so nothing it installs
        // allocates.
        if let Some(runtime) = runtime {
            expansion_host = Some(crate::hosts::expand::ExpansionHost::new(
                Rc::clone(&pass),
                Rc::clone(&live.hir),
                context,
                live.mir,
                Rc::clone(runtime),
                policy,
                plan.module,
                plan.owner,
                plan.ctx,
                plan.call_span,
                plan.position,
                plan.chain.to_vec(),
                timings,
            ));
        }
    }
    if let Some(host) = type_host.as_mut() {
        kernel = kernel.with_queries(host);
    }
    if let Some(host) = scope_host.as_mut() {
        kernel = kernel.with_scopes(host);
    }
    if let Some(host) = expansion_host.as_mut() {
        kernel = kernel.with_expansions(host);
    }
    let argument = {
        let mut parameter = Parameter {
            report: Report { context, dcx },
            env,
            surface: plan.surface,
            definition,
            owner,
            call_span,
            tree,
            arguments_span,
            attribute: plan.attribute.clone(),
            derive: plan.derive.clone(),
            rebuilt,
            budget,
            chain,
            kernel: &mut kernel,
        };
        parameter.bind()?
    };
    let vm = Vm::over(env, context.target().pointer_width());
    let report = Report { context, dcx };
    let mut seen = Vec::new();
    // The arena enforces the chain's heap allowance, not a private default: a
    // macro granted 1 GiB reaches the allocator with 1 GiB.
    let limits = Limits::default().with_heap(budget.limits().heap_bytes);
    let outcome = match vm.run_with_host(owner, &[argument], budget, limits, &mut kernel) {
        Ok(outcome) => outcome,
        Err(failure) => {
            // A run that stopped still reported what it emitted before it
            // stopped: dropping those would hide the macro's own explanation of
            // why the invocation went wrong.
            report_emitted(&mut seen, report, call_span, &kernel);
            // The interpreter wraps every step or host-call refusal in its own
            // error. Cancellation is not a step or host-call limit even when one
            // of those charges observed it first, so the chain's recorded kind
            // decides the diagnostic.
            if budget.refused() == Some(BudgetKind::Cancelled) {
                let path = chain.map(ChainHandle::path);
                report_cancelled(dcx, call_span, &definition.name, path.as_ref());
            } else {
                report_runtime(dcx, call_span, definition, &failure, chain);
            }
            return None;
        }
    };
    let heap_peak = outcome.heap.peak_bytes;
    let value = outcome.value;
    report_emitted(&mut seen, report, call_span, &kernel);
    let produced = read_outcome(
        report,
        Call {
            env,
            definition,
            call_span,
        },
        &kernel,
        &value,
        budget,
        &mut seen,
    );
    let query_fingerprint = kernel.stats().query_fingerprint;
    kernel.finish();
    produced.map(|tokens| Produced {
        tokens,
        query_fingerprint,
        heap_peak,
    })
}

/// One expansion's parameter, which the compiler binds before the body runs.
///
/// The parts travel together because every step of the binding needs them: the
/// surface comes from the standard library, the dispatch runs inside the
/// definition's unit and its budget, and every failure is a diagnostic about
/// the call.
struct Parameter<'a, 'b> {
    report: Report<'a>,
    /// The program the run reads.
    env: &'a dyn seal_vm::Env,
    /// The standard library's binding surface.
    surface: Option<crate::input::Surface>,
    definition: &'a MacroDef,
    owner: DefId,
    call_span: Span,
    tree: &'a [seal_ast::TokenTree],
    arguments_span: Span,
    /// The invocation's attribute spans, when the run is an attribute form.
    attribute: Option<seal_hir::AttributeInvocation>,
    /// The invocation's derive spans, when the run is a derive form.
    derive: Option<seal_hir::DeriveInvocation>,
    /// The tokens the driver rebuilt from the source for an item invocation.
    rebuilt: Option<&'a crate::item_source::InvocationSource>,
    budget: &'a BudgetHandle,
    /// The chain the invocation belongs to, for a path note on a runtime error.
    chain: Option<&'a ChainHandle>,
    kernel: &'a mut Kernel<'b>,
}

impl Parameter<'_, '_> {
    /// Returns the source spelling of a type, for a diagnostic.
    fn parameter_name(&self, ty: seal_ty::TyId) -> String {
        let interner = self.report.context.interner();
        let mut name = String::new();
        self.env
            .with_types(&mut |tcx| name = tcx.display_with(ty, interner).to_string());
        name
    }

    /// Builds the value the definition's parameter receives.
    ///
    /// A handle parameter receives the invocation's tokens themselves; every
    /// other parameter receives the value the language's parser built from
    /// them. A parameter the compiler cannot build is a contract the definition
    /// cannot keep, so the call is rejected instead of running the body with a
    /// value that does not mean what its type says.
    fn bind(&mut self) -> Option<ConstValue> {
        let Some(parameter) = seal_mir::LocalId::from_u32(INVOCATION_PARAMETER)
            .and_then(|local| self.definition.body.locals.get(local))
            .map(|local| local.ty)
        else {
            report_contract(
                self.report.dcx,
                self.call_span,
                self.definition,
                "it declares no parameter for the invocation",
            );
            return None;
        };
        let Some(surface) = self.surface else {
            report_contract(
                self.report.dcx,
                self.call_span,
                self.definition,
                "the standard library's macro surface is not part of this compilation",
            );
            return None;
        };
        match crate::input::binding(self.env.types(), &surface, parameter, self.definition.form) {
            crate::input::Binding::Attribute => self.attribute(parameter, &surface),
            crate::input::Binding::Derive => self.derive(parameter, &surface),
            crate::input::Binding::Stream => {
                let stream = self.kernel.push_tree_at(self.tree, self.arguments_span);
                let Some(word) = stream.as_usize() else {
                    self.report
                        .dcx
                        .bug("a stream the compiler pushed has no handle")
                };
                let Some(value) =
                    crate::input::stream_value(self.env.types(), &surface, parameter, word)
                else {
                    self.report.dcx.bug(format!(
                        "`{}` binds a handle the macro surface does not describe",
                        self.definition.name
                    ))
                };
                Some(value)
            }
            crate::input::Binding::Parsed(instance) => self.parse(parameter, instance),
        }
    }

    /// Builds the `AttributeInput` an attribute macro's parameter receives.
    ///
    /// The target is parsed once by the compiler and the argument group is the
    /// caller's stream, so the macro never has to parse either one to know what
    /// it is annotating.
    fn attribute(
        &mut self,
        parameter: seal_ty::TyId,
        surface: &crate::input::Surface,
    ) -> Option<ConstValue> {
        let Some(invocation) = self.attribute.as_ref() else {
            report_contract(
                self.report.dcx,
                self.call_span,
                self.definition,
                "it is an attribute form without an attribute invocation",
            );
            return None;
        };
        let Some(rebuilt) = self.rebuilt else {
            report_contract(
                self.report.dcx,
                self.call_span,
                self.definition,
                "the compiler did not rebuild the annotated item",
            );
            return None;
        };
        let arguments = self
            .kernel
            .push_tree_at(
                &rebuilt.arguments,
                invocation.arguments.unwrap_or(invocation.attribute),
            )
            .as_usize()?;
        let Some(target) = self.kernel.push_decl(&rebuilt.target, invocation.target) else {
            report_contract(
                self.report.dcx,
                self.call_span,
                self.definition,
                "the annotated item does not parse as one declaration",
            );
            return None;
        };
        let target = target.as_usize()?;
        let span = self.kernel.push_span(invocation.attribute).as_usize()?;
        let helpers = self
            .kernel
            .push_helpers(&helper_group(&rebuilt.helpers))?
            .as_usize()?;
        let Some(value) = crate::input::attribute_value(
            self.env.types(),
            self.report.context.interner(),
            surface,
            parameter,
            crate::input::AttributeInputs {
                arguments,
                target,
                span,
                helpers,
            },
        ) else {
            self.report.dcx.bug(format!(
                "`{}` binds an attribute input the macro surface does not describe",
                self.definition.name
            ))
        };
        Some(value)
    }

    /// Builds the `DeriveInput` a derive macro's parameter receives.
    ///
    /// The target, the name, and the helpers are all compiler-built: the macro
    /// never parses the type and never rescans its attributes to find out what
    /// the group claimed.
    fn derive(
        &mut self,
        parameter: seal_ty::TyId,
        surface: &crate::input::Surface,
    ) -> Option<ConstValue> {
        let Some(invocation) = self.derive.clone() else {
            report_contract(
                self.report.dcx,
                self.call_span,
                self.definition,
                "it is a derive form without a derive invocation",
            );
            return None;
        };
        let Some(rebuilt) = self.rebuilt else {
            report_contract(
                self.report.dcx,
                self.call_span,
                self.definition,
                "the compiler did not rebuild the annotated type",
            );
            return None;
        };
        let Some(target) = self.kernel.push_decl(&rebuilt.target, invocation.target) else {
            report_contract(
                self.report.dcx,
                self.call_span,
                self.definition,
                "the annotated type does not parse as one declaration",
            );
            return None;
        };
        let target = target.as_usize()?;
        let name = self.kernel.push_tree(&rebuilt.name).as_usize()?;
        let span = self.kernel.push_span(rebuilt.span).as_usize()?;
        let helpers = self
            .kernel
            .push_helpers(&helper_group(&rebuilt.helpers))?
            .as_usize()?;
        let Some(value) = crate::input::derive_value(
            self.env.types(),
            self.report.context.interner(),
            surface,
            parameter,
            crate::input::DeriveInputs {
                target,
                name,
                span,
                helpers,
            },
        ) else {
            self.report.dcx.bug(format!(
                "`{}` binds a derive input the macro surface does not describe",
                self.definition.name
            ))
        };
        Some(value)
    }

    /// Runs the language's parser over the invocation's tokens.
    ///
    /// The entry is the standard library's and the implementation is the
    /// author's: the dispatch selects it from the parameter's type while the
    /// call runs, which is why the definition's unit contains the entry and
    /// every implementation the dispatch can reach. The answer is the
    /// parameter's value, or the failure the compiler reports as `E2312` at the
    /// invocation.
    fn parse(
        &mut self,
        parameter: seal_ty::TyId,
        instance: seal_ty::Instance,
    ) -> Option<ConstValue> {
        // The stream starts at the argument group's opening delimiter, which is
        // where the call's own leading comments are: the parser can read them
        // with `trivia` without reaching into the source before the call.
        let stream = self.kernel.push_tree_at(self.tree, self.arguments_span);
        let Some(cursor) = self.kernel.open_cursor(stream) else {
            self.report
                .dcx
                .bug("a stream the compiler pushed has no cursor")
        };
        let Some(word) = cursor.as_usize() else {
            self.report
                .dcx
                .bug("a cursor the compiler opened has no handle")
        };
        // The entry takes the cursor's handle, and its declared parameter type
        // is the type of the value the compiler passes it.
        let Some(argument_ty) = self
            .env
            .body_of(instance.def)
            .and_then(|body| body.locals.get(seal_mir::LocalId::from_u32(1)?))
            .map(|parameter| parameter.ty)
        else {
            self.report.dcx.bug(format!(
                "the input parser of `{}` has no parameter",
                self.definition.name
            ))
        };
        let argument = ConstValue::Int {
            bits: u128::from(word),
            ty: argument_ty,
        };
        let vm = Vm::over(self.env, self.report.context.target().pointer_width());
        let limits = Limits::default().with_heap(self.budget.limits().heap_bytes);
        let value = match vm.run_instance_with_host(
            instance,
            std::slice::from_ref(&argument),
            self.budget,
            limits,
            self.kernel,
        ) {
            Ok(outcome) => outcome.value,
            Err(failure) => {
                if failure.missing_implementation().is_some() {
                    // The entry's only dispatch is the input protocol, so a type
                    // that names no implementation is a contract the definition
                    // cannot keep, not a fault of the parser's code.
                    let name_span = self.env.definitions().get(self.owner).name_span;
                    error(
                        self.report.dcx,
                        name_span,
                        seal_error_codes::E2301,
                        format!(
                            "`{}` cannot build its parameter: `{}` does not implement \
                             `MacroInput`",
                            self.definition.name,
                            self.parameter_name(parameter)
                        ),
                    )
                    .help(
                        "implement `Parse` for the type, so the compiler can parse the \
                         invocation into it",
                    )
                    .emit();
                    return None;
                }
                report_runtime(
                    self.report.dcx,
                    self.call_span,
                    self.definition,
                    &failure,
                    self.chain,
                );
                return None;
            }
        };
        read_parameter(
            self.report,
            self.env,
            self.definition,
            self.call_span,
            self.kernel,
            cursor,
            &value,
        )
    }
}

/// Reads the value a parse returned as the parameter's value.
///
/// `Ok(value)` is the value, provided the parse consumed every token: a macro
/// never receives "almost" its input, so a token left behind is `E2312` at that
/// token. `Err(error)` is the macro's own refusal, reported where it says.
fn read_parameter(
    report: Report<'_>,
    env: &dyn seal_vm::Env,
    definition: &MacroDef,
    call_span: Span,
    kernel: &Kernel<'_>,
    cursor: HostValue,
    value: &ConstValue,
) -> Option<ConstValue> {
    let ConstValue::Variant {
        adt,
        variant,
        fields,
        ..
    } = value
    else {
        report_contract(
            report.dcx,
            call_span,
            definition,
            "its parser returned a value that is not a result",
        );
        return None;
    };
    let interner = report.context.interner();
    if Some(*variant) == env.variant(*adt, interner.intern("Ok")) && fields.len() == 1 {
        if kernel.cursor_at_end(cursor.clone()) != Some(true) {
            let span = kernel.cursor_token_span(cursor).unwrap_or(call_span);
            error(
                report.dcx,
                span,
                seal_error_codes::E2312,
                format!("`{}` has tokens after its input", definition.name),
            )
            .note("the parameter's parse stopped before the end of the call")
            .help(
                "read the extra tokens in the parameter's `Parse` implementation, or remove \
                 them from the call",
            )
            .emit();
            return None;
        }
        return Some(fields[0].1.clone());
    }
    if Some(*variant) == env.variant(*adt, interner.intern("Err")) && fields.len() == 1 {
        let Some((span, message)) = parse_failure(report.context, kernel, &fields[0].1) else {
            report_contract(
                report.dcx,
                call_span,
                definition,
                "its parser failed with an error that carries no message and span",
            );
            return None;
        };
        error(
            report.dcx,
            span,
            seal_error_codes::E2312,
            format!(
                "`{}` cannot parse the invocation: {message}",
                definition.name
            ),
        )
        .help(
            "fix the invocation, or read it differently in the parameter's `Parse` \
             implementation",
        )
        .emit();
        return None;
    }
    report_contract(
        report.dcx,
        call_span,
        definition,
        "its parser returned a result without `Ok` or `Err`",
    );
    None
}

/// Reads the message and the span a parse error names.
///
/// The error is a message and a span handle, so the diagnostic carries the
/// parser's own words and points at the token that broke the construct. `None`
/// means the value is not the surface's error type, which the contract check
/// reports instead of inventing a location.
fn parse_failure(
    context: EngineContext<'_>,
    kernel: &Kernel<'_>,
    field: &ConstValue,
) -> Option<(Span, String)> {
    let ConstValue::Struct { fields, .. } = field else {
        return None;
    };
    let mut message = None;
    let mut span = None;
    for (_, value) in fields {
        match value {
            ConstValue::Str { value, .. } => {
                message = Some(context.interner().resolve(*value).to_owned());
            }
            ConstValue::Int { bits, .. } => {
                span = u64::try_from(*bits)
                    .ok()
                    .and_then(|word| kernel.span_of(HostValue::Usize(word)));
            }
            _ => {}
        }
    }
    Some((span?, message?))
}

/// The session and the sink one expansion reports through.
#[derive(Clone, Copy)]
struct Report<'a> {
    context: EngineContext<'a>,
    dcx: &'a DiagCtxt,
}

/// The definition, its front end, and the call one expansion answers.
///
/// The three travel together because reading an outcome needs all of them: the
/// variant names come from the front end, the call's span from the invocation,
/// and the macro's name from its definition.
#[derive(Clone, Copy)]
struct Call<'a> {
    env: &'a dyn seal_vm::Env,
    definition: &'a MacroDef,
    call_span: Span,
}

/// Reads the outcome a macro returned.
fn read_outcome(
    report: Report<'_>,
    call: Call<'_>,
    kernel: &Kernel<'_>,
    value: &ConstValue,
    budget: &BudgetHandle,
    seen: &mut Vec<SeenDiagnostic>,
) -> Option<Vec<(Token, HostOrigin)>> {
    let definition = call.definition;
    let call_span = call.call_span;
    let env = call.env;
    let ConstValue::Variant {
        adt,
        variant,
        fields,
        ..
    } = value
    else {
        report_contract(
            report.dcx,
            call_span,
            definition,
            "it returned a value that is not an outcome",
        );
        return None;
    };
    let variant_of = |name: &str| env.variant(*adt, report.context.interner().intern(name));
    let ok = variant_of("Ok");
    let failed = variant_of("Failed");
    let partial = variant_of("Partial");
    if Some(*variant) == ok && fields.len() == 1 {
        let tokens = stream_field(report.dcx, definition, call_span, kernel, &fields[0].1)?;
        return charge(report.dcx, call_span, definition, budget, tokens);
    }
    if Some(*variant) == failed && fields.len() == 1 {
        let diagnostic = diagnostic_field(report, definition, call_span, kernel, &fields[0].1)?;
        report_diagnostic(seen, report, call_span, &diagnostic);
        return None;
    }
    if Some(*variant) == partial && fields.len() == 2 {
        let tokens = stream_field(report.dcx, definition, call_span, kernel, &fields[0].1)?;
        let diagnostic = diagnostic_field(report, definition, call_span, kernel, &fields[1].1)?;
        report_diagnostic(seen, report, call_span, &diagnostic);
        return charge(report.dcx, call_span, definition, budget, tokens);
    }
    report_contract(
        report.dcx,
        call_span,
        definition,
        "it returned an outcome without `Ok`, `Failed`, or `Partial`",
    );
    None
}

/// One reported diagnostic's identity, for deduplication.
///
/// A macro may emit a finding and also return it, and a wrapper may forward the
/// same diagnostic twice; the author should read it once. Two findings differ
/// when the severity, the message, or the primary span differs, so two macros
/// blaming one token still both report.
type SeenDiagnostic = (Severity, String, Span);

/// Reads the diagnostic an outcome payload names, reporting a payload that is
/// not one.
fn diagnostic_field(
    report: Report<'_>,
    definition: &MacroDef,
    call_span: Span,
    kernel: &Kernel<'_>,
    field: &ConstValue,
) -> Option<DiagnosticState> {
    let diagnostic = handle_word(field)
        .map(HostValue::Usize)
        .and_then(|value| kernel.diagnostic(&value));
    if diagnostic.is_none() {
        report_contract(
            report.dcx,
            call_span,
            definition,
            "its outcome does not carry a diagnostic",
        );
    }
    diagnostic
}

/// Reports every diagnostic a macro emitted, in the order it emitted them.
fn report_emitted(
    seen: &mut Vec<SeenDiagnostic>,
    report: Report<'_>,
    call_span: Span,
    kernel: &Kernel<'_>,
) {
    for diagnostic in kernel.emitted_diagnostics() {
        report_diagnostic(seen, report, call_span, &diagnostic);
    }
}

/// Reports one diagnostic a macro built, unless it was already reported.
///
/// The macro chose the structure, not the compiler's code: the level comes from
/// its severity, and a macro diagnostic carries no `E` code, because the codes
/// name failures the compiler detects. A label the macro left at zero points at
/// the invocation, which is the only location it was given.
fn report_diagnostic(
    seen: &mut Vec<SeenDiagnostic>,
    report: Report<'_>,
    call_span: Span,
    state: &DiagnosticState,
) {
    let primary = state
        .labels
        .iter()
        .find(|label| label.primary)
        .and_then(|label| label.span)
        .unwrap_or(call_span);
    let key = (state.severity, state.message.clone(), primary);
    if seen.contains(&key) {
        return;
    }
    seen.push(key);
    let level = match state.severity {
        Severity::Error => Level::Error,
        Severity::Warning => Level::Warning,
        Severity::Note => Level::Note,
        Severity::Help => Level::Help,
    };
    let mut diagnostic = RenderedDiagnostic::new(level, state.message.clone());
    for label in &state.labels {
        // The constructor's label is the diagnostic's own location and carries
        // no text: the `error:` line is the text. When the macro also names that
        // span with words, the empty one would draw the same caret twice, so it
        // is dropped and the words are kept.
        if label.message.is_empty()
            && state
                .labels
                .iter()
                .any(|other| other.span == label.span && !other.message.is_empty())
        {
            continue;
        }
        let span = label.span.unwrap_or(call_span);
        let style = if label.primary {
            LabelStyle::Primary
        } else {
            LabelStyle::Secondary
        };
        diagnostic = diagnostic.with_label(span, label.message.clone(), style);
    }
    for note in &state.notes {
        diagnostic = diagnostic.with_note(note.clone());
    }
    for help in &state.helps {
        diagnostic = diagnostic.with_help(help.clone());
    }
    if let Some(suggestion) = &state.suggestion {
        let span = suggestion.span.unwrap_or(call_span);
        diagnostic = diagnostic.with_suggestion(RenderedSuggestion {
            message: "try this".to_owned(),
            applicability: applicability_of(suggestion.applicability),
            replacements: vec![(span, suggestion.replacement.clone())],
        });
    }
    report.dcx.emit(diagnostic);
}

/// Maps the boundary's applicability onto the renderer's.
fn applicability_of(applicability: Applicability) -> RenderedApplicability {
    match applicability {
        Applicability::MachineApplicable => RenderedApplicability::MachineApplicable,
        Applicability::MaybeIncorrect => RenderedApplicability::MaybeIncorrect,
        Applicability::HasPlaceholders => RenderedApplicability::HasPlaceholders,
    }
}

/// Reads a stream payload, reporting a payload that is not a live stream.
fn stream_field(
    dcx: &DiagCtxt,
    definition: &MacroDef,
    call_span: Span,
    kernel: &Kernel<'_>,
    field: &ConstValue,
) -> Option<Vec<(Token, HostOrigin)>> {
    let tokens = handle_word(field).and_then(|word| kernel.stream_tokens(HostValue::Usize(word)));
    if tokens.is_none() {
        report_contract(
            dcx,
            call_span,
            definition,
            "its outcome does not carry a token stream",
        );
    }
    tokens
}

/// Builds the kernel's helper group from the driver's source tokens.
///
/// The kernel shows the group as three positions; the driver reads them from
/// spans. Every field and variant gets a list, empty when nothing was claimed,
/// so the macro's lookup never depends on which member happened to be first.
fn helper_group(
    sources: &[(HelperMemberKind, crate::item_source::HelperSource)],
) -> seal_supermacro::HelperGroup {
    let mut group = seal_supermacro::HelperGroup {
        item: Vec::new(),
        fields: Vec::new(),
        variants: Vec::new(),
    };
    for (member, source) in sources {
        let attribute = seal_supermacro::HelperAttribute {
            path: source.path.clone(),
            arguments: source.arguments.clone(),
            span: source.span,
        };
        match member {
            HelperMemberKind::Item => group.item.push(attribute),
            HelperMemberKind::Field(index) => {
                let index = *index as usize;
                if group.fields.len() <= index {
                    group.fields.resize_with(index + 1, Vec::new);
                }
                group.fields[index].push(attribute);
            }
            HelperMemberKind::Variant(index) => {
                let index = *index as usize;
                if group.variants.len() <= index {
                    group.variants.resize_with(index + 1, Vec::new);
                }
                group.variants[index].push(attribute);
            }
        }
    }
    group
}

/// Returns the handle a value carries.
///
/// The handle is an integer, and the value that carries it is a newtype over
/// one: `Expansion<M>` and `Diagnostic` are such structs, so a value of the
/// macro's own type is followed to the handle it holds.
fn handle_word(value: &ConstValue) -> Option<u64> {
    match value {
        ConstValue::Int { bits, .. } => u64::try_from(*bits).ok(),
        ConstValue::Struct { fields, .. } if fields.len() == 1 => handle_word(&fields[0].1),
        _ => None,
    }
}

/// Charges the expansion's tokens against the chain and returns them.
///
/// The count is what the macro produced, not what parses: a macro that emits far
/// more than the invocation can use is refused before the front end parses any of
/// it.
fn charge(
    dcx: &DiagCtxt,
    call_span: Span,
    definition: &MacroDef,
    budget: &BudgetHandle,
    tokens: Vec<(Token, HostOrigin)>,
) -> Option<Vec<(Token, HostOrigin)>> {
    if let Err(exhausted) = budget.charge_tokens(tokens.len() as u64) {
        report_budget(dcx, call_span, &definition.name, &exhausted, None);
        return None;
    }
    Some(tokens)
}

/// Reports an exhausted chain budget at the invocation.
pub fn report_budget(
    dcx: &DiagCtxt,
    call_span: Span,
    name: &str,
    exhausted: &BudgetExhausted,
    path: Option<&ChainPath>,
) {
    let message = match exhausted.kind {
        BudgetKind::HeapBytes => format!(
            "`{name}` exhausted the chain's heap bytes limit of {} at a peak of {} bytes",
            exhausted.limit, exhausted.observed
        ),
        BudgetKind::Cancelled => {
            format!("`{name}` stopped because the compilation was cancelled")
        }
        kind => format!(
            "`{name}` exhausted the chain's {} limit of {}",
            kind.as_str(),
            exhausted.limit
        ),
    };
    let mut builder = error(dcx, call_span, budget_code(exhausted.kind), message)
        .help(budget_help(exhausted.kind));
    if exhausted.kind == BudgetKind::Cancelled {
        builder = builder.note("the compilation was cancelled");
    }
    if let Some(path) = path.filter(|path| !path.is_empty()) {
        builder = builder.note(format!("the chain ran: {path}"));
    }
    builder.emit();
}

/// Reports a chain that stopped because cancellation was requested.
///
/// The refusal is constructed here, at zero limit and observed values, because
/// cancellation is not a counter: the flag alone decides it. The path is the
/// chain's, so the author sees which invocation was running when the build was
/// stopped.
pub fn report_cancelled(dcx: &DiagCtxt, call_span: Span, name: &str, path: Option<&ChainPath>) {
    report_budget(
        dcx,
        call_span,
        name,
        &BudgetExhausted {
            kind: BudgetKind::Cancelled,
            limit: 0,
            observed: 0,
        },
        path,
    );
}

/// Returns the diagnostic code a refusal of `kind` uses.
///
/// The codes are the language's, not the reporter's convenience: a chain that
/// ran out of steps is `E2321` even when a cache hit, not the interpreter, is
/// what charged the last step.
pub fn budget_code(kind: BudgetKind) -> seal_error_codes::ErrorCode {
    match kind {
        BudgetKind::Steps => seal_error_codes::E2321,
        BudgetKind::HeapBytes => seal_error_codes::E2322,
        BudgetKind::EmittedTokens => seal_error_codes::E2324,
        BudgetKind::HostCalls => seal_error_codes::E2325,
        BudgetKind::Depth | BudgetKind::Expansions | BudgetKind::Cancelled => {
            seal_error_codes::E2326
        }
    }
}

/// Returns the advice a refusal of `kind` offers.
fn budget_help(kind: BudgetKind) -> &'static str {
    match kind {
        BudgetKind::Steps => "make the expansion do less work, or split it into smaller macros",
        BudgetKind::HeapBytes => {
            "allocate less, or raise the declaration's `budget(heap_bytes = ...)` within the ceiling"
        }
        BudgetKind::EmittedTokens => "emit fewer tokens, or move part of the work to another macro",
        BudgetKind::HostCalls => "make fewer host calls in the macro body",
        BudgetKind::Depth | BudgetKind::Expansions => {
            "reduce the nesting or the number of invocations the expansion makes"
        }
        BudgetKind::Cancelled => {
            "the chain stopped at its next step or host call; cancel was requested"
        }
    }
}

/// Reports that the machine, not the language, could not provide the memory.
///
/// This is `E2335`, and the note says so: the same program is accepted where the
/// compiler may use more memory, and the flag that raises the cap is named.
fn report_physical(dcx: &DiagCtxt, call_span: Span, definition: &MacroDef, live: u64, cap: u64) {
    error(
        dcx,
        call_span,
        seal_error_codes::E2335,
        format!(
            "`{}` needs {live} bytes of macro memory, but the compiler may use {cap}",
            definition.name
        ),
    )
    .note(format!(
        "this is a tool guard, not a language rule: the same program compiles when `--macro-memory` is at least {} MiB",
        live.div_ceil(1024 * 1024)
    ))
    .help("raise `--macro-memory=<MIB>`, or make the expansion allocate less")
    .emit();
}

/// Reports a run that failed in the interpreter.
fn report_runtime(
    dcx: &DiagCtxt,
    call_span: Span,
    definition: &MacroDef,
    failure: &seal_vm::VmError,
    chain: Option<&ChainHandle>,
) {
    // A parser failure is reported where the parser stopped: the point of the
    // diagnostic is the token that broke the construct, not the whole call.
    let span = failure.parse_failure().map_or(call_span, |(span, _)| span);
    let mut builder = error(
        dcx,
        span,
        failure.code(),
        format!("`{}` failed while running: {failure}", definition.name),
    );
    // The interpreter reports its own step, heap, and host-call refusals; the
    // path is the chain's, and it is what tells the author which invocation was
    // running when the resource ran out.
    if matches!(failure.code().code(), "E2321" | "E2322" | "E2325")
        && let Some(path) = chain.map(ChainHandle::path)
        && !path.is_empty()
    {
        builder = builder.note(format!("the chain ran: {path}"));
    }
    let depth = failure.backtrace().len();
    if depth > 1 {
        builder = builder.note(format!(
            "the run went through {depth} calls, innermost first"
        ));
    }
    builder.emit();
}

/// Reports an outcome that does not follow the contract.
fn report_contract(dcx: &DiagCtxt, call_span: Span, definition: &MacroDef, detail: &str) {
    error(
        dcx,
        call_span,
        seal_error_codes::E2301,
        format!(
            "`{}` returned an invalid outcome: {detail}",
            definition.name
        ),
    )
    .help("return `Ok(stream)`, `fail(diagnostic)`, or `partial_with(stream, diagnostic)`")
    .emit();
}

/// Returns the build facts of the package `module` belongs to.
pub fn build_facts(hir: &Hir, module: seal_def::ModuleId) -> seal_supermacro::BuildFacts {
    let cfg = &hir.package(hir.module(module).package).cfg;
    seal_supermacro::BuildFacts {
        debug_assertions: cfg.debug_assertions,
        test: cfg.test,
        bench: cfg.bench,
    }
}

/// Returns the target facts a macro may read.
fn target_facts(
    context: EngineContext<'_>,
    build: seal_supermacro::BuildFacts,
) -> seal_supermacro::TargetFacts {
    let target = context.target();
    seal_supermacro::TargetFacts {
        os: target.triple().os().as_str().to_owned(),
        arch: target.triple().arch().as_str().to_owned(),
        pointer_width: u16::from(target.pointer_width()),
        endian: match target.endianness() {
            seal_target::Endianness::Little => 0,
            seal_target::Endianness::Big => 1,
        },
        triple: target.triple().as_str().to_owned(),
        build,
    }
}

/// Returns the build configuration of the package that owns `module`.
///
/// The configuration is a fact of the invocation, like the target: the front end
/// already selected the files to read with it, so a macro that branches on one
/// of the flags produces the expansion that build needs.
/// Returns how much of the chain's budget remains.
fn remaining_budget(budget: &BudgetHandle) -> seal_supermacro::BudgetRemaining {
    let limits = budget.limits();
    seal_supermacro::BudgetRemaining {
        steps: limits.steps.saturating_sub(budget.steps_used()),
        heap_bytes: limits.heap_bytes.saturating_sub(budget.heap_peak()),
        host_calls: limits.host_calls.saturating_sub(budget.host_calls()),
    }
}

/// Maps the front end's position onto the runtime's.
fn position_of(position: InvocationPosition) -> Position {
    match position {
        InvocationPosition::Expr => Position::Expr,
        InvocationPosition::Ty => Position::Ty,
        InvocationPosition::Pat => Position::Pat,
        InvocationPosition::Stmt => Position::Stmt,
        InvocationPosition::Item => Position::Item,
    }
}

/// Checks the call against the shape its declaration states.
///
/// The check reads the tokens the call hands over, before the body runs and
/// before the policy or the budget are consulted: a call the declaration does
/// not describe is refused at the token that broke the shape, and nothing is
/// evaluated on its behalf.
fn check_signature(
    dcx: &DiagCtxt,
    context: EngineContext<'_>,
    definition: &MacroDef,
    invoked: Form,
    plan: &Plan<'_>,
) -> bool {
    let Some(signature) = plan.signature.as_ref() else {
        return true;
    };
    // A derive has no argument group: its declaration is refused when the list
    // is read, so a derive that reaches this point has nothing to match.
    let trees = match invoked {
        Form::Attribute => plan.attribute_arguments,
        Form::Bang => plan.tree,
        Form::Derive => return true,
    };
    crate::signature::check(
        dcx,
        context.interner(),
        definition,
        signature,
        trees,
        plan.call_span,
    )
}

/// Starts an error at `span` with the given code.
pub fn error<'a>(
    dcx: &'a DiagCtxt,
    span: Span,
    code: seal_error_codes::ErrorCode,
    message: impl Into<String>,
) -> seal_diagnostics::ErrorBuilder<'a> {
    dcx.error(message)
        .code(code.diag_code())
        .primary(span, "here")
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use seal_diagnostics::{Diagnostic, Emitter};
    use seal_hash::Fingerprint;
    use seal_index::Idx;
    use seal_session::{Options, Session};
    use seal_span::{FileName, SourceMap};
    use seal_supermacro::{BudgetExhausted, BudgetKind, BudgetLimits, ChainBudget, ChainHandle};

    use super::{budget_code, contexts_fingerprint, report_budget, retained_bytes};

    /// An emitter that keeps every diagnostic the driver emits.
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<Diagnostic>>>);

    impl Emitter for Capture {
        fn emit(&mut self, diagnostic: &Diagnostic, _: &SourceMap) -> std::io::Result<()> {
            self.0
                .lock()
                .expect("the capture is not poisoned")
                .push(diagnostic.clone());
            Ok(())
        }
    }

    /// A session with one eight-byte call, ready to report a refusal at it.
    fn reporting_session() -> (Session, Capture, seal_span::Span) {
        let capture = Capture::default();
        let session = Session::with_emitter(Options::default(), Some(Box::new(capture.clone())))
            .expect("session");
        let file = session
            .add_file(FileName::virtual_name("refusal.sl"), "count!(1)".to_owned())
            .expect("source");
        let span = session.source_map().span(file, 0..8).expect("a valid span");
        (session, capture, span)
    }

    #[test]
    fn context_fingerprints_follow_the_stable_key_not_the_handle() {
        let (_session, _, span) = reporting_session();
        let first_handle = seal_symbol::SyntaxContextId::from_index(3);
        let second_handle = seal_symbol::SyntaxContextId::from_index(9);
        let site = seal_expand::DefSite::new(1, 2, 3, 4);
        let key = seal_expand::ContextKey::new(site, 7);
        let other = seal_expand::ContextKey::new(site, 8);
        let same_key = |ctx| match ctx {
            ctx if ctx == first_handle || ctx == second_handle => Some(key),
            _ => None,
        };
        let first_token = seal_lexer::Token::new(seal_lexer::TokenKind::Comma, span, false)
            .with_ctx(first_handle);
        let second_token = seal_lexer::Token::new(seal_lexer::TokenKind::Comma, span, false)
            .with_ctx(second_handle);
        let first = contexts_fingerprint(&[first_token], first_handle, &same_key);
        let second = contexts_fingerprint(&[second_token], second_handle, &same_key);
        assert!(first.cacheable(), "named contexts are cacheable");
        assert_eq!(
            first, second,
            "the same stable keys must have the same identity in different sessions"
        );
        let different = contexts_fingerprint(&[second_token], second_handle, &|_| Some(other));
        assert_ne!(
            first.fingerprint(),
            different.fingerprint(),
            "a different stable key must give a different identity"
        );
        let unnamed = contexts_fingerprint(&[first_token], first_handle, &|_| None);
        assert!(
            !unnamed.cacheable(),
            "a context without a stable key must not enter the persistent cache"
        );
    }

    #[test]
    fn each_refusal_uses_its_documented_code() {
        let cases = [
            (BudgetKind::Steps, "E2321"),
            (BudgetKind::HeapBytes, "E2322"),
            (BudgetKind::EmittedTokens, "E2324"),
            (BudgetKind::HostCalls, "E2325"),
            (BudgetKind::Depth, "E2326"),
            (BudgetKind::Expansions, "E2326"),
            (BudgetKind::Cancelled, "E2326"),
        ];
        for (kind, expected) in cases {
            assert_eq!(
                budget_code(kind).code(),
                expected,
                "{kind:?} must report {expected}"
            );
        }
    }

    #[test]
    fn the_output_tokens_count_against_their_chain() {
        // The arena is dropped when a run returns, but the tokens it produced
        // stay alive until the front end parses them. The chain is charged for
        // them on top of the arena's peak.
        let mut budget = ChainBudget::new(BudgetLimits {
            heap_bytes: 1_000,
            ..BudgetLimits::default()
        });
        budget.observe_heap(700).expect("the arena's peak fits");
        let retained = retained_bytes(16);
        assert!(retained > 0, "a token and its provenance have a size");
        assert!(
            retained > 300,
            "sixteen tokens and their origins are more than the remaining 300 bytes"
        );
        let refused = budget
            .observe_heap(700 + retained)
            .expect_err("the retained output crosses the bound");
        assert_eq!(refused.kind, BudgetKind::HeapBytes);
        assert_eq!(refused.limit, 1_000);
    }

    #[test]
    fn e2322_names_the_peak_and_the_limit() {
        let (session, capture, span) = reporting_session();
        let mut budget = ChainBudget::new(BudgetLimits {
            heap_bytes: 1_000,
            ..BudgetLimits::default()
        });
        let refused = budget
            .observe_heap(1_200)
            .expect_err("the peak crosses the bound");
        report_budget(session.diag(), span, "count", &refused, None);
        let diagnostics = capture.0.lock().expect("the capture is not poisoned");
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.code().map(|code| code.as_str()), Some("E2322"));
        assert!(
            diagnostic
                .message()
                .contains("heap bytes limit of 1000 at a peak of 1200 bytes"),
            "the message names both numbers: {}",
            diagnostic.message()
        );
    }

    #[test]
    fn the_refusal_names_the_limit_the_value_and_the_path() {
        let (session, capture, span) = reporting_session();
        let chain = ChainHandle::new(BudgetLimits::default());
        let _frame = chain
            .enter(seal_def::DefId::from_usize(0), "outer", Fingerprint::ZERO)
            .expect("the frame opens");
        let _inner = chain
            .enter(seal_def::DefId::from_usize(1), "count", Fingerprint::ZERO)
            .expect("the nested frame opens");
        let path = chain.path();
        report_budget(
            session.diag(),
            span,
            "count",
            &BudgetExhausted {
                kind: BudgetKind::Depth,
                limit: 128,
                observed: 129,
            },
            Some(&path),
        );
        let diagnostics = capture.0.lock().expect("the capture is not poisoned");
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.code().map(|code| code.as_str()), Some("E2326"));
        assert!(
            diagnostic
                .message()
                .contains("expansion depth limit of 128"),
            "the message names the bound and the value: {}",
            diagnostic.message()
        );
        assert!(
            diagnostic
                .notes()
                .iter()
                .any(|note| note.contains("the chain ran: outer -> count")),
            "the note names the path: {:?}",
            diagnostic.notes()
        );
    }
}
