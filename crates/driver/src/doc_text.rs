//! Extracting doc comments from source spans.
//!
//! `seal-parser` keeps the source range of attached documentation comments in
//! the AST. Turning that range into text is shared with the editor, so the
//! compiler and hover show exactly the same documentation.

use seal_span::Span;
use seal_symbol::Interner;

/// Returns the documentation text attached to `docs`, when the span is valid.
pub(crate) fn render(
    source_map: &seal_span::SourceMap,
    docs: Option<Span>,
    _interner: &Interner,
) -> Option<String> {
    let span = docs?;
    let file = source_map.file(span.file())?;
    seal_lexer::docs::render(file.text(), span)
}
