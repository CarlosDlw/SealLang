//! Selection ranges from arena containment.
//!
//! Every node that contains the offset is a candidate, together with the token
//! at that offset. Sorting by span length and keeping only strictly containing
//! ranges produces the innermost-first chain the protocol asks for, without
//! adding parent pointers or a second tree.

use seal_ast::Ast;
use seal_ide_db::Parse;
use seal_lexer::Lexed;
use seal_span::Span;
use seal_vfs::TextRange;

use crate::{Cancellable, CancellationToken};

/// The most ranges one selection chain may have.
const MAX_SELECTION_RANGES: usize = 32;

/// Returns the enclosing ranges of `offset`, innermost first.
///
/// The chain ends at a top-level item unless the 32-range cap truncates it. A
/// file that cannot be addressed answers an empty chain; a position past the
/// end starts from the last top-level item so the editor still receives a valid
/// selection.
pub(crate) fn selection_ranges(
    parse: &Parse,
    text_len: u32,
    lexed: &Lexed,
    offset: u32,
    cancel: &CancellationToken,
) -> Cancellable<Vec<TextRange>> {
    let mut found = Vec::new();
    collect_ast(&parse.ast, offset, text_len, &mut found, cancel)?;
    collect_token(lexed, offset, text_len, &mut found, cancel)?;
    Ok(chain(found, parse, offset, text_len))
}

/// Adds every arena span that contains `offset`.
fn collect_ast(
    ast: &Ast,
    offset: u32,
    text_len: u32,
    found: &mut Vec<TextRange>,
    cancel: &CancellationToken,
) -> Cancellable<()> {
    add_all(
        ast.item_arena().iter(),
        |item| item.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.param_arena().iter(),
        |param| param.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.field_arena().iter(),
        |field| field.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.variant_arena().iter(),
        |variant| variant.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.generic_param_arena().iter(),
        |generic| generic.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.bound_arena().iter(),
        |bound| bound.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.cfg_expr_arena().iter(),
        |cfg| cfg.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.tuple_field_arena().iter(),
        |field| field.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.block_arena().iter(),
        |block| block.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.stmt_arena().iter(),
        |stmt| stmt.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.expr_arena().iter(),
        |expr| expr.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.pattern_arena().iter(),
        |pattern| pattern.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    add_all(
        ast.type_arena().iter(),
        |ty| ty.span,
        offset,
        text_len,
        found,
        cancel,
    )?;
    Ok(())
}

/// Adds all spans of one arena, checking cancellation between batches.
fn add_all<'a, T: 'a>(
    nodes: impl Iterator<Item = &'a T>,
    span: impl Fn(&T) -> Span,
    offset: u32,
    text_len: u32,
    found: &mut Vec<TextRange>,
    cancel: &CancellationToken,
) -> Cancellable<()> {
    for (index, node) in nodes.enumerate() {
        if index % 256 == 0 {
            cancel.check()?;
        }
        add(found, span(node), offset, text_len);
    }
    Ok(())
}

/// Adds the comment or token that starts at or before `offset`.
fn collect_token(
    lexed: &Lexed,
    offset: u32,
    text_len: u32,
    found: &mut Vec<TextRange>,
    cancel: &CancellationToken,
) -> Cancellable<()> {
    for (index, trivia) in lexed.trivia.iter().enumerate() {
        if index % 256 == 0 {
            cancel.check()?;
        }
        add_token(found, trivia.span, offset, text_len);
    }
    for (index, token) in lexed.tokens.iter().enumerate() {
        if index % 256 == 0 {
            cancel.check()?;
        }
        add_token(found, token.span, offset, text_len);
    }
    Ok(())
}

/// Adds a span when it contains the offset.
fn add(found: &mut Vec<TextRange>, span: Span, offset: u32, text_len: u32) {
    let range = TextRange::new(span.lo().to_u32(), span.hi().to_u32()).clamp(text_len);
    if range.is_empty() {
        return;
    }
    if range.start <= offset && (offset < range.end || (offset == range.end && offset == text_len))
    {
        found.push(range);
    }
}

/// Adds a lexed span when the offset is inside it, never at its end.
fn add_token(found: &mut Vec<TextRange>, span: Span, offset: u32, text_len: u32) {
    let range = TextRange::new(span.lo().to_u32(), span.hi().to_u32()).clamp(text_len);
    if !range.is_empty() && range.start <= offset && offset < range.end {
        found.push(range);
    }
}

/// Sorts, deduplicates, and keeps the strictly nested chain.
fn chain(mut found: Vec<TextRange>, parse: &Parse, offset: u32, text_len: u32) -> Vec<TextRange> {
    found.sort_by_key(|range| {
        (
            range.end - range.start,
            std::cmp::Reverse(range.start),
            range.end,
        )
    });
    let mut chain: Vec<TextRange> = Vec::new();
    for range in found {
        if chain.last() == Some(&range) {
            continue;
        }
        let nested = chain
            .last()
            .is_none_or(|inner| strictly_contains(range, *inner));
        if nested {
            chain.push(range);
            if chain.len() == MAX_SELECTION_RANGES {
                break;
            }
        }
    }
    if chain.is_empty() && offset == text_len {
        if let Some(id) = parse.ast.program().items().last() {
            let item = parse.ast.item(*id);
            let range =
                TextRange::new(item.span.lo().to_u32(), item.span.hi().to_u32()).clamp(text_len);
            if !range.is_empty() {
                chain.push(range);
            }
        }
    }
    // Convert to a pure innermost-first chain: a token at the same range as a
    // node was already collapsed, so every step is strictly larger.
    chain
}

/// Returns whether `outer` strictly contains `inner`.
fn strictly_contains(outer: TextRange, inner: TextRange) -> bool {
    outer.start <= inner.start
        && inner.end <= outer.end
        && (outer.start < inner.start || inner.end < outer.end)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_vfs::{Change, ChangeBatch, TextRange, Vfs, VfsPath};
    use seal_workspace::Workspace;

    use crate::{AnalysisHost, CancellationToken};

    fn ranges_at(text: &str, needle: &str) -> Vec<TextRange> {
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let path = VfsPath::parse("/ws/main.sl").expect("path parses");
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from(text),
            version: 1,
        });
        let change = host.vfs().apply(&batch);
        let file = change.vfs.file_id(&path).expect("file registered");
        host.apply_vfs_change(&change);
        let offset =
            u32::try_from(text.find(needle).expect("the needle is in the text")).expect("fits");
        host.snapshot()
            .selection_ranges(file, offset, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the file has text")
    }

    fn offset(text: &str, needle: &str) -> u32 {
        u32::try_from(text.find(needle).expect("the needle is in the text")).expect("fits")
    }

    #[test]
    fn an_identifier_grows_through_expression_statement_block_and_item() {
        let text = "func outer() {\n    let total = alpha + 1;\n    total\n}\n";
        let ranges = ranges_at(text, "alpha");
        assert!(ranges.len() >= 5, "{ranges:?}");
        assert_eq!(
            ranges[0],
            TextRange::new(offset(text, "alpha"), offset(text, "alpha") + 5)
        );
        assert!(ranges.iter().any(|range| {
            range.start == offset(text, "alpha") && range.end == offset(text, "1;") + 1
        }));
        assert!(ranges.iter().any(|range| {
            range.start == offset(text, "let total") && range.end == offset(text, "1;") + 2
        }));
        assert!(
            ranges
                .iter()
                .any(|range| range.start == offset(text, "func outer"))
        );
        for pair in ranges.windows(2) {
            assert!(
                pair[1].start <= pair[0].start && pair[0].end <= pair[1].end,
                "{pair:?}"
            );
            assert!(
                pair[1].start < pair[0].start || pair[0].end < pair[1].end,
                "{pair:?} is not strictly nested"
            );
        }
    }

    #[test]
    fn whitespace_starts_at_the_enclosing_block() {
        let text = "func outer() {\n    let x = 1;\n\n    x\n}\n";
        let ranges = ranges_at(text, "\n\n");
        let block_start = offset(text, "{\n    let x");
        let block_end =
            u32::try_from(text.rfind('}').expect("the block closes")).expect("fits") + 1;
        assert_eq!(ranges[0], TextRange::new(block_start, block_end));
    }

    #[test]
    fn a_multi_line_string_is_selected_before_its_statement() {
        let text = "func f() {\n    let s = \"first\\\nsecond\";\n    s\n}\n";
        let ranges = ranges_at(text, "second");
        let literal_start = offset(text, "\"first");
        let literal_end = offset(text, "second\";") + "second\"".len() as u32;
        assert_eq!(ranges[0], TextRange::new(literal_start, literal_end));
        assert!(ranges.iter().any(|range| {
            range.start == offset(text, "let s") && range.end == offset(text, "second\";") + 8
        }));
    }

    #[test]
    fn eof_and_broken_input_still_answer_a_valid_chain() {
        let text = "func single() {}\n";
        let eof = text.len() as u32;
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let path = VfsPath::parse("/ws/main.sl").expect("path parses");
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from(text),
            version: 1,
        });
        let change = host.vfs().apply(&batch);
        let file = change.vfs.file_id(&path).expect("file registered");
        host.apply_vfs_change(&change);
        let at_eof = host
            .snapshot()
            .selection_ranges(file, eof, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the file has text");
        assert_eq!(at_eof.len(), 1, "{at_eof:?}");
        assert_eq!(at_eof[0].start, 0);

        let broken = ranges_at("func broken(\n", "broken");
        assert!(!broken.is_empty());
        assert!(broken.iter().all(|range| range.start < range.end));
    }
}
