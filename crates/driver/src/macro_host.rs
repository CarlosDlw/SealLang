//! Compiling macro definitions for the front end.
//!
//! [`MacroHost`] is implemented here because this is the lowest layer that owns
//! the type checker and MIR lowering. The front end hands over one lowered body
//! at a time; this module type-checks it, lowers the code it can call, and stores
//! the result as a [`MacroDef`].
//!
//! A definition is compiled as a **unit**: its own body plus every body its code
//! reaches ([`macro_unit`]). The interpreter that runs the definition can only
//! execute code in its table, so a call to a helper of the package — or of the
//! standard library — needs that helper's body there. The front end is the only
//! side that can lower a body, so a unit that needs one answers
//! [`DefinitionOutcome::NeedsBodies`]; the front end lowers the named bodies and
//! asks again.
//!
//! The definition's identity is the macro it produces, which now includes what
//! its helpers compute: [`definition_fingerprint`] hashes every body of the unit,
//! and the query's input includes their HIR fingerprints, so editing a helper
//! recompiles the definition and editing an unrelated function does not.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use seal_attributes::{MacroForm, Signature};
use seal_def::DefId;
use seal_diagnostics::DiagCtxt;
use seal_hash::{Fingerprint, FxHashSet, StableHasher, stable_hash_of};
use seal_hir::{
    BodyId, BodyKind, DefinitionOutcome, ExpansionRequest, Hir, MacroDefinition, MacroHost,
};
use seal_query::{InputKind, QueryError, QueryKey, QueryKind, QueryOutput};
use seal_session::Session;
use seal_supermacro::{
    BudgetKind, BudgetLimits, Capability, ChainBudget, ChainEnterError, ChainHandle, Form,
    MacroDef, MacroDefId, MacroTable, Mode,
};
use seal_symbol::Interner;
use seal_typeck::TypeckResults;

use crate::body_cache;
use crate::expansion::error;
use crate::macro_input::{self, Binding};
use crate::macro_unit;
use crate::query_cache::{self, Cached};

/// The unit a definition compiled.
///
/// `bodies` starts with the definition's own body and continues with every body
/// it reaches, in discovery order. `structures` is the HIR fingerprint of each
/// body in the same order, and it is the definition's identity input: a helper
/// edit changes it, so the query recompiles the definition.
#[derive(Clone)]
struct Unit {
    /// The definition's compiled value, unless its body failed to check.
    definition: Option<MacroDef>,
    /// The definition body first, then the reached bodies.
    bodies: Vec<seal_mir::Body>,
    /// The HIR fingerprint of each body, aligned with `bodies`.
    structures: Vec<Fingerprint>,
}

/// Checks the definition against the authority it declares.
///
/// Every host operation in the unit's bodies must be covered by a capability the
/// definition declares, and the API version must be one the compiler implements.
/// The checks run once, when the definition compiles: a call to an operation the
/// macro never asked for is a property of the macro, not of one invocation.
fn check_definition(
    session: &Session,
    dcx: &DiagCtxt,
    hir: &Hir,
    request: &MacroDefinition<'_>,
    bodies: &[seal_mir::Body],
) -> bool {
    let mut ok = true;
    let api = request.spec.api.unwrap_or(1);
    if api != 1 {
        error(
            dcx,
            hir.definitions().get(request.owner).span,
            seal_error_codes::E2307,
            format!("the supermacro API version `{api}` is not supported"),
        )
        .note("this compiler implements API version 1")
        .help("remove the `api` argument to use version 1")
        .emit();
        ok = false;
    }
    let declared: Vec<&str> = request
        .spec
        .capabilities
        .iter()
        .map(|capability| capability.name())
        .collect();
    let mut seen: Vec<String> = Vec::new();
    for body in bodies {
        for block in &body.blocks {
            for statement in &block.statements {
                let seal_mir::StatementKind::Assign { rvalue, .. } = &statement.kind else {
                    continue;
                };
                let seal_mir::Rvalue::HostCall { def, span, .. } = rvalue else {
                    continue;
                };
                let Some(function) = hir.host_function(*def) else {
                    continue;
                };
                let op = session.interner().resolve(function.op);
                if seal_supermacro::is_nondeterministic(op) {
                    error(
                        dcx,
                        *span,
                        seal_error_codes::E2309,
                        format!("the macro calls `{op}`, which is not deterministic"),
                    )
                    .note("a macro body is a build input, so it cannot read a clock, a thread, a terminal, a process, or ambient state")
                    .help("derive the value from an argument or a declared input instead")
                    .emit();
                    ok = false;
                    continue;
                }
                let Some(spec) = seal_supermacro::OpTable::lookup(op) else {
                    continue;
                };
                let name = spec.capability.name();
                if !Capability::ALWAYS.contains(&spec.capability)
                    && !declared.contains(&name)
                    && seen.iter().all(|seen| seen != name)
                {
                    seen.push(name.to_owned());
                    error(
                        dcx,
                        *span,
                        seal_error_codes::E2303,
                        format!(
                            "the macro calls `{op}`, which needs the `{name}` capability it does not declare"
                        ),
                    )
                    .note(format!("`{op}` is declared here"))
                    .help(format!(
                        "add `{name}` to the macro's `capabilities` argument"
                    ))
                    .emit();
                    ok = false;
                }
            }
        }
    }
    ok
}

#[cfg(test)]
thread_local! {
    static BUDGET_LIMITS: std::cell::Cell<Option<BudgetLimits>> =
        const { std::cell::Cell::new(None) };
}

/// Runs `body` with a host built under `limits` instead of the language's.
///
/// The override is thread-local and restored afterwards, so a test cannot leak a
/// budget into another one that shares the process.
#[cfg(test)]
pub(crate) fn with_budget_limits<T>(limits: BudgetLimits, body: impl FnOnce() -> T) -> T {
    let previous = BUDGET_LIMITS.with(|cell| cell.replace(Some(limits)));
    let value = body();
    BUDGET_LIMITS.with(|cell| cell.set(previous));
    value
}

/// One invocation's value, stored in the expansion query.
///
/// The tokens and the record are what a hit returns; the diagnostics are the
/// ones the run reported, replayed on every request so a cached expansion never
/// hides why it failed.
#[derive(Clone)]
struct ReplayableExpansion {
    tokens: Vec<seal_lexer::Token>,
    record: seal_hir::SupermacroExpansion,
}

/// The host that compiles one package's macro definitions.
pub(crate) struct DefinitionHost<'a> {
    session: &'a Session,
    unit_key: &'a str,
    /// The package's checked declarations, built on the first definition.
    declarations: Option<Arc<TypeckResults>>,
    /// The declaration fingerprint, the identity of `declarations`.
    declarations_fingerprint: Fingerprint,
    /// Every definition that compiled.
    ///
    /// The table is shared by pointer with a running chain, so a nested
    /// expansion reads the definitions that existed when the chain started
    /// without copying their bodies. A definition compiled while a run holds the
    /// snapshot copies the table once, which is the only cost of the sharing.
    table: Rc<MacroTable>,
    /// Every body a compiled unit reached, deduplicated by owner.
    ///
    /// The table is per package lowering, and it grows as definitions compile:
    /// a definition compiled on demand while a body is lowered adds its own
    /// unit here like any other.
    unit_bodies: Vec<seal_mir::Body>,
    /// The owners already in `unit_bodies`.
    unit_owners: FxHashSet<DefId>,
    /// The bodies of those definitions, keyed by owner, built on the first
    /// invocation.
    ///
    /// A run looks its body up by owner, so the definitions are compiled into one
    /// table rather than one per call. A unit that added a body after this was
    /// built drops it, so the next invocation sees the new body.
    bodies: Option<seal_mir::Mir>,
    /// A test's replacement for the effective chain limits.
    ///
    /// Production builds leave this `None` and every top-level invocation takes
    /// the limits its declaration's policy grants. The override exists so a test
    /// can reach a bound without spending a million tokens or nesting a real
    /// recursion, and it is compiled only into this crate's tests.
    limits_override: Option<BudgetLimits>,
    /// The build's macro measurement sink.
    ///
    /// Shared with the host's invocations, so a definition compiled on demand
    /// while a body runs is measured like any other. A disabled sink costs one
    /// branch per definition and per invocation and nothing else.
    timings: &'a crate::timings::MacroTimings,
}

impl<'a> DefinitionHost<'a> {
    /// Creates the host for one package lowering.
    pub(crate) fn new(
        session: &'a Session,
        unit_key: &'a str,
        timings: &'a crate::timings::MacroTimings,
    ) -> Self {
        Self {
            session,
            unit_key,
            declarations: None,
            declarations_fingerprint: Fingerprint::default(),
            table: Rc::new(MacroTable::new()),
            unit_bodies: Vec::new(),
            unit_owners: FxHashSet::default(),
            bodies: None,
            limits_override: Self::test_limits(),
            timings,
        }
    }

    /// Returns the limits a test installed on this thread, if any.
    ///
    /// The seam moves with the chain creation: a test lowers the budget a
    /// top-level invocation creates, because production never touches the
    /// per-call allowance after it is built.
    #[cfg(test)]
    fn test_limits() -> Option<BudgetLimits> {
        BUDGET_LIMITS.with(|cell| cell.get())
    }

    /// Production has no override; the policy decides the limits.
    #[cfg(not(test))]
    fn test_limits() -> Option<BudgetLimits> {
        None
    }

    /// Returns the definitions that compiled.
    pub(crate) fn into_table(self) -> MacroTable {
        Rc::try_unwrap(self.table).unwrap_or_else(|table| (*table).clone())
    }

    /// Type-checks the package's declarations once.
    fn declarations(&mut self, hir: &Hir, dcx: &DiagCtxt) -> Arc<TypeckResults> {
        if let Some(declarations) = &self.declarations {
            return Arc::clone(declarations);
        }
        let results = seal_typeck::check_declarations(
            hir,
            dcx,
            self.session.interner(),
            self.session.target().pointer_width(),
        );
        self.declarations_fingerprint = seal_typeck::declarations_fingerprint(&results);
        let results = Arc::new(results);
        self.declarations = Some(Arc::clone(&results));
        results
    }

    /// Type-checks and lowers one definition's unit.
    ///
    /// Returns `Err` with the bodies the front end must lower first. Diagnostics
    /// are collected, not emitted: the caller replays the ones stored with the
    /// unit, so a recompilation that is reused does not report twice.
    fn analyze(
        &self,
        dcx: &DiagCtxt,
        hir: &Hir,
        declarations: &TypeckResults,
        request: &MacroDefinition<'_>,
    ) -> Result<Unit, Vec<DefId>> {
        let session = self.session;
        let mut unit = Unit {
            definition: None,
            bodies: Vec::new(),
            structures: Vec::new(),
        };
        let errors_before = dcx.error_count();
        let mut typeck = declarations.clone();
        let mut queue: VecDeque<BodyId> = VecDeque::from([request.body]);
        let mut missing: Vec<DefId> = Vec::new();
        let mut seen: FxHashSet<DefId> = FxHashSet::default();
        seen.insert(request.owner);
        // A parsed parameter is built by the language before the body runs, so
        // the entry that parses it and every implementation its dispatch can
        // reach are compiled into the same unit: the run that binds the
        // parameter executes the table the body does.
        let parameter = hir.bodies()[request.body]
            .params
            .first()
            .map(|parameter| parameter.ty);
        let form = match request.spec.form {
            MacroForm::Bang => Form::Bang,
            MacroForm::Attribute => Form::Attribute,
            MacroForm::Derive => Form::Derive,
        };
        if let Some(parameter) = parameter
            && let Some(surface) = macro_input::surface(hir, session.interner())
            && let Binding::Parsed(instance) = macro_input::binding(hir, &surface, parameter, form)
            && seen.insert(instance.def)
        {
            match hir.body_id_of(instance.def) {
                Some(body) => queue.push_back(body),
                None => missing.push(instance.def),
            }
        }
        while let Some(body) = queue.pop_front() {
            let node = &hir.bodies()[body];
            // A closure body is checked from the expression that creates it, so
            // its results are already in the table: the body that creates the
            // closure was checked before its callees were queued.
            if node.kind != BodyKind::Closure {
                let checked = seal_typeck::check_body(
                    hir,
                    dcx,
                    session.interner(),
                    session.target().pointer_width(),
                    declarations,
                    body,
                );
                // A body that did not check has no complete instantiation record,
                // and its MIR is only ever executed: there is nothing to compile,
                // and the emitted diagnostic is the report.
                if dcx.error_count() > errors_before {
                    return Ok(unit);
                }
                typeck.merge(checked);
            }
            let mir = seal_mir::lower_body_with_declarations(hir, &typeck, declarations, node);
            unit.structures.push(body_cache::body_structure(hir, body));
            for callee in macro_unit::callees(hir, &mir) {
                if !seen.insert(callee) {
                    continue;
                }
                match hir.body_id_of(callee) {
                    Some(next) => queue.push_back(next),
                    // The body exists in this package plan; the front end has not
                    // lowered it yet, so the unit cannot be finished now.
                    None => missing.push(callee),
                }
            }
            unit.bodies.push(mir);
        }
        if !missing.is_empty() {
            missing.sort_unstable_by_key(|definition| definition.index());
            missing.dedup();
            return Err(missing);
        }
        if !check_definition(session, dcx, hir, request, &unit.bodies) {
            return Ok(unit);
        }
        unit.definition = self.describe(hir, request, &unit.bodies);
        Ok(unit)
    }

    /// Describes the compiled unit as a macro.
    ///
    /// The steps are the compiler's own: the body was checked against the
    /// package's declarations and lowered to MIR, and the declaration says which
    /// mode it produces. Nothing here is specific to an invocation.
    fn describe(
        &self,
        hir: &Hir,
        request: &MacroDefinition<'_>,
        bodies: &[seal_mir::Body],
    ) -> Option<MacroDef> {
        let owner = request.owner;
        // The contract pass validated the return type, so a definition with no
        // mode is one it already rejected; there is nothing to compile and the
        // definition's diagnostic is the report.
        let mode = hir
            .supermacro_mode(owner)
            .map(|mode| self.session.interner().resolve(mode).to_owned())
            .and_then(|mode| Mode::from_name(&mode))?;
        let name = self
            .session
            .interner()
            .resolve(hir.definitions().name(owner))
            .to_owned();
        let form = match request.spec.form {
            MacroForm::Bang => Form::Bang,
            MacroForm::Attribute => Form::Attribute,
            MacroForm::Derive => Form::Derive,
        };
        let mut capabilities: Vec<Capability> = Vec::with_capacity(request.spec.capabilities.len());
        for capability in &request.spec.capabilities {
            let Some(capability) = Capability::from_name(capability.name()) else {
                continue;
            };
            if !capabilities.contains(&capability) {
                capabilities.push(capability);
            }
        }
        let api = request.spec.api.unwrap_or(1);
        let body = bodies.first().cloned()?;
        let limits = BudgetLimits {
            steps: request.spec.budget.steps(),
            heap_bytes: request.spec.budget.heap_bytes(),
            ..BudgetLimits::default()
        };
        let fingerprint = definition_fingerprint(
            self.session.interner(),
            &Identity {
                name: &name,
                form,
                mode,
                capabilities: &capabilities,
                api,
                limits,
                signature: request.spec.signature.as_ref(),
                bodies,
            },
        );
        Some(MacroDef {
            name,
            form,
            mode,
            capabilities,
            api,
            limits,
            fingerprint,
            body,
        })
    }

    /// Adds the unit's bodies to the interpreter's table.
    ///
    /// Discovery order is preserved and an owner is inserted once, so a body
    /// reached by two definitions is lowered once and the table is deterministic.
    fn store(&mut self, bodies: Vec<seal_mir::Body>) {
        for body in bodies {
            if self.unit_owners.insert(body.owner) {
                self.unit_bodies.push(body);
                // A table built before this insertion is stale.
                self.bodies = None;
            }
        }
    }

    /// Compiles one definition: checks it, names its unit, and stores it.
    ///
    /// Returns `Err` with the bodies the front end must lower first. Diagnostics
    /// are collected, not emitted: the caller replays the ones stored with the
    /// unit, so a recompilation that is reused does not report twice.
    fn compile_definition_inner(&mut self, request: MacroDefinition<'_>) -> DefinitionOutcome {
        let session = self.session;
        let (declarations, diagnostics) =
            query_cache::with_diagnostics(session, |dcx| self.declarations(request.hir, dcx));
        session.diag().replay(&diagnostics);

        let (analysis, diagnostics) = query_cache::with_diagnostics(session, |dcx| {
            self.analyze(dcx, request.hir, &declarations, &request)
        });
        let unit = match analysis {
            Ok(unit) => unit,
            // The unit needs bodies this pass has not lowered. Diagnostics from
            // the part that did check are replayed by the next attempt, which
            // caches the completed unit once.
            Err(missing) => return DefinitionOutcome::NeedsBodies(missing),
        };

        // The definition's identity includes every body of the unit: a helper
        // edit changes what the macro produces, and an unrelated edit does not.
        let input = stable_hash_of(&(
            request.spec.form.name(),
            request.spec.api,
            self.declarations_fingerprint,
            &unit.structures,
        ));
        let Ok(input_id) = session.queries().set_input(
            InputKind::Source,
            format!("macro-def:{}:{}", self.unit_key, request.id.index()),
            input.as_u128().to_be_bytes(),
        ) else {
            return DefinitionOutcome::Failed;
        };
        let Ok(input_dependency) = session.queries().input_dependency(input_id) else {
            return DefinitionOutcome::Failed;
        };
        let key = QueryKey::new(
            QueryKind::MacroDef,
            format!("macro-def:{}:{}", self.unit_key, request.id.index()),
        );
        let output = session.queries().query(key, [input_dependency], || {
            Ok(QueryOutput::new(Cached::new(unit, diagnostics), input))
        });
        let Ok(output) = output else {
            return DefinitionOutcome::Failed;
        };
        query_cache::replay(session, output.value());
        let unit = output.value().value.clone();
        let Some(definition) = unit.definition else {
            return DefinitionOutcome::Failed;
        };
        Rc::make_mut(&mut self.table).insert(MacroDefId::new(request.id.index()), definition);
        self.store(unit.bodies);
        DefinitionOutcome::Compiled
    }
}

impl MacroHost for DefinitionHost<'_> {
    /// Compiles one definition, measured as one attempt.
    ///
    /// The wrapper is what makes the measurement exact: every way out of the
    /// compilation — a unit that needs more bodies, a contract that failed, a
    /// definition that compiled — is one recorded attempt, and no return path can
    /// skip the record without skipping the work.
    fn compile_definition(&mut self, request: MacroDefinition<'_>) -> DefinitionOutcome {
        let timings = self.timings;
        let start = timings.start();
        let outcome = self.compile_definition_inner(request);
        timings.definition(start, matches!(outcome, DefinitionOutcome::Compiled));
        outcome
    }

    fn expand(&mut self, mut request: ExpansionRequest<'_>) -> Option<seal_hir::Expansion> {
        // The front end records spans; the driver owns the source map. Rebuild
        // the target and argument trees here, before the cache identity is
        // computed, so two invocations on different items can never share a run.
        let rebuilt = match request.attribute.clone() {
            Some(invocation) => Some(crate::attribute_source::attribute(
                self.session,
                invocation,
            )?),
            None => request
                .derive
                .clone()
                .and_then(|invocation| crate::attribute_source::derive(self.session, invocation)),
        };
        if let Some(rebuilt) = &rebuilt {
            request.target = seal_expand::flatten(&rebuilt.target);
            request.target_tree = rebuilt.target.clone();
            request.attribute_arguments = rebuilt.arguments.clone();
            request.attribute_argument_tokens = seal_expand::flatten(&rebuilt.arguments);
        }
        let id = MacroDefId::new(request.id.index());
        let session = self.session;
        let unit_key = self.unit_key;
        let DefinitionHost {
            table,
            bodies,
            unit_bodies,
            limits_override,
            ..
        } = self;
        let timings = self.timings;
        let limits_override = *limits_override;
        let definition = table.get(id)?;
        let policy = crate::macro_policy::MacroPolicy::for_call(
            session,
            request.hir.as_ref(),
            session.interner(),
            request.call_span,
            request.owner,
        );
        if let Some((capability, policy_line)) = policy.denial(&definition.capabilities) {
            error(
                session.diag(),
                request.call_span,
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
            return None;
        }
        let policy_fingerprint = policy.fingerprint();
        // A chain belongs to one top-level invocation. Its limits come from the
        // declaration that opened it (capped by the invoking package), and they
        // are fixed before the frame is entered: a nested declaration cannot
        // raise or lower an allowance that already counted this call.
        let effective = limits_override.unwrap_or_else(|| policy.limits_for(&definition.limits));
        let mut chain_budget = ChainBudget::new(effective);
        // Cancellation is a chain resource: every step and host call observes the
        // session's flag, and a watchdog only has to store into it. The budget
        // cannot be retuned afterwards; this is the one registration point.
        chain_budget.observe_cancellation(session.cancellation_flag());
        let budget = chain_budget.shared();
        let chain = ChainHandle::new(effective);
        let mir = bodies.get_or_insert_with(|| {
            let mut mir = seal_mir::Mir::new();
            let mut owners: FxHashSet<DefId> = FxHashSet::default();
            for (_, definition) in table.iter() {
                if owners.insert(definition.body.owner) {
                    mir.push_body(definition.body.clone());
                }
            }
            for body in unit_bodies.iter() {
                if owners.insert(body.owner) {
                    mir.push_body(body.clone());
                }
            }
            mir
        });
        // One invocation is one query value: two requests for the same call
        // (same definition, position, tokens, module, and call site) share the
        // run, its diagnostics, and its record. The definition's fingerprint
        // already hashes the form, mode, capabilities, and API version, so a
        // declaration that changed cannot hit a value it did not produce.
        //
        // The input is the tokens *and the syntax contexts they carry*: a macro
        // reads a context through `token_context`, builds names from it, and
        // keeps it on a spliced token, so two calls that spell the same names
        // but received them from different expansions run different programs.
        let given = if request.attribute.is_some() {
            request.attribute_argument_tokens.as_slice()
        } else {
            request.arguments
        };
        let arguments = crate::expansion::tokens_fingerprint(given);
        let contexts = crate::expansion::contexts_fingerprint(given, request.caller_ctx);
        // An attribute's input is the item it annotates, not the attribute
        // itself: editing the item must invalidate the run even though the
        // attribute's spans did not move. A generated item's tokens carry the
        // generating expansion's contexts, so those are part of the input too.
        let target = stable_hash_of(&(
            crate::expansion::tokens_fingerprint(&request.target),
            crate::expansion::contexts_fingerprint(&request.target, request.caller_ctx),
        ));
        let position = match request.position {
            seal_hir::InvocationPosition::Expr => 0u8,
            seal_hir::InvocationPosition::Ty => 1,
            seal_hir::InvocationPosition::Pat => 2,
            seal_hir::InvocationPosition::Stmt => 3,
            seal_hir::InvocationPosition::Item => 4,
        };
        let identity = stable_hash_of(&(
            stable_hash_of(&(
                definition.fingerprint,
                policy_fingerprint,
                position,
                arguments,
                contexts,
            )),
            stable_hash_of(&(
                request.module.index(),
                request.call_path.lo().to_u32(),
                request.call_path.hi().to_u32(),
                request.call_span.lo().to_u32(),
                request.call_span.hi().to_u32(),
                target,
            )),
        ));
        let runtime =
            crate::expansion_runtime::Runtime::new(Rc::clone(table), budget.clone(), chain.clone());
        // The cost is read before the frame is entered: the record of a run must
        // include the invocation itself, and entering is what counts it.
        let spent = crate::expansion::cost(&budget, &chain);
        // The chain's own frame is entered before anything runs, so a body that
        // expands this same definition with these same tokens is refused as a
        // cycle instead of running until the depth limit stops it.
        let _frame = match runtime.enter_frame(request.owner, arguments, &definition.name) {
            Ok(frame) => frame,
            Err(ChainEnterError::Cycle(path)) => {
                error(
                    session.diag(),
                    request.call_span,
                    seal_error_codes::E2315,
                    crate::expansion_runtime::cycle_message(&path),
                )
                .help("make the recursive call consume part of its input, so each expansion is smaller")
                .emit();
                return None;
            }
            Err(ChainEnterError::Budget(exhausted)) => {
                crate::expansion::report_budget(
                    session.diag(),
                    request.call_span,
                    &definition.name,
                    &exhausted,
                    Some(&chain.path()),
                );
                return None;
            }
        };
        // A cancelled chain does not ask the query database anything: inserting a
        // record for work the build is about to discard would make the next
        // request look like a hit for an invocation that never completed. The
        // frame is already open, so the path names the invocation that stopped.
        if session.is_cancelled() {
            crate::expansion::report_cancelled(
                session.diag(),
                request.call_span,
                &definition.name,
                Some(&chain.path()),
            );
            return None;
        }
        let name = format!(
            "macro-expansion:{unit_key}:{}-{}",
            request.call_span.lo().to_u32(),
            request.call_span.hi().to_u32()
        );
        let input = session
            .queries()
            .set_input(
                InputKind::Source,
                name.clone(),
                identity.as_u128().to_be_bytes(),
            )
            .ok()?;
        let dependency = session.queries().input_dependency(input).ok()?;
        let key = QueryKey::new(QueryKind::MacroExpansion, name);
        let call_span = request.call_span;
        // The memo entry is the expansion itself: its tokens and provenance are
        // what survives the run, so they are the bytes the table bounds. A hit
        // keeps the weight its own run declared.
        let output = session
            .queries()
            .query_with_retained(
                key,
                [dependency],
                |cached: &Cached<ReplayableExpansion>| {
                    crate::expansion::retained_bytes(cached.value.tokens.len())
                },
                || {
                    let (expansion, diagnostics) = query_cache::with_diagnostics(session, |dcx| {
                        let hir = Rc::clone(&request.hir);
                        let expansion = crate::expansion::run(
                            session,
                            dcx,
                            hir.as_ref(),
                            mir,
                            crate::expansion::Invocation {
                                definition,
                                rebuilt: rebuilt.as_ref(),
                                runtime: Some(Rc::clone(&runtime)),
                                spent,
                                timings,
                            },
                            request,
                            &budget,
                        );
                        // A cancellation that lands after the body returned but
                        // before the value is stored still reports `E2326`; a
                        // refusal the budget already observed did so during the
                        // run and must not be reported twice.
                        if session.is_cancelled() && budget.refused() != Some(BudgetKind::Cancelled)
                        {
                            crate::expansion::report_cancelled(
                                dcx,
                                call_span,
                                &definition.name,
                                Some(&chain.path()),
                            );
                        }
                        expansion
                    });
                    let cached = Cached::new(
                        ReplayableExpansion {
                            tokens: expansion.tokens,
                            record: expansion.record,
                        },
                        diagnostics,
                    );
                    if session.is_cancelled() {
                        // Return an error instead of a value: the database then
                        // releases its active guard and inserts no record, while
                        // the diagnostics the cancelled run collected are replayed
                        // exactly once.
                        query_cache::replay(session, &cached);
                        return Err(QueryError::Cancelled);
                    }
                    Ok(QueryOutput::new(cached, identity))
                },
            )
            .ok()?;
        // A hit is charged before it is returned. Cancellation between the entry
        // check and the hit must not apply half of that charge.
        if session.is_cancelled() {
            crate::expansion::report_cancelled(
                session.diag(),
                call_span,
                &definition.name,
                Some(&chain.path()),
            );
            return None;
        }
        query_cache::replay(session, output.value());
        let executed = output.executed();
        let replayable = output.value().value.clone();
        if !executed {
            // The memo answered the invocation without running it. The report
            // separates that from expansion work, because a warm build's speed
            // comes from these hits and a slow build's from their absence.
            timings.hit();
            // A hit is not executed, but the chain is charged as if it had
            // been: the counters a caller observes must not depend on the
            // cache. The invocation itself was counted by `enter_frame`, so the
            // recorded nested count is one short of the run's.
            let cost = replayable.record.cost;
            if let Err(exhausted) = budget.charge_record(seal_supermacro::Charge {
                steps: cost.steps,
                tokens: cost.tokens,
                host_calls: cost.host_calls,
                expansions: 0,
            }) {
                crate::expansion::report_budget(
                    session.diag(),
                    call_span,
                    &definition.name,
                    &exhausted,
                    Some(&chain.path()),
                );
                return None;
            }
            let nested = cost
                .expansions
                .saturating_sub(1)
                .try_into()
                .unwrap_or(u32::MAX);
            if let Err(exhausted) = chain.charge_expansions(nested) {
                crate::expansion::report_budget(
                    session.diag(),
                    call_span,
                    &definition.name,
                    &exhausted,
                    Some(&chain.path()),
                );
                return None;
            }
        }
        Some(seal_hir::Expansion {
            tokens: replayable.tokens.clone(),
            record: replayable.record.clone(),
        })
    }
}

/// Everything the fingerprint of a definition covers.
///
/// One value instead of nine positional arguments of mixed types: a field added
/// to a definition's identity is then one edit here and one at the place that
/// builds it, and the argument order cannot put a `u32` where a span count goes.
struct Identity<'a> {
    /// The name a caller writes.
    name: &'a str,
    /// The form the call takes.
    form: Form,
    /// The mode its outcome produces.
    mode: Mode,
    /// The capabilities it may use.
    capabilities: &'a [Capability],
    /// The API level it was written against.
    api: u32,
    /// The budget it may spend.
    limits: BudgetLimits,
    /// The call-site shape it accepts, when it declares one.
    signature: Option<&'a Signature>,
    /// The bodies of the unit, its own first.
    bodies: &'a [seal_mir::Body],
}

/// Hashes everything that makes two compilations of a definition the same macro.
///
/// The bodies are hashed through their lowered form, so a comment, or an edit that
/// leaves the MIR unchanged, keeps the fingerprint: the definition still expands
/// to the same tokens, and a helper that changed is a different macro.
fn definition_fingerprint(interner: &Interner, identity: &Identity<'_>) -> Fingerprint {
    let Identity {
        name,
        form,
        mode,
        capabilities,
        api,
        limits,
        signature,
        bodies,
    } = *identity;
    let mut hasher = StableHasher::new();
    hasher.write_str(name);
    hasher.write_str(form.name());
    hasher.write_str(mode.name());
    for capability in capabilities {
        hasher.write_str(capability.name());
    }
    hasher.write_u32(api);
    hasher.write_u64(limits.steps);
    hasher.write_u64(limits.heap_bytes);
    // The call-site signature decides which calls the definition accepts, so a
    // cached expansion made under another one is a different expansion even when
    // the body is byte for byte the same. Texts are hashed, not symbols: an
    // interned symbol id is the session's business, and an identity that outlives
    // one session cannot rest on it.
    hasher.write_usize(signature.map_or(0, |signature| signature.parameters.len() + 1));
    if let Some(signature) = signature {
        for parameter in &signature.parameters {
            hasher.write_str(interner.resolve(parameter.name));
            hasher.write_str(parameter.kind.name());
            hasher.write_str(parameter.marker_text());
        }
    }
    hasher.write_usize(bodies.len());
    for body in bodies {
        hasher.write_str(&without_spans(&format!("{body:?}")));
    }
    hasher.finish()
}

/// Renders `debug` without the source ranges it carries.
///
/// A definition's identity is the macro it produces, not where it was written:
/// adding a comment inside the body moves every span after it, and the macro is
/// the same macro. Spans render as `lo..hi`, so blanking those ranges is the
/// whole normalization; every other field of the rendering still distinguishes
/// two definitions that differ in behaviour.
fn without_spans(debug: &str) -> String {
    let bytes = debug.as_bytes();
    let mut text = String::with_capacity(debug.len());
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            text.push(bytes[index] as char);
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        let digits_end = index;
        if bytes.get(index) == Some(&b'.')
            && bytes.get(index + 1) == Some(&b'.')
            && bytes.get(index + 2).is_some_and(u8::is_ascii_digit)
        {
            index += 2;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            text.push_str("..");
            continue;
        }
        text.push_str(&debug[start..digits_end]);
    }
    text
}
