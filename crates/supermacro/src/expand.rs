//! Programmatic expansion: resolving a macro, reading its facts, and running it.
//!
//! A macro body can ask the compiler to resolve another macro in the caller's
//! scope and expand it with the same chain budget. The compiler owns the name
//! resolution, the compiled definition, and the nested run; this module is the
//! boundary between a macro body and that work.
//!
//! The trait is implemented by the driver, which has the front end and the
//! compiled definitions. The kernel validates every handle before calling, so an
//! implementation only sees references it produced.

use seal_lexer::Token;
use seal_span::Span;

use crate::def::{Form, Mode};
use crate::diagnostic::DiagnosticState;

/// What a resolved name is.
///
/// The reference is the implementation's own index: the kernel stores it in a
/// `MacroRef` handle and hands it back on every later question, so a macro can
/// hold a reference across calls without seeing the compiler's tables.
#[derive(Clone, Debug)]
pub struct MacroFacts {
    /// Which engine runs the macro.
    pub engine: Engine,
    /// The declared name.
    pub name: String,
    /// The invocation surface the declaration selects.
    pub form: Form,
    /// The grammar the definition produces.
    pub mode: Mode,
    /// The API version the declaration targets.
    pub api: u32,
    /// The capabilities the declaration grants, in declaration order.
    pub capabilities: Vec<String>,
    /// The helper attributes the declaration claims, in declaration order.
    pub helpers: Vec<String>,
    /// The declared step allowance.
    pub budget_steps: u64,
    /// The declared heap allowance.
    pub budget_heap: u64,
    /// The span of the declaration's name.
    pub span: Span,
}

/// The engine that runs a macro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// The declarative template engine.
    Declarative,
    /// The macro-body engine.
    Supermacro,
}

impl Engine {
    /// Returns the stable tag the boundary carries.
    pub const fn tag(self) -> u64 {
        match self {
            Self::Declarative => 0,
            Self::Supermacro => 1,
        }
    }
}

/// The answer to one resolution.
#[derive(Clone, Debug)]
pub enum ResolveOutcome {
    /// The name resolves to one macro.
    Resolved(u64),
    /// The name resolves to no macro.
    NotFound(String),
    /// The name resolves to more than one macro.
    Ambiguous(String),
}

/// Why a programmatic expansion did not produce tokens.
#[derive(Clone, Debug)]
pub enum ExpandFailure {
    /// The reference names no macro the implementation still holds.
    NotFound,
    /// The name resolved to more than one macro.
    Ambiguous,
    /// The attachment does not match the callee's form.
    WrongForm(Form),
    /// The invoking package denies a capability the callee needs.
    Denied(String),
    /// The expansion re-entered itself with the same input.
    Cycle(String),
    /// The callee failed, and these are the diagnostics it produced.
    Failed(Vec<DiagnosticState>),
    /// The chain would exceed a limit.
    Limit(String),
}

/// A finished programmatic expansion.
#[derive(Clone, Debug)]
pub struct ExpansionRun {
    /// The tokens the callee produced.
    ///
    /// Shared with the memoized expansion the host returned, so a run that is
    /// replayed does not copy its stream to hand it over.
    pub tokens: std::sync::Arc<[Token]>,
    /// The diagnostics the callee reported, ready for the caller to forward.
    pub diagnostics: Vec<DiagnosticState>,
}

/// The compiler operations a macro body can ask for.
pub trait Expansions {
    /// Resolves a macro path at the call site.
    fn resolve(&mut self, tokens: &[Token], span: Span) -> ResolveOutcome;

    /// Returns the facts of a reference this implementation produced.
    fn info(&mut self, reference: u64) -> Option<MacroFacts>;

    /// Runs the macro `reference` names.
    ///
    /// `attachment` is the declaration an attribute or derive callee reads; it
    /// is `None` for a bang callee. A form that does not match the reference is
    /// [`ExpandFailure::WrongForm`].
    fn expand(
        &mut self,
        reference: u64,
        arguments: &[Token],
        attachment: Option<&[Token]>,
    ) -> Result<ExpansionRun, ExpandFailure>;

    /// Reports that the chain refused the nested run for `message`.
    ///
    /// The refusal is the compiler's diagnostic (`E2326`), not a value: a chain
    /// that reached a limit cannot continue, and a macro that swallowed the
    /// report would hide why the build is about to fail. The default does
    /// nothing so a test implementation need not report.
    fn report_limit(&mut self, _message: &str, _span: Span) {}
}
