use std::collections::{BTreeMap, HashMap};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use salsa::{Durability, Setter};
use seal_index::Idx;
use seal_symbol::{Interner, Symbol};
use seal_vfs::FileId;

use crate::project::{Project, ProjectError};
use crate::semantic::{
    DeclKey, ExpansionFiles, FileBodyDiagnostics, HeaderDiagnostics, HeaderFacts, PackageSemantics,
    SemanticCache, SemanticCacheStats, SemanticSnapshot, file_body_lowering, file_semantics_query,
    package_semantics_query,
};
use crate::{Parse, compiler};

/// Returns the span-space id of a VFS file.
///
/// The analysis uses one file identity everywhere: the VFS id, which is stable
/// for the process, is also the id the compiler's spans carry. Parsing a file
/// with this id is what makes a diagnostic's span resolve back to the file the
/// editor knows, without a side table that could desynchronize.
#[inline]
pub fn span_file(file: FileId) -> seal_span::FileId {
    seal_span::FileId::from_usize(file.as_usize())
}

#[allow(missing_docs)]
pub(crate) mod input {
    use std::sync::Arc;

    use seal_vfs::FileId;

    /// The source text of one file, as the analysis sees it.
    ///
    /// The input stores only text, not its path or version: identity is
    /// [`FileId`](seal_vfs::FileId), and the text is what queries depend on.
    /// Writing the same text twice still starts a revision, so the server only
    /// writes when [`seal_vfs::ChangedFile::text_changed`] is set.
    #[salsa::input]
    pub struct FileText {
        /// The VFS identity of the file, fixed at creation.
        pub file: FileId,
        /// The span-space identity of the file, fixed at creation.
        ///
        /// It equals the file's VFS id (see [`span_file`]). Changing it would
        /// move every span the file ever produced, so the input exposes a
        /// setter only because salsa generates one; the database never calls
        /// it.
        pub span_file: seal_span::FileId,
        /// The effective text of the file.
        #[returns(ref)]
        pub text: Arc<str>,
    }
}

pub use input::FileText;

/// The project model, as a salsa input.
#[salsa::input]
pub(crate) struct ProjectModel {
    /// The packages, files, and configuration the analysis lowers.
    #[returns(ref)]
    pub(crate) model: Arc<Project>,
}

/// The analysis database interface shared by every query.
///
/// Queries depend on this trait, not on [`RootDatabase`], so a test can supply
/// a database with extra instrumentation without changing the query graph.
#[salsa::db]
pub trait Db: salsa::Database {
    /// Returns the process-wide symbol table.
    ///
    /// The table is monotonic: a symbol, once interned, resolves for the life
    /// of the process. Sharing one table across files and revisions keeps
    /// identifier equality cheap and does not weaken incrementality, because
    /// the table is only appended to.
    fn symbols(&self) -> &Arc<Interner>;

    /// Returns the input of a file, when the database has one.
    ///
    /// Queries that span a package need the input of every file the project
    /// model names. A file the database does not know is not an error: the
    /// project model may be newer than the loaded files, so callers degrade.
    fn file(&self, file: FileId) -> Option<FileText>;
}

/// The header and body documents merged for one revision.
#[derive(Clone)]
struct MergedExpansions {
    /// The header result the merge was built from.
    header: Arc<ExpansionFiles>,
    /// Header documents followed by the installed body documents.
    merged: Arc<ExpansionFiles>,
}

/// The language server's analysis database.
///
/// Cloning is cheap and yields an immutable snapshot for a worker. The main
/// loop owns the original and is the only writer.
#[salsa::db]
#[derive(Clone, Default)]
pub struct RootDatabase {
    storage: salsa::Storage<Self>,
    files: HashMap<FileId, FileText>,
    project: Option<ProjectModel>,
    symbols: Arc<Interner>,
    cache: Arc<SemanticCache>,
    /// The body-phase documents installed for each file of this revision.
    body_expansions: BTreeMap<FileId, Arc<ExpansionFiles>>,
    /// The header documents of the last successful refresh.
    ///
    /// A real-file edit that cannot add, remove, or change macro invocations
    /// leaves the header lowering result valid: the edited text has no `@`,
    /// `!`, or macro definition in either the old or the new revision, so no
    /// expansion document can depend on it. Such an edit reuses this value
    /// instead of lowering every header of the project again.
    header_expansions: Option<Arc<ExpansionFiles>>,
    /// The cached union of the header documents and `body_expansions`.
    merged_expansions: Option<MergedExpansions>,
}

#[salsa::db]
impl salsa::Database for RootDatabase {}

#[salsa::db]
impl Db for RootDatabase {
    fn symbols(&self) -> &Arc<Interner> {
        &self.symbols
    }

    fn file(&self, file: FileId) -> Option<FileText> {
        self.files.get(&file).copied()
    }
}

/// Parses one file.
///
/// `no_eq` is correct here: the parse is a pure function of the input text, so
/// two executions with the same text always produce the same tree, and skipping
/// the structural comparison avoids walking a large tree on every keystroke.
#[salsa::tracked(no_eq, returns(clone))]
pub(crate) fn parse_file(db: &dyn Db, file: FileText) -> Arc<Parse> {
    let _stage = seal_metrics::Timer::start(seal_metrics::Stage::Parse);
    salsa::Database::unwind_if_revision_cancelled(db);
    compiler::parse_text(
        *file.file(db),
        *file.span_file(db),
        file.text(db),
        Arc::clone(db.symbols()),
    )
}

/// Returns whether `text` carries no marker that can take part in a macro
/// expansion.
///
/// A file without `@`, `!`, or the `macro` keyword can neither invoke a macro
/// nor declare one. The scan is conservative: a marker in a comment or string
/// only costs one header refresh, and it never treats a possible macro as
/// neutral.
fn expansion_neutral(text: &str) -> bool {
    !text.contains('@') && !text.contains('!') && !text.contains("macro")
}

/// Returns whether any source of the project can invoke a macro.
///
/// Both invocation forms leave a marker in the text: a bang call writes
/// `name!(...)` and an attribute or derive writes `@name`. A project whose
/// sources hold neither can name no macro, so no lowering of it produces an
/// expansion document. The scan is deliberately conservative — an `!` in a
/// comparison or an `@` in a string only costs one header lowering — and it
/// never answers `false` for a source that can expand.
///
/// The answer is a tracked query: a snapshot asks for it on every revision, and
/// a file edit is what makes it run again. It is not part of the header facts,
/// because an editor on a macro-free project must not lower the headers to
/// learn that there is nothing to lower.
#[salsa::tracked]
pub(crate) fn may_expand_query(db: &dyn Db, project: ProjectModel) -> bool {
    let model = project.model(db);
    model
        .packages
        .iter()
        .flat_map(|package| package.files.iter())
        .any(|entry| {
            db.file(entry.file).is_some_and(|input| {
                let text = input.text(db);
                text.contains('@') || text.contains('!')
            })
        })
}

impl RootDatabase {
    /// Creates an empty database with a fresh symbol table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the text of a file, creating its input on first use.
    ///
    /// Returns `true` when the input was created.
    pub fn set_file_text(&mut self, file: FileId, text: Arc<str>) -> bool {
        match self.files.get(&file).copied() {
            Some(input) => {
                if input.text(self).as_ref() != text.as_ref() {
                    self.cache = Arc::new(SemanticCache::new());
                    if !file.is_synthetic() {
                        let previous = input.text(self);
                        if !expansion_neutral(previous) || !expansion_neutral(&text) {
                            self.header_expansions = None;
                        }
                        self.clear_body_expansions();
                    }
                }
                input
                    .set_text(self)
                    .with_durability(Durability::LOW)
                    .to(text);
                false
            }
            None => {
                let input = FileText::builder(file, span_file(file), text)
                    .durability(Durability::LOW)
                    .new(self);
                self.files.insert(file, input);
                self.cache = Arc::new(SemanticCache::new());
                if !file.is_synthetic() {
                    self.header_expansions = None;
                    self.clear_body_expansions();
                }
                true
            }
        }
    }

    /// Removes a file from the database.
    ///
    /// The input stays in salsa's storage until it is reclaimed, but no query
    /// can reach it through this database.
    pub fn remove_file(&mut self, file: FileId) -> bool {
        let removed = self.files.remove(&file).is_some();
        if removed {
            self.cache = Arc::new(SemanticCache::new());
            if !file.is_synthetic() {
                self.header_expansions = None;
                self.clear_body_expansions();
            }
        }
        removed
    }

    /// Returns `true` when the file has an input.
    pub fn has_file(&self, file: FileId) -> bool {
        self.files.contains_key(&file)
    }

    /// Copies every file input from another database.
    ///
    /// A database created for a new analysis view starts with the same text
    /// the other views already hold, so a request in the new view never parses
    /// a file the workspace loaded before the view existed.
    pub fn copy_file_inputs_from(&mut self, other: &RootDatabase) {
        let files: Vec<(FileId, Arc<str>)> = other
            .files
            .iter()
            .map(|(file, input)| (*file, Arc::clone(input.text(other))))
            .collect();
        for (file, text) in files {
            self.set_file_text(file, text);
        }
    }

    /// Returns the text of a file.
    pub fn text(&self, file: FileId) -> Option<&Arc<str>> {
        self.files.get(&file).map(|input| input.text(self))
    }

    /// Parses a file, or returns `None` when it has no input.
    pub fn parse(&self, file: FileId) -> Option<Arc<Parse>> {
        self.files
            .get(&file)
            .copied()
            .map(|input| parse_file(self, input))
    }

    /// Returns the number of files with an input.
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Returns the project model the analysis lowers.
    pub fn project(&self) -> Option<&Project> {
        self.project.map(|input| input.model(self).as_ref())
    }

    /// Installs or updates a generated document.
    ///
    /// The span identity is the lowering's, not the file id's: the session that
    /// lowered the expansion allocated the span-space id, and the parse must use
    /// that id so a tree position equals the HIR position it describes. A real
    /// file's span id is its own VFS id, which is what [`RootDatabase::set_file_text`]
    /// writes.
    ///
    /// Returns `true` when an input was created.
    pub fn set_generated_file_text(
        &mut self,
        file: FileId,
        span_file: seal_span::FileId,
        text: Arc<str>,
    ) -> bool {
        match self.files.get(&file).copied() {
            Some(input) => {
                let same_span = *input.span_file(self) == span_file;
                if input.text(self).as_ref() != text.as_ref() || !same_span {
                    if input.text(self).as_ref() != text.as_ref() {
                        input
                            .set_text(self)
                            .with_durability(Durability::LOW)
                            .to(text);
                    }
                    if !same_span {
                        input
                            .set_span_file(self)
                            .with_durability(Durability::LOW)
                            .to(span_file);
                    }
                    self.cache = Arc::new(SemanticCache::new());
                }
                false
            }
            None => {
                let input = FileText::builder(file, span_file, text)
                    .durability(Durability::LOW)
                    .new(self);
                self.files.insert(file, input);
                self.cache = Arc::new(SemanticCache::new());
                true
            }
        }
    }

    /// Drops the body documents cached for the current revision.
    ///
    /// A real input changed, so every body lowering may now describe the
    /// previous text. The synthetic inputs stay until the next refresh removes
    /// the ones the new revision no longer produces.
    fn clear_body_expansions(&mut self) {
        self.body_expansions.clear();
        self.merged_expansions = None;
    }

    /// Updates the generated documents to match the header lowering.
    ///
    /// The documents come from the header query, which already ran the macro
    /// host; installing their text here is what makes a generated file
    /// readable by every query like a project file. A document a later lowering
    /// no longer produces is removed, so a stale expansion cannot answer after
    /// the macro that produced it changed.
    ///
    /// Returns `true` when any input changed.
    ///
    /// A revision that was cancelled while it lowered installs nothing: the
    /// query unwinds, the documents the snapshot already had stay readable,
    /// and the next revision computes its own. Catching the unwind here is
    /// what keeps a cancelled request from writing a half revision.
    pub fn refresh_expansions(&mut self) -> bool {
        self.refresh_expansions_impl(None)
    }

    /// Updates the generated documents, including the body documents of `file`.
    ///
    /// Body invocations run per file, on demand: asking for the expansions of
    /// a file lowers its bodies once and installs the documents they produced,
    /// while the header documents are always installed. Passing `file` is the
    /// request that makes a body call in that file produce a lens and a
    /// document.
    pub fn refresh_expansions_for(&mut self, file: FileId) -> bool {
        self.refresh_expansions_impl(Some(file))
    }

    /// Refreshes the header documents and, when a file is named, its bodies.
    fn refresh_expansions_impl(&mut self, file: Option<FileId>) -> bool {
        let Some(project) = self.project_input() else {
            return false;
        };
        let mut changed = false;
        let may_expand =
            match salsa::Cancelled::catch(AssertUnwindSafe(|| *may_expand_query(self, project))) {
                Ok(answer) => answer,
                Err(_) => return false,
            };
        if !may_expand {
            // A source with no invocation cannot produce an expansion, so this
            // revision owns no generated document. Querying the headers anyway
            // would make an editor on a macro-free project pay for a lowering
            // it never uses; a document a previous revision installed is
            // removed.
            self.header_expansions = None;
            self.clear_body_expansions();
            let stale: Vec<FileId> = self
                .files
                .keys()
                .copied()
                .filter(|file| file.is_synthetic())
                .collect();
            for file in stale {
                changed |= self.remove_file(file);
            }
            return changed;
        }
        // An edit that leaves no macro marker in the text and names no macro
        // definition cannot change any expansion document. Reusing the
        // installed header result keeps a normal body keystroke from lowering
        // the whole project's headers before the body query runs.
        let reusable = file.is_none_or(|file| {
            !file.is_synthetic()
                && self
                    .files
                    .get(&file)
                    .is_some_and(|input| expansion_neutral(input.text(self)))
        });
        let cached = reusable.then(|| self.header_expansions.clone()).flatten();
        let (header, header_computed) = match cached {
            Some(header) => (header, false),
            None => {
                let header = match salsa::Cancelled::catch(AssertUnwindSafe(|| {
                    Arc::clone(crate::semantic::project_facts(self, project).expansions())
                })) {
                    Ok(expansions) => expansions,
                    Err(_) => return false,
                };
                (header, true)
            }
        };
        // Compute the body documents before the first write. A cancelled query
        // then leaves the revision untouched instead of half installed.
        let body_update: Option<(FileId, Arc<ExpansionFiles>)> = if let Some(file) = file {
            let input = self.files.get(&file).copied();
            let has_body_calls = input.is_some_and(|input| {
                input.text(self).contains('!')
                    || header.files().iter().any(|expansion| {
                        expansion.text.contains('!')
                            && expansion.call_site.is_some_and(|site| site.file == file)
                    })
            });
            if has_body_calls {
                let input = input.expect("a file with a body call has an input");
                let lowered = match salsa::Cancelled::catch(AssertUnwindSafe(|| {
                    file_body_lowering(self, project, input)
                })) {
                    Ok(lowered) => lowered,
                    Err(_) => return false,
                };
                Some((file, Arc::clone(&lowered.expansions)))
            } else {
                None
            }
        } else {
            None
        };
        for expansion in header.files() {
            changed |= self.set_generated_file_text(
                expansion.file,
                expansion.span_file,
                Arc::clone(&expansion.text),
            );
        }
        let mut body_changed = false;
        if let Some((file, expansions)) = body_update {
            let old = self.body_expansions.get(&file).cloned();
            body_changed = match &old {
                Some(old) => !Arc::ptr_eq(old, &expansions),
                None => !expansions.is_empty(),
            };
            if body_changed {
                if expansions.is_empty() {
                    self.body_expansions.remove(&file);
                } else {
                    self.body_expansions.insert(file, Arc::clone(&expansions));
                }
                for expansion in expansions.files() {
                    changed |= self.set_generated_file_text(
                        expansion.file,
                        expansion.span_file,
                        Arc::clone(&expansion.text),
                    );
                }
            }
        }
        let needs_merge = body_changed
            || self
                .merged_expansions
                .as_ref()
                .is_none_or(|merged| !Arc::ptr_eq(&merged.header, &header));
        if needs_merge {
            let mut merged = (*header).clone();
            for body in self.body_expansions.values() {
                merged.append(body);
            }
            self.merged_expansions = Some(MergedExpansions {
                header: Arc::clone(&header),
                merged: Arc::new(merged),
            });
        }
        let merged = Arc::clone(
            &self
                .merged_expansions
                .as_ref()
                .expect("the merge is installed just above")
                .merged,
        );
        let stale: Vec<FileId> = self
            .files
            .keys()
            .copied()
            .filter(|file| file.is_synthetic() && merged.for_file(*file).is_none())
            .collect();
        for file in stale {
            changed |= self.remove_file(file);
        }
        if header_computed {
            self.header_expansions = Some(header);
        }
        changed
    }

    /// Returns the generated documents of the installed project.
    ///
    /// The header documents are always included. The body documents of the
    /// files whose bodies were lowered on demand are appended in file order.
    pub fn expansions(&self) -> Option<Arc<ExpansionFiles>> {
        let project = self.project_input()?;
        if let Some(merged) = &self.merged_expansions {
            return Some(Arc::clone(&merged.merged));
        }
        if let Some(header) = &self.header_expansions {
            return Some(Arc::clone(header));
        }
        Some(Arc::clone(
            crate::semantic::project_facts(self, project).expansions(),
        ))
    }

    /// Returns the package that owns `file`.
    ///
    /// A generated document belongs to the package whose lowering produced the
    /// expansion, and a project file belongs to the package that names it. Every
    /// feature resolves the owner through this method, so generated code takes
    /// the same package-wide path as written code.
    pub fn package_of(&self, file: FileId) -> Option<usize> {
        if let Some(package) = self.project()?.package_of_file(file) {
            return Some(package);
        }
        if !file.is_synthetic() {
            return None;
        }
        self.expansions()
            .and_then(|expansions| expansions.package_of(file))
    }

    /// Returns the input handle of the project model.
    ///
    /// Queries take the input, not the value: reading it inside the query is
    /// what records the dependency on the model.
    pub(crate) fn project_input(&self) -> Option<ProjectModel> {
        self.project
    }

    /// Installs a project model.
    ///
    /// Returns `true` when the model changed and a revision started. The model
    /// is validated first: an invalid one leaves the previous model in place
    /// and returns the reason, so a broken workspace configuration cannot make
    /// later queries lower an impossible plan.
    pub fn set_project(&mut self, project: Project) -> Result<bool, ProjectError> {
        project.validate()?;
        match self.project {
            Some(input) => {
                if input.model(self).as_ref() == &project {
                    return Ok(false);
                }
                input
                    .set_model(self)
                    .with_durability(Durability::MEDIUM)
                    .to(Arc::new(project));
                self.cache = Arc::new(SemanticCache::new());
                self.header_expansions = None;
                self.clear_body_expansions();
                Ok(true)
            }
            None => {
                let input = ProjectModel::builder(Arc::new(project))
                    .durability(Durability::MEDIUM)
                    .new(self);
                self.project = Some(input);
                self.cache = Arc::new(SemanticCache::new());
                self.header_expansions = None;
                self.clear_body_expansions();
                Ok(true)
            }
        }
    }

    /// Returns the position-free facts of a package's header phase.
    ///
    /// Returns `None` when the database has no project, the index is out of
    /// range, or the project names a file the database does not have. A caller
    /// then degrades to an empty answer instead of lowering a partial package.
    pub fn package_facts(&self, package: usize) -> Option<Arc<HeaderFacts>> {
        let project = self.project_input()?;
        if package >= project.model(self).packages.len() {
            return None;
        }
        let results = crate::semantic::project_facts(self, project);
        let facts = results.get(package)?;
        facts.facts.is_complete().then(|| Arc::clone(&facts.facts))
    }

    /// Returns the header diagnostics of a package.
    ///
    /// The value is recomputed when the package's text changes and backdates
    /// when the recomputation produces the same diagnostics. `None` has the
    /// same meaning as in [`RootDatabase::package_facts`].
    pub fn header_diagnostics(&self, package: usize) -> Option<Arc<HeaderDiagnostics>> {
        let project = self.project_input()?;
        if package >= project.model(self).packages.len() {
            return None;
        }
        let results = crate::semantic::project_facts(self, project);
        let package = results.get(package)?;
        package
            .diagnostics
            .is_complete()
            .then(|| Arc::clone(&package.diagnostics))
    }

    /// Returns the compact semantic snapshot of `file`.
    ///
    /// The snapshot is built from one lowering and one declaration check, with
    /// only the requested file's bodies checked. It contains no compiler arena
    /// identity. `None` means the file is outside the project or its package is
    /// missing an input.
    pub fn semantic_snapshot(&self, file: FileId) -> Option<Arc<SemanticSnapshot>> {
        let project = self.project_input()?;
        let named = self.project()?.package_of_file(file).is_some();
        if !named && !file.is_synthetic() {
            return None;
        }
        let input = self.files.get(&file).copied()?;
        if let Some(cached) = self.cache.file(file) {
            return Some(cached);
        }
        let value = file_semantics_query(self, project, input).clone();
        if !value.package.is_complete() {
            return None;
        }
        self.cache.insert_file(file, Arc::clone(&value));
        Some(value)
    }

    /// Returns the rendered value of a `const` or `static` declaration.
    ///
    /// Evaluation runs on demand for the selected declaration only, over MIR
    /// built from a fully checked package. The rendered text is cached for the
    /// revision. `None` means the declaration is not a value item, checking or
    /// evaluation failed, or the result could not be rendered.
    pub fn declaration_value(&self, file: FileId, key: DeclKey) -> Option<String> {
        let key = DeclKey { file, ..key };
        if let Some(value) = self.cache.value(file, key) {
            // An empty entry records a failed evaluation for this revision; a
            // rendered value is never empty because even unit renders as `()`.
            return (!value.is_empty()).then_some(value);
        }
        let model = self.project()?;
        let prepared = crate::semantic::prepare(self, model)?;
        let value = crate::semantic::values::evaluate(self, prepared, &key);
        self.cache
            .insert_value(file, key, value.clone().unwrap_or_default());
        value
    }

    /// Returns the size and hit count of the revision-bound semantic cache.
    pub fn semantic_cache_stats(&self) -> SemanticCacheStats {
        self.cache.stats()
    }

    /// Returns the compact package facts for a cross-package target.
    pub fn package_semantics(&self, package: usize) -> Option<Arc<PackageSemantics>> {
        let project = self.project_input()?;
        if package >= self.project()?.packages.len() {
            return None;
        }
        if let Some(cached) = self.cache.package(package) {
            return Some(cached);
        }
        let value = package_semantics_query(self, project, package as u32).clone();
        if !value.is_complete() {
            return None;
        }
        self.cache.insert_package(package, Arc::clone(&value));
        Some(value)
    }

    /// Returns the cached header and body diagnostics of a generated file.
    ///
    /// The result is shared across every diagnostic request of the revision.
    /// Non-generated files and incomplete packages answer `None`.
    pub fn expansion_diagnostics(&self, file: FileId) -> Option<Arc<Vec<crate::Diagnostic>>> {
        if !file.is_synthetic() {
            return None;
        }
        let project = self.project_input()?;
        let input = self.files.get(&file).copied()?;
        Some(Arc::clone(
            crate::expansion_diagnostics::expansion_diagnostics_query(self, project, input),
        ))
    }

    /// Returns the body and type-checking diagnostics of `file`.
    ///
    /// Returns `None` when the file is outside the project, when the package
    /// names a file the database does not have, or when the header phase cannot
    /// produce a complete plan. A partial package is never lowered.
    pub fn file_body_diagnostics(&self, file: FileId) -> Option<Arc<FileBodyDiagnostics>> {
        let lowered = self.file_lowering(file)?;
        lowered
            .diagnostics
            .is_complete()
            .then(|| Arc::clone(&lowered.diagnostics))
    }

    /// Returns the header diagnostics located in `file`.
    ///
    /// The entries come from the same per-file lowering as
    /// [`RootDatabase::file_body_diagnostics`], so reading header and body
    /// diagnostics of one file never lowers its package twice. Returns `None`
    /// under the same conditions as `file_body_diagnostics`.
    pub fn file_header_diagnostics(&self, file: FileId) -> Option<Arc<HeaderDiagnostics>> {
        let lowered = self.file_lowering(file)?;
        lowered
            .header
            .is_complete()
            .then(|| Arc::clone(&lowered.header))
    }

    /// Returns the header and body diagnostics of `file` in one ordered list.
    ///
    /// The list is built by the per-file lowering once, so a consumer that
    /// displays the complete frontend set of a file does not trigger the
    /// package header query on top of the body lowerer. Returns `None` under
    /// the same conditions as `file_body_diagnostics`.
    pub fn file_frontend_diagnostics(&self, file: FileId) -> Option<Arc<FileBodyDiagnostics>> {
        let lowered = self.file_lowering(file)?;
        lowered
            .frontend
            .is_complete()
            .then(|| Arc::clone(&lowered.frontend))
    }

    /// Runs the per-file lowering query for `file`, when the project names it.
    fn file_lowering(&self, file: FileId) -> Option<&crate::semantic::BodyLowering> {
        let project = self.project_input()?;
        let named = self.project()?.package_of_file(file).is_some();
        if !named && !file.is_synthetic() {
            return None;
        }
        let input = self.files.get(&file).copied()?;
        Some(file_body_lowering(self, project, input))
    }

    /// Returns the text of an interned symbol.
    pub fn symbol_name(&self, symbol: Symbol) -> &'static str {
        self.symbols.resolve(symbol)
    }

    /// Unwinds with [`salsa::Cancelled`] when a newer revision started.
    ///
    /// Features call this between expensive steps; the outermost boundary
    /// catches the unwind and reports the request as stale.
    pub fn unwind_if_cancelled(&self) {
        salsa::Database::unwind_if_revision_cancelled(self);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_vfs::{Change, ChangeBatch, FileId, FileState, Vfs, VfsPath};

    use crate::{RootDatabase, Severity};

    fn allocate(count: usize) -> Vec<FileId> {
        let mut batch = ChangeBatch::new();
        for index in 0..count {
            let path = VfsPath::parse(format!("/ws/file{index}.sl")).expect("path parses");
            batch.push(Change::SetFile {
                path,
                state: FileState::Absent,
            });
        }
        Vfs::new()
            .apply(&batch)
            .changed
            .into_iter()
            .map(|file| file.id)
            .collect()
    }

    #[test]
    fn parses_a_clean_file() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func add(a: i32, b: i32) -> i32 { a + b }\n"));
        let parse = db.parse(id).expect("file has an input");
        assert!(parse.diagnostics.is_empty());
        assert_eq!(parse.ast.program().items().len(), 1);
        assert!(parse.is_clean());
    }

    #[test]
    fn partial_input_produces_ranges_inside_the_text() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        let text: Arc<str> = Arc::from("func calculate(");
        db.set_file_text(id, Arc::clone(&text));
        let parse = db.parse(id).expect("file has an input");
        assert!(!parse.diagnostics.is_empty());
        assert!(parse.diagnostics.iter().all(|diagnostic| {
            diagnostic.range.end <= text.len() as u32 && diagnostic.severity == Severity::Error
        }));
        assert!(
            parse
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.is_some())
        );
    }

    #[test]
    fn repeated_reads_of_the_same_revision_reuse_the_value() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func main() {}\n"));
        let first = db.parse(id).expect("text");
        let second = db.parse(id).expect("text");
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn editing_one_file_does_not_reparse_another() {
        let mut db = RootDatabase::new();
        let files = allocate(2);
        let first = files[0];
        let second = files[1];
        db.set_file_text(first, Arc::from("func a() {}\n"));
        db.set_file_text(second, Arc::from("func b() {}\n"));
        let before = db.parse(first).expect("text");

        db.set_file_text(second, Arc::from("func b() { 1 + 2; }\n"));
        let after = db.parse(first).expect("text");
        assert!(Arc::ptr_eq(&before, &after));
    }

    #[test]
    fn editing_a_file_produces_a_new_parse() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func a() {}\n"));
        let before = db.parse(id).expect("text");
        db.set_file_text(id, Arc::from("func a( {}\n"));
        let after = db.parse(id).expect("text");
        assert!(!Arc::ptr_eq(&before, &after));
        assert!(!after.diagnostics.is_empty());
    }

    #[test]
    fn removing_a_file_removes_its_analysis() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func a() {}\n"));
        assert!(db.has_file(id));
        assert!(db.remove_file(id));
        assert!(!db.has_file(id));
        assert!(db.parse(id).is_none());
        assert!(db.text(id).is_none());
    }

    #[test]
    fn symbol_names_resolve_from_the_shared_table() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func calculate() {}\n"));
        let parse = db.parse(id).expect("text");
        let item = &parse.ast.item(parse.ast.program().items()[0]);
        let seal_ast::ItemKind::Func(function) = &item.kind else {
            panic!("expected a function");
        };
        assert_eq!(parse.symbol_name(function.name), "calculate");
    }
}
