//! Type questions a macro may ask the front end.
//!
//! The engine does not resolve names: it runs a macro body over handles, and a
//! handle carries no scope. The answers therefore come from the front end
//! through this trait, which is the host seam the kernel dispatches to. The
//! driver implements it over the live lowering pass, so a name resolves exactly
//! as the pass would resolve the same annotation at the same place.
//!
//! Every answer is a value. A name that does not resolve is an error the macro
//! can inspect and report in its own words, not a diagnostic emitted behind its
//! back, which is what makes a query usable in a conditional.

use seal_lexer::Token;
use seal_span::Span;

/// One refused answer, in the vocabulary the standard library exposes.
///
/// The kind is the stable tag the front end assigned, so a macro branches on a
/// number and never parses the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryError {
    /// The stable refusal kind.
    pub kind: u64,
    /// The front end's explanation, ready for the macro to show.
    pub message: String,
    /// Where the refusal happened, in the tokens the macro asked about.
    pub span: Span,
}

/// What one query answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryOutcome {
    /// The tokens resolve to a type, identified by its front-end word.
    Type(u64),
    /// The type has a size and an alignment, in bytes.
    Layout {
        /// The size, padding included.
        size: u64,
        /// The alignment. Always a power of two.
        align: u64,
    },
    /// The question has no answer.
    Error(QueryError),
}

/// The type questions the kernel can dispatch.
///
/// The trait takes `&mut self` because the front end lends its live pass, which
/// is not re-entrant: a query runs while the pass is suspended in an expansion
/// and must not start another one.
pub trait Queries {
    /// Parses `tokens` as one type and resolves it at the invocation's site.
    fn resolve_type(&mut self, tokens: &[Token], span: Span) -> QueryOutcome;

    /// Renders `ty` in source syntax, as the compiler would print it.
    ///
    /// Rendering cannot fail: every type has a spelling, including an inference
    /// variable, which prints as `?T0`.
    fn type_name(&mut self, ty: u64) -> String;

    /// Returns the source text of `ty`, ready to lex back into tokens.
    ///
    /// The text is the same syntax [`Self::type_name`] prints, so a macro that
    /// splices it back writes the type it resolved instead of a paraphrase.
    fn type_source(&mut self, ty: u64) -> String;

    /// Computes the size and alignment of `ty`.
    fn type_layout(&mut self, ty: u64) -> QueryOutcome;
}
