//! Parallel per-body checking with deterministic ordering.
//!
//! Body checks are independent once the global effects and return sources are
//! solved: each body reads the shared HIR, MIR, and summaries, and writes only
//! its own loans, dataflow states, diagnostics, and call-site facts. Workers
//! claim bodies from a shared counter, capture diagnostics locally, and store
//! one result per body index. The caller replays the captures and merges the
//! call sites in body order, so worker count changes the schedule and never
//! the output.
//!
//! Cancellation is cooperative: a worker checks the flag before claiming each
//! body, stops claiming new work when it is set, and finishes the body it is
//! running. Every worker is joined before the pass returns.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use seal_const_eval::ConstProgram;
use seal_def::DefId;
use seal_diagnostics::DiagCtxt;
use seal_hash::FxHashMap;
use seal_hir::Hir;
use seal_index::Idx;
use seal_mir::{BodyId, Mir};
use seal_profiling::Profiler;
use seal_symbol::Interner;

use crate::CheckOptions;
use crate::aliasing::{BodyFacts, CallSites};
use crate::check::{self, Inputs};
use crate::effects::Effects;
use crate::sources::SourceTable;

/// The shared inputs every parallel pass reads.
#[derive(Clone, Copy)]
pub(crate) struct Shared<'a> {
    pub(crate) hir: &'a Hir,
    pub(crate) mir: &'a Mir,
    pub(crate) program: Option<&'a ConstProgram>,
    pub(crate) dcx: &'a DiagCtxt,
    pub(crate) interner: &'a Interner,
    pub(crate) effects: &'a Effects,
    pub(crate) sources: &'a SourceTable,
    pub(crate) profiler: &'a Profiler,
}

/// The shared state of one parallel pass.
struct Context<'a> {
    hir: &'a Hir,
    mir: &'a Mir,
    program: Option<&'a ConstProgram>,
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    effects: &'a Effects,
    sources: &'a SourceTable,
    profiler: &'a Profiler,
    cancel: Option<&'a AtomicBool>,
    next: AtomicUsize,
    cancelled: AtomicBool,
    facts: Mutex<FxHashMap<DefId, BodyFacts>>,
    calls: Mutex<CallSites>,
    diagnostics: Vec<OnceLock<Vec<seal_diagnostics::Diagnostic>>>,
}

impl Context<'_> {
    /// Claims and checks bodies until none are left or cancellation is requested.
    fn work(&self) {
        let capture = self.dcx.capture();
        let inputs = Inputs {
            hir: self.hir,
            program: self.program,
            effects: self.effects,
            sources: self.sources,
            dcx: capture.dcx(),
            interner: self.interner,
        };
        loop {
            if self.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                self.cancelled.store(true, Ordering::Relaxed);
                return;
            }
            let index = self.next.fetch_add(1, Ordering::Relaxed);
            if index >= self.diagnostics.len() {
                return;
            }
            let body = self.mir.bodies()[BodyId::from_usize(index)].as_ref();
            let mut calls = CallSites::default();
            let facts = check::check_body(body, &inputs, &mut calls, self.profiler);
            let diagnostics = capture.take();
            // Facts are keyed by owner and call sites merge with `and`, so both
            // can be merged as soon as a body finishes without changing the
            // result. Diagnostics stay per body for ordered replay.
            self.facts
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(body.owner, facts);
            self.calls
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .merge(&calls);
            let stored = self.diagnostics[index].set(diagnostics);
            assert!(stored.is_ok(), "each body index is claimed once");
        }
    }
}

/// Checks every body serially or in parallel and merges the results in order.
pub(crate) fn check_bodies(
    shared: &Shared<'_>,
    options: &CheckOptions,
) -> (FxHashMap<DefId, BodyFacts>, CallSites, bool) {
    let Shared {
        hir,
        mir,
        program,
        dcx,
        interner,
        effects,
        sources,
        profiler,
    } = *shared;
    let body_count = mir.bodies().len();
    if options.workers <= 1 || body_count <= 1 {
        let inputs = Inputs {
            hir,
            program,
            effects,
            sources,
            dcx,
            interner,
        };
        let mut calls = CallSites::default();
        let mut bodies = FxHashMap::default();
        for body in mir.bodies().iter() {
            if options
                .cancel
                .as_deref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
            {
                return (bodies, calls, true);
            }
            let facts = check::check_body(body, &inputs, &mut calls, profiler);
            bodies.insert(body.owner, facts);
        }
        return (bodies, calls, false);
    }

    let workers = options.workers.min(body_count);
    let context = Context {
        hir,
        mir,
        program,
        dcx,
        interner,
        effects,
        sources,
        profiler,
        cancel: options.cancel.as_deref(),
        next: AtomicUsize::new(0),
        cancelled: AtomicBool::new(false),
        facts: Mutex::new(FxHashMap::default()),
        calls: Mutex::new(CallSites::default()),
        diagnostics: (0..body_count).map(|_| OnceLock::new()).collect(),
    };
    std::thread::scope(|scope| {
        for worker in 1..workers {
            // If the operating system refuses a worker thread, the calling
            // thread and the workers already started still process every body.
            // Fewer workers only change speed, never the result.
            if std::thread::Builder::new()
                .name(format!("seal-borrowck-{worker}"))
                .spawn_scoped(scope, || context.work())
                .is_err()
            {
                break;
            }
        }
        context.work();
    });

    let Context {
        dcx,
        facts,
        calls,
        diagnostics,
        cancelled,
        ..
    } = context;
    let mut cancelled = cancelled.load(Ordering::Relaxed);
    for slot in diagnostics {
        match slot.into_inner() {
            Some(diagnostics) => dcx.replay(&diagnostics),
            None => cancelled = true,
        }
    }
    let facts = facts
        .into_inner()
        .unwrap_or_else(|error| error.into_inner());
    let calls = calls
        .into_inner()
        .unwrap_or_else(|error| error.into_inner());
    (facts, calls, cancelled)
}
