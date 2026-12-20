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
use std::sync::{Arc, OnceLock};

use seal_hir::{ExpansionOrigin, Hir, InvocationPosition, ModulePath};
use seal_span::{FileId as SpanFile, SourceMap, Span};
use seal_vfs::{FileId, LineIndex, TextRange};

use super::anchors::{AnchorTable, SpanAnchor, anchor_range};
use super::facts::SpanFiles;
use super::header_tree::HeaderLayout;

/// Where a piece of generated code came from, in the editor's file space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
        // Tokens arrive in stream order with non-overlapping, increasing ranges.
        // The partition point is the first token that ends after `offset`; it
        // contains the offset, or the token before it is the closest one.
        let index = self
            .tokens
            .partition_point(|token| token.range.end <= offset);
        if let Some(token) = self.tokens.get(index)
            && token.range.start <= offset
        {
            return Some(token.origin);
        }
        index
            .checked_sub(1)
            .and_then(|index| self.tokens.get(index))
            .map(|token| token.origin)
    }
}

/// Every expansion of one project, in the order the lowering produced them.
#[derive(Clone, Debug, Default)]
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
    /// Expansion indices sharing one call site, in production order. The
    /// position in this list is the lens ordinal of each expansion.
    by_call_site: HashMap<GeneratedFrom, Vec<usize>>,
    /// Expansion indices whose call is written directly in each file, in
    /// production order. Surfaces that list a file's expansions walk this map
    /// instead of scanning the whole project.
    by_caller: HashMap<FileId, Vec<usize>>,
    /// Lens ordinal of each expansion among the documents of its call site.
    ordinals: Vec<u32>,
    /// Root real call site of each expansion, mapped once when the table is
    /// completed.
    root_calls: HashMap<FileId, GeneratedFrom>,
    /// Lazily built line indexes keyed by the expansion document identity.
    line_indexes: HashMap<FileId, OnceLock<Option<Arc<LineIndex>>>>,
}

impl PartialEq for ExpansionFiles {
    fn eq(&self, other: &Self) -> bool {
        self.files == other.files && self.body == other.body
    }
}

impl Eq for ExpansionFiles {}

impl ExpansionFiles {
    /// Builds a table from existing documents, in the given order.
    ///
    /// Every document is treated as a header document. This is the constructor
    /// for embedders and tests that already hold expansion values and need the
    /// same lookup maps as a lowering.
    pub fn from_documents(documents: Vec<ExpansionFile>) -> Self {
        let mut expansions = Self::default();
        for document in documents {
            expansions.push(document, false);
        }
        expansions.rebuild_root_calls();
        expansions
    }

    /// Builds a table from documents that already know their phase.
    pub(crate) fn from_parts(documents: Vec<(ExpansionFile, bool)>) -> Self {
        let mut expansions = Self::default();
        for (document, body) in documents {
            expansions.push(document, body);
        }
        expansions.rebuild_root_calls();
        expansions
    }

    /// Returns every expansion, in production order.
    pub fn files(&self) -> &[ExpansionFile] {
        &self.files
    }

    /// Returns the expansion published as `file`, when one is.
    pub fn for_file(&self, file: FileId) -> Option<&ExpansionFile> {
        self.by_file.get(&file).map(|index| &self.files[*index])
    }

    /// Returns the lens ordinal of the expansion published as `file`.
    ///
    /// The ordinal is the zero-based position among the documents produced by
    /// the same call site, which is the step index of an expansion path.
    pub fn ordinal(&self, file: FileId) -> Option<u32> {
        let index = *self.by_file.get(&file)?;
        self.ordinals.get(index).copied()
    }

    /// Returns the expansions whose call is written directly in `file`, in
    /// production order.
    pub fn for_caller(&self, file: FileId) -> impl Iterator<Item = &ExpansionFile> {
        self.by_caller
            .get(&file)
            .into_iter()
            .flatten()
            .map(|index| &self.files[*index])
    }

    /// Returns the real call that produced the expansion published as `file`.
    ///
    /// The mapping is built once for the table, following nested generated
    /// call sites to the outermost call written in a real file.
    pub fn root_call_site(&self, file: FileId) -> Option<GeneratedFrom> {
        self.root_calls.get(&file).copied()
    }

    /// Returns the lazy line index of the expansion published as `file`.
    pub fn line_index(&self, file: FileId) -> Option<Arc<LineIndex>> {
        let index = *self.by_file.get(&file)?;
        let slot = self.line_indexes.get(&file)?;
        slot.get_or_init(|| {
            LineIndex::new(Arc::clone(&self.files[index].text))
                .ok()
                .map(Arc::new)
        })
        .clone()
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
            if self.by_file.contains_key(&expansion.file) {
                continue;
            }
            let body = other.body.get(index).copied().unwrap_or(false);
            self.push(expansion.clone(), body);
        }
        self.rebuild_root_calls();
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
        let Some(indices) = self.by_caller.get(&file) else {
            return documents;
        };
        for &index in indices {
            if self.body.get(index).copied().unwrap_or(false) {
                documents.push(self.files[index].clone(), true);
            }
        }
        documents.rebuild_root_calls();
        documents
    }

    /// Rebuilds the root real call site of every expansion in one pass.
    fn rebuild_root_calls(&mut self) {
        const MAX_DEPTH: usize = 64;
        self.root_calls.clear();
        for expansion in &self.files {
            let mut current = expansion;
            for _ in 0..MAX_DEPTH {
                let Some(call) = current.call_site else {
                    break;
                };
                if !call.file.is_synthetic() {
                    self.root_calls.insert(expansion.file, call);
                    break;
                }
                let Some(parent) = self.for_file(call.file) else {
                    break;
                };
                current = parent;
            }
        }
    }

    /// Adds one document and its indexes.
    fn push(&mut self, expansion: ExpansionFile, body: bool) {
        let position = self.files.len();
        let ordinal = if let Some(call) = expansion.call_site {
            let site = self.by_call_site.entry(call).or_default();
            let ordinal = u32::try_from(site.len()).unwrap_or(u32::MAX);
            site.push(position);
            self.by_caller.entry(call.file).or_default().push(position);
            ordinal
        } else {
            0
        };
        self.by_span
            .insert(expansion.span_file.as_usize(), position);
        self.by_file.insert(expansion.file, position);
        self.line_indexes.insert(expansion.file, OnceLock::new());
        self.files.push(expansion);
        self.body.push(body);
        self.ordinals.push(ordinal);
    }
}

/// A generated position whose range is stored as an anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredGeneratedFrom {
    /// The file the origin lies in, used to collect layouts.
    pub(crate) file: FileId,
    /// The anchored range of the origin.
    pub(crate) anchor: SpanAnchor,
}

/// The anchor context of one expansion collection pass.
pub(crate) struct ExpansionAnchorContext<'a> {
    /// Layouts of the real files of the pass.
    pub(crate) layouts: &'a BTreeMap<FileId, Arc<HeaderLayout>>,
    /// The current owner item when the span comes from a body AST.
    pub(crate) owner: Option<(FileId, u32, TextRange)>,
}

/// Anchored token origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnchoredTokenOrigin {
    /// A caller token passed through the invocation.
    Caller(AnchoredGeneratedFrom),
    /// A token generated by the template.
    Template(AnchoredGeneratedFrom),
}

/// One anchored produced token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredGeneratedToken {
    /// Range inside the expansion text.
    pub(crate) range: TextRange,
    /// Anchored token origin.
    pub(crate) origin: AnchoredTokenOrigin,
}

/// One expansion document with anchored provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredExpansionFile {
    /// Generated file identity.
    pub(crate) file: FileId,
    /// Span-space identity.
    pub(crate) span_file: SpanFile,
    /// Package that produced it.
    pub(crate) package: usize,
    /// Module the call was written in.
    pub(crate) module: ModulePath,
    /// Displayed document name.
    pub(crate) name: String,
    /// Document text, shared.
    pub(crate) text: Arc<str>,
    /// Anchored call site.
    pub(crate) call_site: Option<AnchoredGeneratedFrom>,
    /// Anchored macro template.
    pub(crate) template: Option<AnchoredGeneratedFrom>,
    /// Anchored produced tokens.
    pub(crate) tokens: Vec<AnchoredGeneratedToken>,
}

/// A set of anchored expansion documents in production order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AnchoredExpansions {
    files: Vec<(AnchoredExpansionFile, bool)>,
}

impl AnchoredExpansions {
    /// Returns the documents and their body flags.
    pub(crate) fn entries(&self) -> &[(AnchoredExpansionFile, bool)] {
        &self.files
    }

    /// Collects the real files whose current layouts resolve the anchors.
    pub(crate) fn layout_files(&self, files: &mut Vec<FileId>) {
        for (document, _) in &self.files {
            if let Some(call) = &document.call_site {
                call.anchor.layout_files(files);
            }
            if let Some(template) = &document.template {
                template.anchor.layout_files(files);
            }
            for token in &document.tokens {
                match token.origin {
                    AnchoredTokenOrigin::Caller(origin) | AnchoredTokenOrigin::Template(origin) => {
                        origin.anchor.layout_files(files)
                    }
                }
            }
        }
    }

    /// Resolves every document against the current layouts.
    ///
    /// An origin whose anchor no longer resolves is dropped: the call site or
    /// template becomes absent and the token keeps no origin instead of
    /// pointing at offset zero.
    pub(crate) fn resolve(&self, table: &AnchorTable) -> ExpansionFiles {
        let mut documents = Vec::with_capacity(self.files.len());
        for (document, body) in &self.files {
            let call_site = document
                .call_site
                .and_then(|site| resolve_generated(site, table));
            let template = document
                .template
                .and_then(|template| resolve_generated(template, table));
            let tokens = document
                .tokens
                .iter()
                .filter_map(|token| {
                    let origin = match token.origin {
                        AnchoredTokenOrigin::Caller(origin) => {
                            TokenOrigin::Caller(resolve_generated(origin, table)?)
                        }
                        AnchoredTokenOrigin::Template(origin) => {
                            TokenOrigin::Template(resolve_generated(origin, table)?)
                        }
                    };
                    Some(GeneratedToken {
                        range: token.range,
                        origin,
                    })
                })
                .collect();
            documents.push((
                ExpansionFile {
                    file: document.file,
                    span_file: document.span_file,
                    package: document.package,
                    module: document.module.clone(),
                    name: document.name.clone(),
                    text: Arc::clone(&document.text),
                    call_site,
                    template,
                    tokens,
                },
                *body,
            ));
        }
        ExpansionFiles::from_parts(documents)
    }

    /// Returns the documents produced by `package`.
    pub(crate) fn for_package(&self, package: usize) -> AnchoredExpansions {
        let files = self
            .files
            .iter()
            .filter(|(document, _)| document.package == package)
            .cloned()
            .collect();
        Self { files }
    }
}

fn resolve_generated(origin: AnchoredGeneratedFrom, table: &AnchorTable) -> Option<GeneratedFrom> {
    let (file, range) = table.resolve(&origin.anchor)?;
    Some(GeneratedFrom { file, range })
}

/// The caller and template anchor contexts of one expansion collection.
#[derive(Clone, Copy)]
pub(crate) struct AnchorContexts<'a> {
    /// The context used for tokens written at the call site.
    pub(crate) call: &'a ExpansionAnchorContext<'a>,
    /// The context used for tokens written in the macro template.
    pub(crate) template: &'a ExpansionAnchorContext<'a>,
}

/// Which synthetic namespace a collection pass uses.
#[derive(Clone, Copy, Debug)]
pub(crate) enum AnchorScope {
    /// One namespace per package, indexed by the package number.
    HeaderPackages,
    /// One namespace for one body owner.
    Owner(u64),
}

/// Collects the expansion documents of `hir` from `start_record`, assigning
/// scoped synthetic identities and anchored provenance.
///
/// Header records use one namespace per package so a dependency's generated
/// documents keep the same ids in every package lowering that includes it.
/// Body records use the owner's namespace, so editing one owner can never
/// collide with or invalidate another owner's generated files.
pub(crate) fn collect_anchored(
    hir: &Hir,
    map: &SourceMap,
    registered_real: usize,
    files: &mut SpanFiles,
    start_record: usize,
    scope: AnchorScope,
    contexts: AnchorContexts<'_>,
) -> AnchoredExpansions {
    let mut documents = Vec::new();
    let mut package_ordinals: HashMap<usize, u32> = HashMap::new();
    let mut owner_ordinal: u32 = 0;
    for record in hir.supermacro_expansions().iter().skip(start_record) {
        let Some(span_file) = record.tokens.first().map(|token| token.span.file()) else {
            continue;
        };
        let index = span_file.as_usize();
        if index < registered_real || files.contains(span_file) {
            continue;
        }
        let Some(source) = map.file(span_file) else {
            continue;
        };
        let package = hir.modules()[record.module].package.index() as usize;
        let synthetic = match scope {
            AnchorScope::HeaderPackages => {
                let ordinal = package_ordinals.entry(package).or_insert(0);
                let id = FileId::scoped_synthetic(package as u64, *ordinal);
                *ordinal = ordinal.saturating_add(1);
                id
            }
            AnchorScope::Owner(scope_id) => {
                let id = FileId::scoped_synthetic(scope_id, owner_ordinal);
                owner_ordinal = owner_ordinal.saturating_add(1);
                id
            }
        };
        files.insert_synthetic(span_file, synthetic);
        let text: Arc<str> = Arc::from(source.text());
        let name = map
            .display_name(span_file)
            .unwrap_or_else(|| format!("<expansion {}>", index));
        let module = hir.module(record.module).path.clone();
        let call_site = anchored_location(record.call_span, files, contexts.call);
        let template = anchored_location(
            hir.definitions().get(record.definition).span,
            files,
            contexts.template,
        );
        let mut tokens = Vec::with_capacity(record.tokens.len());
        for (token, entry) in record.tokens.iter().zip(record.provenance.iter()) {
            let origin = match entry.origin {
                ExpansionOrigin::Source(span) => {
                    anchored_location(span, files, contexts.call).map(AnchoredTokenOrigin::Caller)
                }
                ExpansionOrigin::Expanded { site, .. }
                | ExpansionOrigin::Contextual { site, .. } => {
                    anchored_location(site, files, contexts.template)
                        .map(AnchoredTokenOrigin::Template)
                }
            };
            let Some(origin) = origin else {
                continue;
            };
            tokens.push(AnchoredGeneratedToken {
                range: TextRange::new(token.span.lo().to_u32(), token.span.hi().to_u32()),
                origin,
            });
        }
        let body = record.position != InvocationPosition::Item;
        documents.push((
            AnchoredExpansionFile {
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
        ));
    }
    AnchoredExpansions { files: documents }
}

fn anchored_location(
    span: Span,
    files: &SpanFiles,
    context: &ExpansionAnchorContext,
) -> Option<AnchoredGeneratedFrom> {
    if !files.contains(span.file()) {
        return None;
    }
    let file = files.get(span.file());
    let range = TextRange::new(span.lo().to_u32(), span.hi().to_u32());
    let layout = context.layouts.get(&file).map(|layout| layout.as_ref());
    let owner = context
        .owner
        .filter(|(owner_file, _, _)| *owner_file == file)
        .map(|(_, item, item_range)| (item, item_range));
    Some(AnchoredGeneratedFrom {
        file,
        anchor: anchor_range(file, range, layout, owner),
    })
}
