//! The one place a supermacro invocation runs.
//!
//! The pass never calls the host itself. It describes each invocation as a
//! [`Job`] and hands the queue a batch; the drain runs the batch in call order
//! and returns one result per job. That gives the compiler a single point to
//! account for, order, and — in the parallel phase — group the work, instead of
//! the take-and-put dance around the host that every expansion site used to do.
//!
//! A job owns what the run reads and borrows what it must not copy: the flattened
//! argument tokens are built once, and the argument tree stays a reference into
//! the call's own syntax tree, which lives in an `Rc` the job does not own.
//!
//! The queue also holds the host. Draining moves the queue into a local so the
//! pass can lend itself to the job as the query surface: the host and the pass
//! are two owners, and the host never leaves the queue between invocations.

use std::rc::Rc;

use seal_ast::TokenTree;
use seal_def::DefId;
use seal_lexer::Token;
use seal_span::Span;
use seal_symbol::SyntaxContextId;

use crate::{
    Expansion, ExpansionRequest, Hir, InvocationPosition, MacroDefId, ModuleId, TypeQueries,
};

/// One invocation, as the front end described it.
///
/// The fields are the request's, minus the pass itself: a batch is built before
/// the pass is lent to the first job, so nothing in a job borrows the pass.
pub(super) struct Job<'a> {
    /// The attribute invocation this job expands, when it is one.
    pub(super) attribute: Option<crate::AttributeInvocation>,
    /// The target tokens of an attribute invocation.
    pub(super) target: Vec<Token>,
    /// The target tokens as a tree.
    pub(super) target_tree: Vec<TokenTree>,
    /// The attribute's argument tokens as a tree.
    pub(super) attribute_arguments: Vec<TokenTree>,
    /// The attribute's argument tokens, flattened.
    pub(super) attribute_argument_tokens: Vec<Token>,
    /// The derive invocation this job expands, when it is one.
    pub(super) derive: Option<crate::DeriveInvocation>,
    /// The handle of the definition being expanded.
    pub(super) id: MacroDefId,
    /// The declaration of the definition.
    pub(super) owner: DefId,
    /// The position the call occupies.
    pub(super) position: InvocationPosition,
    /// The argument tokens, flattened.
    pub(super) arguments: Vec<Token>,
    /// The argument tokens as a tree, borrowed from the call's syntax tree.
    pub(super) tree: &'a [TokenTree],
    /// Where the argument group starts.
    pub(super) arguments_span: Span,
    /// The source range of the whole call.
    pub(super) call_span: Span,
    /// The source range of the macro path.
    pub(super) call_path: Span,
    /// The module the call was written in.
    pub(super) module: ModuleId,
    /// The body whose statements are being lowered, when the call is in one.
    pub(super) caller_owner: Option<DefId>,
    /// The context of the call's name token.
    pub(super) caller_ctx: SyntaxContextId,
    /// The context the expansion's generated tokens carry.
    pub(super) ctx: SyntaxContextId,
    /// The definitions already expanding, outermost first.
    pub(super) chain: Vec<DefId>,
}

/// The queue every invocation goes through, and the host that runs it.
#[derive(Default)]
pub(super) struct ExpansionQueue<'a> {
    /// The host that compiles and runs definitions, once the header phase
    /// installs it.
    ///
    /// A pass without a host still resolves calls and records nothing: the job
    /// is refused with `None`, exactly as an expansion refused for another
    /// reason, and the call becomes an error expression.
    host: Option<&'a mut dyn crate::MacroHost>,
}

impl<'a> ExpansionQueue<'a> {
    /// Creates a queue for a pass that has no host yet.
    pub(super) const fn new() -> Self {
        Self { host: None }
    }

    /// Installs the host that runs the queue's jobs.
    ///
    /// The header phase calls this before any body is lowered, and a pass that
    /// never installs one expands nothing.
    pub(super) fn install(&mut self, host: &'a mut dyn crate::MacroHost) {
        self.host = Some(host);
    }

    /// Compiles one definition through the host.
    ///
    /// Returns `None` when the pass has no host, which is the same answer as a
    /// definition that could not be compiled: the caller lowers the body and
    /// records that no unit exists.
    pub(super) fn compile(
        &mut self,
        definition: crate::MacroDefinition<'_>,
    ) -> Option<crate::DefinitionOutcome> {
        self.host
            .as_mut()
            .map(|host| host.compile_definition(definition))
    }

    /// Runs every job in call order and returns one result per job.
    ///
    /// The order is the order the pass submitted the jobs in, so the records the
    /// caller pushes afterwards keep the call order of the source, and a job
    /// sees every declaration the jobs before it produced.
    pub(super) fn drain(
        &mut self,
        queries: &mut dyn TypeQueries,
        hir: Rc<Hir>,
        jobs: Vec<Job<'_>>,
    ) -> Vec<Option<Expansion>> {
        let mut results = Vec::with_capacity(jobs.len());
        let Some(host) = self.host.as_mut() else {
            results.resize_with(jobs.len(), || None);
            return results;
        };
        for job in jobs {
            let request = ExpansionRequest {
                attribute: job.attribute,
                target: job.target,
                target_tree: job.target_tree,
                attribute_arguments: job.attribute_arguments,
                attribute_argument_tokens: job.attribute_argument_tokens,
                derive: job.derive,
                id: job.id,
                owner: job.owner,
                hir: Rc::clone(&hir),
                queries,
                position: job.position,
                arguments: &job.arguments,
                tree: job.tree,
                arguments_span: job.arguments_span,
                call_span: job.call_span,
                call_path: job.call_path,
                module: job.module,
                caller_owner: job.caller_owner,
                caller_ctx: job.caller_ctx,
                ctx: job.ctx,
                chain: &job.chain,
            };
            results.push(host.expand(request));
        }
        results
    }
}

impl<'a> super::Lowering<'a> {
    /// Installs the host that runs queued invocations.
    ///
    /// The header phase installs it before the definitions and bodies are
    /// lowered, which is the first moment a supermacro call can run.
    pub(super) fn install_host(&mut self, host: &'a mut dyn crate::MacroHost) {
        self.queue.install(host);
    }

    /// Runs one batch of invocations and returns one result per job.
    ///
    /// The queue is moved to a local for the duration of the drain, because the
    /// pass lends itself to the batch as the query surface: the host and the
    /// pass are two owners, and neither can borrow the other's field. The host
    /// stays inside the queue across jobs, so a batch pays the move once.
    pub(super) fn run_jobs(&mut self, jobs: Vec<Job<'_>>) -> Vec<Option<Expansion>> {
        let mut queue = std::mem::take(&mut self.queue);
        let hir = Rc::clone(&self.hir);
        let results = queue.drain(self, hir, jobs);
        self.queue = queue;
        results
    }
}
