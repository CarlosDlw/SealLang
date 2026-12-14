//! Running invocations away from the lowering pass.
//!
//! A run needs three things the lowering pass would not lend: a program it can
//! read, its own diagnostic context, and no borrow of the front end. The engine
//! takes them as a [`seal_vm::Env`], a `DiagCtxt`, and a [`Plan`], so a job is
//! plain owned data and a worker is one function call.
//!
//! A job carries everything its run reads, computed on the live thread before
//! the body starts: the invocing package's policy, its build facts, the standard
//! library's binding surface, the signature the call keeps, and a snapshot of
//! the program. Nothing on the worker reaches the front end, the query database,
//! or any value another worker owns, which is why two runs of the same job
//! produce the same tokens whether they run on one thread or on eight.
//!
//! The pool is a scheduler, not a cache: it decides which thread runs which job
//! and nothing else. Accounting — budgets, chains, the query entry, the
//! diagnostics — stays on the live thread, so a pooled run is the same run.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use seal_ast::TokenTree;
use seal_attributes::Signature;
use seal_def::{DefId, ModuleId};
use seal_hir::{AttributeInvocation, DeriveInvocation, Expansion, InvocationPosition};
use seal_lexer::Token;
use seal_span::Span;
use seal_supermacro::{BudgetLimits, BuildFacts, ChainBudget, MacroDef};
use seal_symbol::SyntaxContextId;
use seal_vm::Snapshot;

use crate::context::EngineContext;
use crate::engine::{self, Invocation, Plan};
use crate::input::Surface;
use crate::policy::MacroPolicy;
use crate::query_cache::{self, Cached};
use crate::timings::MacroTimings;

/// One invocation, owned by whichever thread runs it.
///
/// Every field is data: no reference to the front end, no query handle, and no
/// `Rc`. The snapshot is the program the run may read, and the policy is a copy
/// that records the inputs the run declares.
pub struct Job {
    /// The definition the run executes.
    pub definition: MacroDef,
    /// The invoking package's policy.
    pub policy: MacroPolicy,
    /// The invoking package's build facts.
    pub build: BuildFacts,
    /// The standard library's binding surface.
    pub surface: Option<Surface>,
    /// The signature the definition's declaration makes the call keep.
    pub signature: Option<Signature>,
    /// The definition being invoked.
    pub owner: DefId,
    /// Where the call was written.
    pub position: InvocationPosition,
    /// The call's span.
    pub call_span: Span,
    /// The span a chain path note points at.
    pub call_path: Span,
    /// The module the call was written in.
    pub module: ModuleId,
    /// The context the invocation's own tokens carry.
    pub ctx: SyntaxContextId,
    /// The tokens written between the delimiters.
    pub arguments: Vec<Token>,
    /// Those tokens as one tree.
    pub tree: Vec<TokenTree>,
    /// The annotated item's tokens, for the attribute and derive forms.
    pub target: Vec<Token>,
    /// The span the arguments were written at.
    pub arguments_span: Span,
    /// The attribute invocation, when the call is one.
    pub attribute: Option<AttributeInvocation>,
    /// The derive invocation, when the call is one.
    pub derive: Option<DeriveInvocation>,

    /// The allowance the chain grants this invocation.
    pub limits: BudgetLimits,
    /// The build's cancellation flag.
    ///
    /// The chain observes it at every step and host call, so a build that is
    /// abandoned stops a pooled run the same way it stops an inline one.
    pub cancellation: Arc<AtomicBool>,
    /// The tokens of every file this build has already lexed.
    ///
    /// A worker rebuilds the annotated item, and rebuilding it starts from the
    /// file's tokens. The table is shared by every worker, so the file is lexed
    /// once per build instead of once per invocation.
    pub lexed: Arc<crate::item_source::Lexed>,
}

/// The threads a pool may use.
///
/// A pool with one worker runs every job in call order on the calling thread,
/// which is the mode the parity test compares against.
#[derive(Clone, Copy, Debug)]
pub struct Pool {
    /// How many jobs may run at the same time.
    workers: usize,
}

impl Pool {
    /// Creates a pool of `workers` threads, at least one.
    pub const fn new(workers: usize) -> Self {
        Self {
            workers: if workers == 0 { 1 } else { workers },
        }
    }

    /// Creates a pool that runs every job on the calling thread.
    pub const fn serial() -> Self {
        Self::new(1)
    }

    /// Returns how many jobs the pool may run at the same time.
    pub const fn workers(&self) -> usize {
        self.workers
    }

    /// Runs every job and returns one outcome per job, in job order.
    ///
    /// The result of one job never depends on how many workers the pool has:
    /// each job reads its own data and the same frozen program, and the
    /// outcomes are placed by index, not by completion order.
    ///
    /// One snapshot serves every worker. It answers through a lock, so a worker
    /// holds it for one question, never for a run, and eight workers interleave
    /// instead of reading eight copies of the same tables (decision D58).
    pub fn run_all(
        &self,
        context: EngineContext<'_>,
        timings: &MacroTimings,
        snapshot: &Snapshot,
        jobs: &[Job],
    ) -> Vec<Outcome> {
        let started = timings.start();
        let slots: Vec<Mutex<Option<Outcome>>> = jobs.iter().map(|_| Mutex::new(None)).collect();
        let threads = self.workers.min(jobs.len()).max(1);
        if threads == 1 {
            for (index, job) in jobs.iter().enumerate() {
                let outcome = run_job(context, timings, job, snapshot);
                *slots[index]
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome);
            }
            timings.pool_batch(started);
            return slots
                .into_iter()
                .map(|slot| {
                    slot.into_inner()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .expect("every job ran and stored its outcome")
                })
                .collect();
        }
        std::thread::scope(|scope| {
            for worker in 0..threads {
                let outcomes = &slots;
                scope.spawn(move || {
                    for (index, job) in jobs.iter().enumerate().skip(worker).step_by(threads) {
                        let outcome = run_job(context, timings, job, snapshot);
                        *outcomes[index]
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome);
                    }
                });
            }
        });
        timings.pool_batch(started);
        slots
            .into_iter()
            .map(|slot| {
                slot.into_inner()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .expect("every job ran and stored its outcome")
            })
            .collect()
    }
}

/// What one pooled job left behind.
///
/// The item is part of the answer, not part of the question: a worker rebuilds
/// it from the source map, which walks every token of the annotated item and is
/// the most expensive part of applying an invocation. Rebuilding it on the live
/// thread instead would put that walk back in the serial drain.
pub struct Outcome {
    /// The expansion, or nothing when the item could not be rebuilt.
    ///
    /// A `None` means the source map no longer holds the file the invocation
    /// came from, which is an internal invariant; the live thread runs the job
    /// itself so the diagnostic it reports is the one the inline path reports.
    pub expansion: Option<Cached<Expansion>>,
    /// The item the run read, for the apply step.
    pub rebuilt: Option<Arc<crate::item_source::InvocationSource>>,
}

/// Runs one job on the current thread.
///
/// The run has no live pass: a definition that was scheduled here proved it
/// asks the front end nothing, so a provider would be dead weight — and a
/// kernel with no provider refuses the operation instead of answering from a
/// table nobody froze.
pub fn run_job(
    context: EngineContext<'_>,
    timings: &MacroTimings,
    job: &Job,
    snapshot: &Snapshot,
) -> Outcome {
    let mut budget = ChainBudget::new(job.limits);
    budget.observe_cancellation(Arc::clone(&job.cancellation));
    let budget = budget.shared();
    let spent = seal_hir::ExpansionCost {
        steps: 0,
        tokens: 0,
        host_calls: 0,
        expansions: 0,
    };
    // The item is rebuilt here, on the worker: the source map is shared safely,
    // and the result travels back so the live thread applies the expansion
    // against the same tokens. A batch that needed the item earlier hands its
    // own rebuild over, so the source is walked once. A call form has no item to
    // build, and that is not a failure.
    let rebuilt = if job.attribute.is_some() || job.derive.is_some() {
        let source = match job.attribute.clone() {
            Some(invocation) => crate::item_source::attribute(&context, invocation, &job.lexed),
            None => job.derive.clone().and_then(|invocation| {
                crate::item_source::derive(&context, invocation, &job.lexed)
            }),
        };
        let Some(source) = source else {
            return Outcome {
                expansion: None,
                rebuilt: None,
            };
        };
        Some(Arc::new(source))
    } else {
        None
    };
    let (expansion, diagnostics) = query_cache::with_diagnostics(context, |dcx| {
        let attribute = job.attribute.clone();
        let derive = job.derive.clone();
        let target = rebuilt.as_ref().map_or_else(
            || job.target.clone(),
            |item| seal_expand::flatten(&item.target),
        );
        let attribute_arguments = rebuilt
            .as_ref()
            .map(|item| item.arguments.clone())
            .unwrap_or_default();
        let attribute_argument_tokens = rebuilt
            .as_ref()
            .map(|item| seal_expand::flatten(&item.arguments))
            .unwrap_or_default();
        let plan = Plan {
            policy: &job.policy,
            build: job.build,
            surface: job.surface,
            signature: job.signature.clone(),
            owner: job.owner,
            position: job.position,
            call_span: job.call_span,
            call_path: job.call_path,
            module: job.module,
            ctx: job.ctx,
            chain: &[],
            arguments: &job.arguments,
            tree: &job.tree,
            target: &target,
            arguments_span: job.arguments_span,
            attribute,
            derive,
            attribute_arguments: &attribute_arguments,
            attribute_argument_tokens: &attribute_argument_tokens,
        };
        engine::run(
            context,
            dcx,
            snapshot,
            Invocation {
                definition: &job.definition,
                rebuilt: rebuilt.as_deref(),
                runtime: None,
                spent,
                timings,
            },
            &plan,
            None,
            &budget,
        )
    });
    Outcome {
        expansion: Some(Cached::new(expansion, diagnostics)),
        rebuilt,
    }
}
