//! The host kernel: one invocation's tables and the operations over them.
//!
//! The kernel is the only code that reads a handle, and it reads one only after
//! checking the operation, the arity, the argument kinds, and the capability.
//! That order matters: an unknown operation never reaches a table, and a denied
//! capability never reaches a handler, so the authority a macro was granted is
//! the authority its call can use.
//!
//! Everything here is deterministic. The tables are dense vectors, handles are
//! packs of `(kind, index, generation)`, and no operation reads a clock, an
//! address, or a hash order.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use seal_diagnostics::{DiagCtxt, SilentEmitter};
use seal_expand::print_tokens;
use seal_hash::{Fingerprint, StableHasher, stable_hash_of};
use seal_lexer::{NumericBase, NumericSuffix, Token, TokenKind, Trivia, TriviaKind};
use seal_parser::FragmentKind;
use seal_span::{FileId, FileName, SourceMap, Span};
use seal_symbol::{Interner, SyntaxContextId};
use seal_syntax::{NodeId, NodeKind, Tree};

use crate::builder::BuilderState;
use crate::capability::Grants;
use crate::cursor::CursorState;
use crate::def::Form;
use crate::diagnostic::{Applicability, DiagnosticState, Severity};
use crate::error::HostError;
use crate::expand::{ExpandFailure, Expansions, MacroFacts, ResolveOutcome};
use crate::handle::{Handle, HandleKind, HandleTable};
use crate::op::{ArgKind, OpSpec, OpTable};
use crate::origin::Origin;
use crate::queries::{ConfigValue, ConstValue, Queries, QueryOutcome};
use crate::scope::ScopeOps;
use crate::stream::{MAX_STREAM_DEPTH, Shape, StreamBody, StreamNode};
use crate::token::{Delimiter, GROUP_TAG, TokenBody, TokenSlot};
use crate::value::HostValue;
use crate::{BudgetRemaining, TargetFacts};

/// One syntax node handle: a shared tree and the node inside it.
#[derive(Clone, Debug)]
struct SyntaxState {
    tree: Arc<Tree>,
    node: NodeId,
}

/// One syntax context handle: the context and the session that interned it.
#[derive(Clone, Copy, Debug)]
struct ContextState {
    session: u32,
    context: SyntaxContextId,
}

/// The deepest group nesting the printer follows.
///
/// The bound is the design's: a macro may build nested groups, but the printer
/// recurses once per level, so the limit is what keeps a stream a macro produced
/// from exhausting the compiler's stack during a diagnostic.
pub const MAX_GROUP_DEPTH: u32 = 128;

/// What one kernel did, for the expansion record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KernelStats {
    /// Host calls dispatched.
    pub calls: u64,
    /// Streams created.
    pub streams: u64,
    /// Tokens created.
    pub tokens: u64,
    /// Spans created.
    pub spans: u64,
    /// Operations refused because the invocation lacked their capability.
    pub denied: u64,
    /// Diagnostics the invocation built.
    pub diagnostics: u64,
    /// Stream lists created.
    pub lists: u64,
    /// Fragment parses charged to the invocation.
    pub parses: u64,
    /// Syntax trees built.
    pub trees: u64,
    /// Type questions answered.
    pub queries: u64,
    /// A fingerprint of the question names and answers, in call order.
    ///
    /// Two invocations that ask the same questions and receive the same
    /// answers have the same value, whatever handles they happened to receive.
    pub query_fingerprint: Fingerprint,
}

/// The kind of a query answer that carries a resolved type.
const QUERY_TYPE: u64 = 0;
/// The kind of a query answer that carries a layout.
const QUERY_LAYOUT: u64 = 1;
/// The kind of a query answer that carries one definition.
///
/// Success kinds use the high range so the error kinds stay contiguous: `2`
/// through `8` are refusals, and a macro that branches on `kind` can read the
/// number without a shared table.
const QUERY_DEF: u64 = 16;
/// The kind of a query answer that carries a list of definitions.
const QUERY_DEF_LIST: u64 = 17;
/// The kind of a query answer that carries a yes or no.
const QUERY_BOOL: u64 = 18;
/// The kind of a query answer that carries one source span.
const QUERY_SPAN: u64 = 19;
/// The kind of a query answer that carries a constant value.
const QUERY_CONST: u64 = 20;
/// The kind of a query answer that carries a configuration value.
const QUERY_CONFIG: u64 = 21;
/// The kind of a query answer that carries text.
const QUERY_TEXT: u64 = 22;

/// One type the front end resolved, with where it was written.
///
/// The context is the one the view's first token carries, so the tokens a
/// spliced type produces resolve where the annotation would. The span is the
/// view's, so a diagnostic about the type points at the call.
#[derive(Clone, Copy, Debug)]
struct TypeState {
    ty: u64,
    ctx: SyntaxContextId,
    span: Span,
}

/// One definition a query answered.
///
/// The word is the front end's definition index; the kernel never inspects it.
/// The context and span are the call's, so an answer that needs a location is
/// reported at the invocation rather than at a missing one.
#[derive(Clone, Copy, Debug)]
struct DefState {
    def: u64,
    ctx: SyntaxContextId,
    span: Span,
}

/// One answer to a type question.
///
/// `value` and `extra` mean what `kind` says: a type handle for [`QUERY_TYPE`],
/// the size and alignment for [`QUERY_LAYOUT`]. A refusal keeps its stable kind
/// and the front end's message; nothing is guessed when a question has no
/// answer.
#[derive(Clone, Debug)]
struct QueryState {
    kind: u64,
    value: u64,
    extra: u64,
    message: String,
    span: Span,
}

/// The helper attributes one derive group claimed on a target.
///
/// A group is three positions: the target itself, one list per field, and one
/// per variant. The lists are handles so a macro reads them through the same
/// checked boundary as every other object.
#[derive(Clone, Debug)]
struct HelperGroupState {
    item: Handle,
    fields: Vec<Handle>,
    variants: Vec<Handle>,
}

/// One helper attribute, as the compiler read it from the target.
#[derive(Clone, Copy, Debug)]
struct HelperAttributeState {
    path: Handle,
    arguments: Handle,
    span: Handle,
}

/// One helper attribute the driver read from the target's source.
///
/// The tokens are the caller's: the path as written and the argument group's
/// content. The compiler turns them into handles before the macro runs.
pub struct HelperAttribute {
    /// The attribute's path tokens.
    pub path: Vec<seal_ast::TokenTree>,
    /// The argument group's content, without the parentheses.
    pub arguments: Vec<seal_ast::TokenTree>,
    /// The span from `@` through the end of the attribute.
    pub span: Span,
}

/// The answer to one programmatic expansion.
///
/// One state carries every outcome so the boundary has a single handle kind:
/// the macro reads which variant it got, and only the fields of that variant
/// are set.
#[derive(Clone, Debug)]
struct ExpandOutcomeState {
    kind: u64,
    /// The callee, for a successful run.
    reference: Option<Handle>,
    /// The tokens the callee produced, for a successful run.
    tokens: Option<Handle>,
    /// The callee's form, for a form mismatch.
    form: Option<Form>,
    /// The refusal or failure message.
    message: String,
    /// The diagnostics the callee reported, for a failed run.
    diagnostics: Option<Handle>,
}

/// The helpers one derive group claimed, by position.
pub struct HelperGroup {
    /// Helpers written on the target itself.
    pub item: Vec<HelperAttribute>,
    /// Helpers written on each field, in declaration order.
    pub fields: Vec<Vec<HelperAttribute>>,
    /// Helpers written on each variant, in declaration order.
    pub variants: Vec<Vec<HelperAttribute>>,
}

/// The host side of one invocation.
pub struct Kernel<'a> {
    streams: HandleTable<StreamNode>,
    /// The tokens one invocation created.
    ///
    /// A slot holds the token and its origin together, so creating a token is
    /// one write: the origin used to be a second insertion into a side map.
    tokens: HandleTable<TokenSlot>,
    spans: HandleTable<Span>,
    cursors: HandleTable<CursorState>,
    /// The syntax nodes a macro holds, each with the tree it belongs to.
    ///
    /// A node handle names a tree and a node; the tree is shared by every
    /// handle it produced, so a parent, a child, and the root do not copy it.
    syntaxes: HandleTable<SyntaxState>,
    /// The syntax lists a macro built, in creation order.
    syntax_lists: HandleTable<Vec<SyntaxState>>,
    /// The declaration builders a macro is filling in.
    builders: HandleTable<BuilderState>,
    /// The types the front end resolved for this invocation.
    types: HandleTable<TypeState>,
    /// The answers to the type questions this invocation asked.
    queries: HandleTable<QueryState>,
    /// The definitions those answers named.
    ///
    /// A definition travels as its own handle so a macro can hold it, pass it
    /// back to a member query, and not confuse it with a type or a raw number.
    defs: HandleTable<DefState>,
    /// Definition lists those answers produced, in declaration order.
    ///
    /// Each element is a live `Def` handle from `defs`, so a list and its
    /// elements are released together.
    def_lists: HandleTable<Vec<Handle>>,
    /// The constant values those answers carried.
    ///
    /// A value is its own table because it has no front-end identity: a macro
    /// can read it, but it cannot use it where a type or a definition belongs.
    consts: HandleTable<ConstValue>,
    /// The configuration values those answers carried.
    configs: HandleTable<ConfigValue>,
    /// The helper groups a derive input carries.
    helper_groups: HandleTable<HelperGroupState>,
    /// One position's helper attributes.
    helper_lists: HandleTable<Vec<Handle>>,
    /// One helper attribute the group claimed.
    helper_attributes: HandleTable<HelperAttributeState>,
    /// The macros programmatic expansions resolved.
    macro_refs: HandleTable<u64>,
    /// The facts of those macros.
    macro_infos: HandleTable<MacroFacts>,
    /// The answers to programmatic expansions.
    expand_outcomes: HandleTable<ExpandOutcomeState>,
    /// The diagnostics one callee reported.
    diagnostic_lists: HandleTable<Vec<Handle>>,
    /// The syntax contexts a macro built or received.
    contexts: HandleTable<ContextState>,
    /// The stream lists a macro built, in creation order.
    ///
    /// `quote!` repetition needs a growable collection of streams, and a macro
    /// body cannot run the standard library's generic `Vec` methods: a unit
    /// carries concrete bodies only. The list lives here instead, as a handle,
    /// so pushing and reading are kernel calls with no generic code in the unit.
    lists: HandleTable<Vec<Handle>>,
    /// The diagnostics a macro built, in creation order.
    ///
    /// They live here for the same reason streams and spans do: a diagnostic has
    /// a variable number of parts, and a const value cannot carry a list. The
    /// driver reads one entry through the outcome or through the emitted list.
    reported: HandleTable<DiagnosticState>,
    /// The diagnostics the macro asked the compiler to report without failing.
    emitted: Vec<Handle>,
    /// The tokens read out of a respanned stream, keyed by token and span.
    ///
    /// Respanning is a property of a stream: nothing is copied until a token is
    /// read by itself, and then the copy is cached here so a second read of the
    /// same token at the same span answers with the same handle.
    respans: HashMap<(Handle, Span), Handle>,
    /// The comments the lexer found in each file a macro asked about.
    ///
    /// Comments are not tokens, so the only way a cursor can report one is to
    /// read the file's trivia. The lexer runs once per file per invocation and
    /// the list is filtered by span, which keeps a parser that asks about every
    /// token linear instead of re-lexing the file each time.
    comments: HashMap<FileId, Arc<Vec<Trivia>>>,
    capabilities: Grants,
    /// The target facts this invocation may read.
    target: TargetFacts,
    /// The chain budget left when the module was built.
    remaining: BudgetRemaining,
    /// The declared inputs this run read, shared with the invocation's policy.
    reads: Option<Arc<Mutex<BTreeSet<String>>>>,
    /// The context every token a `quote!` literal produces carries.
    ///
    /// The front end allocates one fresh context over the definition's site per
    /// invocation and passes it here. A quoted token takes it, so a name the
    /// template writes resolves at the macro and stays invisible to the caller;
    /// a token the caller spliced keeps the context it arrived with.
    quote_context: Option<SyntaxContextId>,
    /// The span of the whole invocation, name through closing delimiter.
    ///
    /// A macro that reports at the caller's line stamps the tokens it reports
    /// with this span; the host call span a template writes is not the same
    /// thing, so the two cannot be confused.
    call_span: Option<Span>,
    source_map: Arc<SourceMap>,
    interner: &'a Interner,
    /// The front end behind the type questions.
    ///
    /// It is absent in a kernel built without one, and every type operation
    /// refuses instead of inventing an empty answer. The reference is borrowed
    /// rather than boxed: installing a provider costs nothing, which is what
    /// lets a worker hold one kernel and lend it to each invocation.
    provider: Option<&'a mut dyn Queries>,
    /// The compiler behind programmatic expansion.
    ///
    /// It is absent in a kernel built outside an invocation, and every
    /// expansion operation refuses instead of resolving nothing.
    expansions: Option<&'a mut dyn Expansions>,
    /// The compiler behind context operations.
    ///
    /// It is absent in a kernel built outside an invocation, and every context
    /// operation refuses instead of inventing a context.
    scopes: Option<&'a mut dyn ScopeOps>,
    diagnostics: DiagCtxt,
    stats: KernelStats,
    synthetic: u32,
}

impl<'a> Kernel<'a> {
    /// Creates a kernel over one session's source map and interner.
    ///
    /// The interner is the session's, not a copy: a token's identifier resolves
    /// to the same text the session interned, which is what makes printing a
    /// captured token reproduce the macro's own spelling.
    pub fn new(source_map: Arc<SourceMap>, interner: &'a Interner, grants: Grants) -> Self {
        let diagnostics = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::clone(&source_map));
        Self {
            streams: HandleTable::new(HandleKind::Stream),
            tokens: HandleTable::new(HandleKind::Token),
            spans: HandleTable::new(HandleKind::Span),
            cursors: HandleTable::new(HandleKind::Cursor),
            lists: HandleTable::new(HandleKind::StreamList),
            syntaxes: HandleTable::new(HandleKind::Syntax),
            syntax_lists: HandleTable::new(HandleKind::SyntaxList),
            builders: HandleTable::new(HandleKind::Builder),
            types: HandleTable::new(HandleKind::Type),
            queries: HandleTable::new(HandleKind::Query),
            defs: HandleTable::new(HandleKind::Def),
            def_lists: HandleTable::new(HandleKind::DefList),
            consts: HandleTable::new(HandleKind::Const),
            configs: HandleTable::new(HandleKind::Config),
            helper_groups: HandleTable::new(HandleKind::HelperGroup),
            helper_lists: HandleTable::new(HandleKind::HelperList),
            helper_attributes: HandleTable::new(HandleKind::HelperAttribute),
            macro_refs: HandleTable::new(HandleKind::MacroRef),
            macro_infos: HandleTable::new(HandleKind::MacroInfo),
            expand_outcomes: HandleTable::new(HandleKind::ExpandOutcome),
            diagnostic_lists: HandleTable::new(HandleKind::DiagnosticList),
            contexts: HandleTable::new(HandleKind::Context),
            reported: HandleTable::new(HandleKind::Diagnostic),
            emitted: Vec::new(),
            respans: HashMap::new(),
            comments: HashMap::new(),
            capabilities: grants,
            target: TargetFacts::default(),
            remaining: BudgetRemaining::default(),
            reads: None,
            quote_context: None,
            call_span: None,
            source_map,
            interner,
            provider: None,
            expansions: None,
            scopes: None,
            diagnostics,
            stats: KernelStats::default(),
            synthetic: 0,
        }
    }

    /// Returns the capabilities this invocation holds.
    pub fn capabilities(&self) -> Grants {
        self.capabilities
    }

    /// Sets the target facts a macro may read.
    pub fn with_target(mut self, target: TargetFacts) -> Self {
        self.target = target;
        self
    }

    /// Sets the remaining chain budget a macro may read.
    pub fn with_budget(mut self, remaining: BudgetRemaining) -> Self {
        self.remaining = remaining;
        self
    }

    /// Sets the shared read set the invocation records into.
    pub fn with_reads(mut self, reads: Arc<Mutex<BTreeSet<String>>>) -> Self {
        self.reads = Some(reads);
        self
    }

    /// Records one declared input the macro read.
    fn record_read(&self, descriptor: &str) {
        if let Some(reads) = &self.reads {
            reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(descriptor.to_owned());
        }
    }

    /// Sets the context a `quote!` literal's tokens carry.
    ///
    /// The front end allocates it per invocation, so it is set once, before the
    /// macro runs. A kernel without one refuses `token.quote` instead of
    /// inventing a context, because source-context tokens would capture the
    /// caller's names.
    pub fn with_quote_context(mut self, ctx: SyntaxContextId) -> Self {
        self.quote_context = Some(ctx);
        self
    }

    /// Sets the span of the whole invocation.
    pub fn with_call_span(mut self, span: Span) -> Self {
        self.call_span = Some(span);
        self
    }

    /// Sets the front end that answers type questions.
    ///
    /// The driver installs one per invocation, over the pass lowering the call,
    /// so a query resolves at the call's own site. A kernel without a provider
    /// still runs: only the type operations refuse.
    pub fn with_queries(mut self, provider: &'a mut dyn Queries) -> Self {
        self.provider = Some(provider);
        self
    }

    /// Sets the compiler that answers programmatic expansion.
    ///
    /// The driver installs one per invocation over the same runtime the
    /// enclosing macro runs with, so a nested run shares the chain budget and
    /// the cycle stack.
    pub fn with_expansions(mut self, expansions: &'a mut dyn Expansions) -> Self {
        self.expansions = Some(expansions);
        self
    }

    /// Sets the compiler that answers context operations.
    ///
    /// The driver installs one per invocation over the live hygiene table, so a
    /// fresh context, a join, and a strip all use the table the resolver reads.
    /// A kernel without one refuses every context operation.
    pub fn with_scopes(mut self, scopes: &'a mut dyn ScopeOps) -> Self {
        self.scopes = Some(scopes);
        self
    }

    /// Returns what this kernel did.
    pub fn stats(&self) -> KernelStats {
        self.stats
    }

    /// Ends the invocation and releases every object it owned.
    ///
    /// A handle the macro kept resolves as stale afterwards, which is what
    /// `E2327` reports, and the next invocation starts from empty tables.
    pub fn finish(&mut self) {
        self.reset();
    }

    /// Empties every table and drops what the run cached, keeping the memory.
    ///
    /// This is what lets one kernel serve successive invocations: the tables
    /// keep the slots they allocated, so the run after a warm-up inserts into
    /// existing capacity instead of asking the allocator again. Clearing every
    /// table is also what makes a stale handle report as stale — a table left
    /// untouched would let the next invocation resolve a handle this one owned
    /// and read another macro's tokens.
    ///
    /// The compiler the kernel was built over, and the front end that answers
    /// for it, survive: they belong to the session, not to the invocation.
    pub fn reset(&mut self) {
        self.streams.clear();
        self.tokens.clear();
        self.spans.clear();
        self.cursors.clear();
        self.syntaxes.clear();
        self.syntax_lists.clear();
        self.builders.clear();
        self.types.clear();
        self.queries.clear();
        self.defs.clear();
        self.def_lists.clear();
        self.consts.clear();
        self.configs.clear();
        self.helper_groups.clear();
        self.helper_lists.clear();
        self.helper_attributes.clear();
        self.macro_refs.clear();
        self.macro_infos.clear();
        self.expand_outcomes.clear();
        self.diagnostic_lists.clear();
        self.contexts.clear();
        self.lists.clear();
        self.reported.clear();
        self.emitted.clear();
        self.respans.clear();
        self.comments.clear();
        self.synthetic = 0;
    }

    /// Returns how many streams, tokens, and spans are still live.
    pub fn live(&self) -> (usize, usize, usize) {
        (self.streams.len(), self.tokens.len(), self.spans.len())
    }

    /// Adds a stream the compiler produced, such as an invocation's tokens.
    ///
    /// Each token is a caller token, so its origin is its own span. A token a
    /// macro generated goes through [`Self::push_generated_stream`], which
    /// records the macro-body site instead.
    pub fn push_stream(&mut self, tokens: Vec<TokenBody>) -> HostValue {
        self.push_stream_with(tokens, |body| Origin::Source(body.span()))
    }

    /// Adds a stream the compiler built from a token tree, starting at `boundary`.
    ///
    /// This is the invocation's form: the tree is the call's argument group and
    /// `boundary` is that group's opening delimiter, so the comments between `(`
    /// and the first token are readable as the call's leading trivia.
    pub fn push_tree_at(&mut self, tokens: &[seal_ast::TokenTree], boundary: Span) -> HostValue {
        let handle = self.push_tree_stream(tokens, Some(boundary));
        HostValue::Usize(handle.to_word())
    }

    /// Adds a stream the invocation generated at `site`.
    fn push_generated_stream(&mut self, tokens: Vec<TokenBody>, site: Span) -> HostValue {
        HostValue::Usize(self.push_generated_handle(tokens, site).to_word())
    }

    /// Adds a stream the invocation generated at `site` and returns its handle.
    ///
    /// The handle is what a group needs: a group token names its content by
    /// handle, and a macro that rebuilds one — respanning, for instance — passes
    /// the handle rather than the value the surfaces use.
    fn push_generated_handle(&mut self, tokens: Vec<TokenBody>, site: Span) -> Handle {
        let boundary = match tokens.first() {
            Some(body) => self.empty_at(body.span()),
            None => Span::default(),
        };
        let handles: Vec<Handle> = tokens
            .into_iter()
            .map(|body| {
                let origin = Origin::Expanded {
                    site,
                    span: body.span(),
                };
                self.insert_token(body, origin)
            })
            .collect();
        self.push_node(StreamNode::leaf(handles, boundary))
    }

    /// Inserts one token handle and records the origin it was created with.
    ///
    /// Every token handle carries an origin: [`Self::flat_handles`] reads it to
    /// tell a caller's token from a template's, and a handle without one is a
    /// kernel invariant violation that surfaces as a refused expansion. Creating
    /// tokens here is what keeps that invariant true by construction, so a new
    /// operation cannot introduce a token the splicer has no answer for.
    pub(crate) fn insert_token(&mut self, body: TokenBody, origin: Origin) -> Handle {
        self.stats.tokens += 1;
        self.tokens.insert(TokenSlot::new(body, origin))
    }

    /// Inserts a stream node and returns its handle.
    fn push_node(&mut self, node: StreamNode) -> Handle {
        self.stats.streams += 1;
        self.streams.insert(node)
    }

    /// Inserts the tokens and records the origin each one gets.
    fn push_stream_with(
        &mut self,
        tokens: Vec<TokenBody>,
        origin: impl Fn(&TokenBody) -> Origin,
    ) -> HostValue {
        let boundary = match tokens.first() {
            Some(body) => self.empty_at(body.span()),
            None => Span::default(),
        };
        let handles: Vec<Handle> = tokens
            .into_iter()
            .map(|body| {
                let origin = origin(&body);
                self.insert_token(body, origin)
            })
            .collect();
        HostValue::Usize(
            self.push_node(StreamNode::leaf(handles, boundary))
                .to_word(),
        )
    }

    /// Adds a stream the compiler built from a token tree.
    ///
    /// The tree keeps the delimiters the caller wrote: a group is one token
    /// whose content is its own stream, which is what `cursor.delimited`
    /// descends into. [`Self::push_stream`] is the flat form, for tokens that
    /// carry no structure.
    pub fn push_tree(&mut self, tokens: &[seal_ast::TokenTree]) -> HostValue {
        let handle = self.push_tree_stream(tokens, None);
        HostValue::Usize(handle.to_word())
    }

    /// Adds one parsed item and returns its syntax handle.
    ///
    /// The attribute input's target arrives as source token trees, not as a
    /// stream the macro opened: the compiler already knows the item's extent, so
    /// it parses the tree once and hands the macro the same node a view reads.
    pub fn push_decl(&mut self, tokens: &[seal_ast::TokenTree], span: Span) -> Option<HostValue> {
        let stream = self.push_tree_at(tokens, span);
        self.parse_syntax("attribute.target", FragmentKind::Item, &stream, false)
            .ok()
    }

    /// Adds one derive group's helpers and returns the handle for the input.
    ///
    /// Every attribute becomes a path stream, an argument stream, and a span;
    /// the group holds one list per position, so asking for a member is one
    /// lookup instead of a scan of the target's attributes.
    pub fn push_helpers(&mut self, group: &HelperGroup) -> Option<HostValue> {
        let item = self.push_helper_list(&group.item)?;
        let mut fields = Vec::with_capacity(group.fields.len());
        for attributes in &group.fields {
            fields.push(self.push_helper_list(attributes)?);
        }
        let mut variants = Vec::with_capacity(group.variants.len());
        for attributes in &group.variants {
            variants.push(self.push_helper_list(attributes)?);
        }
        Some(HostValue::Usize(
            self.helper_groups
                .insert(HelperGroupState {
                    item,
                    fields,
                    variants,
                })
                .to_word(),
        ))
    }

    /// Adds one position's helper attributes and returns the list handle.
    fn push_helper_list(&mut self, attributes: &[HelperAttribute]) -> Option<Handle> {
        let mut handles = Vec::with_capacity(attributes.len());
        for attribute in attributes {
            let path = Handle::from_word(self.push_tree(&attribute.path).as_usize()?)?;
            let arguments = Handle::from_word(self.push_tree(&attribute.arguments).as_usize()?)?;
            let span = Handle::from_word(self.push_span(attribute.span).as_usize()?)?;
            handles.push(self.helper_attributes.insert(HelperAttributeState {
                path,
                arguments,
                span,
            }));
        }
        Some(self.helper_lists.insert(handles))
    }

    /// Adds one tree as a stream and returns the stream's handle.
    ///
    /// `boundary` is the stream's own beginning when the caller knows it: the
    /// argument group's opening delimiter for an invocation, and nothing for the
    /// content of a nested group, which starts at its first token.
    fn push_tree_stream(
        &mut self,
        tokens: &[seal_ast::TokenTree],
        boundary: Option<Span>,
    ) -> Handle {
        let handles: Vec<Handle> = tokens
            .iter()
            .map(|tree| self.push_tree_token(tree))
            .collect();
        let boundary = boundary.unwrap_or_else(|| match tokens.first() {
            Some(tree) => self.empty_at(tree.span()),
            None => Span::default(),
        });
        self.push_node(StreamNode::leaf(handles, boundary))
    }

    /// Adds one tree and returns the handle it was given.
    fn push_tree_token(&mut self, tree: &seal_ast::TokenTree) -> Handle {
        match tree {
            seal_ast::TokenTree::Token(token) => {
                self.insert_token(TokenBody::leaf(*token), Origin::Source(token.span))
            }
            seal_ast::TokenTree::Group {
                open,
                close,
                tokens,
                ..
            } => {
                let inner = self.push_tree_stream(tokens, None);
                let span = open.span.cover(close.span);
                // The parser matched the delimiters before the tree reached the
                // kernel, so the pair is kept as written rather than re-checked.
                // A tree can only hold a matched pair, so the delimiter exists.
                let delimiter = Delimiter::pair(open.kind, close.kind)
                    .expect("a parsed group has a matched delimiter pair");
                self.insert_token(
                    TokenBody::grouped(span, delimiter, inner),
                    Origin::Source(span),
                )
            }
        }
    }

    /// Adds a span the compiler produced.
    pub fn push_span(&mut self, span: Span) -> HostValue {
        self.stats.spans += 1;
        HostValue::Usize(self.spans.insert(span).to_word())
    }

    /// Adds one syntax node handle over a shared tree.
    fn push_syntax(&mut self, state: SyntaxState) -> HostValue {
        HostValue::Usize(self.syntaxes.insert(state).to_word())
    }

    /// Adds a syntax list over a shared tree.
    fn push_syntax_list(&mut self, tree: Arc<Tree>, nodes: Vec<NodeId>) -> HostValue {
        let list: Vec<SyntaxState> = nodes
            .into_iter()
            .map(|node| SyntaxState {
                tree: Arc::clone(&tree),
                node,
            })
            .collect();
        HostValue::Usize(self.syntax_lists.insert(list).to_word())
    }

    /// Resolves a syntax argument whose node is one of `allowed`.
    fn view(
        &self,
        op: &'static str,
        value: &HostValue,
        allowed: &[NodeKind],
    ) -> Result<SyntaxState, HostError> {
        let state = self.syntax(op, value)?;
        let kind = state.tree.kind(state.node).ok_or(HostError::Invalid {
            op,
            detail: "a syntax handle for a node that does not exist",
        })?;
        if allowed.contains(&kind) {
            Ok(state)
        } else {
            Err(HostError::Invalid {
                op,
                detail: "a node of another kind",
            })
        }
    }

    /// Returns the direct children of `state` with `kind`.
    fn view_children(&self, state: &SyntaxState, kind: NodeKind) -> Vec<NodeId> {
        state
            .tree
            .children(state.node)
            .iter()
            .copied()
            .filter(|id| state.tree.kind(*id) == Some(kind))
            .collect()
    }

    /// Returns the first direct child of `state` with `kind`, or an invalid handle.
    fn view_child(&mut self, state: &SyntaxState, kind: NodeKind) -> HostValue {
        match self.view_children(state, kind).first() {
            Some(node) => self.push_syntax(SyntaxState {
                tree: Arc::clone(&state.tree),
                node: *node,
            }),
            None => HostValue::Usize(0),
        }
    }

    /// Resolves a builder handle.
    fn builder_handle(&self, op: &'static str, value: &HostValue) -> Result<Handle, HostError> {
        self.handle_of(op, value, HandleKind::Builder)
    }

    /// Records a builder failure that the parse step found.
    fn fail_builder(&mut self, handle: Handle, rule: &'static str, span: Span) {
        if let Ok(builder) = self.builders.get_mut(handle) {
            builder.fail(rule, span);
        }
    }

    /// Resolves a syntax argument, checking the kind and the node.
    fn syntax(&self, op: &'static str, value: &HostValue) -> Result<SyntaxState, HostError> {
        let word = value.as_usize().ok_or(HostError::Invalid {
            op,
            detail: "a value that is not a syntax handle",
        })?;
        let handle = Handle::from_word(word).ok_or(HostError::Invalid {
            op,
            detail: "a forged handle",
        })?;
        if handle.kind() != HandleKind::Syntax {
            return Err(HostError::Invalid {
                op,
                detail: "a handle of another kind",
            });
        }
        let state = self
            .syntaxes
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))?;
        if state.tree.node(state.node).is_none() {
            return Err(HostError::Invalid {
                op,
                detail: "a syntax handle for a node that does not exist",
            });
        }
        Ok(state.clone())
    }

    /// Resolves a syntax-list argument.
    fn syntax_list(
        &self,
        op: &'static str,
        value: &HostValue,
    ) -> Result<Vec<SyntaxState>, HostError> {
        let word = value.as_usize().ok_or(HostError::Invalid {
            op,
            detail: "a value that is not a syntax list",
        })?;
        let handle = Handle::from_word(word).ok_or(HostError::Invalid {
            op,
            detail: "a forged handle",
        })?;
        if handle.kind() != HandleKind::SyntaxList {
            return Err(HostError::Invalid {
                op,
                detail: "a handle of another kind",
            });
        }
        self.syntax_lists
            .get(handle)
            .cloned()
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a helper-group argument.
    fn helper_group(
        &self,
        op: &'static str,
        value: &HostValue,
    ) -> Result<&HelperGroupState, HostError> {
        let handle = self.handle_of(op, value, HandleKind::HelperGroup)?;
        self.helper_groups
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a helper-list argument.
    fn helper_list(&self, op: &'static str, value: &HostValue) -> Result<&Vec<Handle>, HostError> {
        let handle = self.handle_of(op, value, HandleKind::HelperList)?;
        self.helper_lists
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a helper-attribute argument.
    fn helper_attribute(
        &self,
        op: &'static str,
        value: &HostValue,
    ) -> Result<&HelperAttributeState, HostError> {
        let handle = self.handle_of(op, value, HandleKind::HelperAttribute)?;
        self.helper_attributes
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Parses a stream as one fragment and builds its tree.
    fn parse_syntax(
        &mut self,
        op: &'static str,
        kind: FragmentKind,
        stream: &HostValue,
        lossy: bool,
    ) -> Result<HostValue, HostError> {
        let tokens: Vec<Token> = self
            .stream_tokens(stream.clone())
            .ok_or(HostError::Invalid {
                op,
                detail: "a value that is not a live stream",
            })?
            .into_iter()
            .map(|(token, _origin)| token)
            .collect();
        self.stats.parses += 1;
        if lossy {
            let tree = Arc::new(Tree::build_lossy(kind, &tokens, self.interner));
            self.stats.trees += 1;
            return Ok(self.push_syntax(SyntaxState {
                tree,
                node: NodeId::from_u32(0),
            }));
        }
        let tree = Tree::build(kind, &tokens, self.interner).map_err(|error| HostError::Parse {
            span: error.span,
            message: error.message,
        })?;
        self.stats.trees += 1;
        let tree = Arc::new(tree);
        let node = tree.roots().first().copied().unwrap_or(NodeId::from_u32(0));
        Ok(self.push_syntax(SyntaxState { tree, node }))
    }

    /// Parses one fragment from the cursor without moving it.
    ///
    /// The cursor advances only after the parse succeeds, so a failure leaves
    /// the position where the caller left it. The returned source is the
    /// flattened token sequence the construct consumed, ready for the syntax
    /// tree builder.
    fn cursor_flat_tokens(
        &mut self,
        op: &'static str,
        cursor_value: &HostValue,
    ) -> Result<(u32, Vec<Handle>, Vec<Token>), HostError> {
        let (stream, start) = {
            let cursor = self.cursor(op, cursor_value)?;
            (cursor.stream, cursor.position)
        };
        let len = self.stream_len(op, stream)?;
        let mut remaining = Vec::with_capacity((len - start) as usize);
        self.handles_in(op, stream, start, len, &mut remaining)?;
        let mut flat = Vec::new();
        self.flatten(op, stream, start, &mut flat)?;
        let tokens = flat.into_iter().map(|(token, _origin)| token).collect();
        Ok((start, remaining, tokens))
    }

    fn parse_cursor_fragment(
        &mut self,
        op: &'static str,
        cursor_value: &HostValue,
        kind: FragmentKind,
    ) -> Result<(u32, usize, usize, Vec<Token>), HostError> {
        let (start, remaining, tokens) = self.cursor_flat_tokens(op, cursor_value)?;
        let consumed = match seal_parser::try_parse_fragment(
            kind,
            &tokens,
            seal_parser::StopSet::new(),
            self.interner,
        ) {
            Ok(fragment) => fragment.consumed,
            Err(error) => {
                return Err(HostError::Parse {
                    span: error.span,
                    message: error.message,
                });
            }
        };
        if consumed > tokens.len() {
            return Err(HostError::Invalid {
                op,
                detail: "a parse that consumed more tokens than the stream holds",
            });
        }
        let mut widths = Vec::new();
        let mut used = 0;
        for handle in &remaining {
            if used >= consumed {
                break;
            }
            let width = self.token_width(op, *handle, 0)?;
            used += width;
            widths.push(width);
        }
        let taken = top_level_taken(widths, consumed).ok_or(HostError::Invalid {
            op,
            detail: "a parse that stopped inside a group",
        })?;
        Ok((start, taken, consumed, tokens[..consumed].to_vec()))
    }

    /// Parses one fragment from a cursor and keeps a parse failure as a node.
    ///
    /// A failed parse does not advance the cursor. The returned tree has one
    /// `Error` node covering the remaining tokens, whose message and span are
    /// the parser's, so a `Parse` implementation can return them as a value.
    fn parse_syntax_cursor_lossy(
        &mut self,
        op: &'static str,
        kind: FragmentKind,
        cursor_value: &HostValue,
    ) -> Result<HostValue, HostError> {
        let (start, remaining, tokens) = self.cursor_flat_tokens(op, cursor_value)?;
        self.stats.parses += 1;
        let Ok(fragment) = seal_parser::try_parse_fragment(
            kind,
            &tokens,
            seal_parser::StopSet::new(),
            self.interner,
        ) else {
            let tree = Arc::new(Tree::build_lossy(kind, &tokens, self.interner));
            self.stats.trees += 1;
            return Ok(self.push_syntax(SyntaxState {
                tree,
                node: NodeId::from_u32(0),
            }));
        };
        let consumed = fragment.consumed;
        if consumed > tokens.len() {
            return Err(HostError::Invalid {
                op,
                detail: "a parse that consumed more tokens than the stream holds",
            });
        }
        let mut widths = Vec::new();
        let mut used = 0;
        for handle in &remaining {
            if used >= consumed {
                break;
            }
            let width = self.token_width(op, *handle, 0)?;
            used += width;
            widths.push(width);
        }
        let taken = top_level_taken(widths, consumed).ok_or(HostError::Invalid {
            op,
            detail: "a parse that stopped inside a group",
        })?;
        let tree = Tree::build(kind, &tokens[..consumed], self.interner).map_err(|error| {
            HostError::Parse {
                span: error.span,
                message: error.message,
            }
        })?;
        self.stats.trees += 1;
        let tree = Arc::new(tree);
        let node = tree.roots().first().copied().unwrap_or(NodeId::from_u32(0));
        self.cursor_mut(op, cursor_value)?.position = start + taken as u32;
        Ok(self.push_syntax(SyntaxState { tree, node }))
    }

    /// Parses one fragment from a cursor and builds its syntax tree.
    fn parse_syntax_cursor(
        &mut self,
        op: &'static str,
        kind: FragmentKind,
        cursor_value: &HostValue,
    ) -> Result<HostValue, HostError> {
        let (start, taken, _consumed, tokens) =
            self.parse_cursor_fragment(op, cursor_value, kind)?;
        self.stats.parses += 1;
        let tree = Tree::build(kind, &tokens, self.interner).map_err(|error| HostError::Parse {
            span: error.span,
            message: error.message,
        })?;
        self.stats.trees += 1;
        let tree = Arc::new(tree);
        let node = tree.roots().first().copied().unwrap_or(NodeId::from_u32(0));
        self.cursor_mut(op, cursor_value)?.position = start + taken as u32;
        Ok(self.push_syntax(SyntaxState { tree, node }))
    }

    /// Opens a cursor before the first token of `stream`.
    ///
    /// The typed-input binding opens the cursor itself, so the parse leaves its
    /// position in the kernel and the compiler can ask whether it reached the
    /// end: the macro never has to hand the cursor back. `None` means the value
    /// is not a live stream, which the caller rejects instead of parsing it.
    ///
    /// The cursor takes the stream's own boundary, so a cursor over a call's
    /// argument group reads the comments before the first token and a cursor
    /// over a slice does not reach past the slice.
    pub fn open_cursor(&mut self, stream: HostValue) -> Option<HostValue> {
        let handle = Handle::from_word(stream.as_usize()?)?;
        if handle.kind() != HandleKind::Stream {
            return None;
        }
        let state = self.stream_content(stream)?;
        Some(self.push_cursor(CursorState::new(handle, state.boundary)))
    }

    /// Returns whether the cursor passed every token it holds.
    ///
    /// `None` means the value is not a live cursor of this invocation.
    pub fn cursor_at_end(&self, cursor: HostValue) -> Option<bool> {
        let state = self.cursor_state(cursor)?;
        let len = self.stream_len("cursor.at_end", state.stream).ok()?;
        Some(state.position >= len)
    }

    /// Returns the span of the token at the cursor, when there is one.
    ///
    /// This is the first token a parse left behind, which is where a trailing
    /// token is reported.
    pub fn cursor_token_span(&self, cursor: HostValue) -> Option<Span> {
        let state = self.cursor_state(cursor)?;
        let (handle, respan) = self.cursor_current("cursor.peek", state).ok()??;
        let span = self.token_at("cursor.peek", handle).ok()?.token().span;
        Some(respan.unwrap_or(span))
    }

    /// Returns the span a span handle names, when it is live.
    ///
    /// The binding reads a failure's span through this accessor: the failure is
    /// a value the macro built, so the handle is the only way it carries a
    /// location back to the compiler.
    pub fn span_of(&self, value: HostValue) -> Option<Span> {
        let handle = Handle::from_word(value.as_usize()?)?;
        if handle.kind() != HandleKind::Span {
            return None;
        }
        self.spans.get(handle).copied().ok()
    }

    /// Returns the diagnostic a value names, when it is a live one.
    ///
    /// The driver reads the outcome's payload and the emitted list through this
    /// accessor: the macro built the parts here, and the compiler is the one
    /// that knows how to print them.
    pub fn diagnostic(&self, value: &HostValue) -> Option<DiagnosticState> {
        let handle = Handle::from_word(value.as_usize()?)?;
        if handle.kind() != HandleKind::Diagnostic {
            return None;
        }
        self.reported.get(handle).ok().cloned()
    }

    /// Returns the diagnostics the macro emitted, in the order it emitted them.
    ///
    /// Each handle is reported once even when the macro emits it twice; two
    /// different handles at one span are two findings and both come back.
    pub fn emitted_diagnostics(&self) -> Vec<DiagnosticState> {
        self.emitted
            .iter()
            .filter_map(|handle| self.reported.get(*handle).ok().cloned())
            .collect()
    }

    /// Inserts a diagnostic and returns the word that names it.
    fn push_diagnostic(&mut self, diagnostic: DiagnosticState) -> HostValue {
        self.stats.diagnostics += 1;
        HostValue::Usize(self.reported.insert(diagnostic).to_word())
    }

    /// Resolves a span argument, where zero means "the invocation".
    ///
    /// A macro has no way to name the call it is expanding, so the boundary
    /// accepts zero for "wherever the compiler put this expansion" and the
    /// driver fills the call span. Any other word must be a live span of this
    /// invocation.
    fn optional_span(
        &self,
        op: &'static str,
        value: &HostValue,
    ) -> Result<Option<Span>, HostError> {
        let Some(word) = value.as_usize() else {
            return Err(HostError::Invalid {
                op,
                detail: "a value that is not a handle",
            });
        };
        if word == 0 {
            return Ok(None);
        }
        let handle = self.handle_of(op, value, HandleKind::Span)?;
        let span = self
            .spans
            .get(handle)
            .copied()
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))?;
        Ok(Some(span))
    }

    /// Resolves a diagnostic argument.
    fn diagnostic_handle(&self, op: &'static str, value: &HostValue) -> Result<Handle, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Diagnostic)?;
        self.reported
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))?;
        Ok(handle)
    }

    /// Returns the tokens a live stream value holds, by handle.
    ///
    /// `None` means the value is not a stream of this invocation; the caller
    /// reports that instead of reading a table with a word it did not get.
    fn stream_content(&self, value: HostValue) -> Option<StreamNode> {
        let handle = Handle::from_word(value.as_usize()?)?;
        if handle.kind() != HandleKind::Stream {
            return None;
        }
        self.streams.get(handle).ok().cloned()
    }

    /// Returns an empty span at `span`'s start, in `span`'s file.
    ///
    /// This is the position a cursor's leading trivia reads up to, so a span
    /// that cannot be rebuilt keeps its start and reads no bytes.
    fn empty_at(&self, span: Span) -> Span {
        let Some(file) = self.source_map.file(span.file()) else {
            return span;
        };
        let start = span.lo().to_u32();
        file.span(start..start).unwrap_or(span)
    }

    /// Returns an empty span after `span`, in `span`'s file.
    ///
    /// A stream sliced out of another starts where the previous token ended, so
    /// its leading trivia is the gap the slice skips.
    fn empty_after(&self, span: Span) -> Span {
        let Some(file) = self.source_map.file(span.file()) else {
            return span;
        };
        let end = span.hi().to_u32();
        file.span(end..end).unwrap_or(span)
    }

    /// Returns the comments of `file`, lexing it once per invocation.
    fn comments(&mut self, file: FileId) -> Result<Arc<Vec<Trivia>>, HostError> {
        if let Some(comments) = self.comments.get(&file) {
            return Ok(Arc::clone(comments));
        }
        let Some(source) = self.source_map.file(file) else {
            return Err(HostError::Invalid {
                op: "cursor.trivia",
                detail: "a token whose file is not in the source map",
            });
        };
        let lexed = seal_lexer::lex(&source, &self.diagnostics, self.interner);
        let comments = Arc::new(lexed.trivia);
        self.comments.insert(file, Arc::clone(&comments));
        Ok(comments)
    }

    /// Returns the file and byte range the trivia before the cursor covers.
    ///
    /// `None` means the cursor stands at the end of its stream, or the token
    /// before it belongs to another file: there is no source text between the
    /// two, so there is no comment to report.
    fn trivia_gap(
        &self,
        op: &'static str,
        value: &HostValue,
    ) -> Result<Option<(FileId, u32, u32)>, HostError> {
        let (stream, position, boundary) = {
            let cursor = self.cursor(op, value)?;
            (cursor.stream, cursor.position, cursor.boundary)
        };
        let Some((current, respan)) = self.cursor_current(op, self.cursor(op, value)?)? else {
            return Ok(None);
        };
        let current_span = self.token_at(op, current)?.token().span;
        let current_span = respan.unwrap_or(current_span);
        let (file, from) = if position == 0 {
            (boundary.file(), boundary.lo().to_u32())
        } else {
            let (previous, respan) = self.handle_at(op, stream, position - 1, None)?;
            let previous_span = self.token_at(op, previous)?.token().span;
            let previous_span = respan.unwrap_or(previous_span);
            (previous_span.file(), previous_span.hi().to_u32())
        };
        if file != current_span.file() {
            return Ok(None);
        }
        let to = current_span.lo().to_u32();
        if from > to {
            return Ok(None);
        }
        Ok(Some((current_span.file(), from, to)))
    }

    /// Returns the token at a cursor, and the span that respans it.
    ///
    /// `None` means the cursor is past the last token. The token is resolved
    /// through the stream's rope, so the cursor itself holds no tokens and a fork
    /// copies no more than a position.
    fn cursor_current(
        &self,
        op: &'static str,
        cursor: &CursorState,
    ) -> Result<Option<(Handle, Option<Span>)>, HostError> {
        let len = self.stream_len(op, cursor.stream)?;
        if cursor.position >= len {
            return Ok(None);
        }
        self.handle_at(op, cursor.stream, cursor.position, None)
            .map(Some)
    }

    /// Returns the token at a cursor with any respan applied.
    ///
    /// A token read out of a respanned stream reports at the respan's span, so
    /// the handle a macro gets is the copy the memo keeps, not the token the rope
    /// names. A stream that was never respanned answers with the token itself.
    fn cursor_token(
        &mut self,
        op: &'static str,
        value: &HostValue,
    ) -> Result<Option<Handle>, HostError> {
        let current = {
            let cursor = self.cursor(op, value)?;
            self.cursor_current(op, cursor)?
        };
        match current {
            Some((handle, Some(span))) => Ok(Some(self.respan_copy(op, handle, span)?)),
            Some((handle, None)) => Ok(Some(handle)),
            None => Ok(None),
        }
    }

    /// Returns a handle for the token at `handle` that reports at `span`.
    ///
    /// Respanning is a property of a stream, not of a token, so a token read out
    /// of a respanned stream is copied when it is read and cached here: one copy
    /// per token per span, however many reads ask for it. The copy keeps
    /// everything that decides what the token means — its kind, its context, and
    /// the origin that says who wrote it — and changes only where it reports. A
    /// group's content is part of the group, so it is respanned too.
    fn respan_copy(
        &mut self,
        op: &'static str,
        handle: Handle,
        span: Span,
    ) -> Result<Handle, HostError> {
        if let Some(copy) = self.respans.get(&(handle, span)) {
            return Ok(*copy);
        }
        let slot = self.token_at(op, handle)?.clone();
        let body = match slot.body {
            TokenBody::Leaf(token) => TokenBody::Leaf(Token { span, ..token }),
            TokenBody::Trivia { kind, .. } => TokenBody::Trivia { kind, span },
            TokenBody::Group {
                delimiter, inner, ..
            } => {
                let source = {
                    let node = self.streams.get(inner).map_err(|error| {
                        HostError::from_handle(op, error, "a group with no content")
                    })?;
                    node.shape(inner)
                };
                let node = StreamNode::respan(source, span);
                let node = self.collapse(op, node)?;
                TokenBody::Group {
                    span,
                    delimiter,
                    inner: self.push_node(node),
                }
            }
        };
        let copy = self.insert_token(body, slot.origin);
        // A group's copy names a content stream of its own, so the memo entry is
        // the token and not the stream: two tokens never share a respan copy.
        self.respans.insert((handle, span), copy);
        Ok(copy)
    }

    /// Returns the tokens of a stream starting at `boundary`.
    ///
    /// A stream a macro cut out of another keeps the tokens and changes where its
    /// leading trivia starts, so the result is a slice of the whole stream with
    /// the boundary it was given.
    fn reanchor(
        &mut self,
        op: &'static str,
        stream: Handle,
        boundary: Span,
    ) -> Result<Handle, HostError> {
        let source = {
            let node = self
                .streams
                .get(stream)
                .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))?;
            node.shape(stream)
        };
        let mut slice = StreamNode::slice(source, 0, source.len);
        slice.boundary = boundary;
        let slice = self.collapse(op, slice)?;
        Ok(self.push_node(slice))
    }

    /// Resolves a cursor value, without an operation name to report.
    fn cursor_state(&self, cursor: HostValue) -> Option<&CursorState> {
        let handle = Handle::from_word(cursor.as_usize()?)?;
        if handle.kind() != HandleKind::Cursor {
            return None;
        }
        self.cursors.get(handle).ok()
    }

    /// Returns the tokens a stream handle names, groups included.
    ///
    /// The compiler reads what a macro returned through this accessor instead of
    /// `token.to_text`: a returned stream is the compiler's input, not a
    /// diagnostic, so no `emit` capability is involved and nothing is printed and
    /// lexed again. The tokens keep their spans and contexts, so a token the macro
    /// captured from its caller still resolves where the caller wrote it and a
    /// diagnostic can point at the source that produced it.
    ///
    /// `None` means the value is not a live stream: a macro that returned
    /// something other than a stream it kept, which the outcome validation
    /// reports.
    pub fn stream_tokens(&self, value: HostValue) -> Option<Vec<(Token, Origin)>> {
        let handle = Handle::from_word(value.as_usize()?)?;
        let len = self.streams.get(handle).ok()?.len;
        let mut flat = Vec::with_capacity(len as usize);
        self.flatten("expand", handle, 0, &mut flat).ok()?;
        Some(flat)
    }

    /// Dispatches one host call.
    ///
    /// The order is fixed: name, arity, kinds, capability, handler.
    pub fn call(
        &mut self,
        op: &str,
        args: &[HostValue],
        span: Span,
    ) -> Result<HostValue, HostError> {
        let Some(spec) = OpTable::lookup(op) else {
            return Err(HostError::UnknownOperation { op: op.to_owned() });
        };
        self.call_spec(spec, args, span)
    }

    /// Dispatches one operation the caller already resolved.
    ///
    /// This is the path a running macro uses. The name lookup is a binary search
    /// over the operation table, and the table is fixed for the build, so a
    /// caller that has resolved an operation once keeps the entry and never
    /// searches again. Everything the boundary promises still happens here: the
    /// arity, the argument kinds, and the capability are checked before any table
    /// is read.
    pub fn call_spec(
        &mut self,
        spec: &'static OpSpec,
        args: &[HostValue],
        span: Span,
    ) -> Result<HostValue, HostError> {
        if args.len() != spec.args.len() {
            return Err(HostError::WrongArity {
                op: spec.name,
                expected: spec.args.len(),
                found: args.len(),
            });
        }
        for (position, (value, kind)) in args.iter().zip(spec.args).enumerate() {
            if !matches_kind(value, *kind) {
                return Err(HostError::WrongArgument {
                    op: spec.name,
                    position,
                    expected: kind.name(),
                    found: value.kind_name(),
                });
            }
        }
        if !self.capabilities.contains(spec.capability) {
            self.stats.denied += 1;
            return Err(HostError::Denied {
                op: spec.name,
                capability: spec.capability,
            });
        }
        self.stats.calls += 1;
        self.run(spec, args, span)
    }

    /// Runs the handler of a validated call.
    fn run(
        &mut self,
        spec: &'static OpSpec,
        args: &[HostValue],
        call_span: Span,
    ) -> Result<HostValue, HostError> {
        match spec.name {
            "diag.new" => {
                let Some(severity) = Severity::from_tag(self.integer(spec.name, &args[0])?) else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a severity the boundary does not know",
                    });
                };
                let span = self.optional_span(spec.name, &args[1])?;
                let message = args[2].as_text().unwrap_or_default().to_owned();
                Ok(self.push_diagnostic(DiagnosticState::new(severity, span, message)))
            }
            "diag.label" => {
                let handle = self.diagnostic_handle(spec.name, &args[0])?;
                let span = self.optional_span(spec.name, &args[1])?;
                let message = args[2].as_text().unwrap_or_default().to_owned();
                let primary = matches!(&args[3], HostValue::Bool(true));
                let state = self.reported.get_mut(handle).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                state.label(span, message, primary);
                Ok(HostValue::Usize(handle.to_word()))
            }
            "diag.note" | "diag.help" => {
                let handle = self.diagnostic_handle(spec.name, &args[0])?;
                let message = args[1].as_text().unwrap_or_default().to_owned();
                let state = self.reported.get_mut(handle).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                if spec.name == "diag.note" {
                    state.notes.push(message);
                } else {
                    state.helps.push(message);
                }
                Ok(HostValue::Usize(handle.to_word()))
            }
            "diag.suggest" => {
                let handle = self.diagnostic_handle(spec.name, &args[0])?;
                let span = self.optional_span(spec.name, &args[1])?;
                let replacement = args[2].as_text().unwrap_or_default().to_owned();
                let applicability = Applicability::from_tag(self.integer(spec.name, &args[3])?)
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "an applicability the boundary does not know",
                    })?;
                let state = self.reported.get_mut(handle).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                if state.suggestion.is_some() {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a second suggestion on one diagnostic",
                    });
                }
                state.suggestion = Some(crate::diagnostic::Suggestion {
                    span,
                    replacement,
                    applicability,
                });
                Ok(HostValue::Usize(handle.to_word()))
            }
            "diag.emit" => {
                let handle = self.diagnostic_handle(spec.name, &args[0])?;
                if !self.emitted.contains(&handle) {
                    self.emitted.push(handle);
                }
                Ok(HostValue::Usize(self.emitted.len() as u64))
            }
            "cursor.new" => {
                let stream = self.stream_handle(spec.name, &args[0])?;
                let boundary = self.stream(spec.name, &args[0])?.boundary;
                Ok(self.push_cursor(CursorState::new(stream, boundary)))
            }
            "cursor.fork" => {
                let fork = self.cursor(spec.name, &args[0])?.fork();
                Ok(self.push_cursor(fork))
            }
            "cursor.is_group" => {
                let Some(handle) = self.cursor_token(spec.name, &args[0])? else {
                    return Ok(HostValue::Bool(false));
                };
                let token = self.token_at(spec.name, handle)?;
                Ok(HostValue::Bool(token.group().is_some()))
            }
            "cursor.ungroup" => {
                let Some(handle) = self.cursor_token(spec.name, &args[0])? else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an ungroup at the end of the stream",
                    });
                };
                let token = self.token_at(spec.name, handle)?;
                let Some(group) = token.group() else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an ungroup of a token that is not a group",
                    });
                };
                let boundary = self.empty_at(token.token().span);
                Ok(HostValue::Usize(
                    self.reanchor(spec.name, group.inner, boundary)?.to_word(),
                ))
            }
            "cursor.trivia" => {
                let gap = self.trivia_gap(spec.name, &args[0])?;
                let Some((file, from, to)) = gap else {
                    return Ok(self.push_stream_handles(Vec::new()));
                };
                let comments = self.comments(file)?;
                let found: Vec<(TriviaKind, Span)> = comments
                    .iter()
                    .filter(|comment| {
                        comment.span.lo().to_u32() >= from && comment.span.hi().to_u32() <= to
                    })
                    .map(|comment| (comment.kind, comment.span))
                    .collect();
                let tokens: Vec<TokenBody> = found
                    .into_iter()
                    .map(|(kind, span)| TokenBody::trivia(kind, span))
                    .collect();
                Ok(self.push_stream(tokens))
            }
            "cursor.is_eof" => {
                let cursor = self.cursor(spec.name, &args[0])?;
                let len = self.stream_len(spec.name, cursor.stream)?;
                Ok(HostValue::Bool(cursor.position >= len))
            }
            "cursor.peek" => {
                let Some(handle) = self.cursor_token(spec.name, &args[0])? else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a peek past the end of the stream",
                    });
                };
                Ok(HostValue::Usize(handle.to_word()))
            }
            "cursor.bump" => {
                let Some(handle) = self.cursor_token(spec.name, &args[0])? else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a bump past the end of the stream",
                    });
                };
                self.cursor_mut(spec.name, &args[0])?.position += 1;
                Ok(HostValue::Usize(handle.to_word()))
            }
            "cursor.eat" => {
                let kind = self.integer(spec.name, &args[1])?;
                let Some(handle) = self.cursor_token(spec.name, &args[0])? else {
                    return Ok(HostValue::Bool(false));
                };
                let token = self.token_at(spec.name, handle)?;
                if token.tag() != kind {
                    return Ok(HostValue::Bool(false));
                }
                self.cursor_mut(spec.name, &args[0])?.position += 1;
                Ok(HostValue::Bool(true))
            }
            "cursor.expect" => {
                let kind = self.integer(spec.name, &args[1])?;
                let Some(handle) = self.cursor_token(spec.name, &args[0])? else {
                    return Err(HostError::Parse {
                        span: call_span,
                        message: "the input ended before the expected token".to_owned(),
                    });
                };
                let token = self.token_at(spec.name, handle)?;
                if token.tag() != kind {
                    return Err(HostError::Parse {
                        span: token.token().span,
                        message: "expected a token of another kind".to_owned(),
                    });
                }
                self.cursor_mut(spec.name, &args[0])?.position += 1;
                Ok(HostValue::Usize(handle.to_word()))
            }
            "cursor.mark" => {
                let cursor = self.cursor(spec.name, &args[0])?;
                Ok(HostValue::Usize(cursor.position as u64))
            }
            "cursor.reset" => {
                let mark = self.integer(spec.name, &args[1])? as u32;
                let stream = self.cursor(spec.name, &args[0])?.stream;
                let len = self.stream_len(spec.name, stream)?;
                let cursor = self.cursor_mut(spec.name, &args[0])?;
                if !cursor.reset(mark, len) {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a mark past the end of the stream",
                    });
                }
                Ok(HostValue::Usize(mark as u64))
            }
            "cursor.advance" => {
                let count = self.integer(spec.name, &args[1])? as u32;
                let stream = self.cursor(spec.name, &args[0])?.stream;
                let len = self.stream_len(spec.name, stream)?;
                let cursor = self.cursor_mut(spec.name, &args[0])?;
                let Some(position) = cursor.position.checked_add(count) else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an advance that overflows the position",
                    });
                };
                if position > len {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an advance past the end of the stream",
                    });
                }
                cursor.position = position;
                Ok(HostValue::Usize(position as u64))
            }
            "cursor.span" => {
                let cursor = self.cursor(spec.name, &args[0])?;
                let span = self.cursor_span(spec.name, cursor, call_span)?;
                Ok(self.push_span(span))
            }
            "cursor.delimited" => {
                let Some(handle) = self.cursor_token(spec.name, &args[0])? else {
                    return Err(HostError::Parse {
                        span: call_span,
                        message: "the input ended before a delimited group".to_owned(),
                    });
                };
                let token = self.token_at(spec.name, handle)?;
                let Some(group) = token.group() else {
                    return Err(HostError::Parse {
                        span: token.token().span,
                        message: "expected a delimited group".to_owned(),
                    });
                };
                let boundary = self.empty_at(token.token().span);
                self.cursor_mut(spec.name, &args[0])?.position += 1;
                Ok(self.push_cursor(CursorState::new(group.inner, boundary)))
            }
            "cursor.rest" => {
                let (stream, position, boundary) = {
                    let cursor = self.cursor(spec.name, &args[0])?;
                    let boundary = if cursor.position == 0 {
                        cursor.boundary
                    } else {
                        let previous =
                            self.handle_at(spec.name, cursor.stream, cursor.position - 1, None)?;
                        self.empty_after(self.token_at(spec.name, previous.0)?.token().span)
                    };
                    (cursor.stream, cursor.position, boundary)
                };
                let source = {
                    let node = self.streams.get(stream).map_err(|error| {
                        HostError::from_handle(spec.name, error, "a handle it did not create")
                    })?;
                    node.shape(stream)
                };
                let mut rest = StreamNode::slice(source, position, source.len);
                rest.boundary = boundary;
                let rest = self.collapse(spec.name, rest)?;
                Ok(HostValue::Usize(self.push_node(rest).to_word()))
            }
            "attribute.helpers" => {
                let list = {
                    let group = self.helper_group(spec.name, &args[0])?;
                    let kind = self.integer(spec.name, &args[1])? as usize;
                    let index = self.integer(spec.name, &args[2])? as usize;
                    match kind {
                        0 => Some(group.item),
                        1 => group.fields.get(index).copied(),
                        2 => group.variants.get(index).copied(),
                        _ => None,
                    }
                };
                let handle = match list {
                    Some(handle) => handle,
                    None => self.helper_lists.insert(Vec::new()),
                };
                Ok(HostValue::Usize(handle.to_word()))
            }
            "attribute.len" => {
                let list = self.helper_list(spec.name, &args[0])?;
                Ok(HostValue::Usize(list.len() as u64))
            }
            "attribute.at" => {
                let list = self.helper_list(spec.name, &args[0])?;
                let index = self.integer(spec.name, &args[1])? as usize;
                let handle = *list.get(index).ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "an index past the end of the helper list",
                })?;
                Ok(HostValue::Usize(handle.to_word()))
            }
            "attribute.path" => {
                let attribute = self.helper_attribute(spec.name, &args[0])?;
                Ok(HostValue::Usize(attribute.path.to_word()))
            }
            "attribute.arguments" => {
                let attribute = self.helper_attribute(spec.name, &args[0])?;
                Ok(HostValue::Usize(attribute.arguments.to_word()))
            }
            "attribute.span" => {
                let attribute = self.helper_attribute(spec.name, &args[0])?;
                Ok(HostValue::Usize(attribute.span.to_word()))
            }
            "syntax.children" => {
                let state = self.syntax(spec.name, &args[0])?;
                let list: Vec<SyntaxState> = state
                    .tree
                    .children(state.node)
                    .iter()
                    .map(|node| SyntaxState {
                        tree: Arc::clone(&state.tree),
                        node: *node,
                    })
                    .collect();
                Ok(HostValue::Usize(self.syntax_lists.insert(list).to_word()))
            }
            "syntax.decl" => self.parse_syntax(spec.name, FragmentKind::Item, &args[0], false),
            "syntax.decl_lossy" => self.parse_syntax(spec.name, FragmentKind::Item, &args[0], true),
            "syntax.detail" => {
                let state = self.syntax(spec.name, &args[0])?;
                let detail = state
                    .tree
                    .detail(state.node)
                    .map_or_else(String::new, |symbol| {
                        self.interner.resolve(symbol).to_owned()
                    });
                Ok(HostValue::Text(detail))
            }
            "syntax.error_message" => {
                let state = self.syntax(spec.name, &args[0])?;
                let message = state
                    .tree
                    .error()
                    .map_or_else(String::new, |error| error.message.clone());
                Ok(HostValue::Text(message))
            }
            "syntax.error_span" => {
                let state = self.syntax(spec.name, &args[0])?;
                let span = state
                    .tree
                    .error()
                    .map_or_else(Span::default, |error| error.span);
                Ok(self.push_span(span))
            }
            "syntax.kind" => {
                let state = self.syntax(spec.name, &args[0])?;
                let kind = state.tree.kind(state.node).ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a syntax handle for a node that does not exist",
                })?;
                Ok(HostValue::Usize(kind.tag()))
            }
            "syntax.list_at" => {
                let list = self.syntax_list(spec.name, &args[0])?;
                let index = self.integer(spec.name, &args[1])? as usize;
                let state = list.get(index).cloned().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a child index past the end of the list",
                })?;
                Ok(self.push_syntax(state))
            }
            "syntax.list_len" => {
                let list = self.syntax_list(spec.name, &args[0])?;
                Ok(HostValue::Usize(list.len() as u64))
            }
            "syntax.parent" => {
                let state = self.syntax(spec.name, &args[0])?;
                let parent = state.tree.node(state.node).and_then(|node| node.parent);
                match parent {
                    Some(node) => Ok(self.push_syntax(SyntaxState {
                        tree: state.tree,
                        node,
                    })),
                    None => Ok(HostValue::Usize(0)),
                }
            }
            "syntax.parse" => {
                let kind = syntax_grammar(self.integer(spec.name, &args[0])?)?;
                self.parse_syntax(spec.name, kind, &args[1], false)
            }
            "syntax.parse_cursor" => {
                let kind = syntax_grammar(self.integer(spec.name, &args[0])?)?;
                self.parse_syntax_cursor(spec.name, kind, &args[1])
            }
            "syntax.parse_cursor_lossy" => {
                let kind = syntax_grammar(self.integer(spec.name, &args[0])?)?;
                self.parse_syntax_cursor_lossy(spec.name, kind, &args[1])
            }
            "syntax.parse_lossy" => {
                let kind = syntax_grammar(self.integer(spec.name, &args[0])?)?;
                self.parse_syntax(spec.name, kind, &args[1], true)
            }
            "syntax.span" => {
                let state = self.syntax(spec.name, &args[0])?;
                let span = state.tree.span(state.node).ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a syntax handle for a node that does not exist",
                })?;
                Ok(self.push_span(span))
            }
            "syntax.text" => {
                let state = self.syntax(spec.name, &args[0])?;
                Ok(HostValue::Text(seal_syntax::text(
                    &state.tree,
                    state.node,
                    &self.source_map,
                    self.interner,
                )))
            }
            "syntax.tokens" => {
                let state = self.syntax(spec.name, &args[0])?;
                let tokens = state
                    .tree
                    .tokens_of(state.node)
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "a syntax handle for a node that does not exist",
                    })?
                    .iter()
                    .map(|token| TokenBody::leaf(*token))
                    .collect();
                Ok(self.push_stream(tokens))
            }
            "syntax.valid" => {
                let Some(word) = args[0].as_usize() else {
                    return Ok(HostValue::Bool(false));
                };
                let Some(handle) = Handle::from_word(word) else {
                    return Ok(HostValue::Bool(false));
                };
                let valid = handle.kind() == HandleKind::Syntax
                    && self
                        .syntaxes
                        .get(handle)
                        .is_ok_and(|state| state.tree.node(state.node).is_some());
                Ok(HostValue::Bool(valid))
            }
            "builder.new" => {
                let kind = self.integer(spec.name, &args[0])?;
                if !(1..=10).contains(&kind) {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a builder kind outside the declaration table",
                    });
                }
                let token_handle = self.token(spec.name, &args[1])?;
                let token = self.token_at(spec.name, token_handle)?.clone();
                if token.group().is_some() {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a group is not a builder anchor",
                    });
                }
                let handle = self.builders.insert(BuilderState::new(kind, token.token()));
                Ok(HostValue::Usize(handle.to_word()))
            }
            "builder.push" => {
                let handle = self.builder_handle(spec.name, &args[0])?;
                let role = self.integer(spec.name, &args[1])?;
                let tokens: Vec<Token> = self
                    .stream_tokens(args[2].clone())
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "a value that is not a live stream",
                    })?
                    .into_iter()
                    .map(|(token, _origin)| token)
                    .collect();
                let builder = self.builders.get_mut(handle).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                Ok(HostValue::Bool(builder.push(role, tokens)))
            }
            "builder.visibility" => {
                let handle = self.builder_handle(spec.name, &args[0])?;
                let visibility = self.integer(spec.name, &args[1])?;
                let builder = self.builders.get_mut(handle).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                Ok(HostValue::Bool(builder.visibility(visibility)))
            }
            "builder.attribute" => {
                let handle = self.builder_handle(spec.name, &args[0])?;
                let tokens: Vec<Token> = self
                    .stream_tokens(args[1].clone())
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "a value that is not a live stream",
                    })?
                    .into_iter()
                    .map(|(token, _origin)| token)
                    .collect();
                let builder = self.builders.get_mut(handle).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                Ok(HostValue::Bool(builder.attribute(tokens)))
            }
            "builder.build" => {
                let handle = self.builder_handle(spec.name, &args[0])?;
                let kind = self
                    .builders
                    .get(handle)
                    .map_err(|error| {
                        HostError::from_handle(spec.name, error, "a handle it did not create")
                    })?
                    .kind();
                let outcome = {
                    let builder = self.builders.get_mut(handle).map_err(|error| {
                        HostError::from_handle(spec.name, error, "a handle it did not create")
                    })?;
                    builder.build(self.interner)
                };
                let tokens = match outcome {
                    Ok(tokens) => tokens,
                    Err(_) => return Ok(HostValue::Usize(0)),
                };
                let tree = Tree::build_lossy(FragmentKind::Item, &tokens, self.interner);
                if let Some(error) = tree.error() {
                    self.fail_builder(handle, "parse", error.span);
                    return Ok(HostValue::Usize(0));
                }
                let Some(root) = tree.roots().first().copied() else {
                    self.fail_builder(handle, "parse", Span::default());
                    return Ok(HostValue::Usize(0));
                };
                if tree.kind(root).map(NodeKind::tag) != Some(kind) {
                    self.fail_builder(handle, "kind", tree.span(root).unwrap_or_default());
                    return Ok(HostValue::Usize(0));
                }
                let tree = Arc::new(tree);
                Ok(self.push_syntax(SyntaxState { tree, node: root }))
            }
            "builder.error_rule" => {
                let handle = self.builder_handle(spec.name, &args[0])?;
                let builder = self.builders.get(handle).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                let rule = builder.error().map_or("", |error| error.rule);
                Ok(HostValue::Text(rule.to_owned()))
            }
            "builder.error_span" => {
                let handle = self.builder_handle(spec.name, &args[0])?;
                let builder = self.builders.get(handle).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                let span = builder
                    .error()
                    .map_or_else(|| builder.anchor_span(), |error| error.span);
                Ok(self.push_span(span))
            }
            "items.new" => {
                let list: Vec<SyntaxState> = Vec::new();
                Ok(HostValue::Usize(self.syntax_lists.insert(list).to_word()))
            }
            "items.push" => {
                let list = self.handle_of(spec.name, &args[0], HandleKind::SyntaxList)?;
                let state = self.syntax(spec.name, &args[1])?;
                let entries = self.syntax_lists.get_mut(list).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                entries.push(state);
                Ok(HostValue::Bool(true))
            }
            "items.build" => {
                let states = self.syntax_list(spec.name, &args[0])?;
                let mut tokens = Vec::new();
                for state in states {
                    let Some(node_tokens) = state.tree.tokens_of(state.node) else {
                        return Err(HostError::Invalid {
                            op: spec.name,
                            detail: "a syntax handle for a node that does not exist",
                        });
                    };
                    tokens.extend(node_tokens.iter().map(|token| TokenBody::leaf(*token)));
                }
                Ok(self.push_stream(tokens))
            }
            "view.cast" => {
                let state = self.syntax(spec.name, &args[0])?;
                let tag = self.integer(spec.name, &args[1])?;
                let node = state.tree.node(state.node).ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a syntax handle for a node that does not exist",
                })?;
                if view_matches(tag, node.kind) {
                    Ok(self.push_syntax(state))
                } else {
                    Ok(HostValue::Usize(0))
                }
            }
            "view.name" => {
                let state = self.view(
                    spec.name,
                    &args[0],
                    &[
                        NodeKind::Struct,
                        NodeKind::Enum,
                        NodeKind::Union,
                        NodeKind::Func,
                        NodeKind::Trait,
                        NodeKind::TraitMethod,
                        NodeKind::Const,
                        NodeKind::Static,
                        NodeKind::TypeAlias,
                        NodeKind::OpaqueType,
                        NodeKind::AssocType,
                        NodeKind::AssocConst,
                        NodeKind::ExternFunc,
                        NodeKind::ExternStatic,
                        NodeKind::MacroDef,
                        NodeKind::Field,
                        NodeKind::TupleField,
                        NodeKind::Variant,
                        NodeKind::Param,
                        NodeKind::GenericParam,
                        NodeKind::Attribute,
                        NodeKind::Path,
                    ],
                )?;
                let name = state
                    .tree
                    .node(state.node)
                    .and_then(|node| node.name)
                    .and_then(|range| state.tree.tokens_of_range(range));
                let Some(token) = name.and_then(|tokens| tokens.first().copied()) else {
                    return Ok(HostValue::Usize(0));
                };
                // The name is a caller token written at the item's source, so the
                // origin is its own span, exactly as `view.attribute_arguments`
                // records the tokens it returns.
                let handle = self.insert_token(TokenBody::leaf(token), Origin::Source(token.span));
                Ok(HostValue::Usize(handle.to_word()))
            }
            "view.visibility" => {
                let state = self.syntax(spec.name, &args[0])?;
                let visibility = state
                    .tree
                    .node(state.node)
                    .and_then(|node| node.visibility)
                    .unwrap_or(3);
                Ok(HostValue::Usize(u64::from(visibility)))
            }
            "view.attributes" => {
                let state = self.syntax(spec.name, &args[0])?;
                let nodes = state
                    .tree
                    .children(state.node)
                    .iter()
                    .copied()
                    .filter(|id| state.tree.kind(*id) == Some(NodeKind::Attribute))
                    .collect();
                Ok(self.push_syntax_list(state.tree.clone(), nodes))
            }
            "view.generics" => {
                let state = self.syntax(spec.name, &args[0])?;
                // The list holds the parameters themselves, not the angle
                // brackets that carry them: a caller reads a parameter's name,
                // and the wrapper has none.
                let mut nodes: Vec<NodeId> = Vec::new();
                for list in self.view_children(&state, NodeKind::Generics) {
                    nodes.extend(
                        state
                            .tree
                            .children(list)
                            .iter()
                            .copied()
                            .filter(|id| state.tree.kind(*id) == Some(NodeKind::GenericParam)),
                    );
                }
                Ok(self.push_syntax_list(state.tree.clone(), nodes))
            }
            "view.fields" => {
                let state = self.view(
                    spec.name,
                    &args[0],
                    &[NodeKind::Struct, NodeKind::Union, NodeKind::Variant],
                )?;
                // A variant's payload is positional or named, so both member
                // kinds are its fields; a struct or union declares named ones.
                let nodes: Vec<NodeId> = state
                    .tree
                    .children(state.node)
                    .iter()
                    .copied()
                    .filter(|id| {
                        matches!(
                            state.tree.kind(*id),
                            Some(NodeKind::Field | NodeKind::TupleField)
                        )
                    })
                    .collect();
                Ok(self.push_syntax_list(state.tree.clone(), nodes))
            }
            "view.variants" => {
                let state = self.view(spec.name, &args[0], &[NodeKind::Enum])?;
                let nodes = self.view_children(&state, NodeKind::Variant);
                Ok(self.push_syntax_list(state.tree.clone(), nodes))
            }
            "view.params" => {
                let state = self.view(
                    spec.name,
                    &args[0],
                    &[NodeKind::Func, NodeKind::TraitMethod, NodeKind::ExternFunc],
                )?;
                let nodes = self.view_children(&state, NodeKind::Param);
                Ok(self.push_syntax_list(state.tree.clone(), nodes))
            }
            "view.field_shape" => {
                let state = self.view(
                    spec.name,
                    &args[0],
                    &[NodeKind::Struct, NodeKind::Union, NodeKind::Variant],
                )?;
                let shape = state
                    .tree
                    .node(state.node)
                    .and_then(|node| node.shape)
                    .unwrap_or(2);
                Ok(HostValue::Usize(u64::from(shape)))
            }
            "view.return_type" => {
                let state = self.view(
                    spec.name,
                    &args[0],
                    &[NodeKind::Func, NodeKind::TraitMethod, NodeKind::ExternFunc],
                )?;
                Ok(self.view_child(&state, NodeKind::Type))
            }
            "view.type_syntax" => {
                let state = self.view(
                    spec.name,
                    &args[0],
                    &[
                        NodeKind::Field,
                        NodeKind::Param,
                        NodeKind::Const,
                        NodeKind::Static,
                        NodeKind::AssocConst,
                    ],
                )?;
                Ok(self.view_child(&state, NodeKind::Type))
            }
            "view.body" => {
                let state = self.view(
                    spec.name,
                    &args[0],
                    &[NodeKind::Func, NodeKind::TraitMethod, NodeKind::ExternFunc],
                )?;
                Ok(self.view_child(&state, NodeKind::Block))
            }
            "view.items" => {
                let state = self.view(
                    spec.name,
                    &args[0],
                    &[
                        NodeKind::Trait,
                        NodeKind::Impl,
                        NodeKind::ExternBlock,
                        NodeKind::Module,
                    ],
                )?;
                let nodes = state
                    .tree
                    .children(state.node)
                    .iter()
                    .copied()
                    .filter(|id| state.tree.kind(*id).is_some_and(NodeKind::is_declaration))
                    .collect();
                Ok(self.push_syntax_list(state.tree.clone(), nodes))
            }
            "view.self_type" => {
                let state = self.view(spec.name, &args[0], &[NodeKind::Impl])?;
                Ok(self.view_child(&state, NodeKind::Type))
            }
            "view.trait_path" => {
                let state = self.view(spec.name, &args[0], &[NodeKind::Impl])?;
                let path = state
                    .tree
                    .children(state.node)
                    .iter()
                    .copied()
                    .find(|id| state.tree.kind(*id) == Some(NodeKind::TraitRef));
                let tokens = path
                    .and_then(|node| state.tree.tokens_of(node))
                    .map(|tokens| tokens.iter().map(|token| TokenBody::leaf(*token)).collect())
                    .unwrap_or_default();
                Ok(self.push_stream(tokens))
            }
            "view.target_type" => {
                let state = self.view(spec.name, &args[0], &[NodeKind::TypeAlias])?;
                Ok(self.view_child(&state, NodeKind::Type))
            }
            "view.value" => {
                let state = self.view(
                    spec.name,
                    &args[0],
                    &[NodeKind::Const, NodeKind::Static, NodeKind::AssocConst],
                )?;
                Ok(self.view_child(&state, NodeKind::Expr))
            }
            "view.attribute_name" => {
                let state = self.view(spec.name, &args[0], &[NodeKind::Attribute])?;
                let name = state
                    .tree
                    .node(state.node)
                    .and_then(|node| node.name)
                    .and_then(|range| state.tree.tokens_of_range(range));
                let Some(token) = name.and_then(|tokens| tokens.first().copied()) else {
                    return Ok(HostValue::Usize(0));
                };
                // The name is a caller token written at the item's source, so the
                // origin is its own span, exactly as `view.attribute_arguments`
                // records the tokens it returns.
                let handle = self.insert_token(TokenBody::leaf(token), Origin::Source(token.span));
                Ok(HostValue::Usize(handle.to_word()))
            }
            "view.attribute_arguments" => {
                let state = self.view(spec.name, &args[0], &[NodeKind::Attribute])?;
                let tokens = state
                    .tree
                    .node(state.node)
                    .and_then(|node| node.arguments)
                    .and_then(|range| state.tree.tokens_of_range(range))
                    .map(|tokens| tokens.iter().map(|token| TokenBody::leaf(*token)).collect())
                    .unwrap_or_default();
                Ok(self.push_stream(tokens))
            }
            "view.path_segments" => {
                let state = self.view(spec.name, &args[0], &[NodeKind::Path])?;
                let nodes = self.view_children(&state, NodeKind::Path);
                Ok(self.push_syntax_list(state.tree.clone(), nodes))
            }
            "view.detail" => {
                let state = self.syntax(spec.name, &args[0])?;
                let detail = state
                    .tree
                    .detail(state.node)
                    .map_or_else(String::new, |detail| {
                        self.interner.resolve(detail).to_owned()
                    });
                Ok(HostValue::Text(detail))
            }
            "parse.cursor" => {
                let kind = parse_kind(self.integer(spec.name, &args[1])?)?;
                let (start, taken, consumed, _tokens) =
                    self.parse_cursor_fragment(spec.name, &args[0], kind)?;
                self.cursor_mut(spec.name, &args[0])?.position = start + taken as u32;
                Ok(HostValue::Usize(consumed as u64))
            }
            "parse.fragment" => {
                let kind = self.integer(spec.name, &args[0])?;
                let kind = parse_kind(kind)?;
                let tokens: Vec<Token> = self
                    .stream_tokens(args[1].clone())
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "a value that is not a live stream",
                    })?
                    .into_iter()
                    .map(|(token, _origin)| token)
                    .collect();
                match seal_parser::try_parse_fragment(
                    kind,
                    &tokens,
                    seal_parser::StopSet::new(),
                    self.interner,
                ) {
                    Ok(fragment) => Ok(HostValue::Usize(fragment.consumed as u64)),
                    Err(error) => Err(HostError::Parse {
                        span: error.span,
                        message: error.message,
                    }),
                }
            }
            "query.resolve_type" => {
                let tokens: Vec<Token> = self
                    .stream_tokens(args[0].clone())
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "a value that is not a live stream",
                    })?
                    .into_iter()
                    .map(|(token, _origin)| token)
                    .collect();
                let ctx = tokens
                    .first()
                    .map_or(SyntaxContextId::ROOT, |token| token.ctx);
                let outcome = self
                    .queries_mut(spec.name)?
                    .resolve_type(&tokens, call_span);
                Ok(self.push_query(spec.name, outcome, ctx, call_span))
            }
            "query.kind" => {
                let kind = self.query_state(spec.name, &args[0])?.kind;
                Ok(HostValue::Usize(kind))
            }
            "query.message" => {
                let message = self.query_state(spec.name, &args[0])?.message.clone();
                Ok(HostValue::Text(message))
            }
            "query.span" => {
                let state = self.query_state(spec.name, &args[0])?;
                if state.kind == QUERY_SPAN {
                    return Ok(HostValue::Usize(state.value));
                }
                Ok(self.push_span(state.span))
            }
            "query.ty" => {
                let state = self.query_state(spec.name, &args[0])?;
                if state.kind != QUERY_TYPE {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an answer that carries no type",
                    });
                }
                Ok(HostValue::Usize(state.value))
            }
            "query.def" => {
                let state = self.query_state(spec.name, &args[0])?;
                if state.kind != QUERY_DEF {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an answer that carries no definition",
                    });
                }
                Ok(HostValue::Usize(state.value))
            }
            "query.def_list" => {
                let state = self.query_state(spec.name, &args[0])?;
                if state.kind != QUERY_DEF_LIST {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an answer that carries no definition list",
                    });
                }
                Ok(HostValue::Usize(state.value))
            }
            "query.bool" => {
                let state = self.query_state(spec.name, &args[0])?;
                if state.kind != QUERY_BOOL {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an answer that carries no boolean",
                    });
                }
                Ok(HostValue::Bool(state.value != 0))
            }
            "query.ty_def" => {
                let state = self.type_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.type_def(state.ty);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.def_kind" => {
                let state = self.def_state(spec.name, &args[0])?;
                let kind = self.queries_mut(spec.name)?.def_kind(state.def);
                Ok(HostValue::Usize(kind))
            }
            "query.def_name" => {
                let state = self.def_state(spec.name, &args[0])?;
                let name = self.queries_mut(spec.name)?.def_name(state.def);
                Ok(HostValue::Text(name))
            }
            "query.def_named" => {
                let state = self.def_state(spec.name, &args[0])?;
                let named = self.queries_mut(spec.name)?.def_named(state.def);
                Ok(HostValue::Bool(named))
            }
            "query.def_fields" => {
                let state = self.def_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.def_fields(state.def);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.def_variants" => {
                let state = self.def_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.def_variants(state.def);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.def_methods" => {
                let state = self.def_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.def_methods(state.def);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.def_type" => {
                let state = self.def_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.def_type(state.def);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.implements" => {
                let state = self.type_state(spec.name, &args[0])?;
                let tokens: Vec<Token> = self
                    .stream_tokens(args[1].clone())
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "a value that is not a live stream",
                    })?
                    .into_iter()
                    .map(|(token, _origin)| token)
                    .collect();
                let outcome = self
                    .queries_mut(spec.name)?
                    .implements(state.ty, &tokens, call_span);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.impls_of" => {
                let tokens: Vec<Token> = self
                    .stream_tokens(args[0].clone())
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "a value that is not a live stream",
                    })?
                    .into_iter()
                    .map(|(token, _origin)| token)
                    .collect();
                let ctx = tokens
                    .first()
                    .map_or(SyntaxContextId::ROOT, |token| token.ctx);
                let outcome = self.queries_mut(spec.name)?.impls_of(&tokens, call_span);
                Ok(self.push_query(spec.name, outcome, ctx, call_span))
            }
            "query.expression_type" => {
                let tokens: Vec<Token> = self
                    .stream_tokens(args[0].clone())
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "a value that is not a live stream",
                    })?
                    .into_iter()
                    .map(|(token, _origin)| token)
                    .collect();
                let ctx = tokens
                    .first()
                    .map_or(SyntaxContextId::ROOT, |token| token.ctx);
                let outcome = self
                    .queries_mut(spec.name)?
                    .expression_type(&tokens, call_span);
                Ok(self.push_query(spec.name, outcome, ctx, call_span))
            }
            "query.const_of" => {
                let state = self.def_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.const_value(state.def);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "config.get" => {
                let key = args[0].as_text().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a key that is not text",
                })?;
                let outcome = self.queries_mut(spec.name)?.config_get(key);
                Ok(self.push_query(spec.name, outcome, SyntaxContextId::ROOT, call_span))
            }
            "config.keys" => {
                let outcome = self.queries_mut(spec.name)?.config_keys();
                Ok(self.push_query(spec.name, outcome, SyntaxContextId::ROOT, call_span))
            }
            "context.call_site" => {
                let context = self.scopes_mut(spec.name)?.call_site();
                self.push_context(context)
            }
            "context.def_site" => {
                let context = self
                    .scopes_mut(spec.name)?
                    .definition()
                    .map_err(|_| HostError::StaleContext { op: spec.name })?;
                self.push_context(context)
            }
            "context.fresh" => {
                let context = self
                    .scopes_mut(spec.name)?
                    .fresh()
                    .map_err(|_| HostError::StaleContext { op: spec.name })?;
                self.push_context(context)
            }
            "context.join" => {
                let left = self.context(spec.name, &args[0])?.context;
                let right = self.context(spec.name, &args[1])?.context;
                let context = self
                    .scopes_mut(spec.name)?
                    .join(left, right)
                    .map_err(|error| match error {
                        seal_expand::HygieneError::Stale => {
                            HostError::StaleContext { op: spec.name }
                        }
                        seal_expand::HygieneError::Foreign => {
                            HostError::ForeignJoin { op: spec.name }
                        }
                    })?;
                self.push_context(context)
            }
            "context.scope_len" => {
                let context = self.context(spec.name, &args[0])?.context;
                let scopes = self
                    .scopes_ref(spec.name)?
                    .scopes(context)
                    .map_err(|_| HostError::StaleContext { op: spec.name })?;
                Ok(HostValue::Usize(scopes.len() as u64))
            }
            "context.scope_at" => {
                let context = self.context(spec.name, &args[0])?.context;
                let index = self.integer(spec.name, &args[1])?;
                let scopes = self
                    .scopes_ref(spec.name)?
                    .scopes(context)
                    .map_err(|_| HostError::StaleContext { op: spec.name })?;
                let Some(scope) = scopes.get(index as usize) else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an index past the end of the scope list",
                    });
                };
                Ok(HostValue::Usize(u64::from(*scope)))
            }
            "context.site_len" => {
                let context = self.context(spec.name, &args[0])?.context;
                let sites = self
                    .scopes_ref(spec.name)?
                    .def_sites(context)
                    .map_err(|_| HostError::StaleContext { op: spec.name })?;
                Ok(HostValue::Usize(sites.len() as u64))
            }
            "context.site_at" => {
                let context = self.context(spec.name, &args[0])?.context;
                let index = self.integer(spec.name, &args[1])?;
                let sites = self
                    .scopes_ref(spec.name)?
                    .def_sites(context)
                    .map_err(|_| HostError::StaleContext { op: spec.name })?;
                let Some(site) = sites.get(index as usize) else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an index past the end of the definition-site list",
                    });
                };
                Ok(HostValue::Usize(u64::from(*site)))
            }
            "context.strip" => {
                let context = self.context(spec.name, &args[0])?.context;
                let stripped = self
                    .scopes_mut(spec.name)?
                    .strip(context)
                    .map_err(|_| HostError::StaleContext { op: spec.name })?;
                self.push_context(stripped)
            }
            "context.token" => {
                let handle = self.token(spec.name, &args[0])?;
                let ctx = self.token_at(spec.name, handle)?.token().ctx;
                self.push_context(ctx)
            }
            "context.with_token" => {
                let handle = self.token(spec.name, &args[0])?;
                let context = self.context(spec.name, &args[1])?.context;
                let slot = self.token_at(spec.name, handle)?.clone();
                let span = slot.span();
                // A group keeps its content; only the token the boundary reads
                // carries the context the macro chose.
                let body = match slot.body {
                    TokenBody::Leaf(token) => TokenBody::Leaf(Token {
                        ctx: context,
                        ..token
                    }),
                    TokenBody::Group {
                        span,
                        delimiter,
                        inner,
                    } => TokenBody::Group {
                        span,
                        delimiter,
                        inner,
                    },
                    TokenBody::Trivia { kind, span } => TokenBody::Trivia { kind, span },
                };
                let new = self.insert_token(body, Origin::Contextual { site: span, span });
                Ok(HostValue::Usize(new.to_word()))
            }
            "context.ident" => {
                let name = args[0].as_text().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a name that is not text",
                })?;
                let context = self.context(spec.name, &args[1])?.context;
                let span = if args[2].as_usize() == Some(0) {
                    call_span
                } else {
                    self.required_span(spec.name, &args[2])?
                };
                let mut tokens = self.lex_text(name, spec.name)?;
                if tokens.len() != 1 || !matches!(tokens[0].kind, TokenKind::Ident(_)) {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a name that is not one identifier",
                    });
                }
                let mut token = tokens.remove(0);
                token.ctx = context;
                token.span = span;
                let handle = self.insert_token(
                    TokenBody::leaf(token),
                    Origin::Contextual { site: span, span },
                );
                Ok(HostValue::Usize(handle.to_word()))
            }
            "expand.resolve" => {
                let Some(tokens) = self.stream_tokens(args[0].clone()) else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a value that is not a live stream",
                    });
                };
                let span = self.required_span(spec.name, &args[1])?;
                let tokens: Vec<seal_lexer::Token> =
                    tokens.into_iter().map(|(token, _origin)| token).collect();
                let outcome = self.expansions_mut(spec.name)?.resolve(&tokens, span);
                let state = match outcome {
                    ResolveOutcome::Resolved(reference) => ExpandOutcomeState {
                        kind: 0,
                        reference: Some(self.macro_refs.insert(reference)),
                        tokens: None,
                        form: None,
                        message: String::new(),
                        diagnostics: None,
                    },
                    ResolveOutcome::NotFound(message) => ExpandOutcomeState {
                        kind: 1,
                        reference: None,
                        tokens: None,
                        form: None,
                        message,
                        diagnostics: None,
                    },
                    ResolveOutcome::Ambiguous(message) => ExpandOutcomeState {
                        kind: 2,
                        reference: None,
                        tokens: None,
                        form: None,
                        message,
                        diagnostics: None,
                    },
                };
                Ok(self.push_expand_outcome(state))
            }
            "expand.info" => {
                let reference = self.macro_reference(spec.name, &args[0])?;
                let facts =
                    self.expansions_mut(spec.name)?
                        .info(reference)
                        .ok_or(HostError::Invalid {
                            op: spec.name,
                            detail: "a reference the compiler did not produce",
                        })?;
                Ok(HostValue::Usize(self.macro_infos.insert(facts).to_word()))
            }
            "expand.run" => {
                let reference = self.macro_reference(spec.name, &args[0])?;
                let arguments = self.tokens_of(spec.name, &args[1])?;
                let attachment = self.tokens_of(spec.name, &args[2])?;
                let has_attachment = matches!(&args[3], HostValue::Bool(true));
                let attachment = has_attachment.then_some(attachment.as_slice());
                let run = self
                    .expansions_mut(spec.name)?
                    .expand(reference, &arguments, attachment);
                let outcome = match run {
                    Ok(run) => {
                        let handle = self
                            .push_stream(run.tokens.iter().copied().map(TokenBody::leaf).collect());
                        let tokens = Handle::from_word(handle.as_usize().unwrap_or_default());
                        let diagnostics = if run.diagnostics.is_empty() {
                            None
                        } else {
                            let handles = run
                                .diagnostics
                                .into_iter()
                                .map(|diagnostic| self.reported.insert(diagnostic))
                                .collect();
                            Some(self.diagnostic_lists.insert(handles))
                        };
                        let reference = self.macro_refs.insert(reference);
                        self.push_expand_outcome(ExpandOutcomeState {
                            kind: 0,
                            reference: Some(reference),
                            tokens,
                            form: None,
                            message: String::new(),
                            diagnostics,
                        })
                    }
                    Err(failure) => self.failed_outcome(failure),
                };
                Ok(outcome)
            }
            "expand.outcome_kind" => {
                let state = self.expand_outcome(spec.name, &args[0])?;
                Ok(HostValue::Usize(state.kind))
            }
            "expand.outcome_ref" => {
                let state = self.expand_outcome(spec.name, &args[0])?;
                Ok(HostValue::Usize(
                    state.reference.map(|handle| handle.to_word()).unwrap_or(0),
                ))
            }
            "expand.outcome_tokens" => {
                let state = self.expand_outcome(spec.name, &args[0])?;
                Ok(HostValue::Usize(
                    state.tokens.map(|handle| handle.to_word()).unwrap_or(0),
                ))
            }
            "expand.outcome_form" => {
                let state = self.expand_outcome(spec.name, &args[0])?;
                Ok(HostValue::Usize(
                    state.form.map(|form| form.tag()).unwrap_or(0),
                ))
            }
            "expand.outcome_message" => {
                let state = self.expand_outcome(spec.name, &args[0])?;
                Ok(HostValue::Text(state.message.clone()))
            }
            "expand.outcome_diagnostics" => {
                let state = self.expand_outcome(spec.name, &args[0])?;
                Ok(HostValue::Usize(
                    state
                        .diagnostics
                        .map(|handle| handle.to_word())
                        .unwrap_or(0),
                ))
            }
            "expand.diag_len" => {
                let list = self.diagnostic_list(spec.name, &args[0])?;
                Ok(HostValue::Usize(list.len() as u64))
            }
            "expand.diag_at" => {
                let list = self.diagnostic_list(spec.name, &args[0])?;
                let index = self.integer(spec.name, &args[1])?;
                Ok(HostValue::Usize(
                    list.get(index as usize)
                        .map(|handle| handle.to_word())
                        .unwrap_or(0),
                ))
            }
            "expand.info_engine" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(HostValue::Usize(facts.engine.tag()))
            }
            "expand.info_name" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(HostValue::Text(facts.name.clone()))
            }
            "expand.info_form" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(HostValue::Usize(facts.form.tag()))
            }
            "expand.info_mode" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(HostValue::Usize(facts.mode.tag()))
            }
            "expand.info_api" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(HostValue::Usize(facts.api as u64))
            }
            "expand.info_steps" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(HostValue::UInt(facts.budget_steps as u128))
            }
            "expand.info_heap" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(HostValue::UInt(facts.budget_heap as u128))
            }
            "expand.info_span" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(self.push_span(facts.span))
            }
            "expand.info_helper_len" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(HostValue::Usize(facts.helpers.len() as u64))
            }
            "expand.info_helper_at" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                let index = self.integer(spec.name, &args[1])?;
                Ok(HostValue::Text(
                    facts
                        .helpers
                        .get(index as usize)
                        .cloned()
                        .unwrap_or_default(),
                ))
            }
            "expand.info_capability_len" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                Ok(HostValue::Usize(facts.capabilities.len() as u64))
            }
            "expand.info_capability_at" => {
                let facts = self.macro_info(spec.name, &args[0])?;
                let index = self.integer(spec.name, &args[1])?;
                Ok(HostValue::Text(
                    facts
                        .capabilities
                        .get(index as usize)
                        .cloned()
                        .unwrap_or_default(),
                ))
            }
            "env.get" => {
                let name = args[0].as_text().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a name that is not text",
                })?;
                let outcome = self.queries_mut(spec.name)?.env_get(name);
                Ok(self.push_query(spec.name, outcome, SyntaxContextId::ROOT, call_span))
            }
            "source.read" => {
                let path = args[0].as_text().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a path that is not text",
                })?;
                let outcome = self.queries_mut(spec.name)?.source_read(path);
                Ok(self.push_query(spec.name, outcome, SyntaxContextId::ROOT, call_span))
            }
            "target.os" => {
                self.record_read("target");
                Ok(HostValue::Text(self.target.os.clone()))
            }
            "target.arch" => {
                self.record_read("target");
                Ok(HostValue::Text(self.target.arch.clone()))
            }
            "target.triple" => {
                self.record_read("target");
                Ok(HostValue::Text(self.target.triple.clone()))
            }
            "target.pointer_width" => {
                self.record_read("target");
                Ok(HostValue::Usize(u64::from(self.target.pointer_width)))
            }
            "target.endian" => {
                self.record_read("target");
                Ok(HostValue::Usize(u64::from(self.target.endian)))
            }
            "build.debug_assertions" => {
                self.record_read("build");
                Ok(HostValue::Bool(self.target.build.debug_assertions))
            }
            "build.test" => {
                self.record_read("build");
                Ok(HostValue::Bool(self.target.build.test))
            }
            "build.bench" => {
                self.record_read("build");
                Ok(HostValue::Bool(self.target.build.bench))
            }
            "budget.remaining_steps" => {
                self.record_read("budget");
                Ok(HostValue::UInt(u128::from(self.remaining.steps)))
            }
            "budget.remaining_heap" => {
                self.record_read("budget");
                Ok(HostValue::UInt(u128::from(self.remaining.heap_bytes)))
            }
            "budget.remaining_host_calls" => {
                self.record_read("budget");
                Ok(HostValue::UInt(u128::from(self.remaining.host_calls)))
            }
            "trace.event" => {
                self.record_read("trace");
                Ok(HostValue::Bool(true))
            }
            "query.text" => {
                let state = self.query_state(spec.name, &args[0])?;
                if state.kind != QUERY_TEXT {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an answer that carries no text",
                    });
                }
                Ok(HostValue::Text(state.message.clone()))
            }
            "query.config_kind" => {
                let value = self.config_value(spec.name, &args[0])?;
                Ok(HostValue::Usize(value.tag()))
            }
            "query.config_text" => match self.config_value(spec.name, &args[0])? {
                ConfigValue::Text(value) => Ok(HostValue::Text(value.clone())),
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a configuration value that is not text",
                }),
            },
            "query.config_int" => match self.config_value(spec.name, &args[0])? {
                ConfigValue::Integer(value) => Ok(HostValue::Int(*value)),
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a configuration value that is not an integer",
                }),
            },
            "query.config_bool" => match self.config_value(spec.name, &args[0])? {
                ConfigValue::Boolean(value) => Ok(HostValue::Bool(*value)),
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a configuration value that is not a boolean",
                }),
            },
            "query.config_len" => match self.config_value(spec.name, &args[0])? {
                ConfigValue::List(values) => Ok(HostValue::Usize(values.len() as u64)),
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a configuration value that is not a list",
                }),
            },
            "query.config_at" => {
                let values = match self.config_value(spec.name, &args[0])? {
                    ConfigValue::List(values) => values,
                    _ => {
                        return Err(HostError::Invalid {
                            op: spec.name,
                            detail: "a configuration value that is not a list",
                        });
                    }
                };
                let index = usize::try_from(self.integer(spec.name, &args[1])?).map_err(|_| {
                    HostError::Invalid {
                        op: spec.name,
                        detail: "an index outside the platform's range",
                    }
                })?;
                let value = values.get(index).cloned().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a configuration index past the end of the list",
                })?;
                let tag = value.tag();
                let handle = self.configs.insert(value);
                let state = QueryState {
                    kind: QUERY_CONFIG,
                    value: handle.to_word(),
                    extra: tag,
                    message: String::new(),
                    span: call_span,
                };
                Ok(HostValue::Usize(self.queries.insert(state).to_word()))
            }
            "query.const_kind" => {
                let value = self.const_value(spec.name, &args[0])?;
                Ok(HostValue::Usize(value.tag()))
            }
            "query.const_bool" => match self.const_value(spec.name, &args[0])? {
                ConstValue::Bool(value) => Ok(HostValue::Bool(*value)),
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a constant that is not a boolean",
                }),
            },
            "query.const_char" => match self.const_value(spec.name, &args[0])? {
                ConstValue::Char(value) => Ok(HostValue::Char(*value)),
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a constant that is not a character",
                }),
            },
            "query.const_int" => match self.const_value(spec.name, &args[0])? {
                ConstValue::Int(value) => Ok(HostValue::Int(*value)),
                ConstValue::Uint(value) => {
                    i128::try_from(*value)
                        .map(HostValue::Int)
                        .map_err(|_| HostError::Invalid {
                            op: spec.name,
                            detail: "an unsigned constant too wide for i128",
                        })
                }
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a constant that is not an integer",
                }),
            },
            "query.const_uint" => match self.const_value(spec.name, &args[0])? {
                ConstValue::Uint(value) => Ok(HostValue::UInt(*value)),
                ConstValue::Int(value) => {
                    u128::try_from(*value)
                        .map(HostValue::UInt)
                        .map_err(|_| HostError::Invalid {
                            op: spec.name,
                            detail: "a negative constant has no unsigned value",
                        })
                }
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a constant that is not an integer",
                }),
            },
            "query.const_float_bits" => match self.const_value(spec.name, &args[0])? {
                ConstValue::Float(value) => Ok(HostValue::UInt(u128::from(value.to_bits()))),
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a constant that is not a float",
                }),
            },
            "query.const_text" => match self.const_value(spec.name, &args[0])? {
                ConstValue::Str(value) => Ok(HostValue::Text(value.clone())),
                _ => Err(HostError::Invalid {
                    op: spec.name,
                    detail: "a constant that is not a string",
                }),
            },
            "query.def_visibility" => {
                let state = self.def_state(spec.name, &args[0])?;
                let visibility = self.queries_mut(spec.name)?.def_visibility(state.def);
                Ok(HostValue::Usize(visibility))
            }
            "query.def_span" => {
                let state = self.def_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.def_span(state.def);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.def_name_span" => {
                let state = self.def_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.def_name_span(state.def);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.def_has_docs" => {
                let state = self.def_state(spec.name, &args[0])?;
                let has_docs = self.queries_mut(spec.name)?.def_has_docs(state.def);
                Ok(HostValue::Bool(has_docs))
            }
            "query.def_docs" => {
                let state = self.def_state(spec.name, &args[0])?;
                let docs = self.queries_mut(spec.name)?.def_docs(state.def);
                Ok(HostValue::Text(docs))
            }
            "query.def_attribute_count" => {
                let state = self.def_state(spec.name, &args[0])?;
                let count = self.queries_mut(spec.name)?.def_attribute_count(state.def);
                Ok(HostValue::Usize(count))
            }
            "query.def_declared_type" => {
                let state = self.def_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.def_declared_type(state.def);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.type_is_copy" | "query.type_needs_drop" | "query.type_is_sized" => {
                let state = self.type_state(spec.name, &args[0])?;
                let outcome = match spec.name {
                    "query.type_is_copy" => self.queries_mut(spec.name)?.type_is_copy(state.ty),
                    "query.type_needs_drop" => {
                        self.queries_mut(spec.name)?.type_needs_drop(state.ty)
                    }
                    _ => self.queries_mut(spec.name)?.type_is_sized(state.ty),
                };
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "query.module_items" | "query.resolve_definition" => {
                let tokens: Vec<Token> = self
                    .stream_tokens(args[0].clone())
                    .ok_or(HostError::Invalid {
                        op: spec.name,
                        detail: "a value that is not a live stream",
                    })?
                    .into_iter()
                    .map(|(token, _origin)| token)
                    .collect();
                let ctx = tokens
                    .first()
                    .map_or(SyntaxContextId::ROOT, |token| token.ctx);
                let outcome = if spec.name == "query.module_items" {
                    self.queries_mut(spec.name)?
                        .module_items(&tokens, call_span)
                } else {
                    self.queries_mut(spec.name)?
                        .resolve_definition(&tokens, call_span)
                };
                Ok(self.push_query(spec.name, outcome, ctx, call_span))
            }
            "query.def_list_len" => {
                let len = self.def_list(spec.name, &args[0])?.len();
                Ok(HostValue::Usize(len as u64))
            }
            "query.def_list_at" => {
                let list = self.def_list(spec.name, &args[0])?;
                let index = usize::try_from(self.integer(spec.name, &args[1])?).map_err(|_| {
                    HostError::Invalid {
                        op: spec.name,
                        detail: "an index outside the platform's range",
                    }
                })?;
                let handle = list.get(index).ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a definition index past the end of the list",
                })?;
                Ok(HostValue::Usize(handle.to_word()))
            }
            "query.size" | "query.align" => {
                let state = self.query_state(spec.name, &args[0])?;
                if state.kind != QUERY_LAYOUT {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an answer that carries no layout",
                    });
                }
                Ok(HostValue::Usize(if spec.name == "query.size" {
                    state.value
                } else {
                    state.extra
                }))
            }
            "query.ty_name" => {
                let state = self.type_state(spec.name, &args[0])?;
                let name = self.queries_mut(spec.name)?.type_name(state.ty);
                Ok(HostValue::Text(name))
            }
            "query.ty_source" => {
                let state = self.type_state(spec.name, &args[0])?;
                let source = self.queries_mut(spec.name)?.type_source(state.ty);
                self.source_stream(spec.name, &source, state.ctx, state.span)
            }
            "query.ty_layout" => {
                let state = self.type_state(spec.name, &args[0])?;
                let outcome = self.queries_mut(spec.name)?.type_layout(state.ty);
                Ok(self.push_query(spec.name, outcome, state.ctx, state.span))
            }
            "token.empty" => Ok(self.push_stream(Vec::new())),
            "token.quote" => {
                let text = args[0].as_text().unwrap_or_default().to_owned();
                self.quoted(spec.name, &text, call_span)
            }
            "token.quote_bool" => {
                let value = args[0].as_bool().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a value that is not a boolean",
                })?;
                let kind = if value {
                    TokenKind::True
                } else {
                    TokenKind::False
                };
                self.quote_tokens(
                    spec.name,
                    vec![Token::new(kind, call_span, false)],
                    call_span,
                )
            }
            "token.quote_char" => {
                let value = args[0].as_char().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a value that is not a character",
                })?;
                self.quote_tokens(
                    spec.name,
                    vec![Token::new(TokenKind::Char(value), call_span, false)],
                    call_span,
                )
            }
            "token.quote_str" => {
                let text = args[0].as_text().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a value that is not text",
                })?;
                // The token holds the unescaped contents, so a quote or a
                // backslash inside the text is rendered by the printer that
                // writes source back, exactly as the lexer would read it.
                let contents = self.interner.intern(text);
                self.quote_tokens(
                    spec.name,
                    vec![Token::new(TokenKind::Str(contents), call_span, false)],
                    call_span,
                )
            }
            "token.quote_int" => {
                let value = args[0].as_int().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a value that is not a signed integer",
                })?;
                let mut tokens = Vec::new();
                // A literal's token holds the magnitude; a negative value is the
                // sign token followed by it, exactly as the source writes it.
                if value < 0 {
                    tokens.push(Token::new(TokenKind::Minus, call_span, false));
                }
                tokens.push(Token::new(
                    TokenKind::Int {
                        value: value.unsigned_abs(),
                        base: NumericBase::Decimal,
                        suffix: Some(NumericSuffix::I128),
                    },
                    call_span,
                    false,
                ));
                self.quote_tokens(spec.name, tokens, call_span)
            }
            "token.quote_uint" => {
                let value = args[0].as_uint().ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a value that is not an unsigned integer",
                })?;
                let tokens = vec![Token::new(
                    TokenKind::Int {
                        value,
                        base: NumericBase::Decimal,
                        suffix: Some(NumericSuffix::U128),
                    },
                    call_span,
                    false,
                )];
                self.quote_tokens(spec.name, tokens, call_span)
            }
            "token.quote_usize" => {
                let value = self.integer(spec.name, &args[0])?;
                let tokens = vec![Token::new(
                    TokenKind::Int {
                        value: u128::from(value),
                        base: NumericBase::Decimal,
                        suffix: Some(NumericSuffix::Usize),
                    },
                    call_span,
                    false,
                )];
                self.quote_tokens(spec.name, tokens, call_span)
            }
            "list.new" => {
                self.stats.lists += 1;
                let handle = self.lists.insert(Vec::new());
                Ok(HostValue::Usize(handle.to_word()))
            }
            "list.push" => {
                let stream = self.stream_handle(spec.name, &args[1])?;
                let list = self.handle_of(spec.name, &args[0], HandleKind::StreamList)?;
                let entries = self.lists.get_mut(list).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                entries.push(stream);
                Ok(HostValue::Usize(entries.len() as u64))
            }
            "list.len" => {
                let list = self.handle_of(spec.name, &args[0], HandleKind::StreamList)?;
                let entries = self.lists.get(list).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                Ok(HostValue::Usize(entries.len() as u64))
            }
            "list.at" => {
                let index = self.integer(spec.name, &args[1])?;
                let list = self.handle_of(spec.name, &args[0], HandleKind::StreamList)?;
                let entries = self.lists.get(list).map_err(|error| {
                    HostError::from_handle(spec.name, error, "a handle it did not create")
                })?;
                let Some(handle) = entries.get(index as usize).copied() else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an index past the end of the list",
                    });
                };
                Ok(HostValue::Usize(handle.to_word()))
            }
            "token.lex" => {
                let text = args[0].as_text().unwrap_or_default().to_owned();
                self.lex(&text, call_span)
            }
            "token.len" => {
                let stream = self.stream(spec.name, &args[0])?;
                Ok(HostValue::Usize(u64::from(stream.len)))
            }
            "token.is_empty" => {
                let stream = self.stream(spec.name, &args[0])?;
                Ok(HostValue::Bool(stream.is_empty()))
            }
            "token.at" => {
                let index = self.integer(spec.name, &args[1])?;
                let stream = self.stream_handle(spec.name, &args[0])?;
                let len = self.stream_len(spec.name, stream)?;
                if index >= u64::from(len) {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an index past the end of the stream",
                    });
                }
                let (handle, respan) = self.handle_at(spec.name, stream, index as u32, None)?;
                let handle = match respan {
                    Some(span) => self.respan_copy(spec.name, handle, span)?,
                    None => handle,
                };
                Ok(HostValue::Usize(handle.to_word()))
            }
            "token.stream" => {
                let handle = self.token(spec.name, &args[0])?;
                Ok(self.push_stream_handles(vec![handle]))
            }
            "token.kind" => {
                let handle = self.token(spec.name, &args[0])?;
                let token = self.token_at(spec.name, handle)?;
                Ok(HostValue::Usize(token.tag()))
            }
            "token.text" => {
                let handle = self.token(spec.name, &args[0])?;
                let text = self.token_text(spec.name, handle)?;
                Ok(HostValue::Text(text))
            }
            "token.span" => {
                let handle = self.token(spec.name, &args[0])?;
                let span = self.token_at(spec.name, handle)?.token().span;
                Ok(self.push_span(span))
            }
            "token.respan" => {
                let span = self.span_of(args[1].clone()).ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a value that is not a span",
                })?;
                let source = self.shape(spec.name, &args[0])?;
                let node = StreamNode::respan(source, span);
                let node = self.collapse(spec.name, node)?;
                Ok(HostValue::Usize(self.push_node(node).to_word()))
            }
            "invocation.span" => {
                let Some(span) = self.call_span else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "an invocation without a call site",
                    });
                };
                Ok(self.push_span(span))
            }
            "token.slice" => {
                let start = self.integer(spec.name, &args[1])?;
                let end = self.integer(spec.name, &args[2])?;
                let source = self.shape(spec.name, &args[0])?;
                if start > end || end > u64::from(source.len) {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a range outside the stream",
                    });
                }
                let (start, end) = (start as u32, end as u32);
                let boundary = if start == 0 {
                    source.boundary
                } else {
                    let (previous, respan) =
                        self.handle_at(spec.name, source.handle, start - 1, None)?;
                    let span = self.token_at(spec.name, previous)?.token().span;
                    self.empty_after(respan.unwrap_or(span))
                };
                let mut slice = StreamNode::slice(source, start, end);
                slice.boundary = boundary;
                let slice = self.collapse(spec.name, slice)?;
                Ok(HostValue::Usize(self.push_node(slice).to_word()))
            }
            "token.balanced" => {
                let stream = self.stream_handle(spec.name, &args[0])?;
                let len = self.stream_len(spec.name, stream)?;
                let mut flat = Vec::with_capacity(len as usize);
                self.flatten(spec.name, stream, 0, &mut flat)?;
                // A group token is flattened into its open token, its content,
                // and its close token, so walking the flat list answers for the
                // whole stream: an opener pushes, a closer must pop the same
                // kind, and the stack must be empty at the end. A splice that
                // closes early escapes its group even when the total is zero.
                let mut open: Vec<TokenKind> = Vec::new();
                for (token, _origin) in &flat {
                    match token.kind {
                        TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                            open.push(token.kind);
                        }
                        TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                            let expected = match token.kind {
                                TokenKind::RParen => TokenKind::LParen,
                                TokenKind::RBracket => TokenKind::LBracket,
                                _ => TokenKind::LBrace,
                            };
                            if open.pop() != Some(expected) {
                                return Ok(HostValue::Bool(false));
                            }
                        }
                        _ => {}
                    }
                }
                Ok(HostValue::Bool(open.is_empty()))
            }
            "token.concat" => {
                let left = self.shape(spec.name, &args[0])?;
                let right = self.shape(spec.name, &args[1])?;
                let node = StreamNode::concat(left, right).ok_or(HostError::Invalid {
                    op: spec.name,
                    detail: "a stream longer than the boundary can count",
                })?;
                let node = self.collapse(spec.name, node)?;
                Ok(HostValue::Usize(self.push_node(node).to_word()))
            }
            "token.group" => {
                let inner = self.stream_handle(spec.name, &args[0])?;
                let len = self.stream_len(spec.name, inner)?;
                let mut group_span = call_span;
                if len > 0 {
                    let (first, first_respan) = self.handle_at(spec.name, inner, 0, None)?;
                    let (last, last_respan) = self.handle_at(spec.name, inner, len - 1, None)?;
                    let first = self.token_at(spec.name, first)?.token().span;
                    let last = self.token_at(spec.name, last)?.token().span;
                    group_span = first_respan
                        .unwrap_or(first)
                        .cover(last_respan.unwrap_or(last));
                }
                let token = TokenBody::grouped(group_span, Delimiter::Paren, inner);
                let handle = self.insert_token(
                    token,
                    Origin::Expanded {
                        site: call_span,
                        span: group_span,
                    },
                );
                let boundary = self.empty_at(self.token_at(spec.name, handle)?.token().span);
                Ok(self.push_stream_at(vec![handle], boundary))
            }
            "token.to_text" => {
                let stream = self.stream_handle(spec.name, &args[0])?;
                let len = self.stream_len(spec.name, stream)?;
                let mut flat = Vec::with_capacity(len as usize);
                self.flatten(spec.name, stream, 0, &mut flat)?;
                let tokens: Vec<Token> = flat.into_iter().map(|(token, _)| token).collect();
                Ok(HostValue::Text(print_tokens(&tokens, self.interner)))
            }
            "span.start" => Ok(HostValue::Usize(
                self.span(spec.name, &args[0])?.lo().to_u32() as u64,
            )),
            "span.end" => Ok(HostValue::Usize(
                self.span(spec.name, &args[0])?.hi().to_u32() as u64,
            )),
            "span.file" => Ok(HostValue::Usize(
                self.span(spec.name, &args[0])?.file().index() as u64,
            )),
            "span.is_empty" => {
                let span = self.span(spec.name, &args[0])?;
                Ok(HostValue::Bool(span.lo() == span.hi()))
            }
            "span.line" | "span.column" => {
                let span = self.span(spec.name, &args[0])?;
                let Some((_, start, _)) = self.source_map.line_col(span) else {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "a span that is not in the source map",
                    });
                };
                let value = if spec.name == "span.line" {
                    start.line
                } else {
                    start.column
                };
                Ok(HostValue::Usize(u64::from(value)))
            }
            "span.join" => {
                let left = self.span(spec.name, &args[0])?;
                let right = self.span(spec.name, &args[1])?;
                if left.file() != right.file() {
                    return Err(HostError::Invalid {
                        op: spec.name,
                        detail: "two spans in different files",
                    });
                }
                Ok(self.push_span(left.cover(right)))
            }
            "span.text" => {
                let span = self.span(spec.name, &args[0])?;
                Ok(HostValue::Text(self.source_text(span)))
            }
            _ => Err(HostError::Unsupported { op: spec.name }),
        }
    }

    /// Lexes `text` into a synthetic file and returns a stream handle.
    ///
    /// The file is registered under a name derived from a per-kernel counter and
    /// always gets a fresh id, so the text a token reports later is the text that
    /// was lexed even when the session's source map already holds a file with the
    /// same name. The lexer's trailing `Eof` is not part of the stream: it marks
    /// the end of input, which a stream already is.
    fn lex(&mut self, text: &str, site: Span) -> Result<HostValue, HostError> {
        let tokens = self
            .lex_text(text, "token.lex")?
            .into_iter()
            .map(TokenBody::leaf)
            .collect();
        Ok(self.push_generated_stream(tokens, site))
    }

    /// Lexes `text` into a stream whose tokens carry the invocation's context.
    ///
    /// This is where a template's text becomes tokens. Without a context the
    /// operation is refused, because a token that resolved in the caller's scope
    /// would capture its names.
    fn quoted(&mut self, op: &'static str, text: &str, span: Span) -> Result<HostValue, HostError> {
        let tokens = self.lex_text(text, op)?;
        self.quote_tokens(op, tokens, span)
    }

    /// Stamps quoted tokens with the invocation's context and its span.
    ///
    /// Every scalar constructor goes through here: the token is built from the
    /// value directly, so there is no text to parse twice and no spelling the
    /// lexer could reject.
    fn quote_tokens(
        &mut self,
        op: &'static str,
        tokens: Vec<Token>,
        span: Span,
    ) -> Result<HostValue, HostError> {
        let Some(ctx) = self.quote_context else {
            return Err(HostError::Invalid {
                op,
                detail: "an invocation without a definition site",
            });
        };
        let tokens = tokens
            .into_iter()
            .map(|token| Token { ctx, span, ..token })
            .map(TokenBody::leaf)
            .collect();
        Ok(self.push_generated_stream(tokens, span))
    }

    /// Returns the provider, or the refusal an unconfigured kernel raises.
    fn queries_mut(&mut self, op: &'static str) -> Result<&mut (dyn Queries + 'a), HostError> {
        match self.provider.as_mut() {
            Some(provider) => Ok(&mut **provider),
            None => Err(HostError::Invalid {
                op,
                detail: "a build without type queries",
            }),
        }
    }

    /// Returns the compiler behind programmatic expansion.
    fn expansions_mut(
        &mut self,
        op: &'static str,
    ) -> Result<&mut (dyn Expansions + 'a), HostError> {
        match self.expansions.as_mut() {
            Some(expansions) => Ok(&mut **expansions),
            None => Err(HostError::Invalid {
                op,
                detail: "a build without programmatic expansion",
            }),
        }
    }

    /// Stores one expansion outcome and returns its handle word.
    fn push_expand_outcome(&mut self, state: ExpandOutcomeState) -> HostValue {
        HostValue::Usize(self.expand_outcomes.insert(state).to_word())
    }

    /// Returns the compiler behind context operations.
    fn scopes_mut(&mut self, op: &'static str) -> Result<&mut (dyn ScopeOps + 'a), HostError> {
        match self.scopes.as_mut() {
            Some(scopes) => Ok(&mut **scopes),
            None => Err(HostError::Invalid {
                op,
                detail: "a build without a hygiene table",
            }),
        }
    }

    /// Returns the compiler behind context operations, for a read.
    fn scopes_ref(&self, op: &'static str) -> Result<&(dyn ScopeOps + 'a), HostError> {
        match self.scopes.as_ref() {
            Some(scopes) => Ok(&**scopes),
            None => Err(HostError::Invalid {
                op,
                detail: "a build without a hygiene table",
            }),
        }
    }

    /// Validates a `Context` argument and returns its state.
    ///
    /// The session check is what makes a context from a finished table `E2340`
    /// instead of a silent resolution against whatever reused the index.
    fn context(&self, op: &'static str, value: &HostValue) -> Result<ContextState, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Context)?;
        let state = *self
            .contexts
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a context it did not create"))?;
        let session = self.scopes_ref(op)?.session();
        if state.session != session {
            return Err(HostError::StaleContext { op });
        }
        Ok(state)
    }

    /// Stores one context and returns its handle word.
    fn push_context(&mut self, context: SyntaxContextId) -> Result<HostValue, HostError> {
        let session = self.scopes.as_ref().map_or(0, |scopes| scopes.session());
        Ok(HostValue::Usize(
            self.contexts
                .insert(ContextState { session, context })
                .to_word(),
        ))
    }

    /// Builds a failed expansion outcome from one failure.
    fn failed_outcome(&mut self, failure: ExpandFailure) -> HostValue {
        let mut state = ExpandOutcomeState {
            kind: 0,
            reference: None,
            tokens: None,
            form: None,
            message: String::new(),
            diagnostics: None,
        };
        match failure {
            ExpandFailure::NotFound => state.kind = 1,
            ExpandFailure::Ambiguous => state.kind = 2,
            ExpandFailure::WrongForm(form) => {
                state.kind = 3;
                state.form = Some(form);
            }
            ExpandFailure::Denied(message) => {
                state.kind = 4;
                state.message = message;
            }
            ExpandFailure::Cycle(message) => {
                state.kind = 5;
                state.message = message;
            }
            ExpandFailure::Failed(diagnostics) => {
                state.kind = 6;
                let handles: Vec<Handle> = diagnostics
                    .into_iter()
                    .map(|diagnostic| self.reported.insert(diagnostic))
                    .collect();
                state.diagnostics = Some(self.diagnostic_lists.insert(handles));
            }
            ExpandFailure::Limit(message) => {
                state.kind = 7;
                state.message = message;
            }
        }
        self.push_expand_outcome(state)
    }

    /// Resolves a required span argument.
    fn required_span(&self, op: &'static str, value: &HostValue) -> Result<Span, HostError> {
        self.span_of(value.clone()).ok_or(HostError::Invalid {
            op,
            detail: "a value that is not a live span",
        })
    }

    /// Resolves a stream argument to the tokens it holds.
    ///
    /// A stream is flat at the boundary, so the sequence is exactly the tokens
    /// the macro passed, with the contexts the callee will see.
    fn tokens_of(&self, op: &'static str, value: &HostValue) -> Result<Vec<Token>, HostError> {
        self.stream_tokens(value.clone())
            .map(|tokens| tokens.into_iter().map(|(token, _origin)| token).collect())
            .ok_or(HostError::Invalid {
                op,
                detail: "a value that is not a live stream",
            })
    }

    /// Returns the reference a live `MacroRef` handle names.
    fn macro_reference(&self, op: &'static str, value: &HostValue) -> Result<u64, HostError> {
        let handle = self.handle_of(op, value, HandleKind::MacroRef)?;
        self.macro_refs
            .get(handle)
            .copied()
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a live `MacroInfo` argument.
    fn macro_info(&self, op: &'static str, value: &HostValue) -> Result<&MacroFacts, HostError> {
        let handle = self.handle_of(op, value, HandleKind::MacroInfo)?;
        self.macro_infos
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a live `ExpandOutcome` argument.
    fn expand_outcome(
        &self,
        op: &'static str,
        value: &HostValue,
    ) -> Result<&ExpandOutcomeState, HostError> {
        let handle = self.handle_of(op, value, HandleKind::ExpandOutcome)?;
        self.expand_outcomes
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a live `DiagnosticList` argument.
    fn diagnostic_list(
        &self,
        op: &'static str,
        value: &HostValue,
    ) -> Result<&Vec<Handle>, HostError> {
        let handle = self.handle_of(op, value, HandleKind::DiagnosticList)?;
        self.diagnostic_lists
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Folds one query's answer into the invocation's query fingerprint.
    ///
    /// The answer's values are what enters, not the handle it received: two
    /// runs that learn the same facts about different handle numbers must have
    /// the same fingerprint, or a cache would miss for no semantic reason.
    fn record_query(&mut self, op: &'static str, outcome: &QueryOutcome) {
        let mut answer = StableHasher::new();
        answer.write_str(op);
        match outcome {
            QueryOutcome::Type(ty) => {
                answer.write_u8(0);
                answer.write_u64(*ty);
            }
            QueryOutcome::Layout { size, align } => {
                answer.write_u8(1);
                answer.write_u64(*size);
                answer.write_u64(*align);
            }
            QueryOutcome::Def(def) => {
                answer.write_u8(2);
                answer.write_u64(*def);
            }
            QueryOutcome::DefList(defs) => {
                answer.write_u8(3);
                answer.write_length(defs.len());
                for def in defs {
                    answer.write_u64(*def);
                }
            }
            QueryOutcome::Bool(value) => {
                answer.write_u8(4);
                answer.write_u8(u8::from(*value));
            }
            QueryOutcome::Span(span) => {
                answer.write_u8(5);
                answer.write_u32(span.file().index());
                answer.write_u32(span.lo().to_u32());
                answer.write_u32(span.hi().to_u32());
            }
            QueryOutcome::Const(value) => {
                answer.write_u8(7);
                answer.write_u64(value.tag());
                match value {
                    ConstValue::Bool(value) => answer.write_u8(u8::from(*value)),
                    ConstValue::Char(value) => answer.write_u32(*value as u32),
                    ConstValue::Int(value) => answer.write_u128(*value as u128),
                    ConstValue::Uint(value) => answer.write_u128(*value),
                    ConstValue::Float(value) => answer.write_u64(value.to_bits()),
                    ConstValue::Str(value) => answer.write_str(value),
                    ConstValue::Unit => {}
                }
            }
            QueryOutcome::Config(value) => {
                write_config(&mut answer, value);
            }
            QueryOutcome::Text(value) => {
                answer.write_u8(9);
                answer.write_str(value);
            }
            QueryOutcome::Error(error) => {
                answer.write_u8(6);
                answer.write_u64(error.kind);
                answer.write_str(&error.message);
            }
        }
        self.stats.query_fingerprint = stable_hash_of(&(
            self.stats.query_fingerprint.as_u128(),
            answer.finish().as_u128(),
        ));
    }

    /// Records one query answer and returns its handle.
    ///
    /// A resolved type gets an entry of its own, so the answer can carry the
    /// type's context and span; a layout travels in the answer itself.
    fn push_query(
        &mut self,
        op: &'static str,
        outcome: QueryOutcome,
        ctx: SyntaxContextId,
        span: Span,
    ) -> HostValue {
        self.stats.queries += 1;
        self.record_query(op, &outcome);
        let state = match outcome {
            QueryOutcome::Type(ty) => {
                let handle = self.types.insert(TypeState { ty, ctx, span });
                QueryState {
                    kind: QUERY_TYPE,
                    value: handle.to_word(),
                    extra: 0,
                    message: String::new(),
                    span,
                }
            }
            QueryOutcome::Layout { size, align } => QueryState {
                kind: QUERY_LAYOUT,
                value: size,
                extra: align,
                message: String::new(),
                span,
            },
            QueryOutcome::Def(def) => {
                let handle = self.defs.insert(DefState { def, ctx, span });
                QueryState {
                    kind: QUERY_DEF,
                    value: handle.to_word(),
                    extra: 0,
                    message: String::new(),
                    span,
                }
            }
            QueryOutcome::DefList(defs) => {
                let handles: Vec<Handle> = defs
                    .into_iter()
                    .map(|def| self.defs.insert(DefState { def, ctx, span }))
                    .collect();
                let handle = self.def_lists.insert(handles);
                QueryState {
                    kind: QUERY_DEF_LIST,
                    value: handle.to_word(),
                    extra: 0,
                    message: String::new(),
                    span,
                }
            }
            QueryOutcome::Bool(value) => QueryState {
                kind: QUERY_BOOL,
                value: u64::from(value),
                extra: 0,
                message: String::new(),
                span,
            },
            QueryOutcome::Span(value) => {
                let handle = self.spans.insert(value);
                QueryState {
                    kind: QUERY_SPAN,
                    value: handle.to_word(),
                    extra: 0,
                    message: String::new(),
                    span,
                }
            }
            QueryOutcome::Const(value) => {
                let tag = value.tag();
                let handle = self.consts.insert(value);
                QueryState {
                    kind: QUERY_CONST,
                    value: handle.to_word(),
                    extra: tag,
                    message: String::new(),
                    span,
                }
            }
            QueryOutcome::Config(value) => {
                let tag = value.tag();
                let handle = self.configs.insert(value);
                QueryState {
                    kind: QUERY_CONFIG,
                    value: handle.to_word(),
                    extra: tag,
                    message: String::new(),
                    span,
                }
            }
            QueryOutcome::Text(value) => QueryState {
                kind: QUERY_TEXT,
                value: 0,
                extra: 0,
                message: value,
                span,
            },
            QueryOutcome::Error(error) => QueryState {
                kind: error.kind,
                value: 0,
                extra: 0,
                message: error.message,
                span: if error.span == Span::default() {
                    span
                } else {
                    error.span
                },
            },
        };
        HostValue::Usize(self.queries.insert(state).to_word())
    }

    /// Lexes `text` into tokens with `ctx` and `span`.
    ///
    /// The source of a resolved type must resolve where the annotation would,
    /// not at the macro's definition site, so the context is the view's rather
    /// than the invocation's `quote!` context.
    fn source_stream(
        &mut self,
        op: &'static str,
        text: &str,
        ctx: SyntaxContextId,
        span: Span,
    ) -> Result<HostValue, HostError> {
        let tokens = self.lex_text(text, op)?;
        let tokens = tokens
            .into_iter()
            .map(|token| Token { ctx, span, ..token })
            .map(TokenBody::leaf)
            .collect();
        Ok(self.push_generated_stream(tokens, span))
    }

    /// Lexes `text` into a synthetic file and returns its tokens.
    ///
    /// The text is registered as its own file, so comments and token spellings
    /// are the lexer's; the caller decides which context and span the tokens
    /// carry.
    fn lex_text(&mut self, text: &str, op: &'static str) -> Result<Vec<Token>, HostError> {
        let name = FileName::virtual_name(format!("<supermacro:{}>", self.synthetic));
        self.synthetic += 1;
        let file = self
            .source_map
            .add_file_distinct(name, text.to_owned())
            .map_err(|_| HostError::Invalid {
                op,
                detail: "text that cannot be registered",
            })?;
        let file = self.source_map.file(file).ok_or(HostError::Invalid {
            op,
            detail: "a file the source map did not keep",
        })?;
        let lexed = seal_lexer::lex(&file, &self.diagnostics, self.interner);
        Ok(lexed
            .tokens
            .into_iter()
            .filter(|token| token.kind != TokenKind::Eof)
            .collect())
    }

    /// Flattens a stream into the sequence the printer reads.
    ///
    /// A group contributes its opening delimiter, its content, and its closing
    /// delimiter, so the printer sees `( a, b )` as written instead of an empty
    /// pair. The walk holds its own stack: a stream and a group are both nesting,
    /// so one explicit stack covers both, and a macro's own output cannot exhaust
    /// the compiler's stack however deeply it nests.
    ///
    /// Nesting is still bounded: a stream nested deeper than [`MAX_GROUP_DEPTH`]
    /// groups is refused, with the same message it has always had.
    fn flatten(
        &self,
        op: &'static str,
        root: Handle,
        start: u32,
        out: &mut Vec<(Token, Origin)>,
    ) -> Result<(), HostError> {
        /// One piece of the walk: tokens still to read, or a delimiter to close.
        enum Step {
            Tokens {
                stream: Handle,
                next: u32,
                respan: Option<Span>,
            },
            Close {
                token: Token,
                origin: Origin,
            },
        }
        let mut stack = vec![Step::Tokens {
            stream: root,
            next: start,
            respan: None,
        }];
        let mut groups: usize = 0;
        while let Some(step) = stack.last_mut() {
            let Step::Tokens {
                stream,
                next,
                respan,
            } = &mut *step
            else {
                let Some(Step::Close { token, origin }) = stack.pop() else {
                    return Err(HostError::Invalid {
                        op,
                        detail: "a walk that ended without a closer",
                    });
                };
                out.push((token, origin));
                groups -= 1;
                continue;
            };
            let (stream, respan) = (*stream, *respan);
            let len = self.stream_len(op, stream)?;
            if *next >= len {
                stack.pop();
                continue;
            }
            let (handle, respan) = self.handle_at(op, stream, *next, respan)?;
            *next += 1;
            let token = self.token_at(op, handle)?;
            if token.is_trivia() {
                // A comment is trivia: an expansion that carried one would lose it
                // in the parse that follows, and the printer would have to invent
                // text for it. Refusing is the only answer that is not a lie.
                return Err(HostError::Invalid {
                    op,
                    detail: "a token stream that holds a comment",
                });
            }
            let TokenBody::Group {
                span,
                delimiter,
                inner,
            } = token.body()
            else {
                let origin = token.origin();
                let token = self.respanned(token.token(), respan);
                out.push((token, origin));
                continue;
            };
            if groups >= MAX_GROUP_DEPTH as usize {
                return Err(HostError::Invalid {
                    op,
                    detail: "a stream nested deeper than 128 groups",
                });
            }
            let (span, inner) = (*span, *inner);
            let more = respan.unwrap_or(span);
            let origin = token.origin();
            let ctx = token.token().ctx;
            out.push((
                Token {
                    kind: delimiter.open(),
                    span: more,
                    preceded_by_newline: false,
                    ctx,
                },
                origin,
            ));
            stack.push(Step::Close {
                token: Token {
                    kind: delimiter.close(),
                    span: more,
                    preceded_by_newline: false,
                    ctx,
                },
                origin,
            });
            stack.push(Step::Tokens {
                stream: inner,
                next: 0,
                respan,
            });
            groups += 1;
        }
        Ok(())
    }

    /// Returns `token` with `span` applied, when a respan wrapper applies.
    fn respanned(&self, token: Token, span: Option<Span>) -> Token {
        match span {
            Some(span) => Token { span, ..token },
            None => token,
        }
    }

    /// Returns how many top-level handles a stream holds.
    fn stream_len(&self, op: &'static str, stream: Handle) -> Result<u32, HostError> {
        self.streams
            .get(stream)
            .map(|node| node.len)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Returns the handle at `index` of `stream`, and the span that respans it.
    ///
    /// The walk is index arithmetic, not a materialized copy: a concatenation is
    /// a subtraction, a slice is an addition, and a respan passes its span down.
    /// The rope is at most [`MAX_STREAM_DEPTH`] deep, so a handle that sits in the
    /// middle of a long stream costs a bounded number of steps.
    ///
    /// The outermost respan wins, because respanning a respanned stream reports
    /// the new span, which is what the eager copy used to do.
    fn handle_at(
        &self,
        op: &'static str,
        root: Handle,
        index: u32,
        mut respan: Option<Span>,
    ) -> Result<(Handle, Option<Span>), HostError> {
        let mut node = root;
        let mut index = index;
        loop {
            let state = self
                .streams
                .get(node)
                .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))?;
            if index >= state.len {
                return Err(HostError::Invalid {
                    op,
                    detail: "an index past the end of the stream",
                });
            }
            match &state.body {
                StreamBody::Leaf(handles) => return Ok((handles[index as usize], respan)),
                StreamBody::Concat { left, right } => {
                    let left_len = self.stream_len(op, *left)?;
                    if index < left_len {
                        node = *left;
                    } else {
                        index -= left_len;
                        node = *right;
                    }
                }
                StreamBody::Slice { source, start, .. } => {
                    index += start;
                    node = *source;
                }
                StreamBody::Respan { source, span } => {
                    respan.get_or_insert(*span);
                    node = *source;
                }
            }
        }
    }

    /// Collects the handles `start..end` of a stream, in order.
    ///
    /// This is the walk a stream needs when it has to name its own tokens rather
    /// than print them: a group's content, a flattening that replaces a rope too
    /// deep to keep. It reads the rope and never expands a group, so a handle that
    /// is a group arrives as the group.
    fn handles_in(
        &self,
        op: &'static str,
        root: Handle,
        start: u32,
        end: u32,
        out: &mut Vec<Handle>,
    ) -> Result<(), HostError> {
        if start >= end {
            return Ok(());
        }
        let mut stack = vec![(root, start, end)];
        while let Some((node, from, to)) = stack.pop() {
            let state = self
                .streams
                .get(node)
                .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))?;
            match &state.body {
                StreamBody::Leaf(handles) => {
                    if to as usize > handles.len() {
                        return Err(HostError::Invalid {
                            op,
                            detail: "a range past the end of the stream",
                        });
                    }
                    out.extend_from_slice(&handles[from as usize..to as usize]);
                }
                StreamBody::Slice { source, start, .. } => {
                    stack.push((*source, from + start, to + start));
                }
                StreamBody::Respan { source, .. } => stack.push((*source, from, to)),
                StreamBody::Concat { left, right } => {
                    let left_len = self.stream_len(op, *left)?;
                    if from < left_len {
                        if to > left_len {
                            stack.push((*right, 0, to - left_len));
                        }
                        stack.push((*left, from, to.min(left_len)));
                    } else {
                        stack.push((*right, from - left_len, to - left_len));
                    }
                }
            }
        }
        Ok(())
    }

    /// Returns a leaf over `node`'s handles, or `node` itself when it is one.
    ///
    /// This is the rebalancing step: a rope deeper than [`MAX_STREAM_DEPTH`] is
    /// replaced by one leaf, so the next joins start from depth one. The cost is
    /// paid once per depth > 32 joins, which is what keeps *n* joins amortized
    /// O(n) instead of O(n·depth).
    fn collapse(&mut self, op: &'static str, node: StreamNode) -> Result<StreamNode, HostError> {
        if node.depth <= MAX_STREAM_DEPTH {
            return Ok(node);
        }
        let handle = self.push_node(node.clone());
        let mut handles = Vec::with_capacity(node.len as usize);
        self.handles_in(op, handle, 0, node.len, &mut handles)?;
        // The node exists only for the walk, and nothing else can name it.
        let _ = self.streams.remove(handle);
        Ok(StreamNode::leaf(handles, node.boundary))
    }

    /// Returns the source text a span covers.
    /// Returns the text a token covers.
    ///
    /// A group covers its content and a comment covers its own text, so both read
    /// the source at their span. A token the macro generated has no source of its
    /// own: its span says where it reports — the template line that built it, or
    /// the call it was respanned to — and the source there spells something else.
    /// The answer is then the token's own spelling, which is what the lexer reads
    /// back, so a format literal a macro builds still parses as a literal.
    fn token_text(&mut self, op: &'static str, handle: Handle) -> Result<String, HostError> {
        let slot = self.token_at(op, handle)?.clone();
        let token = slot.token();
        let source = self.source_text(token.span);
        if !matches!(slot.body, TokenBody::Leaf(_)) {
            return Ok(source);
        }
        let spelled = self
            .lex_text(&source, op)
            .is_ok_and(|tokens| matches!(tokens.as_slice(), [only] if only.kind == token.kind));
        if spelled {
            return Ok(source);
        }
        Ok(seal_expand::token_text(token, self.interner))
    }

    fn source_text(&self, span: Span) -> String {
        let Some(file) = self.source_map.file(span.file()) else {
            return String::new();
        };
        let text = file.text();
        let start = span.lo().to_usize().min(text.len());
        let end = span.hi().to_usize().min(text.len());
        if start > end {
            return String::new();
        }
        text[start..end].to_owned()
    }

    /// Wraps token handles into a stream value, starting at its first token.
    fn push_stream_handles(&mut self, handles: Vec<Handle>) -> HostValue {
        let boundary = match handles.first() {
            Some(handle) => self
                .token_at("stream", *handle)
                .map(|token| self.empty_at(token.token().span))
                .unwrap_or_default(),
            None => Span::default(),
        };
        self.push_stream_at(handles, boundary)
    }

    /// Wraps token handles into a stream value that starts at `boundary`.
    fn push_stream_at(&mut self, handles: Vec<Handle>, boundary: Span) -> HostValue {
        HostValue::Usize(
            self.push_node(StreamNode::leaf(handles, boundary))
                .to_word(),
        )
    }

    /// Adds a cursor the compiler created.
    fn push_cursor(&mut self, state: CursorState) -> HostValue {
        HostValue::Usize(self.cursors.insert(state).to_word())
    }

    /// Resolves a cursor argument.
    fn cursor(&self, op: &'static str, value: &HostValue) -> Result<&CursorState, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Cursor)?;
        self.cursors
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a cursor argument for mutation.
    fn cursor_mut(
        &mut self,
        op: &'static str,
        value: &HostValue,
    ) -> Result<&mut CursorState, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Cursor)?;
        self.cursors
            .get_mut(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Returns the span the cursor passed.
    ///
    /// With no consumed token the span is the current token's, and at the end of
    /// the stream it is the call site: there is no range a diagnostic could
    /// point at, so the cursor reports where the invocation was written.
    fn cursor_span(
        &self,
        op: &'static str,
        cursor: &CursorState,
        call_span: Span,
    ) -> Result<Span, HostError> {
        let span_at = |index: u32| -> Result<Span, HostError> {
            let (handle, respan) = self.handle_at(op, cursor.stream, index, None)?;
            let span = self.token_at(op, handle)?.token().span;
            Ok(respan.unwrap_or(span))
        };
        if cursor.position == 0 {
            let len = self.stream_len(op, cursor.stream)?;
            if len == 0 {
                return Ok(call_span);
            }
            return span_at(0);
        }
        let first = span_at(0)?;
        let last = span_at(cursor.position - 1)?;
        Ok(first.cover(last))
    }

    /// Returns how many flat tokens one cursor token covers.
    fn token_width(
        &self,
        op: &'static str,
        handle: Handle,
        depth: u32,
    ) -> Result<usize, HostError> {
        if depth > MAX_GROUP_DEPTH {
            return Err(HostError::Invalid {
                op,
                detail: "a stream nested deeper than 128 groups",
            });
        }
        let token = self.token_at(op, handle)?;
        let Some(group) = token.group() else {
            return Ok(1);
        };
        let len = self.stream_len(op, group.inner)?;
        let mut handles = Vec::with_capacity(len as usize);
        self.handles_in(op, group.inner, 0, len, &mut handles)?;
        let mut width = 2;
        for handle in handles {
            width += self.token_width(op, handle, depth + 1)?;
        }
        Ok(width)
    }

    /// Resolves a stream argument to the shape a new node over it needs.
    ///
    /// This is what a join and a slice read: the length, the depth and the
    /// boundary, never the handles, so building a node over a long stream costs
    /// three scalars instead of a copy of it.
    fn shape(&self, op: &'static str, value: &HostValue) -> Result<Shape, HostError> {
        let handle = self.stream_handle(op, value)?;
        let node = self
            .streams
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))?;
        Ok(node.shape(handle))
    }

    /// Resolves a stream argument.
    fn stream(&self, op: &'static str, value: &HostValue) -> Result<&StreamNode, HostError> {
        let handle = self.stream_handle(op, value)?;
        self.streams
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a stream argument to its handle.
    fn stream_handle(&self, op: &'static str, value: &HostValue) -> Result<Handle, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Stream)?;
        self.streams
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))?;
        Ok(handle)
    }

    /// Resolves a token argument to its handle.
    fn token(&self, op: &'static str, value: &HostValue) -> Result<Handle, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Token)?;
        self.token_at(op, handle)?;
        Ok(handle)
    }

    /// Resolves a token handle to its slot.
    fn token_at(&self, op: &'static str, handle: Handle) -> Result<&TokenSlot, HostError> {
        self.tokens
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Returns how deep a stream's rope is, for the tests.
    ///
    /// `None` means the value is not a live stream of this invocation.
    #[cfg(test)]
    pub(crate) fn stream_depth(&self, value: HostValue) -> Option<u16> {
        let handle = Handle::from_word(value.as_usize()?)?;
        self.streams.get(handle).ok().map(|node| node.depth)
    }

    /// Returns the context a token handle carries, for the tests.
    #[cfg(test)]
    pub(crate) fn quoted_context(&self, word: u64) -> Option<SyntaxContextId> {
        let handle = crate::handle::Handle::from_word(word)?;
        self.tokens.get(handle).ok().map(|slot| slot.token().ctx)
    }

    /// Resolves a type handle to the type it names.
    fn type_state(&self, op: &'static str, value: &HostValue) -> Result<TypeState, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Type)?;
        self.types
            .get(handle)
            .copied()
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a definition handle to the definition it names.
    fn def_state(&self, op: &'static str, value: &HostValue) -> Result<DefState, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Def)?;
        self.defs
            .get(handle)
            .copied()
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Returns the live definition handles of a list.
    fn def_list(&self, op: &'static str, value: &HostValue) -> Result<Vec<Handle>, HostError> {
        let handle = self.handle_of(op, value, HandleKind::DefList)?;
        self.def_lists
            .get(handle)
            .cloned()
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a query handle to the answer it carries.
    fn query_state(&self, op: &'static str, value: &HostValue) -> Result<&QueryState, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Query)?;
        self.queries
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a constant answer to the value it carries.
    fn const_value(&self, op: &'static str, value: &HostValue) -> Result<&ConstValue, HostError> {
        let state = self.query_state(op, value)?;
        if state.kind != QUERY_CONST {
            return Err(HostError::Invalid {
                op,
                detail: "an answer that carries no constant value",
            });
        }
        let Some(handle) = Handle::from_word(state.value) else {
            return Err(HostError::Invalid {
                op,
                detail: "a forged handle",
            });
        };
        self.consts
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a configuration answer to the value it carries.
    fn config_value(&self, op: &'static str, value: &HostValue) -> Result<&ConfigValue, HostError> {
        let state = self.query_state(op, value)?;
        if state.kind != QUERY_CONFIG {
            return Err(HostError::Invalid {
                op,
                detail: "an answer that carries no configuration value",
            });
        }
        let Some(handle) = Handle::from_word(state.value) else {
            return Err(HostError::Invalid {
                op,
                detail: "a forged handle",
            });
        };
        self.configs
            .get(handle)
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Resolves a span argument.
    fn span(&self, op: &'static str, value: &HostValue) -> Result<Span, HostError> {
        let handle = self.handle_of(op, value, HandleKind::Span)?;
        self.spans
            .get(handle)
            .copied()
            .map_err(|error| HostError::from_handle(op, error, "a handle it did not create"))
    }

    /// Unpacks a handle argument and checks its kind.
    fn handle_of(
        &self,
        op: &'static str,
        value: &HostValue,
        kind: HandleKind,
    ) -> Result<Handle, HostError> {
        let Some(word) = value.as_usize() else {
            return Err(HostError::Invalid {
                op,
                detail: "a value that is not a handle",
            });
        };
        let Some(handle) = Handle::from_word(word) else {
            return Err(HostError::Invalid {
                op,
                detail: "a forged handle",
            });
        };
        if handle.kind() != kind {
            return Err(HostError::Invalid {
                op,
                detail: "a handle of another kind",
            });
        }
        Ok(handle)
    }

    /// Reads an integer argument.
    fn integer(&self, op: &'static str, value: &HostValue) -> Result<u64, HostError> {
        value.as_usize().ok_or(HostError::Invalid {
            op,
            detail: "a value that is not an integer",
        })
    }
}

/// Hashes one configuration value into a query fingerprint.
fn write_config(answer: &mut seal_hash::StableHasher, value: &ConfigValue) {
    answer.write_u8(8);
    answer.write_u64(value.tag());
    match value {
        ConfigValue::Text(value) => answer.write_str(value),
        ConfigValue::Integer(value) => answer.write_u128(*value as u128),
        ConfigValue::Boolean(value) => answer.write_u8(u8::from(*value)),
        ConfigValue::List(values) => {
            answer.write_length(values.len());
            for value in values {
                write_config(answer, value);
            }
        }
    }
}

/// Returns whether a node kind matches a stable view tag.
///
/// The tags are part of the host contract: `1` struct through `23` declaration.
/// An unknown tag matches nothing, so a cast with it yields an invalid handle
/// instead of a panic or a node of an unrelated kind.
fn view_matches(tag: u64, kind: NodeKind) -> bool {
    match tag {
        1 => kind == NodeKind::Struct,
        2 => kind == NodeKind::Enum,
        3 => kind == NodeKind::Union,
        4 => kind == NodeKind::Func,
        5 => kind == NodeKind::Trait,
        6 => kind == NodeKind::Impl,
        7 => kind == NodeKind::Const,
        8 => kind == NodeKind::Static,
        9 => kind == NodeKind::TypeAlias,
        10 => kind == NodeKind::Use,
        11 => kind == NodeKind::Field,
        12 => kind == NodeKind::Variant,
        13 => kind == NodeKind::Param,
        14 => kind == NodeKind::GenericParam,
        15 => kind == NodeKind::WhereClause,
        16 => kind == NodeKind::Attribute,
        17 => kind == NodeKind::Path,
        18 => kind == NodeKind::Expr,
        19 => kind == NodeKind::Type,
        20 => kind == NodeKind::Pattern,
        21 => kind == NodeKind::Block,
        22 => kind == NodeKind::Stmt,
        23 => kind.is_declaration(),
        _ => false,
    }
}

/// Maps the stable kind tag of `parse.fragment` to a fragment grammar.
///
/// The tags are part of the host contract: `1` expression, `2` type, `3`
/// pattern, `4` item, `5` statement, `6` block, `7` path, `8` identifier, `9`
/// literal, `10` token tree, `11` field, `12` variant, `13` parameter, `14`
/// generic parameter, `15` where clause, `16` attribute. A tag outside the range
/// is a boundary error, not a parse failure.
fn parse_kind(tag: u64) -> Result<seal_parser::FragmentKind, HostError> {
    use seal_ast::CaptureKind;
    use seal_parser::FragmentKind;

    Ok(match tag {
        1 => FragmentKind::Capture(CaptureKind::Expr),
        2 => FragmentKind::Capture(CaptureKind::Ty),
        3 => FragmentKind::Capture(CaptureKind::Pat),
        4 => FragmentKind::Capture(CaptureKind::Item),
        5 => FragmentKind::Capture(CaptureKind::Stmt),
        6 => FragmentKind::Capture(CaptureKind::Block),
        7 => FragmentKind::Capture(CaptureKind::Path),
        8 => FragmentKind::Capture(CaptureKind::Ident),
        9 => FragmentKind::Capture(CaptureKind::Literal),
        10 => FragmentKind::Capture(CaptureKind::Tt),
        11 => FragmentKind::Field,
        12 => FragmentKind::Variant,
        13 => FragmentKind::Param,
        14 => FragmentKind::GenericParam,
        15 => FragmentKind::WhereClause,
        16 => FragmentKind::Attribute,
        _ => {
            return Err(HostError::Invalid {
                op: "parse.fragment",
                detail: "an unknown fragment kind",
            });
        }
    })
}

/// Returns how many top-level tokens cover `consumed` flat tokens.
///
/// A parse must end on a top-level boundary. A group is one position but many
/// flat tokens, so a count that ends inside one has no answer and is refused
/// instead of advancing the cursor by a guess.
pub(crate) fn top_level_taken(
    widths: impl IntoIterator<Item = usize>,
    consumed: usize,
) -> Option<usize> {
    let mut used = 0;
    let mut taken = 0;
    for width in widths {
        if used >= consumed {
            break;
        }
        used = used.checked_add(width)?;
        taken += 1;
    }
    (used == consumed).then_some(taken)
}

/// Maps the stable tag of `syntax.parse` to a fragment grammar.
///
/// The tags are the host contract: `1` item, `2` items, `3` type, `4`
/// expression, `5` pattern, `6` statement, `7` block, `8` path, `9` field,
/// `10` variant, `11` parameter, `12` generic parameter, `13` where clause,
/// `14` attribute. A tag outside the range is a boundary error, not a parse
/// failure.
fn syntax_grammar(tag: u64) -> Result<FragmentKind, HostError> {
    use seal_ast::CaptureKind;

    Ok(match tag {
        1 => FragmentKind::Item,
        2 => FragmentKind::Items,
        3 => FragmentKind::Capture(CaptureKind::Ty),
        4 => FragmentKind::Capture(CaptureKind::Expr),
        5 => FragmentKind::Capture(CaptureKind::Pat),
        6 => FragmentKind::Capture(CaptureKind::Stmt),
        7 => FragmentKind::Capture(CaptureKind::Block),
        8 => FragmentKind::Capture(CaptureKind::Path),
        9 => FragmentKind::Field,
        10 => FragmentKind::Variant,
        11 => FragmentKind::Param,
        12 => FragmentKind::GenericParam,
        13 => FragmentKind::WhereClause,
        14 => FragmentKind::Attribute,
        _ => {
            return Err(HostError::Invalid {
                op: "syntax.parse",
                detail: "an unknown grammar kind",
            });
        }
    })
}

/// Returns the tag a group token reports.
pub const GROUP_KIND: u64 = GROUP_TAG;

/// Returns whether a value has the kind an argument declares.
///
/// A handle crosses as an integer, so the kind test for a handle is the integer
/// test here: which table it names is checked when it is resolved.
fn matches_kind(value: &HostValue, kind: ArgKind) -> bool {
    match kind {
        ArgKind::Usize => matches!(value, HostValue::Usize(_)),
        ArgKind::Int => matches!(value, HostValue::Int(_)),
        ArgKind::UInt => matches!(value, HostValue::UInt(_)),
        ArgKind::Bool => matches!(value, HostValue::Bool(_)),
        ArgKind::Char => matches!(value, HostValue::Char(_)),
        ArgKind::Text => matches!(value, HostValue::Text(_)),
        ArgKind::Stream
        | ArgKind::Token
        | ArgKind::Span
        | ArgKind::Cursor
        | ArgKind::Diagnostic
        | ArgKind::Syntax
        | ArgKind::SyntaxList
        | ArgKind::Builder
        | ArgKind::Type
        | ArgKind::Query
        | ArgKind::Def
        | ArgKind::DefList => matches!(value, HostValue::Usize(_)),
    }
}
