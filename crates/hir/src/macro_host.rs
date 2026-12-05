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

use seal_ast::TokenTree;
use seal_attributes::SupermacroSpec;
use seal_def::DefId;
use seal_lexer::Token;
use seal_span::Span;
use seal_symbol::SyntaxContextId;

use crate::{BodyId, Hir};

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
    /// The handle of the definition being expanded.
    pub id: MacroDefId,
    /// The declaration of the definition.
    pub owner: DefId,
    /// The tree the definition was compiled from.
    pub hir: &'a Hir,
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
}

/// What one invocation produced, once the host is done with it.
///
/// The tokens are what the front end lowers; the record is what the tools read.
/// Both come back together because the driver builds the record from the same
/// run that produced the tokens, and splitting them would let a caller keep one
/// without the other.
pub struct Expansion {
    /// The tokens the invocation emitted, in the order the macro produced them.
    pub tokens: Vec<Token>,
    /// What the invocation did.
    pub record: crate::SupermacroExpansion,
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
