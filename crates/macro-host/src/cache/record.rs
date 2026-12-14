//! Rebuilding a record from a stored entry and a live invocation.
//!
//! An entry holds what a run produced. It cannot hold what names the session:
//! the definition, the module, the call spans, the chain, the context handle,
//! the argument fingerprints, the grants and the limits. Those are facts of the
//! invocation the caller is answering, so they are read from it — which is what
//! makes it impossible for one process's identifiers to reach another through
//! the cache.

use std::sync::Arc;

use seal_def::{DefId, ModuleId};
use seal_diagnostics::Diagnostic;
use seal_expansion::cache::Entry;
use seal_hash::Fingerprint;
use seal_hir::{InvocationPosition, SupermacroExpansion};
use seal_span::Span;
use seal_supermacro::{Form, Mode};
use seal_symbol::SyntaxContextId;

/// The facts of one live invocation that an entry cannot carry.
///
/// Everything here is a position in this session's tables or a property of the
/// declaration the caller already holds, so the store reads it from the call
/// instead of writing it down.
pub(crate) struct Invocation {
    /// The declaration that ran.
    pub(crate) owner: DefId,
    /// The form it was invoked through.
    pub(crate) form: Form,
    /// The grammar it declared.
    pub(crate) mode: Mode,
    /// Whether a run of the definition could leave the pass.
    pub(crate) parallel_safe: bool,
    /// The position the call occupied.
    pub(crate) position: InvocationPosition,
    /// The span of the whole call.
    pub(crate) call_span: Span,
    /// The span of the macro path.
    pub(crate) call_path: Span,
    /// The module the call was written in.
    pub(crate) module: ModuleId,
    /// How many expansions enclose the call.
    pub(crate) depth: u32,
    /// The chain the invocation belonged to.
    pub(crate) chain: u64,
    /// The context the invocation's own tokens carry.
    pub(crate) context: SyntaxContextId,
    /// The fingerprint of the caller's argument tokens.
    pub(crate) arguments: Fingerprint,
    /// The fingerprint of an attribute's target.
    pub(crate) target: Fingerprint,
    /// The capabilities the declaration grants, sorted by name.
    pub(crate) grants: Vec<&'static str>,
    /// The effective step limit of the invocation.
    pub(crate) step_limit: u64,
    /// The effective heap limit of the invocation, in bytes.
    pub(crate) heap_limit: u64,
}

/// Builds the record of an invocation that a stored entry answered.
///
/// The result is the record the run would have produced, field for field: the
/// tokens and their provenance, the cost, the reads, both fingerprints, the two
/// flags and the diagnostic count come from the entry, and every session-local
/// fact comes from `live`. The diagnostics travel beside the record, because a
/// hit replays them exactly as a run would have reported them.
pub(crate) fn expansion(entry: Entry, live: Invocation) -> (SupermacroExpansion, Vec<Diagnostic>) {
    let Entry {
        facts,
        tokens,
        provenance,
        diagnostics,
    } = entry;
    let expansion = SupermacroExpansion {
        definition: live.owner,
        form: seal_expansion::form_of(live.form),
        mode: seal_expansion::mode_of(live.mode),
        position: live.position,
        call_span: live.call_span,
        call_path: live.call_path,
        module: live.module,
        context: live.context,
        arguments: live.arguments,
        target: live.target,
        output: facts.output,
        query_fingerprint: facts.query,
        grants: live.grants,
        api: facts.api,
        step_limit: live.step_limit,
        heap_limit: live.heap_limit,
        reads: facts.reads,
        depth: live.depth,
        chain: live.chain,
        cost: facts.cost,
        diagnostics: facts.diagnostics,
        tokens: Arc::clone(&tokens),
        provenance: Arc::clone(&provenance),
        parallel_safe: live.parallel_safe,
        failed: facts.failed,
    };
    (expansion, diagnostics)
}
