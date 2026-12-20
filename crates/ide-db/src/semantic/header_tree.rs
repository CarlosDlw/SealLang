//! Position-normalized header syntax and its current source layout.
//!
//! A [`HeaderItemTree`] is the part of one file that can influence header
//! analysis: every token and comment outside function, constant, static, trait
//! method, and associated-constant bodies. Token text and token boundaries are
//! preserved; absolute positions are not. Two files whose header text is equal
//! produce equal trees even when a body edit shifts every later line.
//!
//! [`HeaderLayout`] carries the positions of those same lexemes, plus the full
//! span of every item. It is recomputed from the current parse and is never
//! compared by the position-free header queries. Anchors are resolved against
//! it, so a cached header result survives a body edit and still reports exact
//! current ranges.

// `salsa::tracked` expands a helper that clippy attributes to a newer MSRV.
#![allow(clippy::incompatible_msrv)]

use std::collections::BTreeMap;
use std::sync::Arc;

use seal_ast::{Ast, ItemKind};
use seal_lexer::TriviaKind;
use seal_symbol::Interner;
use seal_vfs::{FileId, TextRange};

use crate::Parse;
use crate::db::Db;
use crate::workspace::{WorkspaceInput, file_data_query, parse_file};

/// What one header lexeme is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum HeaderLexemeKind {
    /// A significant token. The end-of-file token is not part of the tree.
    Token,
    /// A line comment.
    LineComment,
    /// A block comment.
    BlockComment,
    /// An outer line documentation comment.
    OuterLineDoc,
    /// An inner line documentation comment.
    InnerLineDoc,
    /// An outer block documentation comment.
    OuterBlockDoc,
    /// An inner block documentation comment.
    InnerBlockDoc,
}

impl HeaderLexemeKind {
    fn from_trivia(kind: TriviaKind) -> Self {
        match kind {
            TriviaKind::LineComment => Self::LineComment,
            TriviaKind::BlockComment => Self::BlockComment,
            TriviaKind::OuterLineDoc => Self::OuterLineDoc,
            TriviaKind::InnerLineDoc => Self::InnerLineDoc,
            TriviaKind::OuterBlockDoc => Self::OuterBlockDoc,
            TriviaKind::InnerBlockDoc => Self::InnerBlockDoc,
        }
    }
}

/// One semantic header lexeme.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct HeaderLexeme {
    /// The lexeme category.
    pub(crate) kind: HeaderLexemeKind,
    /// The exact source text.
    pub(crate) text: Arc<str>,
    /// Whether a line break preceded this token. Comments carry `false`;
    /// their text already fixes their own spelling and placement in the tree.
    pub(crate) preceded_by_newline: bool,
}

/// The position-free header projection of one file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct HeaderItemTree {
    lexemes: Vec<HeaderLexeme>,
}

impl HeaderItemTree {
    /// Returns the header lexemes in source order.
    pub(crate) fn lexemes(&self) -> &[HeaderLexeme] {
        &self.lexemes
    }

    /// Returns whether the header has no lexemes.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.lexemes.is_empty()
    }

    /// Returns a stable fingerprint of the tree.
    pub(crate) fn fingerprint(&self) -> u128 {
        let mut hasher = seal_hash::StableHasher::new();
        hasher.write_usize(self.lexemes.len());
        for lexeme in &self.lexemes {
            hasher.write_u8(lexeme.kind as u8);
            hasher.write_u8(u8::from(lexeme.preceded_by_newline));
            hasher.write_usize(lexeme.text.len());
            hasher.write_str(&lexeme.text);
        }
        hasher.finish().as_u128()
    }
}

/// One located lexeme in the current parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HeaderLexemeRange {
    /// The current byte range of the lexeme.
    pub(crate) range: TextRange,
}

/// Current positions of a file's header lexemes and items.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HeaderLayout {
    lexemes: Vec<HeaderLexemeRange>,
    items: BTreeMap<u32, TextRange>,
    text_len: u32,
}

impl HeaderLayout {
    /// Returns the current range of the lexeme with `ordinal`.
    pub(crate) fn lexeme(&self, ordinal: u32) -> Option<TextRange> {
        self.lexemes.get(ordinal as usize).map(|entry| entry.range)
    }

    /// Returns the current full span of the item with raw id `item`.
    pub(crate) fn item(&self, item: u32) -> Option<TextRange> {
        self.items.get(&item).copied()
    }

    /// Returns the current text length of the file.
    pub(crate) fn text_len(&self) -> u32 {
        self.text_len
    }

    /// Returns the number of header lexemes.
    pub(crate) fn len(&self) -> usize {
        self.lexemes.len()
    }
}

/// A header parse whose equality ignores body edits and line shifts.
#[derive(Clone)]
pub(crate) struct HeaderParse {
    /// The tree of the revision that produced the header state.
    pub(crate) ast: Arc<Ast>,
    /// The text of that revision, shared with the session that lowers it.
    pub(crate) text: Arc<str>,
    /// The position-free header projection.
    pub(crate) tree: Arc<HeaderItemTree>,
    /// The layout of the header revision, used to anchor its spans.
    pub(crate) layout: Arc<HeaderLayout>,
}

impl PartialEq for HeaderParse {
    fn eq(&self, other: &Self) -> bool {
        self.tree == other.tree
    }
}

impl Eq for HeaderParse {}

impl std::fmt::Debug for HeaderParse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeaderParse")
            .field("lexemes", &self.tree.lexemes.len())
            .field("text_len", &self.text.len())
            .finish()
    }
}

/// Extracts the header tree and current layout from one parse.
pub(crate) fn extract_header(
    parse: &Parse,
    text: &Arc<str>,
    symbols: &Interner,
) -> (HeaderItemTree, HeaderLayout) {
    seal_cancel::checkpoint();
    let excluded = excluded_body_spans(&parse.ast, symbols);
    let text_len = u32::try_from(text.len()).unwrap_or(u32::MAX);

    struct Entry {
        start: u32,
        end: u32,
        kind: HeaderLexemeKind,
        newline: bool,
    }

    let mut entries: Vec<Entry> = Vec::with_capacity(parse.lexed.tokens.len());
    for token in &parse.lexed.tokens {
        seal_cancel::checkpoint();
        if token.kind == seal_lexer::TokenKind::Eof {
            continue;
        }
        let start = token.span.lo().to_u32();
        let end = token.span.hi().to_u32();
        if is_excluded(start, end, &excluded) {
            continue;
        }
        entries.push(Entry {
            start,
            end,
            kind: HeaderLexemeKind::Token,
            newline: token.preceded_by_newline,
        });
    }
    for trivia in &parse.lexed.trivia {
        let start = trivia.span.lo().to_u32();
        let end = trivia.span.hi().to_u32();
        if is_excluded(start, end, &excluded) {
            continue;
        }
        entries.push(Entry {
            start,
            end,
            kind: HeaderLexemeKind::from_trivia(trivia.kind),
            newline: false,
        });
    }
    entries.sort_by_key(|entry| (entry.start, entry.end));

    let mut lexemes = Vec::with_capacity(entries.len());
    let mut ranges = Vec::with_capacity(entries.len());
    for entry in entries {
        let text_slice = text
            .get(entry.start as usize..entry.end as usize)
            .unwrap_or_default();
        lexemes.push(HeaderLexeme {
            kind: entry.kind,
            text: Arc::from(text_slice),
            preceded_by_newline: entry.newline,
        });
        ranges.push(HeaderLexemeRange {
            range: TextRange::new(entry.start, entry.end),
        });
    }

    let mut items = BTreeMap::new();
    for (id, item) in parse.ast.item_arena().iter_enumerated() {
        items.insert(
            id.as_usize() as u32,
            TextRange::new(item.span.lo().to_u32(), item.span.hi().to_u32()),
        );
    }
    (
        HeaderItemTree { lexemes },
        HeaderLayout {
            lexemes: ranges,
            items,
            text_len,
        },
    )
}

/// Extracts the normalized lexemes inside `range` and their current ranges.
pub(crate) fn lexemes_in_range(
    parse: &Parse,
    text: &Arc<str>,
    range: TextRange,
) -> (Vec<HeaderLexeme>, Vec<TextRange>) {
    let mut entries: Vec<(u32, u32, HeaderLexemeKind, bool)> = Vec::new();
    for token in &parse.lexed.tokens {
        seal_cancel::checkpoint();
        if token.kind == seal_lexer::TokenKind::Eof {
            continue;
        }
        let start = token.span.lo().to_u32();
        let end = token.span.hi().to_u32();
        if start >= range.start && end <= range.end && start < end {
            entries.push((
                start,
                end,
                HeaderLexemeKind::Token,
                token.preceded_by_newline,
            ));
        }
    }
    for trivia in &parse.lexed.trivia {
        let start = trivia.span.lo().to_u32();
        let end = trivia.span.hi().to_u32();
        if start >= range.start && end <= range.end && start < end {
            entries.push((
                start,
                end,
                HeaderLexemeKind::from_trivia(trivia.kind),
                false,
            ));
        }
    }
    entries.sort_by_key(|entry| (entry.0, entry.1));
    let mut lexemes = Vec::with_capacity(entries.len());
    let mut ranges = Vec::with_capacity(entries.len());
    for (start, end, kind, preceded_by_newline) in entries {
        let slice = text.get(start as usize..end as usize).unwrap_or_default();
        lexemes.push(HeaderLexeme {
            kind,
            text: Arc::from(slice),
            preceded_by_newline,
        });
        ranges.push(TextRange::new(start, end));
    }
    (lexemes, ranges)
}

/// Returns whether `range` lies inside one of the excluded body spans.
fn is_excluded(start: u32, end: u32, excluded: &[(u32, u32)]) -> bool {
    excluded
        .iter()
        .any(|(lo, hi)| start >= *lo && end <= *hi && start < end)
}

/// Collects every body range that is not part of the header projection.
fn excluded_body_spans(ast: &Ast, symbols: &Interner) -> Vec<(u32, u32)> {
    let mut spans = Vec::new();
    for (_, item) in ast.item_arena().iter_enumerated() {
        // A `@supermacro` definition's body is part of the header semantics:
        // the macro host compiles it before any item expansion completes.
        let is_supermacro = item
            .attributes
            .iter()
            .any(|attribute| symbols.resolve(attribute.name) == "supermacro");
        if is_supermacro {
            continue;
        }
        let body = match &item.kind {
            ItemKind::Func(function) => function.body.map(|block| ast.block(block).span),
            ItemKind::Const(constant) => Some(ast.expr(constant.init).span),
            ItemKind::Static(declaration) => Some(ast.expr(declaration.init).span),
            ItemKind::TraitMethod(method) => method.body.map(|block| ast.block(block).span),
            ItemKind::AssocConst(constant) => constant.value.map(|expr| ast.expr(expr).span),
            _ => None,
        };
        if let Some(span) = body {
            spans.push((span.lo().to_u32(), span.hi().to_u32()));
        }
    }
    spans
}

/// Parses one file into its position-normalized header representation.
#[salsa::tracked(returns(clone))]
pub(crate) fn header_parse_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    file: FileId,
) -> Option<Arc<HeaderParse>> {
    salsa::Database::unwind_if_revision_cancelled(db);
    let parse = parse_file(db, workspace, file)?;
    let data = file_data_query(db, workspace, file)?;
    let (tree, layout) = extract_header(&parse, &data.text, db.symbols());
    Some(Arc::new(HeaderParse {
        ast: Arc::clone(&parse.ast),
        text: data.text,
        tree: Arc::new(tree),
        layout: Arc::new(layout),
    }))
}

/// Computes the current positions of a file's header lexemes.
#[salsa::tracked(returns(clone))]
pub(crate) fn header_layout_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    file: FileId,
) -> Option<Arc<HeaderLayout>> {
    salsa::Database::unwind_if_revision_cancelled(db);
    let parse = parse_file(db, workspace, file)?;
    let data = file_data_query(db, workspace, file)?;
    let (_, layout) = extract_header(&parse, &data.text, db.symbols());
    Some(Arc::new(layout))
}

/// Returns the header item tree of one file.
#[cfg(test)]
pub(crate) fn header_item_tree(
    db: &dyn Db,
    workspace: WorkspaceInput,
    file: FileId,
) -> Option<Arc<HeaderItemTree>> {
    header_parse_query(db, workspace, file).map(|parse| Arc::new(parse.tree.as_ref().clone()))
}
