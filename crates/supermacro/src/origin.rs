//! Where a token an invocation produced came from.
//!
//! Provenance is a kernel fact, not a reconstruction: the synthetic file a macro
//! lexed from is registered per invocation and freed with it, so only the kernel
//! can say that a token came from `token.lex` in the macro body or from the
//! caller's argument. The record keeps the entries its output needs, so a
//! diagnostic in generated code can point at the macro body while a token the
//! macro passed through still points at the caller.

use seal_span::Span;

/// The origin of one token an invocation emitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A caller token the invocation passed through, at its own source span.
    Source(Span),
    /// A token the invocation generated.
    ///
    /// `site` is the macro-body call that generated it, which is where a
    /// diagnostic about the token belongs; `span` is where the token itself
    /// covers, which may be in a synthetic file.
    Expanded {
        /// The macro-body call that generated the token.
        site: Span,
        /// The range the generated token covers.
        span: Span,
    },
    /// A token the invocation generated with a context it chose.
    ///
    /// The compiler keeps the context the macro put on the token instead of
    /// replacing it with the invocation's own: `context.ident` and
    /// `context.with_token` exist to choose it. A diagnostic about the token
    /// still points at the macro body, like [`Origin::Expanded`].
    Contextual {
        /// The macro-body call that generated the token.
        site: Span,
        /// The range the generated token covers.
        span: Span,
    },
}
