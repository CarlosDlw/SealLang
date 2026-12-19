use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use salsa::{Durability, Setter};
use seal_hash::StableHasher;
use seal_index::Idx;
use seal_symbol::{Interner, Symbol};
use seal_vfs::FileId;

use crate::Parse;
use crate::project::{Project, ProjectError};
use crate::semantic::{
    DeclKey, ExpansionFiles, FileBodyDiagnostics, HeaderDiagnostics, HeaderFacts, PackageSemantics,
    SemanticCache, SemanticCacheStats, SemanticSnapshot, SemanticStamp, file_body_lowering,
    file_semantics_query, package_semantics_query,
};
use crate::workspace::{
    FileData, WorkspaceInput, expansion_scope_query, file_data_query, parse_file,
};

pub(crate) use crate::workspace::parse_file as parse_workspace_file;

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

    /// Returns the effective data of a file, when the database has one.
    ///
    /// Queries that span a package need the data of every file the project
    /// model names. Generated documents are resolved from the lowering queries;
    /// they are never stored as inputs. A file the database does not know is
    /// not an error: the model may be newer than the loaded files, so callers
    /// degrade.
    fn file(&self, file: FileId) -> Option<FileData>;

    /// Returns the caller file that produced a generated document, when the
    /// request registered one.
    ///
    /// A generated body document is found directly from its producer instead
    /// of lowering every candidate caller in the project.
    fn generated_producer(&self, file: FileId) -> Option<FileId>;
}

/// The language server's analysis database.
///
/// Cloning is cheap and yields an immutable snapshot for a worker. The main
/// loop owns the original and is the only writer.
#[salsa::db]
#[derive(Clone, Default)]
pub struct RootDatabase {
    storage: salsa::Storage<Self>,
    workspace: Option<WorkspaceInput>,
    symbols: Arc<Interner>,
    cache: Arc<SemanticCache>,
    /// Generation of the installed project model, used by semantic cache stamps.
    project_generation: u64,
    /// The file whose body documents the next expansion lookup includes.
    expansion_scope: Option<FileId>,
    /// Producer mapping for generated documents handed out by the server.
    generated_producers: Option<Arc<HashMap<FileId, FileId>>>,
}

#[salsa::db]
impl salsa::Database for RootDatabase {}

#[salsa::db]
impl Db for RootDatabase {
    fn symbols(&self) -> &Arc<Interner> {
        &self.symbols
    }

    fn file(&self, file: FileId) -> Option<FileData> {
        let workspace = self.workspace?;
        file_data_query(self, workspace, file)
    }

    fn generated_producer(&self, file: FileId) -> Option<FileId> {
        self.generated_producers
            .as_ref()
            .and_then(|producers| producers.get(&file).copied())
    }
}

impl RootDatabase {
    /// Creates an empty database with a fresh symbol table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a database over one project and its effective file texts.
    ///
    /// The workspace input is installed once, so materializing a view pays one
    /// Salsa revision regardless of how many files it contains.
    pub fn from_sources(
        project: Project,
        files: impl IntoIterator<Item = (FileId, Arc<str>)>,
    ) -> Result<Self, ProjectError> {
        Self::from_workspace(Some(project), files)
    }

    /// Creates a database over an optional project and its effective texts.
    ///
    /// A missing model is valid: the view answers syntax-only requests while
    /// the workspace has no project installed.
    pub fn from_workspace(
        project: Option<Project>,
        files: impl IntoIterator<Item = (FileId, Arc<str>)>,
    ) -> Result<Self, ProjectError> {
        if let Some(project) = &project {
            project.validate()?;
        }
        let mut table = BTreeMap::new();
        for (file, text) in files {
            table.insert(file, FileData::from_text(file, text));
        }
        let has_project = project.is_some();
        let mut db = Self::default();
        let workspace = WorkspaceInput::builder(Arc::new(table), project.map(Arc::new))
            .durability(Durability::LOW)
            .new(&db);
        db.workspace = Some(workspace);
        db.project_generation = u64::from(has_project);
        Ok(db)
    }

    /// Creates a database over shared immutable inputs.
    ///
    /// The file table and symbol interner are shared with every other view
    /// materialized from the same workspace snapshot; the view installs only
    /// its own project model. The model is validated before any input is built.
    pub fn from_shared_workspace(
        project: Option<Arc<Project>>,
        files: Arc<BTreeMap<FileId, FileData>>,
        symbols: Arc<Interner>,
    ) -> Result<Self, ProjectError> {
        if let Some(project) = &project {
            project.validate()?;
        }
        let has_project = project.is_some();
        let mut db = Self {
            symbols,
            ..Self::default()
        };
        let workspace = WorkspaceInput::builder(files, project)
            .durability(Durability::LOW)
            .new(&db);
        db.workspace = Some(workspace);
        db.project_generation = u64::from(has_project);
        Ok(db)
    }

    /// Returns the shared immutable file table of this view, when installed.
    pub fn workspace_files(&self) -> Option<Arc<BTreeMap<FileId, FileData>>> {
        self.workspace
            .map(|workspace| Arc::clone(workspace.files(self)))
    }

    /// Applies one logical file batch as a single workspace input update.
    ///
    /// Returns `true` when the batch changed at least one file. Every changed
    /// text and every removal lands in the same Salsa revision and cancellation
    /// epoch.
    pub fn apply_file_batch(&mut self, changes: &[(FileId, Option<Arc<str>>)]) -> bool {
        if changes.is_empty() {
            return false;
        }
        let Some(workspace) = self.workspace else {
            let mut table = BTreeMap::new();
            if !apply_table_changes(&mut table, changes) {
                return false;
            }
            let workspace = WorkspaceInput::builder(Arc::new(table), None)
                .durability(Durability::LOW)
                .new(&*self);
            self.workspace = Some(workspace);
            return true;
        };
        let mut files = (**workspace.files(self)).clone();
        let changed = apply_table_changes(&mut files, changes);
        if !changed {
            return false;
        }
        workspace
            .set_files(self)
            .with_durability(Durability::LOW)
            .to(Arc::new(files));
        true
    }

    /// Sets the text of a file, creating its input on first use.
    ///
    /// Returns `true` when the input was created.
    pub fn set_file_text(&mut self, file: FileId, text: Arc<str>) -> bool {
        if let Some(workspace) = self.workspace {
            let updated = FileData::from_text(file, text);
            if workspace.files(self).get(&file) == Some(&updated) {
                return false;
            }
            let mut files = (**workspace.files(self)).clone();
            files.insert(file, updated);
            workspace
                .set_files(self)
                .with_durability(Durability::LOW)
                .to(Arc::new(files));
            false
        } else {
            let mut table = BTreeMap::new();
            table.insert(file, FileData::from_text(file, text));
            let workspace = WorkspaceInput::builder(Arc::new(table), None)
                .durability(Durability::LOW)
                .new(&*self);
            self.workspace = Some(workspace);
            true
        }
    }

    /// Removes a real file from the database.
    ///
    /// Generated documents are query outputs, so there is no synthetic input to
    /// remove; they disappear when the lowering that produced them changes.
    pub fn remove_file(&mut self, file: FileId) -> bool {
        let Some(workspace) = self.workspace else {
            return false;
        };
        let mut files = (**workspace.files(self)).clone();
        if files.remove(&file).is_none() {
            return false;
        }
        workspace
            .set_files(self)
            .with_durability(Durability::LOW)
            .to(Arc::new(files));
        true
    }

    /// Returns `true` when the file has a real input.
    pub fn has_file(&self, file: FileId) -> bool {
        self.workspace
            .is_some_and(|workspace| workspace.files(self).contains_key(&file))
    }

    /// Copies every file text from another database in one workspace update.
    ///
    /// A database created for a new analysis view starts with the same text
    /// the other views already hold, so a request in the new view never parses
    /// a file the workspace loaded before the view existed.
    pub fn copy_file_inputs_from(&mut self, other: &RootDatabase) {
        let Some(source) = other.workspace else {
            return;
        };
        let Some(workspace) = self.workspace else {
            return;
        };
        let mut files = (**workspace.files(self)).clone();
        let mut changed = false;
        for (file, data) in source.files(other).iter() {
            if files.get(file) != Some(data) {
                files.insert(*file, data.clone());
                changed = true;
            }
        }
        if changed {
            workspace
                .set_files(self)
                .with_durability(Durability::LOW)
                .to(Arc::new(files));
        }
    }

    /// Returns the effective text of a file, real or generated.
    ///
    /// The value comes from the per-file query, so a generated document is
    /// resolved through the lowering that produced it without a side input.
    pub fn text(&self, file: FileId) -> Option<Arc<str>> {
        let workspace = self.workspace?;
        file_data_query(self, workspace, file).map(|data| data.text)
    }

    /// Parses a file, or returns `None` when the database has no such file.
    pub fn parse(&self, file: FileId) -> Option<Arc<Parse>> {
        let workspace = self.workspace?;
        parse_file(self, workspace, file)
    }

    /// Returns the number of real files with an input.
    pub fn file_count(&self) -> usize {
        self.workspace
            .map_or(0, |workspace| workspace.files(self).len())
    }

    /// Returns the project model the analysis lowers.
    pub fn project(&self) -> Option<&Project> {
        self.workspace
            .and_then(|workspace| workspace.project(self).as_deref())
    }

    /// Returns the generated documents visible to this request scope.
    ///
    /// Header documents always come from the header query. When the snapshot
    /// was scoped to a body file, that file's body documents are derived from
    /// the body query and appended; no generated input is ever written.
    pub fn expansions(&self) -> Option<Arc<ExpansionFiles>> {
        let workspace = self.workspace?;
        workspace.project(self).as_ref()?;
        Some(expansion_scope_query(self, workspace, self.expansion_scope))
    }

    /// Returns the package that owns `file`.
    ///
    /// A generated document belongs to the package whose lowering produced the
    /// expansion, and a project file belongs to the package that names it. Every
    /// feature resolves the owner through this method, so generated code takes
    /// the same package-wide path as written code.
    pub fn package_of(&self, file: FileId) -> Option<usize> {
        let workspace = self.workspace?;
        let model = workspace.project(self).as_deref()?;
        if let Some(package) = model.package_of_file(file) {
            return Some(package);
        }
        if !file.is_synthetic() {
            return None;
        }
        crate::workspace::generated_expansion_query(self, workspace, file)
            .and_then(|expansions| expansions.package_of(file))
    }

    /// Returns the workspace input handle, including its file table and model.
    pub(crate) fn workspace_input(&self) -> Option<WorkspaceInput> {
        self.workspace
    }

    /// Returns a snapshot that scopes expansion lookup to `body`.
    pub fn with_expansion_scope(mut self, body: Option<FileId>) -> Self {
        self.expansion_scope = body;
        self
    }

    /// Attaches the generated-document producer mapping for this snapshot.
    pub fn with_generated_producers(
        mut self,
        producers: Option<Arc<HashMap<FileId, FileId>>>,
    ) -> Self {
        self.generated_producers = producers;
        self
    }

    /// Installs a project model.
    ///
    /// Returns `true` when the model changed and a revision started. The model
    /// is validated first: an invalid one leaves the previous model in place
    /// and returns the reason, so a broken workspace configuration cannot make
    /// later queries lower an impossible plan.
    pub fn set_project(&mut self, project: Project) -> Result<bool, ProjectError> {
        project.validate()?;
        let Some(workspace) = self.workspace else {
            let workspace =
                WorkspaceInput::builder(Arc::new(BTreeMap::new()), Some(Arc::new(project)))
                    .durability(Durability::LOW)
                    .new(&*self);
            self.workspace = Some(workspace);
            self.project_generation = 1;
            return Ok(true);
        };
        if workspace.project(self).as_deref() == Some(&project) {
            return Ok(false);
        }
        workspace
            .set_project(self)
            .with_durability(Durability::MEDIUM)
            .to(Some(Arc::new(project)));
        self.project_generation = self.project_generation.wrapping_add(1);
        Ok(true)
    }

    /// Applies one project and file batch atomically in one workspace revision.
    ///
    /// Returns `true` when the model or any file changed. A combined model and
    /// file update installs a new workspace input once, so readers observe both
    /// changes together and the freshness generation advances once.
    pub fn apply_batch(
        &mut self,
        project: Option<Project>,
        changes: &[(FileId, Option<Arc<str>>)],
    ) -> Result<bool, ProjectError> {
        if let Some(project) = &project {
            project.validate()?;
        }
        let model_changed = project
            .as_ref()
            .is_some_and(|project| self.project() != Some(project));
        if !model_changed {
            return Ok(self.apply_file_batch(changes));
        }
        let Some(workspace) = self.workspace else {
            let mut files = BTreeMap::new();
            apply_table_changes(&mut files, changes);
            let workspace = WorkspaceInput::builder(
                Arc::new(files),
                Some(Arc::new(project.expect("a changed model is present"))),
            )
            .durability(Durability::LOW)
            .new(&*self);
            self.workspace = Some(workspace);
            self.project_generation = self.project_generation.wrapping_add(1).max(1);
            return Ok(true);
        };
        let mut files = (**workspace.files(self)).clone();
        apply_table_changes(&mut files, changes);
        let next_generation = self.project_generation.wrapping_add(1).max(1);
        let workspace = WorkspaceInput::builder(
            Arc::new(files),
            Some(Arc::new(project.expect("a changed model is present"))),
        )
        .durability(Durability::LOW)
        .new(&*self);
        self.workspace = Some(workspace);
        self.project_generation = next_generation;
        self.expansion_scope = None;
        Ok(true)
    }

    /// Returns the position-free facts of a package's header phase.
    ///
    /// Returns `None` when the database has no project, the index is out of
    /// range, or the project names a file the database does not have. A caller
    /// then degrades to an empty answer instead of lowering a partial package.
    pub fn package_facts(&self, package: usize) -> Option<Arc<HeaderFacts>> {
        let workspace = self.workspace_input()?;
        let model = workspace.project(self).as_deref()?;
        if package >= model.packages.len() {
            return None;
        }
        let results = crate::semantic::project_facts(self, workspace);
        let facts = results.get(package)?;
        facts.facts.is_complete().then(|| Arc::clone(&facts.facts))
    }

    /// Returns the header diagnostics of a package.
    ///
    /// The value is recomputed when the package's text changes and backdates
    /// when the recomputation produces the same diagnostics. `None` has the
    /// same meaning as in [`RootDatabase::package_facts`].
    pub fn header_diagnostics(&self, package: usize) -> Option<Arc<HeaderDiagnostics>> {
        let workspace = self.workspace_input()?;
        let model = workspace.project(self).as_deref()?;
        if package >= model.packages.len() {
            return None;
        }
        let results = crate::semantic::project_facts(self, workspace);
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
        let workspace = self.workspace_input()?;
        let model = workspace.project(self).as_deref()?;
        let named = model.package_of_file(file).is_some();
        if !named && !file.is_synthetic() {
            return None;
        }
        let stamp = self.semantic_stamp(workspace, file)?;
        self.cache.get_or_build_file(file, stamp, || {
            let value = file_semantics_query(self, workspace, file).clone();
            value.package.is_complete().then_some(value)
        })
    }

    /// Returns the rendered value of a `const` or `static` declaration.
    ///
    /// Evaluation runs on demand for the selected declaration only, over MIR
    /// built from a fully checked package. The rendered text is cached for the
    /// revision. `None` means the declaration is not a value item, checking or
    /// evaluation failed, or the result could not be rendered.
    pub fn declaration_value(&self, file: FileId, key: DeclKey) -> Option<String> {
        let key = DeclKey { file, ..key };
        let workspace = self.workspace_input()?;
        let stamp = self.semantic_stamp(workspace, file)?;
        let value = self.cache.get_or_build_value(file, key, stamp, || {
            let rendered = workspace
                .project(self)
                .as_deref()
                .and_then(|model| crate::semantic::prepare(self, workspace, model))
                .and_then(|prepared| crate::semantic::values::evaluate(self, prepared, &key));
            Arc::new(rendered.unwrap_or_default())
        })?;
        // An empty entry records a failed evaluation for this stamp range; a
        // rendered value is never empty because even unit renders as `()`.
        (!value.is_empty()).then(|| value.as_ref().clone())
    }

    /// Returns the size and hit count of the semantic cache.
    pub fn semantic_cache_stats(&self) -> SemanticCacheStats {
        self.cache.stats()
    }

    /// Returns the compact package facts for a cross-package target.
    pub fn package_semantics(&self, package: usize) -> Option<Arc<PackageSemantics>> {
        let workspace = self.workspace_input()?;
        let model = workspace.project(self).as_deref()?;
        if package >= model.packages.len() {
            return None;
        }
        let stamp = self.package_stamp(workspace, package)?;
        self.cache.get_or_build_package(package, stamp, || {
            let value = package_semantics_query(self, workspace, package as u32).clone();
            value.is_complete().then_some(value)
        })
    }

    /// Computes the content and package-cluster stamp of `file`.
    fn semantic_stamp(&self, workspace: WorkspaceInput, file: FileId) -> Option<SemanticStamp> {
        let data = crate::workspace::file_data_query(self, workspace, file)?;
        let model = workspace.project(self).as_deref()?;
        let package = model.package_of_file(file).or_else(|| {
            crate::workspace::generated_expansion_query(self, workspace, file)
                .and_then(|expansions| expansions.package_of(file))
        })?;
        let cluster = self.cluster_fingerprint(workspace, model, package)?;
        Some(SemanticStamp::new(data.fingerprint, cluster))
    }

    /// Computes the package-cluster stamp of a package entry.
    fn package_stamp(&self, workspace: WorkspaceInput, package: usize) -> Option<SemanticStamp> {
        let model = workspace.project(self).as_deref()?;
        let cluster = self.cluster_fingerprint(workspace, model, package)?;
        Some(SemanticStamp::new(0, cluster))
    }

    /// Fingerprints the transitive dependency cluster of `package`.
    ///
    /// The hash covers the model generation, every package in the transitive
    /// dependency closure, its dependency edges, and the fingerprints of all
    /// files those packages name. A change outside the closure leaves the
    /// stamp unchanged, so unrelated edits reuse cached package values.
    fn cluster_fingerprint(
        &self,
        workspace: WorkspaceInput,
        model: &Project,
        package: usize,
    ) -> Option<u128> {
        let files = workspace.files(self);
        let mut seen = BTreeSet::new();
        let mut stack = vec![package];
        while let Some(index) = stack.pop() {
            if index >= model.packages.len() || !seen.insert(index) {
                continue;
            }
            for dependency in &model.packages[index].dependencies {
                stack.push(dependency.package);
            }
        }
        let mut hasher = StableHasher::new();
        hasher.write_u64(self.project_generation);
        hasher.write_usize(seen.len());
        for index in seen {
            let package = &model.packages[index];
            hasher.write_usize(index);
            hasher.write_str(&package.name);
            hasher.write_usize(package.files.len());
            for entry in &package.files {
                hasher.write_u32(entry.file.as_u32());
                hasher.write_u8(u8::from(entry.primary));
                match files.get(&entry.file) {
                    Some(data) => hasher.write_u128(data.fingerprint),
                    None => hasher.write_u128(0),
                }
            }
            hasher.write_usize(package.dependencies.len());
            for dependency in &package.dependencies {
                hasher.write_usize(dependency.package);
                hasher.write_str(&dependency.alias);
            }
        }
        Some(hasher.finish().as_u128())
    }

    /// Returns the cached header and body diagnostics of a generated file.
    ///
    /// The result is shared across every diagnostic request of the revision.
    /// Non-generated files and incomplete packages answer `None`.
    pub fn expansion_diagnostics(&self, file: FileId) -> Option<Arc<Vec<crate::Diagnostic>>> {
        if !file.is_synthetic() {
            return None;
        }
        let workspace = self.workspace_input()?;
        workspace.project(self).as_ref()?;
        Some(Arc::clone(
            crate::expansion_diagnostics::expansion_diagnostics_query(self, workspace, file),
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
        let workspace = self.workspace_input()?;
        let model = workspace.project(self).as_deref()?;
        let named = model.package_of_file(file).is_some();
        if !named && !file.is_synthetic() {
            return None;
        }
        crate::workspace::file_data_query(self, workspace, file)?;
        Some(file_body_lowering(self, workspace, file))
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

/// Applies file changes to a table and reports whether any entry changed.
fn apply_table_changes(
    files: &mut BTreeMap<FileId, FileData>,
    changes: &[(FileId, Option<Arc<str>>)],
) -> bool {
    let mut changed = false;
    for (file, text) in changes {
        match text {
            Some(text) => {
                let updated = FileData::from_text(*file, Arc::clone(text));
                if files.get(file) != Some(&updated) {
                    files.insert(*file, updated);
                    changed = true;
                }
            }
            None => {
                if files.remove(file).is_some() {
                    changed = true;
                }
            }
        }
    }
    changed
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
