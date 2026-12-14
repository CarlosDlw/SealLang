//! Running a drain's invocations away from the lowering pass.
//!
//! The queue hands a whole round to the host. Most rounds are one call, and a
//! call that may ask the front end a question must run on the thread that owns
//! the pass. What is left — the invocations whose definitions proved they ask
//! the pass nothing — can run on a worker against a frozen program, and a round
//! of two hundred derives is exactly that case.
//!
//! This module turns a front-end [`Job`] into a [`pool::Job`] and runs the
//! batch. It decides eligibility, and nothing else: the budget, the chain, the
//! query entry and the diagnostics stay with the live thread, so a pooled run
//! and an inline run finish through the same code.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use seal_hir::{Expansion, Hir, Job};
use seal_supermacro::{BudgetLimits, MacroDefId, MacroTable};
use seal_vm::Snapshot;

use crate::EngineContext;
use crate::macro_policy::MacroPolicy;
use crate::timings::MacroTimings;
use seal_expansion::pool::{self, Pool};
use seal_expansion::query_cache::Cached;

/// What a host knows when a drain's batch arrives.
pub(crate) struct Batch<'a> {
    /// The build's five borrowed facts.
    pub(crate) context: EngineContext<'a>,
    /// The tree the batch was lowered from.
    pub(crate) hir: &'a Hir,
    /// Every body the definition table holds.
    pub(crate) mir: &'a seal_mir::Mir,
    /// The definitions that compiled so far.
    pub(crate) table: &'a MacroTable,
    /// How many jobs may run at the same time.
    pub(crate) pool: Pool,
    /// The build's macro measurement sink.
    pub(crate) timings: &'a MacroTimings,
    /// The build's cancellation flag.
    pub(crate) cancellation: Arc<AtomicBool>,
    /// A test's replacement for the effective chain limits.
    pub(crate) limits_override: Option<BudgetLimits>,
}

impl Batch<'_> {
    /// Returns the pooled job for `job`, or `None` when it must run inline.
    ///
    /// A job is eligible when its definition asked the front end nothing, when
    /// it is not already inside another macro's run, and when the invoking
    /// package denies none of its capabilities. Each of those answers is the
    /// live thread's: they are what a worker could not compute, and what the
    /// inline path would report.
    pub(crate) fn prepare(&self, job: &Job<'_>) -> Option<pool::Job> {
        if !job.chain.is_empty() {
            return None;
        }
        let definition = self.table.get(MacroDefId::new(job.id.index()))?;
        if !definition.parallel_safe {
            return None;
        }
        let policy = MacroPolicy::for_call(
            &self.context,
            self.hir,
            self.context.interner(),
            job.call_span,
            job.owner,
        );
        if policy.denial(&definition.capabilities).is_some() {
            return None;
        }
        // An attribute or a derive receives its item as tokens the driver built
        // from the source map. The worker cannot lex, so the rebuilt item is
        // prepared here; a form that cannot be rebuilt runs inline and reports
        // there.
        let rebuilt = match job.attribute.clone() {
            Some(invocation) => Some(crate::attribute_source::attribute(
                &self.context,
                invocation,
            )?),
            None => match job.derive.clone() {
                Some(invocation) => {
                    Some(crate::attribute_source::derive(&self.context, invocation)?)
                }
                None => None,
            },
        };
        let limits = self
            .limits_override
            .unwrap_or_else(|| policy.limits_for(&definition.limits));
        Some(pool::Job {
            definition: definition.clone(),
            policy,
            build: crate::expansion::build_facts(self.hir, job.module),
            surface: crate::macro_input::surface(self.hir, self.context.interner()),
            signature: self
                .hir
                .supermacro_spec(job.owner)
                .and_then(|spec| spec.signature.clone()),
            owner: job.owner,
            position: job.position,
            call_span: job.call_span,
            call_path: job.call_path,
            module: job.module,
            ctx: job.ctx,
            arguments: job.arguments.clone(),
            tree: job.tree.to_vec(),
            target: rebuilt
                .as_ref()
                .map_or_else(|| job.target.clone(), |item| flatten(&item.target)),
            arguments_span: job.arguments_span,
            attribute: job.attribute.clone(),
            derive: job.derive.clone(),
            attribute_arguments: rebuilt.as_ref().map_or_else(
                || job.attribute_arguments.clone(),
                |item| item.arguments.clone(),
            ),
            attribute_argument_tokens: rebuilt.as_ref().map_or_else(
                || job.attribute_argument_tokens.clone(),
                |item| flatten(&item.arguments),
            ),
            limits,
            cancellation: Arc::clone(&self.cancellation),
        })
    }

    /// Runs every pooled job and returns one outcome per job, in order.
    ///
    /// The batch freezes the program once and hands the same frozen program to
    /// every worker: a snapshot answers through a lock, so the copy is made once
    /// per batch instead of once per worker.
    pub(crate) fn run(&self, jobs: &[pool::Job]) -> Vec<Cached<Expansion>> {
        let interner = Arc::clone(self.context.interner());
        let snapshot = Snapshot::new(self.hir, self.mir, interner);
        self.pool
            .run_all(self.context, self.timings, &snapshot, jobs)
    }
}

/// Flattens a token tree into one list, keeping every token's span and context.
fn flatten(tree: &[seal_ast::TokenTree]) -> Vec<seal_lexer::Token> {
    seal_expand::flatten(tree)
}
