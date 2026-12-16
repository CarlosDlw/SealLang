//! The documents a macro expansion produced, as the editor sees them.
//!
//! In editor mode the macro host prints each expansion into a file of its own
//! and places every produced token inside that file's text. The lowering then
//! works as it always does: a generated item is an item, at a position in a
//! file, so every span-based feature answers on it without a translation step.
//! This module is the other half of that: it names the generated files in the
//! editor's id space, keeps their text, and records where each piece of
//! generated code came from.
//!
//! The provenance the run attaches to every produced token is what makes the
//! map possible: a token the macro generated points at the template call that
//! wrote it, and a token the invocation passed through points at the caller.
//! The table is kept per token range inside the expansion text, so a position
//! in generated code resolves to the template line or the caller position it
//! came from.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use seal_hir::{ExpansionOrigin, Hir, InvocationPosition, ModulePath};
use seal_span::{FileId as SpanFile, SourceMap, Span};
use seal_vfs::{FileId, TextRange};

use super::facts::SpanFiles;

/// Where a piece of generated code came from, in the editor's file space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeneratedFrom {
    /// The file the origin lies in: a real file, or another expansion.
    pub file: FileId,
    /// The byte range inside that file.
    pub range: TextRange,
}

/// Where one token of an expansion came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenOrigin {
    /// A caller token the invocation passed through, at its own position.
    Caller(GeneratedFrom),
    /// A token the macro generated, at the template call that wrote it.
    Template(GeneratedFrom),
}

/// One token of an expansion: the range it occupies in the expansion text and
/// where it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeneratedToken {
    /// The range in the expansion's text.
    pub range: TextRange,
    /// The origin of the token.
    pub origin: TokenOrigin,
}

/// One expansion published as a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionFile {
    /// The generated file id the analysis gives the expansion.
    pub file: FileId,
    /// The span-space id the lowering used for the expansion's tokens.
    pub span_file: SpanFile,
    /// The package whose lowering produced the expansion.
    pub package: usize,
    /// The module the call was written in, which is where the generated items
    /// belong and which scopes a name inside them sees.
    pub module: ModulePath,
    /// The displayed name of the document.
    pub name: String,
    /// The text of the document: the printed expansion.
    pub text: Arc<str>,
    /// The call that produced the expansion.
    pub call_site: Option<GeneratedFrom>,
    /// The macro definition that ran, at its declaration.
    pub template: Option<GeneratedFrom>,
    /// Every produced token, in stream order.
    pub tokens: Vec<GeneratedToken>,
}

impl ExpansionFile {
    /// Returns the number of bytes in the expansion's text.
    pub fn len(&self) -> u32 {
        u32::try_from(self.text.len()).unwrap_or(u32::MAX)
    }

    /// Returns whether the expansion produced no text.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns the origin of the token at `offset` in the expansion text.
    ///
    /// A position between tokens resolves to the token before it, or to the
    /// first token when the position precedes it, so a caret at the end of a
    /// name still names that name.
    pub fn origin_at(&self, offset: u32) -> Option<TokenOrigin> {
        let mut chosen: Option<&GeneratedToken> = None;
        for token in &self.tokens {
            if token.range.contains(offset) {
                return Some(token.origin);
            }
            if token.range.end <= offset {
                chosen = Some(token);
            }
        }
        chosen.map(|token| token.origin)
    }
}

/// Every expansion of one project, in the order the lowering produced them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpansionFiles {
    files: Vec<ExpansionFile>,
    /// Whether each entry was produced by a body invocation.
    ///
    /// Item, attribute and derive invocations belong to the header phase;
    /// expression, statement, type and pattern invocations belong to the body
    /// phase. The body lowering keeps only its own documents for a file, so
    /// this flag keeps the two phases apart when one lowering contains both.
    body: Vec<bool>,
    by_span: BTreeMap<usize, usize>,
    by_file: HashMap<FileId, usize>,
}

impl ExpansionFiles {
    /// Returns every expansion, in production order.
    pub fn files(&self) -> &[ExpansionFile] {
        &self.files
    }

    /// Returns the expansion published as `file`, when one is.
    pub fn for_file(&self, file: FileId) -> Option<&ExpansionFile> {
        self.by_file.get(&file).map(|index| &self.files[*index])
    }

    /// Returns the expansion whose tokens used `span_file`.
    pub fn for_span(&self, span_file: SpanFile) -> Option<&ExpansionFile> {
        self.by_span
            .get(&span_file.as_usize())
            .map(|index| &self.files[*index])
    }

    /// Returns the package whose lowering produced `file`.
    pub fn package_of(&self, file: FileId) -> Option<usize> {
        self.for_file(file).map(|expansion| expansion.package)
    }

    /// Returns the origin of the generated position `span`.
    pub fn origin_at(&self, span: Span) -> Option<TokenOrigin> {
        let expansion = self.for_span(span.file())?;
        expansion.origin_at(span.lo().to_u32())
    }

    /// Returns whether no expansion produced a document.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Appends every document of `other` that this table does not hold yet.
    ///
    /// The header documents and the body documents of one revision share one
    /// file space, so a span or file already present is the same document and
    /// is skipped. The order is deterministic: the caller decides the order of
    /// the inputs to this method.
    pub(crate) fn append(&mut self, other: &ExpansionFiles) {
        for (index, expansion) in other.files.iter().enumerate() {
            if self.by_span.contains_key(&expansion.span_file.as_usize())
                || self.by_file.contains_key(&expansion.file)
            {
                continue;
            }
            let body = other.body.get(index).copied().unwrap_or(false);
            self.push(expansion.clone(), body);
        }
    }

    /// Returns the documents the body lowering produced from calls in `file`.
    ///
    /// A document belongs to the file that holds the call that produced it: a
    /// call in a real file answers for that file, and a call inside a generated
    /// document answers for that document. A nested call therefore becomes
    /// visible when the document that holds it is itself lowered, which keeps
    /// every surface keyed by the file the call is written in.
    pub(crate) fn body_for(&self, file: FileId) -> ExpansionFiles {
        let mut documents = ExpansionFiles::default();
        for (index, expansion) in self.files.iter().enumerate() {
            if !self.body.get(index).copied().unwrap_or(false) {
                continue;
            }
            if expansion.call_site.is_some_and(|site| site.file == file) {
                documents.push(expansion.clone(), true);
            }
        }
        documents
    }

    /// Adds one document and its indexes.
    fn push(&mut self, expansion: ExpansionFile, body: bool) {
        let position = self.files.len();
        self.by_span
            .insert(expansion.span_file.as_usize(), position);
        self.by_file.insert(expansion.file, position);
        self.files.push(expansion);
        self.body.push(body);
    }
}

/// Names the generated files of one lowering and maps their spans.
///
/// `registered` is the number of files the lowering registered before any
/// macro ran: every file from that id onwards belongs to the run. The order is
/// the registration order of the source map, which is the order the pass
/// applied the expansions, so a second lowering of the same inputs assigns the
/// same ids to the same documents.
///
/// `files` receives the mapping from each generated span file to its editor
/// id, so every consumer that translates a span resolves generated positions
/// like any other.
pub(crate) fn collect(
    hir: &Hir,
    map: &SourceMap,
    registered: usize,
    files: &mut SpanFiles,
) -> ExpansionFiles {
    let mut expansions = ExpansionFiles::default();
    for record in hir.supermacro_expansions() {
        let Some(span_file) = record.tokens.first().map(|token| token.span.file()) else {
            continue;
        };
        let index = span_file.as_usize();
        // Only a document the host created for an expansion belongs to the
        // editor's file space. The macro runtime also registers scratch files
        // of its own in the same map; nothing refers to those and they are not
        // addressable positions of the project, so they are skipped here.
        if index < registered || expansions.by_span.contains_key(&index) {
            continue;
        }
        let Some(source) = map.file(span_file) else {
            continue;
        };
        let synthetic = FileId::synthetic(
            u32::try_from(index - registered).expect("a source map holds fewer than 2^31 files"),
        );
        files.insert_synthetic(span_file, synthetic);
        let text: Arc<str> = Arc::from(source.text());
        let name = map
            .display_name(span_file)
            .unwrap_or_else(|| format!("<expansion {}>", index - registered));
        let package = hir.modules()[record.module].package.index() as usize;
        let module = hir.module(record.module).path.clone();
        let call_site = location(record.call_span, files);
        let template = location(hir.definitions().get(record.definition).span, files);
        let mut tokens = Vec::with_capacity(record.tokens.len());
        for (token, entry) in record.tokens.iter().zip(record.provenance.iter()) {
            let origin = match entry.origin {
                ExpansionOrigin::Source(span) => location(span, files).map(TokenOrigin::Caller),
                ExpansionOrigin::Expanded { site, .. }
                | ExpansionOrigin::Contextual { site, .. } => {
                    location(site, files).map(TokenOrigin::Template)
                }
            };
            let Some(origin) = origin else {
                continue;
            };
            tokens.push(GeneratedToken {
                range: TextRange::new(token.span.lo().to_u32(), token.span.hi().to_u32()),
                origin,
            });
        }
        let body = record.position != InvocationPosition::Item;
        expansions.push(
            ExpansionFile {
                file: synthetic,
                span_file,
                package,
                module,
                name,
                text,
                call_site,
                template,
                tokens,
            },
            body,
        );
    }
    expansions
}

/// Converts a compiler span into an editor location, through `files`.
fn location(span: Span, files: &SpanFiles) -> Option<GeneratedFrom> {
    if !files.contains(span.file()) {
        return None;
    }
    Some(GeneratedFrom {
        file: files.get(span.file()),
        range: TextRange::new(span.lo().to_u32(), span.hi().to_u32()),
    })
}
