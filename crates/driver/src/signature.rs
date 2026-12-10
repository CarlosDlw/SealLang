//! Matching an invocation against the macro's declared call-site signature.
//!
//! A `@supermacro` declaration may state the shape of a call with
//! `signature(...)`: one entry per parameter, each entry a name, a kind, and an
//! optional cardinality marker. The check runs before the macro body, so a call
//! that writes another shape is refused at the token that broke it and nothing
//! is evaluated.
//!
//! The check reads tokens only. It never parses an expression, resolves a type,
//! evaluates a constant, or runs the macro, which is what lets the compiler and
//! the editor agree about a call without executing anything. The body keeps the
//! deep grammar of the tokens it receives; this list is the shallow surface the
//! declaration promises.
//!
//! The verdict is a reachability pass over (parameter, argument) pairs, so `*`
//! and `?` never need backtracking and one call costs one sweep of its tokens
//! per parameter. The diagnostic is a greedy replay of the same list: the
//! verdict already said the call is wrong, so the replay only has to explain one
//! reading of it.

use seal_ast::{SignatureMarker, TokenTree};
use seal_attributes::{Signature, SignatureKind, accepts, arguments, matches};
use seal_diagnostics::DiagCtxt;
use seal_lexer::TokenKind;
use seal_span::Span;
use seal_supermacro::MacroDef;
use seal_symbol::Interner;

use crate::expansion::error;

/// The largest number of characters one rendered argument may contribute.
const MAX_FOUND_CHARS: usize = 48;

/// Returns whether `trees` match `signature`, reporting `E2336` when they do not.
///
/// `call_span` is the whole call, which anchors the diagnostic for a parameter
/// the call does not write at all.
pub(crate) fn check(
    dcx: &DiagCtxt,
    interner: &Interner,
    definition: &MacroDef,
    signature: &Signature,
    trees: &[TokenTree],
    call_span: Span,
) -> bool {
    let arguments = arguments(trees);
    if matches(signature, &arguments) {
        return true;
    }
    report(dcx, interner, definition, signature, &arguments, call_span);
    false
}

/// How a call and a declared list part ways.
enum Failure {
    /// A required parameter has no argument left.
    Missing(usize),
    /// An argument is not written in the shape a parameter names.
    Mismatch {
        /// The index of the parameter, not of the argument.
        position: usize,
        /// The index of the argument.
        argument: usize,
    },
    /// Every parameter is filled and arguments remain.
    Unexpected(usize),
}

/// Reports the diagnostic for a call that does not match.
fn report(
    dcx: &DiagCtxt,
    interner: &Interner,
    definition: &MacroDef,
    signature: &Signature,
    arguments: &[&[TokenTree]],
    call_span: Span,
) {
    let name = &definition.name;
    let listed = signature.render(interner);
    let Some(failure) = replay(signature, arguments) else {
        // Unreachable in practice: every consumption the replay takes is one the
        // reachability pass allows, so a call that pass rejected cannot replay to
        // its end. The branch stays so a future change to either pass reports the
        // call instead of dropping it without a word.
        error(
            dcx,
            call_span,
            seal_error_codes::E2336,
            format!("`{name}` does not match its declared signature"),
        )
        .note(format!("the declared signature is `{listed}`"))
        .emit();
        return;
    };
    match failure {
        Failure::Missing(position) => {
            let parameter = &signature.parameters[position];
            error(
                dcx,
                call_span,
                seal_error_codes::E2336,
                format!(
                    "`{name}` expects {} for `{}`, but the call ends before it",
                    parameter.kind.shape(),
                    interner.resolve(parameter.name)
                ),
            )
            .secondary(parameter.span, "the parameter is declared here")
            .help(format!("the declared signature is `{listed}`"))
            .emit();
        }
        Failure::Mismatch { position, argument } => {
            let parameter = &signature.parameters[position];
            let found = describe(interner, arguments.get(argument).copied().unwrap_or(&[]));
            error(
                dcx,
                span_of(arguments, argument, call_span),
                seal_error_codes::E2336,
                format!(
                    "`{name}` expects {} for `{}`, found `{found}`",
                    parameter.kind.shape(),
                    interner.resolve(parameter.name)
                ),
            )
            .secondary(parameter.span, "the parameter is declared here")
            .help(format!("the declared signature is `{listed}`"))
            .emit();
        }
        Failure::Unexpected(argument) => {
            let written = arguments.get(argument).copied().unwrap_or(&[]);
            if written.is_empty() && declares_format(signature) {
                // A format macro parses its literal and its argument list
                // together. An empty slot between commas is a malformed entry
                // in that deeper grammar, not a value the shallow signature can
                // describe, so the call is refused with the message the format
                // grammar uses instead of the generic shape wording.
                error(
                    dcx,
                    span_of(arguments, argument, call_span),
                    seal_error_codes::E2336,
                    "a format argument is empty",
                )
                .note(format!("the declared signature is `{listed}`"))
                .help("write an expression between the commas, or remove one comma")
                .emit();
                return;
            }
            let found = describe(interner, written);
            error(
                dcx,
                span_of(arguments, argument, call_span),
                seal_error_codes::E2336,
                format!("`{name}` has no parameter for `{found}`"),
            )
            .note(format!("the declared signature is `{listed}`"))
            .help("remove the argument, or declare a parameter that accepts it")
            .emit();
        }
    }
}

/// Returns whether the signature declares a format message.
///
/// A `format` parameter means the macro owns the grammar of the literal and
/// the arguments after it. An empty slot in that list is therefore reported by
/// the format grammar, not as an argument no parameter describes.
fn declares_format(signature: &Signature) -> bool {
    signature
        .parameters
        .iter()
        .any(|parameter| parameter.kind == SignatureKind::Format)
}

/// Returns the first place the declared list and the call disagree.
///
/// The replay walks the list the way a reader would: a repetition takes what it
/// can, an optional parameter is written when its shape fits, and a required one
/// is expected to be there. `None` means the replay reached the end of the list
/// and the end of the arguments, which the caller only reaches for a call the
/// reachability pass already accepted.
fn replay(signature: &Signature, arguments: &[&[TokenTree]]) -> Option<Failure> {
    let mut argument = 0usize;
    for (position, parameter) in signature.parameters.iter().enumerate() {
        match parameter.marker {
            SignatureMarker::Required => {
                let Some(written) = arguments.get(argument) else {
                    return Some(Failure::Missing(position));
                };
                if !accepts(parameter.kind, written) {
                    return Some(Failure::Mismatch { position, argument });
                }
                argument += 1;
            }
            SignatureMarker::Optional => {
                if arguments
                    .get(argument)
                    .is_some_and(|written| accepts(parameter.kind, written))
                {
                    argument += 1;
                }
            }
            SignatureMarker::Repetition => {
                while arguments
                    .get(argument)
                    .is_some_and(|written| accepts(parameter.kind, written))
                {
                    argument += 1;
                }
            }
        }
    }
    (argument < arguments.len()).then_some(Failure::Unexpected(argument))
}

/// Returns the span the diagnostic points at.
///
/// An empty argument is a repeated comma, which has no token of its own; the
/// call's own span is the honest place for it.
fn span_of(arguments: &[&[TokenTree]], argument: usize, call_span: Span) -> Span {
    arguments
        .get(argument)
        .and_then(|written| written.first())
        .map_or(call_span, TokenTree::span)
}

/// Returns the text of one argument, capped for a diagnostic.
fn describe(interner: &Interner, written: &[TokenTree]) -> String {
    if written.is_empty() {
        return "nothing".to_owned();
    }
    let mut text = String::new();
    for tree in written {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&tree_text(interner, tree));
    }
    capped(text)
}

/// Returns the text of one tree for a diagnostic.
fn tree_text(interner: &Interner, tree: &TokenTree) -> String {
    match tree {
        TokenTree::Token(token) => token_text(interner, &token.kind),
        TokenTree::Group {
            delimiter, tokens, ..
        } => {
            let (open, close) = (delimiter.open(), delimiter.close());
            format!("{open}{} trees{close}", tokens.len())
        }
    }
}

/// Returns the spelling of one token kind.
///
/// The text of a name or a string lives in the interner, and the text of a fixed
/// token lives in the lexer's spelling table, so a diagnostic quotes a token
/// without reaching for the source file it came from.
fn token_text(interner: &Interner, kind: &TokenKind) -> String {
    match kind {
        TokenKind::Ident(symbol) => interner.resolve(*symbol).to_owned(),
        TokenKind::Str(symbol) => format!("\"{}\"", interner.resolve(*symbol)),
        TokenKind::CStr(symbol) => format!("c\"{}\"", interner.resolve(*symbol)),
        TokenKind::Char(value) => format!("'{value}'"),
        TokenKind::Byte(value) => format!("b'{value}'"),
        TokenKind::Int { value, .. } => value.to_string(),
        TokenKind::Float { value, .. } => value.to_string(),
        _ => kind.spelling().unwrap_or("a token").to_owned(),
    }
}

/// Cuts a rendered argument to the diagnostic's limit.
fn capped(text: String) -> String {
    if text.chars().count() <= MAX_FOUND_CHARS {
        return text;
    }
    let mut truncated: String = text.chars().take(MAX_FOUND_CHARS).collect();
    truncated.push('…');
    truncated
}
