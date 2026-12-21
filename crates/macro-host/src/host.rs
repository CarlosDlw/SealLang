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
use seal_hash::{Fingerprint, FxHashMap, FxHashSet, StableHash, StableHasher, stable_hash_of};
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

use crate::expansion::error;
use crate::macro_input::{self, Binding};
use crate::query_cache::{self, Cached};
use crate::structure::body_structure;
use crate::unit as macro_unit;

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
    ///
    /// The bodies are shared: the interpreter's table appends the same
    /// allocations, so storing a unit and running it never copies a body.
    bodies: Vec<Arc<seal_mir::Body>>,
    /// The HIR fingerprint of each body, aligned with `bodies`.
    structures: Vec<Fingerprint>,
}

/// Checks the definition against the authority it declares.
///
/// Every host operation in the unit's bodies must be covered by a capability the
/// definition declares, and the API version must be one the compiler implements.
/// The checks run once, when the definition compiles: a call to an operation the
/// macro never asked for is a property of the macro, not of one invocation.
/// What checking a definition established about its unit.
struct Check {
    /// Whether every operation the unit calls is declared, deterministic and
    /// implemented.
    ok: bool,
    /// Whether a run of the unit can leave the lowering pass.
    parallel_safe: bool,
}

fn check_definition(
    session: &Session,
    dcx: &DiagCtxt,
    hir: &Hir,
    request: &MacroDefinition<'_>,
    bodies: &[Arc<seal_mir::Body>],
) -> Check {
    let mut ok = true;
    let mut parallel_safe = true;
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
        seal_cancel::checkpoint();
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
                if seal_supermacro::needs_live_pass(op) {
                    parallel_safe = false;
                }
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
    Check { ok, parallel_safe }
}

#[cfg(feature = "test-seams")]
thread_local! {
    static BUDGET_LIMITS: std::cell::Cell<Option<BudgetLimits>> =
        const { std::cell::Cell::new(None) };
}

/// Runs `body` with a host built under `limits` instead of the language's.
///
/// The override is thread-local and restored afterwards, so a test cannot leak a
/// budget into another one that shares the process.
#[cfg(feature = "test-seams")]
pub fn with_budget_limits<T>(limits: BudgetLimits, body: impl FnOnce() -> T) -> T {
    let previous = BUDGET_LIMITS.with(|cell| cell.replace(Some(limits)));
    let value = body();
    BUDGET_LIMITS.with(|cell| cell.set(previous));
    value
}

/// One invocation's value, stored in the expansion query.
///
/// The tokens and the record are what a hit returns; the diagnostics are the
/// ones the run reported, replayed on every request so a cached expansion never
/// hides why it failed. Both halves are shared: the front end lowers the same
/// token stream the entry holds and pushes the same record it returns, so a hit
/// clones two pointers and copies no token, no origin, and no printout.
#[derive(Clone)]
struct ReplayableExpansion {
    tokens: Arc<[seal_lexer::Token]>,
    record: Arc<seal_hir::SupermacroExpansion>,
}

/// Stores an expansion a worker produced and charges the chain for it.
///
/// The value goes under the identity this thread computed, with the diagnostics
/// the run reported, so a later request for the same call is a hit and the
/// build's error counts do not depend on which thread ran it. The charge is the
/// one the inline run would have made step by step: the record it produced.
#[allow(clippy::too_many_arguments)]
fn store_prepared(
    session: &Session,
    chain: &seal_supermacro::ChainHandle,
    budget: &seal_supermacro::BudgetHandle,
    key: QueryKey,
    dependency: seal_query::Dependency,
    identity: Fingerprint,
    call_span: seal_span::Span,
    name: &str,
    prepared: &seal_hir::PreparedExpansion,
) -> Option<seal_hir::Expansion> {
    // The worker ran the invocation on its own chain. The chain a record names
    // and the cost it reports are this thread's: the inline path charges them
    // here, so a pooled value must describe the same chain and the same cost it
    // would have described inline.
    let cost = prepared.expansion.record.cost;
    let mut record = (*prepared.expansion.record).clone();
    record.chain = chain.id().get();
    // The worker counted the expansions its run nested; the invocation itself
    // is this chain's frame, which the inline path enters before running.
    record.cost.expansions = cost.expansions.saturating_add(1);
    let record = Arc::new(record);
    let cached = ReplayableExpansion {
        tokens: Arc::clone(&prepared.expansion.tokens),
        record: Arc::clone(&record),
    };
    let value = Cached::new(cached, prepared.diagnostics.clone());
    let stored = session
        .queries()
        .query(key, [dependency], || Ok(QueryOutput::new(value, identity)))
        .ok()?;
    query_cache::replay(session, stored.value());
    if let Err(exhausted) = budget.charge_record(seal_supermacro::Charge {
        steps: cost.steps,
        tokens: cost.tokens,
        host_calls: cost.host_calls,
        expansions: 0,
    }) {
        crate::expansion::report_budget(
            session.diag(),
            call_span,
            name,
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
            name,
            &exhausted,
            Some(&chain.path()),
        );
        return None;
    }
    Some(seal_hir::Expansion {
        tokens: Arc::clone(&prepared.expansion.tokens),
        record,
    })
}

/// Answers one invocation from the persistent cache, or returns `None`.
///
/// The lookup runs on the thread that owns the pass, because naming the stored
/// contexts needs the session's hygiene table and a worker has none. A miss is
/// the answer for every failure, so the caller simply runs the invocation.
fn from_cache(
    session: &Session,
    cache: &crate::macro_cache::Cache,
    identity: Fingerprint,
    queries: &mut dyn seal_hir::TypeQueries,
    invocation: crate::macro_cache::Invocation,
) -> Option<Cached<ReplayableExpansion>> {
    let mut contexts = crate::macro_cache::PassContexts::new(queries);
    let entry = cache.lookup(
        identity,
        session.source_map(),
        &mut contexts,
        session.interner(),
    )?;
    let (record, diagnostics) = crate::macro_cache::expansion(entry, invocation);
    let record = Arc::new(record);
    let replayable = ReplayableExpansion {
        tokens: Arc::clone(&record.tokens),
        record,
    };
    Some(Cached::new(replayable, diagnostics))
}

/// Charges one chain for an invocation this thread did not run.
///
/// A memo hit and a stored entry are the same from the caller's side: both
/// replay a record instead of producing it, so both charge that record. The
/// counters a consumer observes must not depend on where the value came from.
/// Returns `false` when the charge was refused, and the refusal is reported.
fn charge_unrun(
    session: &Session,
    chain: &seal_supermacro::ChainHandle,
    budget: &seal_supermacro::BudgetHandle,
    call_span: seal_span::Span,
    name: &str,
    cost: seal_hir::ExpansionCost,
) -> bool {
    if let Err(exhausted) = budget.charge_record(seal_supermacro::Charge {
        steps: cost.steps,
        tokens: cost.tokens,
        host_calls: cost.host_calls,
        expansions: 0,
    }) {
        crate::expansion::report_budget(
            session.diag(),
            call_span,
            name,
            &exhausted,
            Some(&chain.path()),
        );
        return false;
    }
    // The invocation itself was counted by `enter_frame`, so the recorded
    // nested count is one short of what the run counted.
    let nested = cost
        .expansions
        .saturating_sub(1)
        .try_into()
        .unwrap_or(u32::MAX);
    if let Err(exhausted) = chain.charge_expansions(nested) {
        crate::expansion::report_budget(
            session.diag(),
            call_span,
            name,
            &exhausted,
            Some(&chain.path()),
        );
        return false;
    }
    true
}

/// Stores one produced expansion, so a second build does not run it again.
///
/// Only what the run produced is written: the tokens, their provenance, the
/// cost, the reads, both fingerprints, the two flags and the diagnostics. The
/// definition, the module, the spans and the chain stay with the invocation, so
/// no identifier of this session can reach another one through the entry.
fn store_in_cache(
    session: &Session,
    cache: &crate::macro_cache::Cache,
    identity: Fingerprint,
    record: &seal_hir::SupermacroExpansion,
    diagnostics: &[seal_diagnostics::Diagnostic],
    queries: &mut dyn seal_hir::TypeQueries,
) {
    let entry = seal_expansion::cache::Entry {
        facts: seal_expansion::cache::Facts {
            api: record.api,
            cost: record.cost,
            reads: record.reads.clone(),
            output: record.output,
            query: record.query_fingerprint,
            parallel_safe: record.parallel_safe,
            failed: record.failed,
            diagnostics: record.diagnostics,
        },
        tokens: Arc::clone(&record.tokens),
        provenance: Arc::clone(&record.provenance),
        diagnostics: diagnostics.to_vec(),
    };
    let contexts = crate::macro_cache::PassContexts::new(queries);
    cache.store(
        identity,
        &entry,
        session.source_map(),
        &contexts,
        session.interner(),
    );
}

/// The host that compiles one package's macro definitions.
pub struct DefinitionHost<'a> {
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
    unit_bodies: Vec<Arc<seal_mir::Body>>,
    /// The owners already in `unit_bodies`.
    unit_owners: FxHashSet<DefId>,
    /// The interpreter's table: one entry per body any definition reached.
    ///
    /// A run looks its body up by owner, so every definition is compiled into one
    /// table rather than one per call. The table is append-only: a definition
    /// compiled after the table was built shares its bodies with it instead of
    /// dropping the table and lowering everything again.
    bodies: seal_mir::Mir,
    /// The item the batch already rebuilt, for the next invocation to store.
    ///
    /// Only a pooled drain sets it, and only for the job it is about to apply,
    /// so an inline call always finds it empty and rebuilds from source.
    pending_rebuilt: Option<Arc<crate::attribute_source::InvocationSource>>,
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
    /// How many invocations may run away from the pass at the same time.
    ///
    /// One means every batch is drained inline, which is the mode a build gets
    /// with `--macro-jobs=1`. The count never changes what an invocation
    /// produces: a pooled run and an inline run read the same facts and store
    /// their value under the same identity.
    pool: seal_expansion::pool::Pool,
    /// The persistent cache, or `None` when the session runs without one.
    ///
    /// One directory serves the whole package lowering. A build that finds an
    /// entry replays it; a build that does not runs the invocation and writes
    /// one, so the next build repeats none of the work.
    cache: Option<crate::macro_cache::Cache>,
    /// The tokens of every file this build has already lexed for an item.
    ///
    /// Shared with the workers, so a drain that expands two hundred items of one
    /// file lexes that file once instead of once per invocation.
    lexed: Arc<seal_expansion::item_source::Lexed>,
    /// Every body a unit has already checked and lowered.
    ///
    /// A unit is analyzed again each time the host names a body the pass has
    /// not lowered yet, and the same helpers belong to several units. Checking
    /// a body twice is pure cost: the declarations it reads are the package's
    /// and do not change between attempts.
    checked_bodies: std::cell::RefCell<FxHashMap<BodyId, CheckedBody>>,
}

/// One body a unit reached, checked and lowered once.
struct CheckedBody {
    /// The body's own type-check results, absent for a closure, which is checked
    /// from the expression that creates it.
    results: Option<TypeckResults>,
    /// The body's MIR.
    mir: Arc<seal_mir::Body>,
    /// The body's structural fingerprint, for the unit's identity.
    structure: Fingerprint,
}

impl<'a> DefinitionHost<'a> {
    /// Creates the host for one package lowering.
    pub fn new(
        session: &'a Session,
        unit_key: &'a str,
        timings: &'a crate::timings::MacroTimings,
    ) -> Self {
        Self {
            session,
            unit_key,
            declarations: None,
            declarations_fingerprint: Fingerprint::default(),
            pending_rebuilt: None,
            table: Rc::new(MacroTable::new()),
            unit_bodies: Vec::new(),
            unit_owners: FxHashSet::default(),
            bodies: seal_mir::Mir::new(),
            limits_override: Self::test_limits(),
            timings,
            pool: seal_expansion::pool::Pool::new(session.options().macro_jobs),
            cache: crate::macro_cache::Cache::from_options(session.options()),
            lexed: Arc::new(seal_expansion::item_source::Lexed::new()),
            checked_bodies: std::cell::RefCell::new(FxHashMap::default()),
        }
    }

    /// Returns the limits a test installed on this thread, if any.
    ///
    /// The seam moves with the chain creation: a test lowers the budget a
    /// top-level invocation creates, because production never touches the
    /// per-call allowance after it is built.
    #[cfg(feature = "test-seams")]
    fn test_limits() -> Option<BudgetLimits> {
        BUDGET_LIMITS.with(|cell| cell.get())
    }

    /// Production has no override; the policy decides the limits.
    #[cfg(not(feature = "test-seams"))]
    fn test_limits() -> Option<BudgetLimits> {
        None
    }

    /// Returns the definitions that compiled.
    pub fn into_table(self) -> MacroTable {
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
            && let Binding::Parsed(instance) =
                macro_input::binding(hir.ty_ctxt(), &surface, parameter, form)
            && seen.insert(instance.def)
        {
            match hir.body_id_of(instance.def) {
                Some(body) => queue.push_back(body),
                None => missing.push(instance.def),
            }
        }
        while let Some(body) = queue.pop_front() {
            seal_cancel::checkpoint();
            let node = &hir.bodies()[body];
            // A body this host already checked and lowered is reused: a unit is
            // analyzed again for every body the pass had not lowered yet, and
            // the same helper belongs to several units.
            let cached = self.checked_bodies.borrow().get(&body).map(|checked| {
                (
                    checked.results.clone(),
                    Arc::clone(&checked.mir),
                    checked.structure,
                )
            });
            let (mir, structure) = match cached {
                Some((checked, mir, structure)) => {
                    if let Some(checked) = checked {
                        typeck.merge(checked);
                    }
                    (mir, structure)
                }
                None => {
                    // A closure body is checked from the expression that creates
                    // it, so its results are already in the table: the body that
                    // creates the closure was checked before its callees were
                    // queued.
                    let checked = if node.kind != BodyKind::Closure {
                        let checked = seal_typeck::check_body(
                            hir,
                            dcx,
                            session.interner(),
                            session.target().pointer_width(),
                            declarations,
                            body,
                        );
                        // A body that did not check has no complete instantiation
                        // record, and its MIR is only ever executed: there is
                        // nothing to compile, and the emitted diagnostic is the
                        // report.
                        if dcx.error_count() > errors_before {
                            return Ok(unit);
                        }
                        typeck.merge(checked.clone());
                        Some(checked)
                    } else {
                        None
                    };
                    let mir = Arc::new(seal_mir::lower_body_with_declarations(
                        hir,
                        &typeck,
                        declarations,
                        node,
                    ));
                    let structure = body_structure(hir, body);
                    self.checked_bodies.borrow_mut().insert(
                        body,
                        CheckedBody {
                            results: checked,
                            mir: Arc::clone(&mir),
                            structure,
                        },
                    );
                    (mir, structure)
                }
            };
            unit.structures.push(structure);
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
        let check = check_definition(session, dcx, hir, request, &unit.bodies);
        if !check.ok {
            return Ok(unit);
        }
        unit.definition = self.describe(hir, request, &unit.bodies, check.parallel_safe);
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
        bodies: &[Arc<seal_mir::Body>],
        parallel_safe: bool,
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
        let body = Arc::clone(bodies.first()?);
        let limits = BudgetLimits {
            steps: request.spec.budget.steps(),
            heap_bytes: request.spec.budget.heap_bytes(),
            ..BudgetLimits::default()
        };
        let sources = self.unit_sources(hir, bodies);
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
                sources: &sources,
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
            parallel_safe,
        })
    }

    /// Returns the tokens of every file the unit's bodies came from, in order.
    ///
    /// The MIR cannot identify a definition on its own: a name, a string, and
    /// a path literal reach the body as a symbol, which is an index into this
    /// session's table. Two compilations that differ in one literal intern
    /// different text at the same index, so their walks agree over every token
    /// and the bodies are not the same program. The spelling is the ground
    /// truth the run depends on, so the identity hashes it: a file the unit was
    /// lowered from is part of what the definition is.
    fn unit_sources(&self, hir: &Hir, bodies: &[Arc<seal_mir::Body>]) -> Vec<Fingerprint> {
        let mut files: Vec<seal_span::FileId> = Vec::new();
        for body in bodies {
            let Some(file) = hir.definitions().get(body.owner).file else {
                continue;
            };
            if !files.contains(&file) {
                files.push(file);
            }
        }
        let map = self.session.source_map();
        let context = crate::engine_context(self.session);
        let interner = self.session.interner();
        files
            .into_iter()
            .filter_map(|file| {
                let tokens = self.lexed.tokens(&context, map.full_span(file).ok()?)?;
                let mut hasher = StableHasher::new();
                // Tokens, not bytes: a comment or a re-indentation is the same
                // program, and the lexer already dropped both. Every token is
                // spelled through the interner, so two sessions that read the
                // same text hash the same words whatever symbols they interned.
                for token in tokens.iter() {
                    hasher.write_str(&seal_expand::token_text(*token, interner));
                }
                Some(hasher.finish())
            })
            .collect()
    }

    /// Adds the unit's bodies to the interpreter's table.
    ///
    /// Discovery order is preserved and an owner is inserted once, so a body
    /// reached by two definitions is lowered once and the table is deterministic.
    /// The table appends the same allocations the unit owns, and it appends to a
    /// table a run already used instead of rebuilding it.
    fn store(&mut self, bodies: Vec<Arc<seal_mir::Body>>) {
        for body in bodies {
            if self.unit_owners.insert(body.owner) {
                self.bodies.push_shared(Arc::clone(&body));
                self.unit_bodies.push(body);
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

    /// Runs the round's invocations, pooling the ones that may leave the pass.
    ///
    /// The round is drained once, and no job's output is applied before the
    /// last one returns, so every job reads the declarations it would read
    /// inline. A job whose definition asks the pass a question runs here; the
    /// rest run on the pool, and this thread stores and charges their results
    /// in call order.
    fn expand_batch(
        &mut self,
        queries: &mut dyn seal_hir::TypeQueries,
        hir: Rc<Hir>,
        jobs: Vec<seal_hir::Job<'_>>,
    ) -> Vec<Option<seal_hir::Expansion>> {
        let drain = self.timings.start();
        let mut prepared: Vec<Option<Cached<seal_hir::Expansion>>> =
            (0..jobs.len()).map(|_| None).collect();
        let mut rebuilt: Vec<Option<Arc<crate::attribute_source::InvocationSource>>> =
            (0..jobs.len()).map(|_| None).collect();
        if self.pool.workers() > 1 && jobs.len() > 1 {
            // The batch borrows the host's tables, so it is built, used and
            // dropped before `expand` needs the host mutably.
            {
                let batch = crate::macro_pool::Batch {
                    context: crate::engine_context(self.session),
                    hir: hir.as_ref(),
                    mir: &self.bodies,
                    table: &self.table,
                    pool: self.pool,
                    timings: self.timings,
                    cancellation: self.session.cancellation_flag(),
                    limits_override: self.limits_override,
                    lexed: Arc::clone(&self.lexed),
                };
                let mut order = Vec::new();
                let mut pooled = Vec::new();
                for (index, job) in jobs.iter().enumerate() {
                    if let Some(job) = batch.prepare(job) {
                        order.push(index);
                        pooled.push(job);
                    }
                }
                if pooled.len() > 1 {
                    let outcomes = batch.run(&pooled);
                    for (index, outcome) in order.into_iter().zip(outcomes) {
                        // An outcome with no expansion did not run: the worker
                        // could not rebuild the item, so this thread runs the
                        // job itself and reports what the inline path reports.
                        prepared[index] = outcome.expansion;
                        rebuilt[index] = outcome.rebuilt;
                    }
                }
            }
        }
        let mut results = Vec::with_capacity(jobs.len());
        for (index, job) in jobs.iter().enumerate() {
            let done = prepared[index]
                .as_ref()
                .map(|cached| seal_hir::PreparedExpansion {
                    expansion: seal_hir::Expansion {
                        tokens: Arc::clone(&cached.value.tokens),
                        record: Arc::clone(&cached.value.record),
                    },
                    diagnostics: cached.diagnostics.clone(),
                });
            let request = job.request(Rc::clone(&hir), &mut *queries, done.as_ref());
            self.pending_rebuilt = rebuilt[index].take();
            results.push(self.expand(request));
        }
        self.timings.drain(drain);
        results
    }

    /// Runs one invocation and moves its output into a generated document when
    /// the caller asked for generated spans.
    ///
    /// The rewrite sits at this boundary because it must happen once per
    /// invocation and in one order: the pass applies the round's results in call
    /// order, so the generated files receive ids that a second lowering of the
    /// same inputs repeats exactly. A memo or cache hit is rewritten here like a
    /// run, because the caller cannot tell the two apart.
    fn expand(&mut self, request: ExpansionRequest<'_>) -> Option<seal_hir::Expansion> {
        let expansion = self.expand_owned(request);
        self.with_expansion_file(expansion)
    }
}

impl DefinitionHost<'_> {
    /// Runs one invocation: rebuilds the item, checks the call, charges the
    /// chain, and returns the value the memo, the cache, or the run produced.
    fn expand_owned(&mut self, mut request: ExpansionRequest<'_>) -> Option<seal_hir::Expansion> {
        // The front end records spans; the driver owns the source map. Rebuild
        // the target and argument trees here, before the cache identity is
        // computed, so two invocations on different items can never share a run.
        // A pooled drain already rebuilt the item to prepare its job, and that
        // rebuild walks every token of the item, so the batch hands its own over
        // instead of paying for a second walk.
        let prepared = self.pending_rebuilt.take();
        let built: Option<crate::attribute_source::InvocationSource>;
        let rebuilt = match prepared.as_ref() {
            Some(source) => Some(source.as_ref()),
            None => {
                built = match request.attribute.clone() {
                    Some(invocation) => Some(crate::attribute_source::attribute(
                        &crate::engine_context(self.session),
                        invocation,
                        &self.lexed,
                    )?),
                    None => request.derive.clone().and_then(|invocation| {
                        crate::attribute_source::derive(
                            &crate::engine_context(self.session),
                            invocation,
                            &self.lexed,
                        )
                    }),
                };
                built.as_ref()
            }
        };
        if let Some(rebuilt) = rebuilt {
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
            limits_override,
            cache,
            ..
        } = self;
        let timings = self.timings;
        let limits_override = *limits_override;
        let definition = table.get(id)?;
        let context = crate::engine_context(session);
        let policy = crate::macro_policy::MacroPolicy::for_call(
            &context,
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
        // The table holds every body a definition reached, each one once, and it
        // was filled when those definitions compiled: a run borrows it as it is.
        let mir: &seal_mir::Mir = bodies;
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
        let build = crate::expansion::build_facts(&request.hir, request.module);
        let identity = invocation_identity(&InvocationKey {
            definition: definition.fingerprint,
            policy: policy_fingerprint,
            build,
            position: request.position,
            arguments: given,
            caller_ctx: request.caller_ctx,
            target: &request.target,
            module: request.module,
            call_path: request.call_path,
            call_span: request.call_span,
            queries: &*request.queries,
        });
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
                identity.fingerprint.as_u128().to_be_bytes(),
            )
            .ok()?;
        let dependency = session.queries().input_dependency(input).ok()?;
        let key = QueryKey::new(QueryKind::MacroExpansion, name);
        let call_span = request.call_span;
        // A previous build may have run this very invocation. The lookup comes
        // before the memo because a value that arrived from a worker has no
        // closure to look in: it is stored by `store_prepared`, so the one place
        // that answers both paths is here, where the pass is available.
        if identity.cacheable
            && let Some(cache) = cache
            && let Some(cached) = from_cache(
                session,
                cache,
                identity.fingerprint,
                &mut *request.queries,
                crate::macro_cache::Invocation {
                    owner: request.owner,
                    form: definition.form,
                    mode: definition.mode,
                    parallel_safe: definition.parallel_safe,
                    position: request.position,
                    call_span,
                    call_path: request.call_path,
                    module: request.module,
                    depth: u32::try_from(request.chain.len()).unwrap_or(u32::MAX),
                    chain: chain.id().get(),
                    context: request.ctx,
                    arguments,
                    // The record names the target the run read, which is the
                    // rebuilt item's tokens; the identity hashes those tokens
                    // together with their contexts, which is a different value.
                    target: crate::expansion::tokens_fingerprint(&request.target),
                    grants: policy.grants(&definition.capabilities).names(),
                    step_limit: effective.steps,
                    heap_limit: effective.heap_bytes,
                },
            )
        {
            // A stored entry is charged exactly like a memo hit: the counters a
            // caller observes must not depend on where the value came from.
            let cost = cached.value.record.cost;
            if !charge_unrun(session, &chain, &budget, call_span, &definition.name, cost) {
                return None;
            }
            query_cache::replay(session, &cached);
            // The value joins the in-process table as any produced value does,
            // so a second request for the same call inside this build is a memo
            // hit and the report counts the invocation like a run's.
            let tokens = Arc::clone(&cached.value.tokens);
            let record = Arc::clone(&cached.value.record);
            session
                .queries()
                .query_with_retained(
                    key,
                    [dependency],
                    |cached: &Cached<ReplayableExpansion>| {
                        crate::expansion::retained_bytes(cached.value.tokens.len())
                    },
                    || Ok(QueryOutput::new(cached, identity.fingerprint)),
                )
                .ok()?;
            return Some(seal_hir::Expansion { tokens, record });
        }
        // A run that already happened away from the pass arrives here. The
        // identity, the chain frame and the cancellation checks above are the
        // same ones the inline path uses, so the value is stored and charged
        // exactly as if this thread had produced it.
        if let Some(prepared) = request.prepared {
            let expansion = store_prepared(
                session,
                &chain,
                &budget,
                key,
                dependency,
                identity.fingerprint,
                call_span,
                &definition.name,
                prepared,
            )?;
            if identity.cacheable
                && let Some(cache) = cache
            {
                // The stored record is the one this thread returns, not the one
                // the worker produced: the pooled value's cost names this
                // chain's frame, and an entry must replay what the caller saw.
                store_in_cache(
                    session,
                    cache,
                    identity.fingerprint,
                    &expansion.record,
                    &prepared.diagnostics,
                    &mut *request.queries,
                );
            }
            return Some(expansion);
        }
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
                    let context = crate::engine_context(session);
                    let (expansion, diagnostics) = query_cache::with_diagnostics(session, |dcx| {
                        let hir = Rc::clone(&request.hir);
                        let plan = crate::expansion::Plan {
                            policy: &policy,
                            build,
                            surface: crate::macro_input::surface(&hir, context.interner()),
                            signature: hir
                                .supermacro_spec(request.owner)
                                .and_then(|spec| spec.signature.clone()),
                            owner: request.owner,
                            position: request.position,
                            call_span: request.call_span,
                            call_path: request.call_path,
                            module: request.module,
                            ctx: request.ctx,
                            chain: request.chain,
                            arguments: request.arguments,
                            tree: request.tree,
                            target: &request.target,
                            arguments_span: request.arguments_span,
                            attribute: request.attribute.clone(),
                            derive: request.derive.clone(),
                            attribute_arguments: &request.attribute_arguments,
                            attribute_argument_tokens: &request.attribute_argument_tokens,
                        };
                        let live = crate::expansion::Live {
                            hir: Rc::clone(&hir),
                            mir,
                            // A reborrow, so this thread keeps the pass for the
                            // store that follows the run: the value's contexts
                            // are named through it.
                            queries: &mut *request.queries,
                            caller_owner: request.caller_owner,
                            caller_ctx: request.caller_ctx,
                        };
                        let expansion = crate::expansion::run(
                            context,
                            dcx,
                            &seal_vm::Program::new(&hir, mir, context.interner()),
                            crate::expansion::Invocation {
                                definition,
                                rebuilt,
                                runtime: Some(Rc::clone(&runtime)),
                                spent,
                                timings,
                            },
                            &plan,
                            Some(live),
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
                    Ok(QueryOutput::new(cached, identity.fingerprint))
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
            if !charge_unrun(
                session,
                &chain,
                &budget,
                call_span,
                &definition.name,
                replayable.record.cost,
            ) {
                return None;
            }
        } else if identity.cacheable
            && let Some(cache) = cache
        {
            // The run produced a value, so the next build can reuse it. A
            // cancelled run never reaches here: it returned an error from the
            // closure above, which stores nothing.
            store_in_cache(
                session,
                cache,
                identity.fingerprint,
                &replayable.record,
                &output.value().diagnostics,
                &mut *request.queries,
            );
        }
        Some(seal_hir::Expansion {
            tokens: replayable.tokens.clone(),
            record: replayable.record.clone(),
        })
    }

    /// Returns `expansion` with every produced token placed in a generated file.
    ///
    /// The file's text is the printed expansion and each token's range is where
    /// it sits in that text, so a token's span names a real position in real
    /// text. The build keeps the template positions the run produced
    /// ([`MacroSpans::Template`]), so this is the editor's view only; the
    /// provenance the record carries is not touched, which is what lets a tool
    /// map a generated position back to the call site and the template.
    fn with_expansion_file(
        &self,
        expansion: Option<seal_hir::Expansion>,
    ) -> Option<seal_hir::Expansion> {
        let expansion = expansion?;
        if self.session.options().macro_spans != seal_session::MacroSpans::Expansion
            || expansion.tokens.is_empty()
        {
            return Some(expansion);
        }
        let map = self.session.source_map();
        let printed = seal_expand::print_tokens_spanned(&expansion.tokens, self.session.interner());
        let name = map.generated_name("expansion", expansion.record.call_span);
        let Ok(file) = map.add_file_distinct(seal_span::FileName::virtual_name(name), printed.text)
        else {
            return Some(expansion);
        };
        let mut tokens = expansion.tokens;
        for (token, (start, end)) in Arc::make_mut(&mut tokens).iter_mut().zip(printed.ranges) {
            if let Ok(span) = map.span(file, start..end) {
                token.span = span;
            }
        }
        // The record carries the same stream for the tools that describe a
        // run, so its copy moves into the generated document too. The record
        // is shared with the memo table and the cache, so the rewrite clones
        // it instead of changing the stored value.
        let record = Arc::new(seal_hir::SupermacroExpansion {
            tokens: Arc::clone(&tokens),
            ..(*expansion.record).clone()
        });
        Some(seal_hir::Expansion { tokens, record })
    }
}

/// Everything the identity of one invocation covers.
///
/// The identity is the memo key and the persistent cache's file name, so it is
/// computed by one function for both callers: the invocation that is about to
/// run, and the batch that asks the cache before it lets a worker run anything.
/// A second formula would let a pre-check disagree with the run it precedes.
struct InvocationKey<'a> {
    /// The fingerprint of the compiled definition.
    definition: Fingerprint,
    /// The fingerprint of the invoking package's policy.
    policy: Fingerprint,
    /// The build facts the invocation may read.
    build: seal_supermacro::BuildFacts,
    /// The position the call occupies.
    position: seal_hir::InvocationPosition,
    /// The tokens the invocation receives.
    arguments: &'a [seal_lexer::Token],
    /// The context the calling tokens carry.
    caller_ctx: seal_symbol::SyntaxContextId,
    /// The tokens of the item an attribute or derive annotates.
    target: &'a [seal_lexer::Token],
    /// The module the call was written in.
    module: seal_def::ModuleId,
    /// The span of the macro path.
    call_path: seal_span::Span,
    /// The span of the whole call.
    call_span: seal_span::Span,
    /// The pass that owns the syntax context table.
    queries: &'a dyn seal_hir::TypeQueries,
}

/// The identity of one invocation and whether the persistent cache can use it.
///
/// The fingerprint names the call inside one session. The persistent cache also
/// needs every context in the call to have a stable key, because handles are
/// interned per session and a stored entry must answer the same call in the
/// next build. An invocation with an unnameable context is memoized but never
/// written to or read from the persistent cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InvocationIdentity {
    fingerprint: Fingerprint,
    cacheable: bool,
}

/// Returns the identity of one invocation.
///
/// The tokens enter with the syntax contexts they carry: a macro reads a context
/// through `token_context`, builds names from it, and keeps it on a spliced
/// token, so two calls that spell the same names but received them from
/// different expansions run different programs.
///
/// An attribute's input is the item it annotates, not the attribute itself:
/// editing the item must invalidate the run even though the attribute's spans
/// did not move. A generated item's tokens carry the generating expansion's
/// contexts, so those enter too.
fn invocation_identity(key: &InvocationKey<'_>) -> InvocationIdentity {
    let arguments = crate::expansion::tokens_fingerprint(key.arguments);
    let context_key = |ctx: seal_symbol::SyntaxContextId| key.queries.context_key(ctx);
    let contexts =
        crate::expansion::contexts_fingerprint(key.arguments, key.caller_ctx, &context_key);
    let target_contexts =
        crate::expansion::contexts_fingerprint(key.target, key.caller_ctx, &context_key);
    let target = stable_hash_of(&(
        crate::expansion::tokens_fingerprint(key.target),
        target_contexts.fingerprint(),
    ));
    let position = match key.position {
        seal_hir::InvocationPosition::Expr => 0u8,
        seal_hir::InvocationPosition::Ty => 1,
        seal_hir::InvocationPosition::Pat => 2,
        seal_hir::InvocationPosition::Stmt => 3,
        seal_hir::InvocationPosition::Item => 4,
    };
    let build = (key.build.debug_assertions, key.build.test, key.build.bench);
    let fingerprint = stable_hash_of(&(
        stable_hash_of(&(
            key.definition,
            key.policy,
            build,
            position,
            arguments,
            contexts.fingerprint(),
        )),
        stable_hash_of(&(
            key.module.index(),
            key.call_path.lo().to_u32(),
            key.call_path.hi().to_u32(),
            key.call_span.lo().to_u32(),
            key.call_span.hi().to_u32(),
            target,
        )),
    ));
    InvocationIdentity {
        fingerprint,
        cacheable: contexts.cacheable() && target_contexts.cacheable(),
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
    bodies: &'a [Arc<seal_mir::Body>],
    /// The text of every file those bodies came from.
    sources: &'a [Fingerprint],
}

/// Hashes everything that makes two compilations of a definition the same macro.
///
/// The bodies are hashed through their structure, so a comment, or an edit that
/// leaves the MIR unchanged, keeps the fingerprint: the definition still expands
/// to the same tokens, and a helper that changed is a different macro.
///
/// The structure walk is not enough on its own, and the source text closes what
/// it cannot see. A name, a string, and a path literal reach a body as a symbol,
/// which is an index into the session's table; two compilations that differ in
/// one literal intern different text at the same index, so their walks agree. A
/// cached expansion kept under such an identity would answer a call that runs a
/// different program, which is why the files the unit was lowered from are part
/// of the identity.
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
        sources,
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
        body.structure_hash().stable_hash(&mut hasher);
    }
    hasher.write_usize(sources.len());
    for source in sources {
        source.stable_hash(&mut hasher);
    }
    hasher.finish()
}
