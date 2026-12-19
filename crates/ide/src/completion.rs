//! Editor-neutral completion items and the request entry point.
//!
//! A request classifies the cursor, collects candidate names from the sources
//! that are legal there, ranks them once, and returns plain data. The protocol
//! layer converts the result; nothing here knows `lsp_types`.

mod attributes;
mod builtins;
mod context;
mod docs;
mod format;
mod imports;
mod keywords;
pub(crate) mod members;
mod metadata;
mod paths;
mod patterns;
mod ranking;
mod scope;
mod supermacros;

pub(crate) use context::receiver_range;
pub(crate) use members::resolve_named_item;
pub(crate) use paths::resolve_value_path;

use std::collections::HashSet;

use seal_ide_db::RootDatabase;
use seal_vfs::{FileId, TextRange, Vfs};

use crate::lex;
use crate::{Cancellable, CancellationToken, Cancelled};

use self::context::{CursorContext, PathContext};
use self::ranking::Candidate;

/// The default number of items one response may carry.
pub const DEFAULT_MAX_ITEMS: usize = 500;
/// The largest accepted item cap.
pub const MAX_ITEMS: usize = 2_000;
/// The number of candidates generated before filtering.
pub const CANDIDATE_LIMIT: usize = 10_000;

/// What a completion item introduces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CompletionKind {
    /// A function.
    Function,
    /// A method of a receiver.
    Method,
    /// A struct field.
    Field,
    /// A local binding.
    Variable,
    /// A struct.
    Struct,
    /// A union.
    Union,
    /// An enum.
    Enum,
    /// An enum variant.
    Variant,
    /// A trait.
    Trait,
    /// A module.
    Module,
    /// A constant.
    Constant,
    /// A static.
    Static,
    /// A type alias.
    TypeAlias,
    /// An opaque type.
    OpaqueType,
    /// A generic type parameter or `Self`.
    TypeParameter,
    /// A declarative macro.
    Macro,
    /// A keyword.
    Keyword,
    /// A structural snippet.
    Snippet,
    /// A compiler builtin.
    Builtin,
}

/// Where a completion item came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CompletionOrigin {
    /// The file being edited.
    CurrentFile,
    /// Another package, module, or the prelude.
    Workspace,
    /// A dependency package.
    Dependency,
    /// A standard-library package.
    Stdlib,
    /// A compiler intrinsic.
    Intrinsic,
}

/// How to insert an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionInsert {
    /// Plain text.
    Text(String),
    /// A snippet with `$` placeholders.
    Snippet(String),
}

impl CompletionInsert {
    /// Returns the text the item inserts.
    pub fn text(&self) -> &str {
        match self {
            Self::Text(text) | Self::Snippet(text) => text,
        }
    }
}

/// The secondary description of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionLabelDetail {
    /// The signature shown next to the label.
    pub detail: Option<String>,
    /// The owner, module, or kind that distinguishes the item.
    pub description: Option<String>,
}

/// One text edit that accompanies an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionTextEdit {
    /// The range the edit replaces.
    pub range: TextRange,
    /// The inserted text.
    pub text: String,
}

/// The declaration an item describes, for a later resolve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionTarget {
    /// The file path in the VFS.
    pub path: String,
    /// The range of the declaration's name.
    pub range: TextRange,
}

/// One ranked completion item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    /// The display label.
    pub label: String,
    /// What the item introduces.
    pub kind: CompletionKind,
    /// A signature or short type description.
    pub detail: Option<String>,
    /// The expanded label detail.
    pub label_detail: Option<CompletionLabelDetail>,
    /// Documentation, when resolve is unavailable and the value is local.
    pub documentation: Option<String>,
    /// How the item is inserted.
    pub insert: CompletionInsert,
    /// The range the item replaces.
    pub replace: TextRange,
    /// The server-owned ranking key.
    pub sort_text: String,
    /// The text the client filters with.
    pub filter_text: String,
    /// Whether the declaration is deprecated.
    pub deprecated: bool,
    /// Edits that must accompany the item.
    pub additional_edits: Vec<CompletionTextEdit>,
    /// The declaration the item describes.
    pub target: Option<CompletionTarget>,
    /// Where the item came from.
    pub origin: CompletionOrigin,
}

/// One completion response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionResult {
    /// The ranked items, capped by the request options.
    pub items: Vec<CompletionItem>,
    /// Whether more items exist than the response could carry.
    pub is_incomplete: bool,
}

/// The options one completion request uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CompletionOptions {
    /// Whether snippets may be offered.
    pub snippets: bool,
    /// Whether names from other modules may add an import edit.
    pub auto_import: bool,
    /// The maximum number of items to return.
    pub max_items: usize,
    /// Whether docs may be embedded when the client cannot resolve.
    pub inline_docs: bool,
}

impl Default for CompletionOptions {
    fn default() -> Self {
        Self {
            snippets: true,
            auto_import: true,
            max_items: DEFAULT_MAX_ITEMS,
            inline_docs: false,
        }
    }
}

/// Returns whether the caret accepts a callable as a call.
///
/// A `use` path is a different context, and a type annotation never offers a
/// function, so only the expression, member, and typed-path positions add the
/// argument list.
fn call_position(context: &CursorContext) -> bool {
    matches!(
        context,
        CursorContext::Expression(_)
            | CursorContext::Member { .. }
            | CursorContext::Path(PathContext::Module { .. } | PathContext::Associated { .. })
    )
}

/// Turns one source's cancellation into the soft-deadline flag.
///
/// A deadline keeps the candidates the source pushed before it stopped; an
/// explicit client cancellation stops the request with no response.
fn stopped(result: Cancellable<()>, cancel: &CancellationToken) -> Cancellable<bool> {
    match result {
        Ok(()) => Ok(false),
        Err(Cancelled::Deadline) if !cancel.hard_deadline_expired() => Ok(true),
        Err(reason) => Err(reason),
    }
}

/// Returns whether the file's package has no complete header facts.
///
/// A file outside the project, and a database without a project, are complete
/// by definition: the syntactic sources are the whole answer there.
fn package_facts_incomplete(db: &RootDatabase, file: FileId) -> bool {
    if db.project().is_none() {
        return false;
    }
    db.package_of(file)
        .is_some_and(|package| db.package_facts(package).is_none())
}

/// Computes completion at `offset`.
///
/// Returns `None` only when the file has no text. A suppressed context answers
/// a complete empty list; a file outside the project still gets syntactic
/// names, keywords, snippets, primitives, and builtins. The deadline is soft:
/// the collectors stop at the next source boundary and the partial list is
/// marked incomplete.
pub(crate) fn completion(
    db: &RootDatabase,
    vfs: &Vfs,
    cache: &crate::cache::AnalysisCache,
    file: FileId,
    offset: u32,
    options: CompletionOptions,
    cancel: &CancellationToken,
) -> Cancellable<Option<CompletionResult>> {
    let Some(parse) = db.parse(file) else {
        return Ok(None);
    };
    let Some(text) = db.text(file) else {
        return Ok(None);
    };
    let text = text.as_ref();
    let Some(lexed) = lex::lex(db, file, text) else {
        return Ok(None);
    };
    let offset = offset.min(parse.text_len);
    let cursor = context::classify(db, file, &parse, &lexed, text, offset);
    if matches!(cursor.context, CursorContext::Suppressed) {
        return Ok(Some(CompletionResult {
            items: Vec::new(),
            is_incomplete: false,
        }));
    }

    let mut deadline = cancel.deadline_expired();
    let mut candidates = Vec::new();
    let mut truncated = false;
    let mut push = |candidate: Candidate| {
        if candidates.len() < CANDIDATE_LIMIT {
            candidates.push(candidate);
        } else {
            truncated = true;
        }
    };

    let mut shadowed = HashSet::new();
    let mut scope_push = |candidate: Candidate| {
        shadowed.insert(candidate.label.clone());
        push(candidate);
    };
    if !deadline {
        deadline = stopped(
            scope::collect(
                db,
                cache,
                file,
                &parse,
                text,
                offset,
                &cursor,
                options,
                cancel,
                &mut scope_push,
            ),
            cancel,
        )?;
    }
    if !deadline {
        deadline = stopped(
            members::collect(
                db,
                file,
                &parse,
                text,
                offset,
                &cursor.context,
                options,
                cancel,
                &mut push,
            ),
            cancel,
        )?;
    }
    if !deadline {
        deadline = stopped(
            paths::collect(db, file, &cursor, offset, options, cancel, &mut push),
            cancel,
        )?;
    }
    if !deadline {
        attributes::collect(
            db,
            file,
            &parse.ast,
            offset,
            &cursor.context,
            options,
            &mut push,
        );
        format::collect(&cursor.context, &mut push);
        if let CursorContext::Pattern(position) = &cursor.context {
            deadline = stopped(
                patterns::collect(db, file, text, offset, position, options, cancel, &mut push),
                cancel,
            )?;
        }
    }
    let mut scan_capped = false;
    if !deadline {
        if matches!(cursor.context, CursorContext::Region) {
            scope::collect_regions(db, &parse.ast, offset, &mut push);
        }
        keywords::collect(&cursor, options, &mut push);
        builtins::collect(&cursor, options, &mut |candidate| {
            if !shadowed.contains(&candidate.label) {
                push(candidate);
            }
        });
        match imports::collect(
            db, file, &parse, text, &cursor, options, &shadowed, cancel, &mut push,
        ) {
            Ok(capped) => scan_capped = capped,
            Err(Cancelled::Deadline) if !cancel.hard_deadline_expired() => deadline = true,
            Err(reason) => return Err(reason),
        }
    }
    if options.snippets && call_position(&cursor.context) && !deadline {
        for candidate in &mut candidates {
            candidate.push_call_snippet();
        }
    }

    let (items, ranking_truncated) = ranking::rank(
        candidates,
        cursor.prefix,
        cursor.replace,
        options.max_items.clamp(1, MAX_ITEMS),
        truncated,
        cancel,
        |candidate| {
            metadata::enrich(db, cache, vfs, file, options.inline_docs, candidate);
        },
    )?;
    let facts_incomplete = !deadline && package_facts_incomplete(db, file);
    Ok(Some(CompletionResult {
        items,
        is_incomplete: truncated
            || ranking_truncated
            || scan_capped
            || facts_incomplete
            || deadline,
    }))
}

/// Returns the docs of the declaration whose name occupies `range`.
pub(crate) fn resolve(db: &RootDatabase, file: FileId, range: TextRange) -> Option<String> {
    docs::resolve(db, file, range)
}

#[cfg(test)]
mod tests {
    use super::{CompletionInsert, CompletionKind, CompletionOptions};

    #[test]
    fn defaults_are_complete() {
        let options = CompletionOptions::default();
        assert!(options.snippets);
        assert!(options.auto_import);
        assert_eq!(options.max_items, super::DEFAULT_MAX_ITEMS);
        assert!(!options.inline_docs);
    }

    #[test]
    fn insert_text_is_exposed_for_every_form() {
        assert_eq!(CompletionInsert::Text("name".into()).text(), "name");
        assert_eq!(
            CompletionInsert::Snippet("func $0".into()).text(),
            "func $0"
        );
        assert_eq!(CompletionKind::Function, CompletionKind::Function);
    }
}
