//! The host side of supermacros.
//!
//! A macro body is ordinary Seal code, so everything it can do is a **host
//! operation**: a small typed function declared by the standard library with
//! `@host("namespace.op")` and implemented here. The boundary is deliberately
//! narrow:
//!
//! - [`op`] is the manifest. One entry per operation, with arity, argument kinds,
//!   result kind, and the capability it needs. It is sorted and frozen, and the
//!   standard library's declarations are checked against it.
//! - [`handle`] is how objects cross. A handle packs a kind, a slot index, and a
//!   generation, so a token cannot be used as a stream and a handle from a
//!   finished invocation is `E2327` instead of the next invocation's object.
//! - [`kernel`] is the dispatch. It checks the name, the arity, the kinds, and
//!   the capability before a handler runs, and it owns every table one
//!   invocation uses.
//! - [`capability`] is the authority vocabulary, and the grant set a macro's
//!   declaration produces.
//! - [`budget`] is what one invocation chain may spend, shared by nested calls
//!   instead of granted per level.
//! - [`chain`] is the chain's identity, its open frames, and the two limits a
//!   stack owns: depth and the number of invocations.
//!
//! Values that cross are integers, booleans, text, and handles. No Rust type, no
//! address, and no borrow reaches a macro, which is what makes the boundary
//! reviewable and the execution deterministic: no operation reads a clock, an
//! address, the environment, or a file.
//!
//! # Example
//!
//! ```ignore
//! let mut kernel = Kernel::new(source_map, interner, Grants::always());
//! let stream = kernel.call("token.lex", &[HostValue::Text("a + b".to_owned())], span)?;
//! let len = kernel.call("token.len", &[stream], span)?;
//! assert_eq!(len, HostValue::Usize(3));
//! kernel.finish();
//! ```

#![warn(missing_docs)]

pub mod budget;
mod builder;
pub mod capability;
pub mod chain;
mod cursor;
pub mod def;
pub mod diagnostic;
pub mod error;
pub mod expand;
pub mod handle;
pub mod kernel;
pub mod op;
pub mod origin;
pub mod queries;
pub mod scope;
mod stream;
pub mod token;
pub mod value;

#[cfg(test)]
mod tests;

use seal_span::Span;

pub use budget::{BudgetExhausted, BudgetHandle, BudgetKind, BudgetLimits, ChainBudget, Charge};
pub use capability::{Capability, Grants};
pub use chain::{ChainEnter, ChainEnterError, ChainFrame, ChainHandle, ChainId, ChainPath};
pub use def::{Form, MacroDef, MacroDefId, MacroTable, Mode, Position};
pub use diagnostic::{Applicability, DiagnosticState, Severity};
pub use error::HostError;
pub use expand::{Engine, ExpandFailure, ExpansionRun, Expansions, MacroFacts, ResolveOutcome};
pub use handle::{Handle, HandleError, HandleKind, HandleTable};
pub use kernel::{HelperAttribute, HelperGroup, Kernel, KernelStats, MAX_GROUP_DEPTH};
pub use op::{ArgKind, OpSpec, OpTable, is_nondeterministic, needs_live_pass};
pub use origin::Origin;
pub use queries::{ConfigValue, ConstValue, Queries, QueryError, QueryOutcome};
pub use scope::ScopeOps;

/// The target facts a macro may read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetFacts {
    /// The target operating system.
    pub os: String,
    /// The target architecture.
    pub arch: String,
    /// The pointer width in bits.
    pub pointer_width: u16,
    /// The endianness tag: `0` little, `1` big.
    pub endian: u8,
    /// The target triple.
    pub triple: String,
    /// The configuration this build was planned with.
    pub build: BuildFacts,
}

/// The build configuration a macro may read.
///
/// These facts come from the invocation that started the build, not from the
/// machine that runs it: the configuration selects which files the front end
/// reads, so a macro that branches on one of them produces the expansion the
/// selected build needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BuildFacts {
    /// Whether debug assertions are active.
    pub debug_assertions: bool,
    /// Whether this instance is a test build.
    pub test: bool,
    /// Whether this instance is a benchmark build.
    pub bench: bool,
}

/// How much of one chain's budget remains at a query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BudgetRemaining {
    /// Steps left in the chain.
    pub steps: u64,
    /// Heap bytes left in the chain.
    pub heap_bytes: u64,
    /// Host calls left in the chain.
    pub host_calls: u64,
}
pub use token::{Delimiter, GROUP_TAG, Group, TokenBody, TokenSlot, kind_tag};
pub use value::HostValue;

/// The host side a macro runtime dispatches into.
///
/// The trait exists so the interpreter never depends on how the tables are
/// arranged: it hands over the operation name, the arguments, and the source
/// range of the call, and receives either a value or the reason the boundary
/// refused.
pub trait Host {
    /// Dispatches one operation by name.
    fn call(&mut self, op: &str, args: &[HostValue], span: Span) -> Result<HostValue, HostError>;

    /// Dispatches one operation the caller already resolved through
    /// [`OpTable`].
    ///
    /// This is the path a running macro uses: the interpreter resolves a
    /// declaration's operation name once, keeps the table entry, and passes it
    /// here, so a call costs no name lookup, no allocation and no clone.
    fn call_spec(
        &mut self,
        spec: &'static OpSpec,
        args: &[HostValue],
        span: Span,
    ) -> Result<HostValue, HostError>;
}

impl Host for Kernel<'_> {
    fn call(&mut self, op: &str, args: &[HostValue], span: Span) -> Result<HostValue, HostError> {
        Kernel::call(self, op, args, span)
    }

    fn call_spec(
        &mut self,
        spec: &'static OpSpec,
        args: &[HostValue],
        span: Span,
    ) -> Result<HostValue, HostError> {
        Kernel::call_spec(self, spec, args, span)
    }
}
