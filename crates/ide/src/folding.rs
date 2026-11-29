//! Folding ranges derived from item, block, and trivia spans.
//!
//! There is no separate fold tree: the parser already records every item and
//! every block, and the lexer keeps comments and the exact literal spans. A
//! range is line based, so this module converts byte spans to lines and drops
//! anything that does not cross one. The caller maps the kind to the protocol
//! value.

use std::collections::HashSet;
use std::sync::Arc;

use seal_ast::ItemKind;
use seal_ide_db::Parse;
use seal_lexer::{Lexed, TokenKind};
use seal_vfs::{LineIndex, PositionEncoding, TextRange};

use crate::{Cancellable, CancellationToken};

/// The most ranges one file may return.
const MAX_FOLDING_RANGES: usize = 1000;

/// How the editor groups a folded region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldingKind {
    /// A run of consecutive comments.
    Comment,
    /// A run of consecutive imports.
    Imports,
    /// An item, a block, or a multi-line literal.
    Region,
}

/// One foldable range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldingRange {
    /// The byte range the fold covers.
    pub range: TextRange,
    /// What the range represents.
    pub kind: FoldingKind,
}

/// Returns every foldable range of `parse`, ordered by start offset.
///
/// Only ranges that begin and end on different lines are returned. Ranges that
/// cover the same lines are collapsed, keeping the kind collected first (an
/// import run over the item that happens to cover the same lines).
pub(crate) fn folding_ranges(
    parse: &Parse,
    text: &str,
    lexed: &Lexed,
    cancel: &CancellationToken,
) -> Cancellable<Vec<FoldingRange>> {
    let Ok(index) = LineIndex::new(Arc::from(text)) else {
        return Ok(Vec::new());
    };
    let text_len = parse.text_len;
    let mut ranges = Vec::new();

    cancel.check()?;
    comment_runs(&lexed.trivia, &index, text_len, &mut ranges, cancel)?;
    import_runs(parse, &index, text_len, &mut ranges, cancel)?;
    literal_runs(lexed, &index, text_len, &mut ranges, cancel)?;
    item_ranges(parse, &index, text_len, &mut ranges, cancel)?;
    block_ranges(parse, &index, text_len, &mut ranges, cancel)?;

    ranges.sort_by_key(|entry| (entry.range.start, entry.range.end));
    // Folding is line based: an item and the block it contains often start and
    // end on the same lines even though their byte spans differ, and the client
    // cannot show two folds for one line range.
    let mut seen = HashSet::new();
    ranges.retain(|entry| seen.insert(lines(&index, entry.range)));
    ranges.truncate(MAX_FOLDING_RANGES);
    Ok(ranges)
}

/// Adds a range when it spans more than one line.
fn push(
    ranges: &mut Vec<FoldingRange>,
    index: &LineIndex,
    range: TextRange,
    kind: FoldingKind,
    text_len: u32,
) {
    let range = range.clamp(text_len);
    if range.is_empty() {
        return;
    }
    let (start, end) = lines(index, range);
    if start == end {
        return;
    }
    ranges.push(FoldingRange { range, kind });
}

/// Returns the first and last line a byte range touches.
fn lines(index: &LineIndex, range: TextRange) -> (u32, u32) {
    let start = index.position(range.start, PositionEncoding::Utf8).0;
    let end = index
        .position(range.end.saturating_sub(1), PositionEncoding::Utf8)
        .0;
    (start, end)
}

/// Groups comments whose lines touch.
fn comment_runs(
    trivia: &[seal_lexer::Trivia],
    index: &LineIndex,
    text_len: u32,
    ranges: &mut Vec<FoldingRange>,
    cancel: &CancellationToken,
) -> Cancellable<()> {
    let mut run: Option<(u32, u32, u32)> = None;
    for (position, comment) in trivia.iter().enumerate() {
        if position % 256 == 0 {
            cancel.check()?;
        }
        let range =
            TextRange::new(comment.span.lo().to_u32(), comment.span.hi().to_u32()).clamp(text_len);
        let (start_line, end_line) = lines(index, range);
        match run {
            Some((start, _, previous_end)) if start_line <= previous_end.saturating_add(1) => {
                run = Some((start, range.end, end_line));
            }
            Some((start, end, _)) => {
                push(
                    ranges,
                    index,
                    TextRange::new(start, end),
                    FoldingKind::Comment,
                    text_len,
                );
                run = Some((range.start, range.end, end_line));
            }
            None => run = Some((range.start, range.end, end_line)),
        }
    }
    if let Some((start, end, _)) = run {
        push(
            ranges,
            index,
            TextRange::new(start, end),
            FoldingKind::Comment,
            text_len,
        );
    }
    Ok(())
}

/// Groups consecutive top-level imports.
fn import_runs(
    parse: &Parse,
    index: &LineIndex,
    text_len: u32,
    ranges: &mut Vec<FoldingRange>,
    cancel: &CancellationToken,
) -> Cancellable<()> {
    let mut run: Option<(u32, u32)> = None;
    for (position, id) in parse.ast.program().items().iter().enumerate() {
        if position % 256 == 0 {
            cancel.check()?;
        }
        let item = parse.ast.item(*id);
        if matches!(item.kind, ItemKind::Use(_)) {
            let start = item.span.lo().to_u32().min(text_len);
            let end = item.span.hi().to_u32().min(text_len);
            run = Some((run.map_or(start, |(start, _)| start), end));
        } else if let Some((start, end)) = run.take() {
            push(
                ranges,
                index,
                TextRange::new(start, end),
                FoldingKind::Imports,
                text_len,
            );
        }
    }
    if let Some((start, end)) = run {
        push(
            ranges,
            index,
            TextRange::new(start, end),
            FoldingKind::Imports,
            text_len,
        );
    }
    Ok(())
}

/// Adds multi-line string and C-string tokens.
fn literal_runs(
    lexed: &Lexed,
    index: &LineIndex,
    text_len: u32,
    ranges: &mut Vec<FoldingRange>,
    cancel: &CancellationToken,
) -> Cancellable<()> {
    for (position, token) in lexed.tokens.iter().enumerate() {
        if position % 256 == 0 {
            cancel.check()?;
        }
        if !matches!(token.kind, TokenKind::Str(_) | TokenKind::CStr(_)) {
            continue;
        }
        push(
            ranges,
            index,
            TextRange::new(token.span.lo().to_u32(), token.span.hi().to_u32()),
            FoldingKind::Region,
            text_len,
        );
    }
    Ok(())
}

/// Adds every item span, including impl and trait members.
fn item_ranges(
    parse: &Parse,
    index: &LineIndex,
    text_len: u32,
    ranges: &mut Vec<FoldingRange>,
    cancel: &CancellationToken,
) -> Cancellable<()> {
    for (position, item) in parse.ast.item_arena().iter().enumerate() {
        if position % 256 == 0 {
            cancel.check()?;
        }
        // Imports have their own kind; adding the item too would duplicate the
        // range and force the region kind to win the deduplication.
        if matches!(item.kind, ItemKind::Use(_)) {
            continue;
        }
        push(
            ranges,
            index,
            TextRange::new(item.span.lo().to_u32(), item.span.hi().to_u32()),
            FoldingKind::Region,
            text_len,
        );
    }
    Ok(())
}

/// Adds every block span.
fn block_ranges(
    parse: &Parse,
    index: &LineIndex,
    text_len: u32,
    ranges: &mut Vec<FoldingRange>,
    cancel: &CancellationToken,
) -> Cancellable<()> {
    for (position, block) in parse.ast.block_arena().iter().enumerate() {
        if position % 256 == 0 {
            cancel.check()?;
        }
        push(
            ranges,
            index,
            TextRange::new(block.span.lo().to_u32(), block.span.hi().to_u32()),
            FoldingKind::Region,
            text_len,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_vfs::{Change, ChangeBatch, Vfs, VfsPath};
    use seal_workspace::Workspace;

    use crate::{AnalysisHost, CancellationToken, FoldingKind, FoldingRange};

    fn folds(text: &str) -> Vec<FoldingRange> {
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
        host.snapshot()
            .folding_ranges(file, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("the file has text")
    }

    fn offset(text: &str, needle: &str) -> u32 {
        u32::try_from(text.find(needle).expect("the needle is in the text")).expect("fits")
    }

    #[test]
    fn items_blocks_imports_comments_and_literals_fold() {
        let text = concat!(
            "module main;\n",
            "use app::one;\n",
            "use app::two;\n",
            "\n",
            "// first\n",
            "// second\n",
            "\n",
            "func outer() {\n",
            "    let value = \"first\\\n",
            "second\";\n",
            "    if true {\n",
            "        let inner = 1;\n",
            "    }\n",
            "}\n",
        );
        let ranges = folds(text);

        let imports_start = offset(text, "use app::one;");
        let imports_end = offset(text, "use app::two;") + "use app::two;".len() as u32;
        assert!(ranges.iter().any(|range| {
            range.kind == FoldingKind::Imports
                && range.range.start == imports_start
                && range.range.end == imports_end
        }));

        let comments_start = offset(text, "// first");
        let comments_end = offset(text, "// second") + "// second".len() as u32;
        assert!(ranges.iter().any(|range| {
            range.kind == FoldingKind::Comment
                && range.range.start == comments_start
                && range.range.end == comments_end
        }));

        let literal_start = offset(text, "\"first\\");
        let literal_end = offset(text, "second\";") + "second\"".len() as u32;
        assert!(ranges.iter().any(|range| {
            range.kind == FoldingKind::Region
                && range.range.start == literal_start
                && range.range.end == literal_end
        }));

        let function_start = offset(text, "func outer()");
        let inner = offset(text, "let inner");
        assert!(ranges.iter().any(|range| {
            range.kind == FoldingKind::Region
                && range.range.start == function_start
                && range.range.end > inner
        }));
        assert!(ranges.iter().any(|range| {
            range.kind == FoldingKind::Region
                && range.range.start > function_start
                && range.range.start <= inner
                && range.range.end > inner
        }));
    }

    #[test]
    fn one_line_ranges_are_dropped_and_identical_ranges_collapse() {
        let text = concat!(
            "use app::{\n",
            "    one,\n",
            "};\n",
            "func single() {}\n",
            "// note\n",
        );
        let ranges = folds(text);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].kind, FoldingKind::Imports);
        assert_eq!(ranges[0].range.start, 0);
        assert_eq!(ranges[0].range.end, offset(text, "};") + "};".len() as u32);
    }

    #[test]
    fn crlf_ranges_use_the_same_lines_as_lf() {
        let text = "func outer() {\r\n    let value = 1;\r\n}\r\n";
        let ranges = folds(text);
        assert!(!ranges.is_empty());
        let first = ranges
            .iter()
            .find(|range| range.range.start == 0)
            .expect("the function starts at offset zero");
        let start_line = text[..first.range.start as usize].matches('\n').count();
        let end_line = text[..first.range.end as usize - 1].matches('\n').count();
        assert_eq!(start_line, 0);
        assert_eq!(end_line, 2);
        for range in &ranges {
            assert!(range.range.start < range.range.end);
            assert!(range.range.end as usize <= text.len());
        }
        let mut lines = std::collections::HashSet::new();
        for range in &ranges {
            let start = text[..range.range.start as usize].matches('\n').count();
            let end = text[..range.range.end as usize - 1].matches('\n').count();
            assert!(lines.insert((start, end)), "duplicate line fold: {range:?}");
        }
    }
}
