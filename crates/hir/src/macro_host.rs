//! The host the front end asks to compile macro definitions.
//!
//! A `@supermacro` declaration is ordinary Seal source, but its body is not part
//! of the program: it runs inside the compiler, during expansion. The front end
//! owns the declaration and its lowered body; compiling a body into a callable
//! macro needs the type checker and MIR lowering, which sit above this crate.
//!
//! [`MacroHost`] is that seam. It is inverted on purpose: `seal-hir` names no
//! type from the macro runtime, so the front end stays free of the value model
//! and the dependency graph stays acyclic. The definition is handed over as an
//! opaque request carrying the tree, the owner, and the lowered body, and the
//! answer is whether a definition was compiled; the handle the front end keeps is
//! [`MacroDefId`], a number it assigned itself.
//!
//! A definition whose compilation failed is not compiled again by a call site:
//! the call reports the definition's own diagnostic, so one mistake is one
//! message.

use std::rc::Rc;
use std::sync::Arc;

use seal_ast::TokenTree;
use seal_attributes::SupermacroSpec;
use seal_def::DefId;
use seal_lexer::Token;
use seal_span::Span;
use seal_symbol::SyntaxContextId;
use seal_ty::TyId;

use crate::{BodyId, Hir, ModuleId};

/// Why a type query could not answer.
///
/// The kinds are stable across the boundary: the standard library exposes the
/// same numbers, so a macro can branch on the answer without reading the text
/// of the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeQueryKind {
    /// The name resolves to no declaration the query may see.
    NotFound,
    /// The name resolves to more than one declaration at the query site.
    Ambiguous,
    /// The syntax is not a type the language accepts.
    NotAType,
    /// The answer needs a phase that has not run, or a generic parameter with
    /// no enclosing item.
    PhaseUnavailable,
    /// The type exists, but the question it was asked has no supported answer.
    Unsupported,
    /// The type's layout cannot exist: it is recursive by value, too large, or
    /// otherwise outside the layout rules.
    InvalidTarget,
    /// The name resolves to something that is not a trait, where a trait was
    /// required.
    NotATrait,
}

/// Why a context operation could not answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextError {
    /// The context belongs to a table that has been reset, or to no table.
    Stale,
    /// The operation would merge scopes from different definition sites.
    Foreign,
}

impl TypeQueryKind {
    /// Returns the stable tag the boundary carries.
    pub const fn tag(self) -> u64 {
        match self {
            Self::NotFound => 2,
            Self::Ambiguous => 3,
            Self::NotAType => 4,
            Self::PhaseUnavailable => 5,
            Self::Unsupported => 6,
            Self::InvalidTarget => 7,
            Self::NotATrait => 8,
        }
    }
}

/// One refused type query.
///
/// The error is a value, not a diagnostic: a macro may ask a question and handle
/// the answer, so a query never emits a diagnostic of its own. The caller
/// decides whether the refusal is reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeQueryError {
    /// What kind of answer is missing.
    pub kind: TypeQueryKind,
    /// The compiler's own explanation, ready for the macro to show.
    pub message: String,
    /// Where the failure happened, in the view's tokens.
    pub span: Span,
}

impl TypeQueryError {
    /// Builds a refused query.
    pub fn new(kind: TypeQueryKind, message: impl Into<String>, span: Span) -> Self {
        Self {
            kind,
            message: message.into(),
            span,
        }
    }
}

/// The type questions a macro may ask the front end.
///
/// The answers come from the live lowering pass, so a name written at a call
/// site resolves in the scope it was written in: the module, the imports, the
/// enclosing item's generics, and the context-to-site table are the ones the
/// pass would use for the same annotation in that position. There is one type
/// resolver, the pass's own, which is what keeps the answer from drifting.
///
/// The trait is not re-entrant: a query runs while the pass is suspended inside
/// an expansion, and the pass must not start a second expansion from it.
pub trait TypeQueries {
    /// Parses `tokens` as one type and lowers it at the current call site.
    ///
    /// `span` is the view's span, used when the lowering reports no location of
    /// its own. A failed parse, an unresolved name, an ambiguous name, and a
    /// phase that has not run all come back as a [`TypeQueryError`].
    fn resolve_type(&mut self, tokens: &[Token], span: Span) -> Result<TyId, TypeQueryError>;

    /// Parses `tokens` as one trait path and builds the reference it names with
    /// `self_ty` as the implementing type.
    ///
    /// The pass lowers the path exactly as it lowers a bound: the trait name
    /// resolves at the call site, explicit arguments are lowered, defaults are
    /// filled with `self_ty`, and an associated-type binding is carried with the
    /// reference. A name that is not a trait, an unknown trait, a wrong argument
    /// count, and a projection that has no answer at this phase all come back as
    /// a [`TypeQueryError`].
    fn resolve_trait(
        &mut self,
        self_ty: TyId,
        tokens: &[Token],
        span: Span,
    ) -> Result<seal_ty::TraitRef, TypeQueryError>;

    /// Resolves `tokens` as one trait name and returns the trait's definition.
    ///
    /// This is the identity half of [`TypeQueries::resolve_trait`]: the name
    /// resolves at the call site, but the question is about the trait itself, so
    /// it takes no implementing type and no arguments. A qualifier, a name that
    /// is not a trait, and an unknown name are refusals.
    fn resolve_trait_definition(
        &mut self,
        tokens: &[Token],
        span: Span,
    ) -> Result<DefId, TypeQueryError>;

    /// Resolves `tokens` as one path and returns the declaration it names.
    ///
    /// The path has no generic arguments: the question is about a declaration's
    /// identity, and a declaration is the same whichever arguments are applied.
    /// An unqualified name is looked up in the namespaces the call site can see;
    /// a qualified path resolves the module first and then the declaration in
    /// it. A name that several namespaces declare answers with the first one the
    /// query can represent: the type, then the trait, then the value.
    fn resolve_definition(&mut self, tokens: &[Token], span: Span)
    -> Result<DefId, TypeQueryError>;

    /// Returns one fresh expansion context over `definition`'s site.
    ///
    /// A programmatic run needs what a written invocation gets: a context whose
    /// names resolve at the callee and are invisible to the caller. The pass
    /// allocates it, because it owns the hygiene table. A definition with no
    /// recorded site has none, and the caller refuses the run.
    fn fresh_expansion_context(&mut self, definition: DefId) -> Option<SyntaxContextId>;

    /// Returns the compiled handle of `definition`, compiling it when it has
    /// not compiled yet.
    ///
    /// A definition compiles when something invokes it, so a programmatic run
    /// that resolves a name and then expands it finds no handle otherwise. The
    /// pass compiles the definition here, which is the same fixed point a
    /// written call reaches (D40). `None` means the definition is not a
    /// supermacro at all, or that its unit did not compile; the caller decides
    /// whether it is callable.
    fn supermacro_handle(&mut self, definition: DefId) -> Option<MacroDefId>;

    /// Runs one declarative macro over `tokens` and returns its output.
    ///
    /// The call is matched against the definition's rules exactly as a written
    /// call is: the same expander, the same budget, and the same output
    /// contexts. The input is a token stream, not a parsed fragment, because a
    /// body composes tokens; the caller decides how to read what comes back.
    /// A definition that is not declarative, a stream that is not one token
    /// tree list, and a call no rule matches are refusals.
    fn expand_declarative(
        &mut self,
        definition: DefId,
        tokens: &[Token],
        span: Span,
    ) -> Result<Vec<Token>, TypeQueryError>;

    /// Resolves `tokens` as one path and returns the macro it names in `module`.
    ///
    /// The module is the one the invocation was written in, not the one the
    /// pass happens to be lowering: an attribute body runs while the pass is
    /// building the replacement unit, and a name must still resolve where the
    /// caller wrote it. An unqualified name goes through the same lookup an
    /// attribute uses, and a qualified path resolves the module first. A name
    /// that no macro declares, a name a glob import makes ambiguous, and a path
    /// with generic arguments are refusals. The answer is the definition, not a
    /// compiled handle: the caller decides whether it is callable.
    fn resolve_macro(
        &mut self,
        module: ModuleId,
        tokens: &[Token],
        span: Span,
    ) -> Result<DefId, TypeQueryError>;

    /// Returns every declaration of the module `tokens` name, in declaration
    /// order.
    ///
    /// The tokens are a module path; an empty stream names the module the call
    /// is written in. The list is the module's own declarations, not its
    /// imports, because an import is a name in another module rather than an
    /// item of this one.
    fn module_items(&mut self, tokens: &[Token], span: Span) -> Result<Vec<DefId>, TypeQueryError>;

    /// Returns the value of the constant `def` names, when its initializer is a
    /// value the current phase has lowered.
    ///
    /// A constant initializer is lowered before any function body, so a literal
    /// is available to a body query. An initializer that needs constant
    /// evaluation has no value yet, and the answer is
    /// [`TypeQueryKind::PhaseUnavailable`] instead of an unevaluated tree.
    fn const_value(&mut self, def: DefId) -> Result<ConstValue, TypeQueryError>;

    /// Returns the inferred type of `tokens` as one expression.
    ///
    /// Type checking runs after the body containing the call is expanded, so a
    /// well-formed expression is always [`TypeQueryKind::PhaseUnavailable`] at
    /// this phase. The tokens are still parsed, because malformed input is a
    /// syntax refusal rather than a phase one.
    fn expression_type(&mut self, tokens: &[Token], span: Span) -> Result<TyId, TypeQueryError>;

    /// Returns the session the hygiene table belongs to.
    fn context_session(&self) -> u32;

    /// Returns the context of the definition site `ctx` resolves beside.
    fn context_definition(&mut self, ctx: SyntaxContextId)
    -> Result<SyntaxContextId, ContextError>;

    /// Returns a fresh context over `ctx`'s definition site.
    fn context_fresh(&mut self, ctx: SyntaxContextId) -> Result<SyntaxContextId, ContextError>;

    /// Joins two contexts of one definition-site family.
    fn context_join(
        &mut self,
        left: SyntaxContextId,
        right: SyntaxContextId,
    ) -> Result<SyntaxContextId, ContextError>;

    /// Removes the scopes of `owned` from `ctx`.
    fn context_strip(
        &mut self,
        owned: SyntaxContextId,
        ctx: SyntaxContextId,
    ) -> Result<SyntaxContextId, ContextError>;

    /// Returns the scope handles of a context, ascending.
    fn context_scopes(&self, ctx: SyntaxContextId) -> Result<Vec<u32>, ContextError>;

    /// Returns the definition-site handles of a context, in scope order.
    fn context_def_sites(&self, ctx: SyntaxContextId) -> Result<Vec<u32>, ContextError>;

    /// Returns the pair that rebuilds `ctx`, when one pair can.
    ///
    /// The pair is what a caller writes down when a context has to be named
    /// outside the table that interned it. A context built from more than one
    /// site or more than one mark has no pair, and the answer is `None`: the
    /// caller leaves its work uncached rather than store a guess.
    fn context_key(&self, ctx: SyntaxContextId) -> Option<seal_expand::ContextKey>;

    /// Interns a stored pair in this session's table.
    ///
    /// The mark is reserved, so a later expansion cannot receive it. `None`
    /// means the table could not hold the context, and the caller treats the
    /// entry as a miss.
    fn intern_context(&mut self, key: seal_expand::ContextKey) -> Option<SyntaxContextId>;
}

/// One constant value the front end can hand to a macro.
///
/// The variants are the values a literal initializer produces without constant
/// evaluation. A computed initializer is a phase error, so no variant here can
/// carry an unevaluated expression.
#[derive(Clone, Debug, PartialEq)]
pub enum ConstValue {
    /// The unit value.
    Unit,
    /// A boolean.
    Bool(bool),
    /// A Unicode scalar value.
    Char(char),
    /// A signed integer.
    Int(i128),
    /// An unsigned integer.
    Uint(u128),
    /// A floating-point value.
    Float(f64),
    /// A string, without a terminator.
    Str(String),
}

/// The opaque identity of one macro definition inside its unit.
///
/// The front end assigns the ids in declaration order, which is what makes them
/// stable across a recompilation that does not add or remove a definition. The
/// driver's compiled-definition table uses the same number, so the two sides
/// never have to agree on an ordering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MacroDefId(u32);

impl MacroDefId {
    /// Builds the id of the definition at `index` in declaration order.
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    /// Returns the index the id was built from.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// One definition the front end asks the host to compile.
///
/// The request is a borrow, not a value: the tree is live, and the host reads the
/// body, the signature, and the declaration through it. Everything the host needs
/// to decide is here, so the host never searches the tree for the owner.
pub struct MacroDefinition<'a> {
    /// The handle the front end assigned to this definition.
    pub id: MacroDefId,
    /// The declaration the body belongs to.
    pub owner: DefId,
    /// The lowered body of the macro.
    pub body: BodyId,
    /// The tree the definition lives in.
    pub hir: &'a Hir,
    /// The validated `@supermacro` contract of the declaration.
    pub spec: &'a SupermacroSpec,
}

/// The syntactic position a bang invocation occupies.
///
/// This is the front end's vocabulary, not the runtime's: the two crates keep
/// their own enums for the same reason [`MacroDefId`] exists twice, so the front
/// end never names a type from the macro runtime. The driver maps one to the
/// other when it checks the definition's mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InvocationPosition {
    /// An expression.
    Expr,
    /// A type.
    Ty,
    /// A pattern.
    Pat,
    /// A statement in a block.
    Stmt,
    /// An item of a module.
    Item,
}

impl InvocationPosition {
    /// Returns the name a tool prints.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Expr => "expr",
            Self::Ty => "ty",
            Self::Pat => "pat",
            Self::Stmt => "stmt",
            Self::Item => "item",
        }
    }
}

/// One bang invocation the front end asks the host to expand.
///
/// Everything the expansion needs is here: the definition's handle, the tree the
/// definition and its callees live in, the argument tokens in caller order, and
/// where the call stood. The request is a borrow because the tree is live while
/// the macro runs.
pub struct ExpansionRequest<'a> {
    /// The attribute invocation this request expands, when it is one.
    ///
    /// A bang call has no attribute: the field is what tells the host to build
    /// an `AttributeInput` instead of binding the caller's tokens to the usual
    /// input type.
    pub attribute: Option<AttributeInvocation>,
    /// The target tokens the driver rebuilt for an attribute invocation.
    ///
    /// The front end records the spans; the driver lexes the source because it
    /// owns the source map. A bang call leaves this empty.
    pub target: Vec<Token>,
    /// The target tokens as a tree, for parsing the input node.
    pub target_tree: Vec<TokenTree>,
    /// The attribute argument tokens as a tree, for the macro's stream.
    pub attribute_arguments: Vec<TokenTree>,
    /// The flattened attribute arguments, for the record and cache identity.
    pub attribute_argument_tokens: Vec<Token>,
    /// The derive invocation this request expands, when it is one.
    ///
    /// A derive has no argument group: the field is what tells the host to
    /// build a `DeriveInput` from the target, the derive's name, and the
    /// helpers the group claimed.
    pub derive: Option<DeriveInvocation>,
    /// The handle of the definition being expanded.
    pub id: MacroDefId,
    /// The declaration of the definition.
    pub owner: DefId,
    /// The tree the definition was compiled from.
    ///
    /// The tree is shared with the pass instead of borrowed: the pass keeps
    /// lowering after the invocation returns, and a query that runs inside the
    /// invocation must be able to answer from the same tables. An [`Rc`] keeps
    /// the tree alive without lending the whole pass immutably.
    pub hir: Rc<Hir>,
    /// The type questions the invocation may ask the live lowering pass.
    ///
    /// The pass lends itself only for the duration of the invocation. A query
    /// runs while the pass is suspended, so it cannot start another expansion;
    /// it answers from the declarations and fragments that already exist.
    pub queries: &'a mut dyn TypeQueries,
    /// The position the call occupies.
    pub position: InvocationPosition,
    /// The argument tokens, flattened, with the contexts the caller wrote.
    ///
    /// The list is what the fingerprint and the record cover, so two calls that
    /// pass the same tokens are the same step of a chain however they nested
    /// them.
    pub arguments: &'a [Token],
    /// The argument tokens as a tree, with each group in one token.
    ///
    /// A macro reads the invocation through a cursor, and `delimited` descends
    /// into a group: flattening the tree for the run would erase the delimiters
    /// the caller wrote. The flattened list stays for everything that compares
    /// tokens, which must not depend on how they were nested.
    pub tree: &'a [TokenTree],
    /// Where the argument group starts: its opening delimiter, or the single
    /// tree when the call has no group.
    ///
    /// A cursor opened over `tree` reads leading trivia from here, so the
    /// comments between `(` and the first token belong to the call instead of
    /// being missed or borrowed from the source before it.
    pub arguments_span: Span,
    /// The source range of the whole call.
    pub call_span: Span,
    /// The source range of the macro path, without the arguments.
    pub call_path: Span,
    /// The module the call was written in.
    pub module: crate::ModuleId,
    /// The body whose statements are being lowered, when the call is in one.
    ///
    /// A query about a type that mentions a parameter needs the enclosing item's
    /// bounds, and this is the only side that knows which item that is. A call in
    /// an item signature has no owner yet: its bounds are not installed, so a
    /// question that needs them is a phase failure instead of a guess.
    pub caller_owner: Option<DefId>,
    /// The context of the call's name token.
    pub caller_ctx: SyntaxContextId,
    /// The context the expansion's generated tokens carry.
    ///
    /// One fresh context over the definition's site per invocation: a `quote!`
    /// literal resolves at the macro and is invisible to the caller, while a
    /// captured token keeps the context it was written with.
    pub ctx: SyntaxContextId,
    /// The definitions already expanding, outermost first.
    pub chain: &'a [DefId],
    /// The run's value, when the host already produced it.
    ///
    /// A host may run an eligible invocation away from the lowering pass. The
    /// request then arrives with the result the run produced, and the host's
    /// job is the same either way: check the call, charge the chain, store the
    /// value under the call's identity, and replay its diagnostics.
    pub prepared: Option<&'a PreparedExpansion>,
}

/// An expansion a host already ran, with the diagnostics it reported.
///
/// The pair is what a run produces and what the query database stores, so a
/// run that left the lowering pass and a run that happened inline can be
/// completed by the same code path.
pub struct PreparedExpansion {
    /// The tokens and the record the run produced.
    pub expansion: Expansion,
    /// What the run reported, in the order it reported it.
    pub diagnostics: Vec<seal_diagnostics::Diagnostic>,
}

/// What the host needs from the front end to finish a definition.
///
/// A definition is compiled together with the bodies its code can call, and the
/// front end is the only side that can lower a body. When the unit calls a
/// function whose body does not exist yet, the host names it and the front end
/// lowers it before asking again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefinitionOutcome {
    /// The host compiled the definition.
    Compiled,
    /// The front end must lower these bodies, then ask again.
    ///
    /// Every name is a function or method declaration of the package plan whose
    /// body the pass has not lowered. The list is deduplicated and ordered by
    /// the host, so the same request produces the same lowering order.
    NeedsBodies(Vec<DefId>),
    /// The definition was not compiled. The host already reported why, and the
    /// front end records the failure so a call reports that diagnostic instead
    /// of compiling the definition again.
    Failed,
}

/// The host that compiles and runs macros for the front end.
///
/// One host instance serves one package lowering: it may keep state (compiled
/// definitions, the unit's bodies, the chain's budget, diagnostics) for the
/// whole package, and it is called once per definition, in declaration order,
/// and once per invocation as bodies are lowered.
pub trait MacroHost {
    /// Compiles the definition `request` describes with the code it calls.
    ///
    /// [`DefinitionOutcome::NeedsBodies`] is the pull half of the protocol: the
    /// front end lowers the named bodies and calls again.
    /// [`DefinitionOutcome::Failed`] means the body could not be compiled into a
    /// macro, which the host has already reported.
    fn compile_definition(&mut self, request: MacroDefinition<'_>) -> DefinitionOutcome;

    /// Runs one invocation and returns the tokens it produced.
    ///
    /// The host owns the execution, the chain budget, and the outcome protocol,
    /// so the front end stays free of the value model. `None` means the expansion
    /// failed and the host has already reported why: the call becomes an error
    /// expression, and the expansion is never half-applied.
    ///
    /// The tokens come back with the contexts the kernel gave them, so a token the
    /// macro captured from the caller resolves where the caller wrote it. The
    /// record comes back with them, and `None` means the invocation failed and
    /// the host has already reported why.
    fn expand(&mut self, request: ExpansionRequest<'_>) -> Option<Expansion>;

    /// Runs one batch of invocations and returns one result per job, in order.
    ///
    /// The default is the serial drain: every job is described as a request and
    /// run in call order. A host that can run jobs away from the pass overrides
    /// this with the same answer for every job, and the front end cannot tell
    /// which path ran.
    ///
    /// The queue is drained once per fixed-point round, and no job's output is
    /// applied before the batch returns, so every request in one batch reads the
    /// same declarations.
    fn expand_batch(
        &mut self,
        queries: &mut dyn TypeQueries,
        hir: Rc<Hir>,
        jobs: Vec<crate::lower::Job<'_>>,
    ) -> Vec<Option<Expansion>> {
        let mut results = Vec::with_capacity(jobs.len());
        for job in &jobs {
            let request = job.request(Rc::clone(&hir), &mut *queries, None);
            results.push(self.expand(request));
        }
        results
    }
}

/// The generated tokens an attribute or derive invocation reads.
///
/// A declaration an expansion produced carries template spans, so the source
/// map cannot rebuild it. The front end records the item's token trees and the
/// positions of the attributes the invocation consumes.
#[derive(Clone, Debug)]
pub struct GeneratedSource {
    /// The item's raw token tree, attributes and members included.
    pub trees: std::sync::Arc<[TokenTree]>,
    /// The custom attribute's index among the item's leading attributes.
    pub attribute_index: Option<usize>,
    /// The derive group's index among the item's leading attributes.
    pub derive_group_index: Option<usize>,
    /// The derive name inside the group, for a derive invocation.
    pub derive_name: Option<seal_symbol::Symbol>,
}

/// The source ranges one attribute invocation covers.
#[derive(Clone, Debug)]
pub struct AttributeInvocation {
    /// The annotated item, including its documentation and attributes.
    pub target: Span,
    /// The declaration itself, starting at its first keyword.
    ///
    /// The driver scans back from here to the end of the previous declaration,
    /// which is where the visibility, modifiers, and attributes the item wrote
    /// begin. Those tokens are part of the target the macro re-emits.
    pub item: Span,
    /// The argument group, including its parentheses; `None` when none were
    /// written.
    pub arguments: Option<Span>,
    /// The complete attribute, from `@` through its closing parenthesis.
    pub attribute: Span,
    /// The attribute name, without the `@`.
    pub name: Span,
    /// The derive group written on the same item, when there is one.
    ///
    /// The group belongs to the item, not to the attribute's input: the derive
    /// pass consumes it after the replacement, so the target the attribute reads
    /// does not carry it and cannot re-emit it.
    pub derive_group: Option<Span>,
    /// The helper attributes this attribute macro claims on the target, in
    /// source order.
    ///
    /// A helper is removed from the target before the macro reads it and is
    /// reachable only through `AttributeInput::helpers`.
    pub helpers: Vec<HelperMember>,
    /// The generated item tokens, when an expansion produced the item.
    pub generated: Option<GeneratedSource>,
}

/// The source ranges one derive invocation covers.
#[derive(Clone, Debug)]
pub struct DeriveInvocation {
    /// The annotated type, including its documentation and attributes.
    pub target: Span,
    /// The declaration itself, starting at its first keyword.
    ///
    /// The driver scans back from here to the end of the previous declaration,
    /// exactly as it does for an attribute.
    pub item: Span,
    /// The complete `@derive(...)` group.
    pub group: Span,
    /// The name this derive was written under, without its path segments.
    pub name: Span,
    /// The helper attributes the group claims on the target, in source order.
    pub helpers: Vec<HelperMember>,
    /// The generated item tokens, when an expansion produced the item.
    pub generated: Option<GeneratedSource>,
}

/// One helper attribute and the position it decorates.
#[derive(Clone, Copy, Debug)]
pub struct HelperMember {
    /// The position the helper belongs to.
    pub member: HelperMemberKind,
    /// The complete attribute, from `@` through its closing parenthesis.
    pub span: Span,
    /// The attribute's path, without the `@`.
    pub name: Span,
    /// The attribute's name, for the unused-helper bookkeeping.
    pub symbol: seal_symbol::Symbol,
    /// The argument group, including its parentheses; `None` when none were
    /// written.
    pub arguments: Option<Span>,
}

/// The position a helper attribute belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelperMemberKind {
    /// The annotated type itself.
    Item,
    /// The field at this index.
    Field(u32),
    /// The enum variant at this index.
    Variant(u32),
}

/// What one invocation produced, once the host is done with it.
///
/// The tokens are what the front end lowers; the record is what the tools read.
/// Both come back together because the driver builds the record from the same
/// run that produced the tokens, and splitting would let a caller keep one
/// without the other. Both are shared with the memoized expansion, so a reuse
/// hands back the same allocation instead of a copy of it.
pub struct Expansion {
    /// The tokens the invocation emitted, in the order the macro produced them.
    ///
    /// The front end rewrites the context of a generated token, and it copies
    /// the stream once at that point: the memo and the record below still name
    /// the run's own tokens.
    pub tokens: Arc<[Token]>,
    /// What the invocation did. Shared with the memo entry.
    pub record: Arc<crate::SupermacroExpansion>,
}

impl<T: MacroHost + ?Sized> MacroHost for &mut T {
    fn compile_definition(&mut self, request: MacroDefinition<'_>) -> DefinitionOutcome {
        (**self).compile_definition(request)
    }

    fn expand(&mut self, request: ExpansionRequest<'_>) -> Option<Expansion> {
        (**self).expand(request)
    }

    fn expand_batch(
        &mut self,
        queries: &mut dyn TypeQueries,
        hir: Rc<Hir>,
        jobs: Vec<crate::lower::Job<'_>>,
    ) -> Vec<Option<Expansion>> {
        (**self).expand_batch(queries, hir, jobs)
    }
}

/// A host that compiles nothing.
///
/// [`crate::PackageHeaders::finish`] uses it, so lowering a package without a
/// macro runtime keeps working for every consumer that does not need one: the
/// definitions are still published, resolved, and rejected as values, and only
/// their bodies stay uncompiled.
#[derive(Clone, Copy, Debug, Default)]
pub struct EmptyHost;

impl MacroHost for EmptyHost {
    fn compile_definition(&mut self, _request: MacroDefinition<'_>) -> DefinitionOutcome {
        DefinitionOutcome::Failed
    }

    fn expand(&mut self, _request: ExpansionRequest<'_>) -> Option<Expansion> {
        None
    }
}
