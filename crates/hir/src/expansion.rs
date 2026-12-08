//! What one supermacro invocation did.
//!
//! The declarative engine records its expansions in [`crate::ExpansionRecord`],
//! which is a rule match: captures, the matched rule, the printed template. A
//! supermacro invocation is a program run, so its record is different: what the
//! declaration promised, where the call stood, what the run cost, and whether it
//! produced tokens or refused the call.
//!
//! The record is a value because two consumers need it: the expansion query
//! stores it with the tokens it produced, and `seal expand` prints it. Keeping
//! the declarative record untouched means the declarative output cannot change
//! because a supermacro was recorded next to it.

use seal_def::DefId;
use seal_hash::Fingerprint;
use seal_span::Span;
use seal_symbol::SyntaxContextId;

use crate::{InvocationPosition, ModuleId};

/// The invocation surface the definition serves.
///
/// The engine has its own form enum; this one is the front end's copy, for the
/// same reason [`crate::MacroDefId`] exists twice: `seal-hir` names no type from
/// the macro runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExpansionForm {
    /// `name!(...)`.
    Bang,
    /// `@name(...)` on a declaration.
    Attribute,
    /// `@derive(Name)` on a type.
    Derive,
}

impl ExpansionForm {
    /// Returns the spelling a tool prints.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bang => "bang",
            Self::Attribute => "attribute",
            Self::Derive => "derive",
        }
    }
}

/// The grammar the definition declared it produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExpansionMode {
    /// An expression.
    Expr,
    /// A type.
    Ty,
    /// A pattern.
    Pat,
    /// A statement.
    Stmt,
    /// One declaration.
    Item,
    /// A sequence of declarations.
    Items,
    /// Raw tokens whose grammar is the position of the call.
    Tokens,
}

impl ExpansionMode {
    /// Returns the name written inside `Outcome<...>`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Expr => "Expr",
            Self::Ty => "Ty",
            Self::Pat => "Pat",
            Self::Stmt => "Stmt",
            Self::Item => "Item",
            Self::Items => "Items",
            Self::Tokens => "Tokens",
        }
    }
}

/// What one invocation spent.
///
/// The numbers are deltas of the chain budget across the run, so a nested
/// invocation reports what it and its callees spent, and the outermost
/// invocation reports the whole chain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExpansionCost {
    /// Interpreter steps executed.
    pub steps: u64,
    /// Tokens the invocation emitted.
    pub tokens: u64,
    /// Host operations dispatched.
    pub host_calls: u64,
    /// Invocations entered, including this one and its callees.
    pub expansions: u64,
}

/// Where one emitted token came from.
///
/// The invocation's own record cannot name the kernel's types, so this is the
/// front end's copy of the origin: a caller token the invocation passed through,
/// or a token it generated at a macro-body site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpansionOrigin {
    /// A caller token the invocation passed through, at its own source span.
    Source(Span),
    /// A token the invocation generated.
    Expanded {
        /// The macro-body call that generated the token.
        site: Span,
        /// The range the generated token covers.
        span: Span,
    },
    /// A token the invocation generated with a context it chose.
    ///
    /// The name resolves against the scopes the macro selected, so the front
    /// end must not replace the context with the invocation's own.
    Contextual {
        /// The macro-body call that generated the token.
        site: Span,
        /// The range the generated token covers.
        span: Span,
    },
}

/// The origin of one token the invocation emitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Provenance {
    /// The index of the token in the emitted stream.
    pub token: u32,
    /// Where that token came from.
    pub origin: ExpansionOrigin,
}

/// One invocation, as the compiler observed it.
#[derive(Clone, Debug)]
pub struct SupermacroExpansion {
    /// The definition that ran.
    pub definition: DefId,
    /// The form it was invoked through.
    pub form: ExpansionForm,
    /// The grammar it declared.
    pub mode: ExpansionMode,
    /// The position the call occupied.
    pub position: InvocationPosition,
    /// The span of the whole call, argument group included.
    pub call_span: Span,
    /// The span of the macro path, without the arguments.
    pub call_path: Span,
    /// The module the call was written in.
    pub module: ModuleId,
    /// How many expansions enclose the call, zero for a top-level one.
    ///
    /// The number is syntactic: it is the length of the ancestor chain the
    /// front end carries while lowering, so it is a property of the program and
    /// does not change when a memoized expansion is reused.
    pub depth: u32,
    /// The chain the invocation belonged to.
    ///
    /// A chain starts at a top-level invocation, and every expansion that
    /// invocation asks for belongs to it, so two records share this number
    /// exactly when they ran on one chain. The value is build-local: it comes
    /// from a process counter and is never printed, because a report must not
    /// depend on which chains other sessions happened to open. A consumer counts
    /// the distinct values, which is deterministic even when the records were
    /// reused from the memo table.
    pub chain: u64,
    /// The context the invocation's own tokens carry.
    ///
    /// The report names it by handle so a tool can find the scope set in the
    /// document's `contexts` list. The handle is an index into the session's
    /// table, which is what the snapshot of that table uses as its id.
    pub context: SyntaxContextId,
    /// The fingerprint of the caller's argument tokens, ignoring spans.
    pub arguments: Fingerprint,
    /// The fingerprint of an attribute's target, ignoring spans.
    ///
    /// A bang or derive record leaves this zero; an attribute uses it to tell
    /// two invocations of one macro on different items apart.
    pub target: Fingerprint,
    /// The fingerprint of the tokens the invocation produced.
    pub output: Fingerprint,
    /// The fingerprint of the semantic questions the invocation asked and the
    /// answers it received, in call order.
    ///
    /// The answer values enter, not the handles, so two runs that learn the
    /// same facts have the same fingerprint. A change that alters an answer
    /// changes this value even when the emitted tokens do not, which is what
    /// makes a cached expansion depend on what the macro observed.
    pub query_fingerprint: Fingerprint,
    /// The capabilities the declaration grants, sorted by name.
    pub grants: Vec<&'static str>,
    /// The supermacro API version the definition was written against.
    pub api: u32,
    /// The effective step limit of the invocation.
    pub step_limit: u64,
    /// The effective heap limit of the invocation, in bytes.
    pub heap_limit: u64,
    /// The declared inputs the invocation read, without their values.
    pub reads: Vec<String>,
    /// What the run spent.
    pub cost: ExpansionCost,
    /// How many diagnostics the run reported.
    pub diagnostics: u32,
    /// The tokens the run produced, printed the way `seal expand` shows them.
    pub printed: String,
    /// Where every emitted token came from, in stream order.
    pub provenance: Vec<Provenance>,
    /// Whether the invocation refused the call.
    ///
    /// A refusal expands to nothing and its record still exists: a tool that
    /// explains a failed build needs to show the invocation that failed.
    pub failed: bool,
}
