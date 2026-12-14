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
    /// The attribute's argument trees.
    pub attribute_arguments: Vec<TokenTree>,
    /// The attribute's argument tokens, flattened.
    pub attribute_argument_tokens: Vec<Token>,
    /// The allowance the chain grants this invocation.
    pub limits: BudgetLimits,
    /// The build's cancellation flag.
    ///
    /// The chain observes it at every step and host call, so a build that is
    /// abandoned stops a pooled run the same way it stops an inline one.
    pub cancellation: Arc<AtomicBool>,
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
    /// each job reads its own data and its own snapshot, and the outcomes are
    /// placed by index, not by completion order.
    pub fn run_all(
        &self,
        context: EngineContext<'_>,
        timings: &MacroTimings,
        snapshot: impl Fn() -> Snapshot,
        jobs: &[Job],
    ) -> Vec<Cached<Expansion>> {
        let outcomes: Vec<Mutex<Option<Cached<Expansion>>>> =
            jobs.iter().map(|_| Mutex::new(None)).collect();
        let threads = self.workers.min(jobs.len()).max(1);
        if threads == 1 {
            let frozen = snapshot();
            for (index, job) in jobs.iter().enumerate() {
                let outcome = run_job(context, timings, job, &frozen);
                *outcomes[index]
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome);
            }
            return outcomes
                .into_iter()
                .map(|outcome| {
                    outcome
                        .into_inner()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .expect("every job ran and stored its outcome")
                })
                .collect();
        }
        // The snapshots are built on the calling thread, one per worker: a
        // snapshot copies the program's tables and is not shared between
        // threads, so each worker owns the copy it reads.
        let snapshots: Vec<Snapshot> = (0..threads).map(|_| snapshot()).collect();
        std::thread::scope(|scope| {
            for (worker, snapshot) in snapshots.into_iter().enumerate() {
                let outcomes = &outcomes;
                scope.spawn(move || {
                    for (index, job) in jobs.iter().enumerate().skip(worker).step_by(threads) {
                        let outcome = run_job(context, timings, job, &snapshot);
                        *outcomes[index]
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome);
                    }
                });
            }
        });
        outcomes
            .into_iter()
            .map(|outcome| {
                outcome
                    .into_inner()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .expect("every job ran and stored its outcome")
            })
            .collect()
    }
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
) -> Cached<Expansion> {
    let mut budget = ChainBudget::new(job.limits);
    budget.observe_cancellation(Arc::clone(&job.cancellation));
    let budget = budget.shared();
    let spent = seal_hir::ExpansionCost {
        steps: 0,
        tokens: 0,
        host_calls: 0,
        expansions: 0,
    };
    let (expansion, diagnostics) = query_cache::with_diagnostics(context, |dcx| {
        let attribute = job.attribute.clone();
        let derive = job.derive.clone();
        let rebuilt = match attribute.clone() {
            Some(invocation) => crate::item_source::attribute(&context, invocation),
            None => derive
                .clone()
                .and_then(|invocation| crate::item_source::derive(&context, invocation)),
        };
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
            target: &job.target,
            arguments_span: job.arguments_span,
            attribute,
            derive,
            attribute_arguments: &job.attribute_arguments,
            attribute_argument_tokens: &job.attribute_argument_tokens,
        };
        engine::run(
            context,
            dcx,
            snapshot,
            Invocation {
                definition: &job.definition,
                rebuilt: rebuilt.as_ref(),
                runtime: None,
                spent,
                timings,
            },
            &plan,
            None,
            &budget,
        )
    });
    Cached::new(expansion, diagnostics)
}
