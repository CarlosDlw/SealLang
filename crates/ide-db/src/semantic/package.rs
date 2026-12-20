//! Package-level header lowering with dependency-aware caching.
//!
//! Each package owns one immutable header state: a frozen [`HeaderSnapshot`]
//! behind a mutex (for body lowering), its parsed closure, its anchored
//! diagnostics and expansions, and its position-free facts. A dependency is
//! consumed through a [`PackageDependencyImage`], whose equality is the
//! dependency's exported API fingerprint. A private edit inside a dependency
//! therefore backdates its image and never reruns a dependent package header.

// `salsa::tracked` expands a helper that clippy attributes to a newer MSRV.
#![allow(clippy::incompatible_msrv)]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use seal_def::{DefId, PackageId, Visibility};
use seal_hir::{HeaderSnapshot, lower_package_header_snapshot};
use seal_index::Idx;
use seal_macro_host::DefinitionHost;
use seal_session::Session;
use seal_span::FileId as SpanFile;
use seal_ty::{CAbiProperties, TyCtxt};
use seal_vfs::{FileId, TextRange};

use super::anchors::{AnchorTable, AnchoredDiagnostic, anchor_diagnostic};
use super::diagnostics::{self, HeaderDiagnostics, LocatedDiagnostic};
use super::expansions::{
    AnchorContexts, AnchorScope, AnchoredExpansions, ExpansionAnchorContext, ExpansionFiles,
    collect_anchored,
};
use super::facts::{HeaderFacts, SpanFiles, build as build_facts};
use super::header_tree::{HeaderItemTree, HeaderLayout, header_parse_query};
use super::snapshot::{DeclarationKeys, declarations_keys};
use crate::compiler::Recording;
use crate::db::Db;
use crate::db::span_file;
use crate::project::Project;
use crate::workspace::WorkspaceInput;

/// One parsed file kept by a package header state.
#[derive(Clone)]
pub(crate) struct ParsedHeaderFile {
    /// Tree of the header revision.
    pub(crate) ast: Arc<seal_ast::Ast>,
    /// Text of that revision.
    pub(crate) text: Arc<str>,
    /// Header layout of that revision.
    pub(crate) layout: Arc<HeaderLayout>,
    /// Position-free header lexemes of that revision.
    pub(crate) tree: Arc<HeaderItemTree>,
    /// Fingerprint of the position-free header tree.
    pub(crate) tree_fingerprint: u128,
}

/// One lowerable owner of a package header state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OwnerSlot {
    /// Compiler definition of the owner in this snapshot.
    pub(crate) owner: DefId,
    /// Source file of the item.
    pub(crate) file: FileId,
    /// Raw item index in that file's AST arena.
    pub(crate) item: u32,
    /// Serial number of the owner inside its package.
    pub(crate) ordinal: u32,
}

/// Owners indexed by source file and source item.
#[derive(Clone, Debug, Default)]
pub(crate) struct OwnerIndex {
    slots: Vec<OwnerSlot>,
    by_file: BTreeMap<FileId, Vec<usize>>,
    by_key: BTreeMap<(FileId, u32), usize>,
}

impl OwnerIndex {
    /// Returns every owner of `file`.
    pub(crate) fn for_file(&self, file: FileId) -> Vec<OwnerSlot> {
        self.by_file
            .get(&file)
            .into_iter()
            .flatten()
            .filter_map(|index| self.slots.get(*index).copied())
            .collect()
    }

    /// Returns the owner with source key `(file, item)`.
    pub(crate) fn get(&self, file: FileId, item: u32) -> Option<OwnerSlot> {
        self.by_key
            .get(&(file, item))
            .and_then(|index| self.slots.get(*index).copied())
    }

    /// Returns every owner in stable order.
    pub(crate) fn slots(&self) -> &[OwnerSlot] {
        &self.slots
    }
}

/// The bit that marks a generated-file scope as an owner body scope.
const BODY_SCOPE_FLAG: u64 = 1 << 63;

/// The synthetic scope of one body owner.
pub(crate) fn body_scope(package: usize, ordinal: u32) -> u64 {
    BODY_SCOPE_FLAG | ((package as u64) << 32) | u64::from(ordinal)
}

/// Recovers the package and owner ordinal from a body scope.
pub(crate) fn decode_body_scope(scope: u64) -> Option<(usize, u32)> {
    if scope & BODY_SCOPE_FLAG == 0 {
        return None;
    }
    let package = usize::try_from((scope >> 32) & 0x7fff_ffff).ok()?;
    let ordinal = u32::try_from(scope & u64::from(u32::MAX)).ok()?;
    Some((package, ordinal))
}

/// The complete cached header image of one package.
pub(crate) struct PackageHeaderLowering {
    key: u128,
    pub(crate) export_fingerprint: u128,
    pub(crate) snapshot: Option<Mutex<HeaderSnapshot>>,
    pub(crate) parsed: Arc<BTreeMap<FileId, ParsedHeaderFile>>,
    pub(crate) layouts: Arc<BTreeMap<FileId, Arc<HeaderLayout>>>,
    pub(crate) texts: Arc<BTreeMap<FileId, Arc<str>>>,
    pub(crate) span_files: SpanFiles,
    pub(crate) lengths: Arc<BTreeMap<FileId, u32>>,
    pub(crate) header_extra_files: usize,
    pub(crate) header_expansion_count: usize,
    pub(crate) header_supermacro_count: usize,
    pub(crate) keys: Arc<DeclarationKeys>,
    pub(crate) body_keys: Arc<std::collections::HashSet<super::DeclKey>>,
    pub(crate) facts: Arc<HeaderFacts>,
    pub(crate) anchored_expansions: AnchoredExpansions,
    pub(crate) anchored_diagnostics: Vec<AnchoredDiagnostic>,
    pub(crate) owners: OwnerIndex,
}

impl PartialEq for PackageHeaderLowering {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for PackageHeaderLowering {}

impl PackageHeaderLowering {
    /// Returns the semantic state key used by dependent query equality.
    pub(crate) fn key(&self) -> u128 {
        self.key
    }

    fn empty(package: usize, model: &Project) -> Self {
        let fingerprint = empty_export_fingerprint(model, package);
        Self {
            key: fingerprint,
            export_fingerprint: fingerprint,
            snapshot: None,
            parsed: Arc::new(BTreeMap::new()),
            layouts: Arc::new(BTreeMap::new()),
            texts: Arc::new(BTreeMap::new()),
            span_files: SpanFiles::new(
                std::iter::empty(),
                project_primary_file(model).unwrap_or_else(|| FileId::synthetic(0)),
            ),
            lengths: Arc::new(BTreeMap::new()),
            header_extra_files: 0,
            header_expansion_count: 0,
            header_supermacro_count: 0,
            keys: Arc::new(DeclarationKeys::new()),
            body_keys: Arc::new(std::collections::HashSet::new()),
            facts: Arc::new(HeaderFacts::empty(true)),
            anchored_expansions: AnchoredExpansions::default(),
            anchored_diagnostics: Vec::new(),
            owners: OwnerIndex::default(),
        }
    }
}

/// A dependency package as its dependents consume it.
pub(crate) struct PackageDependencyImage {
    fingerprint: u128,
    pub(crate) backend: Arc<PackageHeaderLowering>,
}

impl PartialEq for PackageDependencyImage {
    fn eq(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint
    }
}

impl Eq for PackageDependencyImage {}

/// Returns the primary file used for diagnostics without a location.
pub(crate) fn project_primary_file(model: &Project) -> Option<FileId> {
    model
        .packages
        .get(model.primary)
        .and_then(|package| {
            package
                .files
                .iter()
                .find(|entry| entry.primary)
                .or_else(|| package.files.first())
        })
        .or_else(|| {
            model
                .packages
                .iter()
                .flat_map(|package| package.files.iter())
                .find(|entry| entry.primary)
        })
        .or_else(|| {
            model
                .packages
                .iter()
                .flat_map(|package| package.files.iter())
                .next()
        })
        .map(|entry| entry.file)
}

fn closure_packages(model: &Project, package: usize) -> BTreeSet<usize> {
    let mut closure = BTreeSet::new();
    let mut stack = vec![package];
    while let Some(index) = stack.pop() {
        if index >= model.packages.len() || !closure.insert(index) {
            continue;
        }
        let entry = &model.packages[index];
        for dependency in &entry.dependencies {
            stack.push(dependency.package);
        }
        if let Some(prelude) = &entry.prelude {
            stack.push(prelude.package);
        }
    }
    closure
}

/// Registers closure texts in a session source map, filling missing real ids
/// with empty entries so every file keeps its span-space index.
pub(crate) fn register_session_texts(
    session: &Session,
    texts: &BTreeMap<FileId, Arc<str>>,
) -> usize {
    let map = session.source_map();
    let mut next = 0usize;
    for (id, text) in texts {
        let target = id.as_usize();
        while next < target {
            let _ = map.add_file_distinct_shared(
                seal_span::FileName::virtual_name("<removed>"),
                Arc::from(""),
            );
            next += 1;
        }
        let registered = map.add_file_distinct_shared(
            seal_span::FileName::virtual_name(format!("file{}", id.as_usize())),
            Arc::clone(text),
        );
        debug_assert_eq!(registered.ok().map(|id| id.as_usize()), Some(id.as_usize()));
        next += 1;
    }
    next
}

/// Reserves source-map slots for the header lowering's generated files.
pub(crate) fn reserve_session_files(session: &Session, count: usize) {
    let map = session.source_map();
    for _ in 0..count {
        let _ = map.add_file_distinct_shared(
            seal_span::FileName::virtual_name("<reserved>"),
            Arc::from(""),
        );
    }
}

fn hash_str(hasher: &mut seal_hash::StableHasher, value: &str) {
    hasher.write_str(value);
}

fn empty_export_fingerprint(model: &Project, package: usize) -> u128 {
    let mut hasher = seal_hash::StableHasher::new();
    hasher.write_u8(6);
    hasher.write_usize(package);
    if let Some(entry) = model.packages.get(package) {
        hash_str(&mut hasher, &format!("{entry:?}"));
    }
    hasher.finish().as_u128()
}

fn state_key(
    model: &Project,
    package: usize,
    parsed: &BTreeMap<FileId, ParsedHeaderFile>,
    dependency_fingerprints: &BTreeMap<usize, u128>,
) -> u128 {
    let mut hasher = seal_hash::StableHasher::new();
    hasher.write_u8(9);
    hasher.write_usize(package);
    if let Some(entry) = model.packages.get(package) {
        hash_str(&mut hasher, &format!("{entry:?}"));
    }
    let own_files: BTreeSet<FileId> = model
        .packages
        .get(package)
        .map(|entry| entry.files.iter().map(|file| file.file).collect())
        .unwrap_or_default();
    for file in &own_files {
        if let Some(parsed) = parsed.get(file) {
            hasher.write_u128(file.as_u128());
            hasher.write_u128(parsed.tree_fingerprint);
        }
    }
    hasher.write_usize(dependency_fingerprints.len());
    for (dependency, fingerprint) in dependency_fingerprints {
        hasher.write_usize(*dependency);
        hasher.write_u128(*fingerprint);
    }
    hasher.finish().as_u128()
}

fn token_fingerprint(parsed: &ParsedHeaderFile, range: TextRange) -> Option<u128> {
    let mut hasher = seal_hash::StableHasher::new();
    let mut count = 0usize;
    for (ordinal, lexeme) in parsed.tree.lexemes().iter().enumerate() {
        let Some(located) = parsed.layout.lexeme(ordinal as u32) else {
            continue;
        };
        if located.start < range.start || located.end > range.end {
            continue;
        }
        count += 1;
        hasher.write_u8(lexeme.kind as u8);
        hasher.write_u8(u8::from(lexeme.preceded_by_newline));
        hasher.write_usize(lexeme.text.len());
        hasher.write_str(&lexeme.text);
    }
    (count > 0).then(|| hasher.finish().as_u128())
}

/// Computes the header token fingerprint of every declared source item.
fn item_token_fingerprints(
    hir: &seal_hir::Hir,
    parsed: &BTreeMap<FileId, ParsedHeaderFile>,
    span_files: &SpanFiles,
    package: usize,
) -> HashMap<DefId, u128> {
    let mut fingerprints = HashMap::new();
    for (def, data) in hir.definitions().iter_enumerated() {
        seal_cancel::checkpoint();
        if data.file.is_none() || data.package.index() as usize != package {
            continue;
        }
        let Some(file) = span_files.try_get(data.span.file()) else {
            continue;
        };
        let Some(parsed_file) = parsed.get(&file) else {
            continue;
        };
        let range = TextRange::new(data.span.lo().to_u32(), data.span.hi().to_u32());
        if let Some(fingerprint) = token_fingerprint(parsed_file, range) {
            fingerprints.insert(def, fingerprint);
        }
    }
    fingerprints
}

fn export_fingerprint(
    model: &Project,
    package: usize,
    facts: &HeaderFacts,
    keys: &DeclarationKeys,
    tokens: &HashMap<DefId, u128>,
    hir: &seal_hir::Hir,
    dependency_fingerprints: &BTreeMap<usize, u128>,
) -> u128 {
    let mut hasher = seal_hash::StableHasher::new();
    hasher.write_u8(7);
    hasher.write_usize(package);
    if let Some(entry) = model.packages.get(package) {
        hash_str(&mut hasher, &format!("{entry:?}"));
    }
    hasher.write_usize(dependency_fingerprints.len());
    for (dependency, fingerprint) in dependency_fingerprints {
        hasher.write_usize(*dependency);
        hasher.write_u128(*fingerprint);
    }
    let by_key: HashMap<_, _> = keys.iter().map(|(def, key)| (*key, *def)).collect();
    for module in facts.modules() {
        hasher.write_u8(u8::from(module.exposed));
        hash_str(&mut hasher, &format!("{:?}", module.path));
        hasher.write_usize(module.files.len());
        for file in &module.files {
            hasher.write_u128(file.as_u128());
        }
        if !module.exposed {
            continue;
        }
        let mut exports = facts.exports(&module.path);
        exports.sort_by_key(|export| format!("{:?}", export));
        for export in exports {
            if export.visibility == Visibility::Private {
                continue;
            }
            hash_str(&mut hasher, &format!("{export:?}"));
            if let super::Imported::Item { key, .. }
            | super::Imported::Variant { enum_key: key, .. } = &export.target
            {
                let declaration_key = super::DeclKey::from_item(*key);
                if let Some(def) = by_key.get(&declaration_key) {
                    hasher.write_u128(tokens.get(def).copied().unwrap_or(0));
                }
                if let Some(declaration) = facts.declaration(*key) {
                    hash_str(&mut hasher, &format!("{declaration:?}"));
                }
                if let Some(macros) = facts.macro_facts(*key) {
                    hash_str(&mut hasher, &format!("{macros:?}"));
                }
            }
        }
    }
    // Public implementation methods are part of the type's API even when the
    // impl block lives in a file that is not itself exported as a module.
    let package_id = PackageId::from_usize(package);
    for implementation in hir.inherent_impls() {
        for (_, method) in &implementation.methods {
            let data = hir.definitions().get(*method);
            if data.package != package_id || data.visibility == Visibility::Private {
                continue;
            }
            if let Some(fingerprint) = tokens.get(method) {
                hasher.write_u8(1);
                hasher.write_u128(*fingerprint);
            }
        }
    }
    for implementation in hir.ty_ctxt().trait_impls() {
        for (_, method) in &implementation.methods {
            let data = hir.definitions().get(*method);
            if data.package != package_id || data.visibility == Visibility::Private {
                continue;
            }
            if let Some(fingerprint) = tokens.get(method) {
                hasher.write_u8(2);
                hasher.write_u128(*fingerprint);
            }
        }
    }
    hasher.finish().as_u128()
}

/// Lowers the header phase of one package and its dependency closure.
pub(crate) fn build_package_header(
    db: &dyn Db,
    workspace: WorkspaceInput,
    model: &Project,
    package: usize,
    images: &BTreeMap<usize, Arc<PackageDependencyImage>>,
    dependency_fingerprints: &BTreeMap<usize, u128>,
) -> Option<Arc<PackageHeaderLowering>> {
    seal_cancel::checkpoint();
    let closure = closure_packages(model, package);
    let own_files: Vec<FileId> = model
        .packages
        .get(package)?
        .files
        .iter()
        .map(|entry| entry.file)
        .collect();

    // A closure with no files is a valid empty package (or a package whose
    // dependencies are empty): no compiler plan can lower zero units.
    let any_files = closure.iter().any(|index| {
        model
            .packages
            .get(*index)
            .is_some_and(|entry| !entry.files.is_empty())
    });
    if !any_files {
        return Some(Arc::new(PackageHeaderLowering::empty(package, model)));
    }

    let mut parsed: BTreeMap<FileId, ParsedHeaderFile> = BTreeMap::new();
    for file in &own_files {
        seal_cancel::checkpoint();
        let parsed_file = header_parse_query(db, workspace, *file)?;
        parsed.insert(
            *file,
            ParsedHeaderFile {
                ast: Arc::clone(&parsed_file.ast),
                text: Arc::clone(&parsed_file.text),
                layout: Arc::clone(&parsed_file.layout),
                tree_fingerprint: parsed_file.tree.fingerprint(),
                tree: Arc::clone(&parsed_file.tree),
            },
        );
    }
    for index in &closure {
        seal_cancel::checkpoint();
        let index = *index;
        if index == package {
            continue;
        }
        let entry = model.packages.get(index)?;
        if entry.files.is_empty() {
            continue;
        }
        let image = images.get(&index)?;
        if image.backend.parsed.is_empty() {
            return None;
        }
        for file in &entry.files {
            if parsed.contains_key(&file.file) {
                continue;
            }
            let parsed_file = image.backend.parsed.get(&file.file)?;
            parsed.insert(file.file, parsed_file.clone());
        }
    }

    let mut texts = BTreeMap::new();
    let mut layouts = BTreeMap::new();
    let mut parsed_lengths = BTreeMap::new();
    for (file, entry) in &parsed {
        texts.insert(*file, Arc::clone(&entry.text));
        layouts.insert(*file, Arc::clone(&entry.layout));
        parsed_lengths.insert(*file, u32::try_from(entry.text.len()).unwrap_or(u32::MAX));
    }

    let recorder = Recording::default();
    let session = Session::with_emitter(
        seal_session::Options {
            macro_spans: seal_session::MacroSpans::Expansion,
            ..seal_session::Options::default()
        },
        Some(Box::new(recorder.clone())),
    )
    .ok()?
    .share_interner(Arc::clone(db.symbols()));
    let registered_real = register_session_texts(&session, &texts);

    let mut plan = model.to_plan(db.symbols());
    for (index, entry) in plan.packages.iter_mut().enumerate() {
        if !closure.contains(&index) {
            // Packages outside the closure take no part in this lowering. Their
            // API declarations would otherwise fail against the cleared module
            // graph and report phantom diagnostics on the project's primary file.
            entry.files.clear();
            entry.exposed.clear();
            entry.dependencies.clear();
            entry.prelude = None;
        }
    }
    let mut asts: Vec<(SpanFile, Arc<seal_ast::Ast>)> = Vec::new();
    let mut seen: BTreeSet<SpanFile> = BTreeSet::new();
    for index in &closure {
        for entry in &model.packages[*index].files {
            let parsed_file = parsed.get(&entry.file)?;
            let span = span_file(entry.file);
            if seen.insert(span) {
                asts.push((span, Arc::clone(&parsed_file.ast)));
            }
        }
    }

    let timings = seal_macro_host::timings::MacroTimings::disabled();
    let mut host = DefinitionHost::new(&session, "ide", &timings);
    let snapshot = lower_package_header_snapshot(
        &plan,
        &asts,
        session.diag_arc(),
        Arc::clone(db.symbols()),
        TyCtxt::with_c_abi(CAbiProperties::default()),
        &mut host,
    )?;
    drop(host);

    let mut span_files = SpanFiles::new(
        parsed.keys().map(|file| (span_file(*file), *file)),
        project_primary_file(model).unwrap_or_else(|| FileId::synthetic(0)),
    );
    let header_context = ExpansionAnchorContext {
        layouts: &layouts,
        owner: None,
    };
    let closure_expansions = collect_anchored(
        snapshot.hir(),
        session.source_map(),
        registered_real,
        &mut span_files,
        0,
        AnchorScope::HeaderPackages,
        AnchorContexts {
            call: &header_context,
            template: &header_context,
        },
    );
    let header_extra_files = session.source_map().len().saturating_sub(registered_real);

    let mut lengths = parsed_lengths.clone();
    for (document, _) in closure_expansions.entries() {
        lengths.insert(
            document.file,
            u32::try_from(document.text.len()).unwrap_or(u32::MAX),
        );
    }

    let keys = Arc::new(declarations_keys(snapshot.hir(), &span_files));

    let own_anchored = closure_expansions.for_package(package);
    let mut old_table = AnchorTable::default();
    for (file, layout) in &layouts {
        old_table.insert_layout(*file, Arc::clone(layout));
    }
    for (document, _) in closure_expansions.entries() {
        old_table.insert_length(
            document.file,
            u32::try_from(document.text.len()).unwrap_or(u32::MAX),
        );
    }
    let own_old_expansions = own_anchored.resolve(&old_table);
    let facts = Arc::new(build_facts(
        snapshot.hir(),
        &span_files,
        &own_old_expansions,
        db.symbols().as_ref(),
        package,
        true,
    ));

    let mut file_owners: BTreeMap<FileId, usize> = BTreeMap::new();
    for index in &closure {
        if let Some(entry) = model.packages.get(*index) {
            for file in &entry.files {
                file_owners.insert(file.file, *index);
            }
        }
    }
    for (document, _) in closure_expansions.entries() {
        file_owners.insert(document.file, document.package);
    }
    let compiler_diagnostics = recorder.take();
    let mut entries = diagnostics::locate(compiler_diagnostics, &span_files, &lengths);
    entries.retain(|entry| file_owners.get(&entry.file).copied() == Some(package));
    let anchored_diagnostics: Vec<AnchoredDiagnostic> = entries
        .into_iter()
        .map(|entry| {
            anchor_diagnostic(
                entry,
                |file| layouts.get(&file).map(|layout| layout.as_ref()),
                None,
            )
        })
        .collect();

    let owner_package = PackageId::from_usize(package);
    let mut owner_slots = Vec::new();
    let mut owners_by_file: BTreeMap<FileId, Vec<usize>> = BTreeMap::new();
    let mut owners_by_key: BTreeMap<(FileId, u32), usize> = BTreeMap::new();
    let mut body_keys = std::collections::HashSet::new();
    for owner in snapshot.body_owners() {
        seal_cancel::checkpoint();
        let definition = snapshot.hir().definitions().get(owner);
        if definition.package != owner_package || definition.file.is_none() {
            continue;
        }
        let has_body = snapshot.owner_has_body(owner);
        if has_body && let Some(key) = keys.get(&owner) {
            body_keys.insert(*key);
        }
        if !has_body {
            continue;
        }
        let Some(source) = snapshot.owner_source(owner) else {
            continue;
        };
        let Some(file) = span_files.try_get(source.file) else {
            continue;
        };
        // A declarative item macro produces its fragment inline, not as a
        // generated document. That fragment has no source file to parse for an
        // owner body, so it stays out of the per-owner file index; its macro
        // call facts are still recorded by the owning callers.
        if source.generated && !file.is_synthetic() {
            continue;
        }
        let ordinal = u32::try_from(owner_slots.len()).ok()?;
        let index = owner_slots.len();
        let slot = OwnerSlot {
            owner,
            file,
            item: source.item,
            ordinal,
        };
        owner_slots.push(slot);
        owners_by_file.entry(file).or_default().push(index);
        owners_by_key.insert((file, source.item), index);
    }
    let owners = OwnerIndex {
        slots: owner_slots,
        by_file: owners_by_file,
        by_key: owners_by_key,
    };

    let tokens = item_token_fingerprints(snapshot.hir(), &parsed, &span_files, package);
    let export_fp = export_fingerprint(
        model,
        package,
        &facts,
        &keys,
        &tokens,
        snapshot.hir(),
        dependency_fingerprints,
    );
    let key = state_key(model, package, &parsed, dependency_fingerprints);
    let header_expansion_count = snapshot.hir().expansions().len();
    let header_supermacro_count = snapshot.hir().supermacro_expansions().len();
    Some(Arc::new(PackageHeaderLowering {
        key,
        export_fingerprint: export_fp,
        snapshot: Some(Mutex::new(snapshot)),
        parsed: Arc::new(parsed),
        layouts: Arc::new(layouts),
        texts: Arc::new(texts),
        span_files,
        lengths: Arc::new(lengths),
        header_extra_files,
        header_expansion_count,
        header_supermacro_count,
        keys,
        body_keys: Arc::new(body_keys),
        facts,
        anchored_expansions: own_anchored,
        anchored_diagnostics,
        owners,
    }))
}

/// The header state of one package.
#[salsa::tracked(returns(clone))]
pub(crate) fn package_header_lowering_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
) -> Option<Arc<PackageHeaderLowering>> {
    salsa::Database::unwind_if_revision_cancelled(db);
    let model = workspace.project(db).as_deref()?;
    let package = package as usize;
    if package >= model.packages.len() {
        return None;
    }
    let closure = closure_packages(model, package);
    let mut images = BTreeMap::new();
    let mut dependency_fingerprints = BTreeMap::new();
    for index in &closure {
        if *index == package {
            continue;
        }
        let image = package_dependency_image_query(db, workspace, *index as u32)?;
        dependency_fingerprints.insert(*index, image.fingerprint);
        images.insert(*index, image);
    }
    build_package_header(
        db,
        workspace,
        model,
        package,
        &images,
        &dependency_fingerprints,
    )
}

/// The exported API image of one package as dependents consume it.
#[salsa::tracked(returns(clone))]
pub(crate) fn package_dependency_image_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
) -> Option<Arc<PackageDependencyImage>> {
    let backend = package_header_lowering_query(db, workspace, package)?;
    Some(Arc::new(PackageDependencyImage {
        fingerprint: backend.export_fingerprint,
        backend,
    }))
}

/// Returns the position-free header facts of one package.
#[salsa::tracked(returns(clone))]
pub(crate) fn package_facts_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
) -> Option<Arc<HeaderFacts>> {
    package_header_lowering_query(db, workspace, package).map(|state| Arc::clone(&state.facts))
}

/// Builds the current anchor table for anchored diagnostics or expansions.
pub(crate) fn current_anchor_table(
    db: &dyn Db,
    workspace: WorkspaceInput,
    files: impl IntoIterator<Item = FileId>,
    fallback_lengths: &BTreeMap<FileId, u32>,
) -> AnchorTable {
    let mut table = AnchorTable::default();
    for (file, length) in fallback_lengths {
        table.insert_length(*file, *length);
    }
    for file in files {
        if !file.is_synthetic()
            && let Some(layout) = super::header_tree::header_layout_query(db, workspace, file)
        {
            table.insert_layout(file, layout);
        }
    }
    table
}

/// Returns the resolved header diagnostics of one package.
#[salsa::tracked(returns(clone))]
pub(crate) fn package_header_diagnostics_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
) -> Option<Arc<HeaderDiagnostics>> {
    let state = package_header_lowering_query(db, workspace, package)?;
    let mut files = Vec::new();
    for diagnostic in &state.anchored_diagnostics {
        diagnostic.layout_files(&mut files);
    }
    files.sort_unstable();
    files.dedup();
    let table = current_anchor_table(db, workspace, files, &state.lengths);
    let mut entries: Vec<LocatedDiagnostic> = state
        .anchored_diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic.resolve(&table))
        .collect();
    entries.sort_by(|left, right| {
        left.file
            .cmp(&right.file)
            .then_with(|| {
                left.diagnostic
                    .range
                    .start
                    .cmp(&right.diagnostic.range.start)
            })
            .then_with(|| left.diagnostic.range.end.cmp(&right.diagnostic.range.end))
            .then_with(|| left.diagnostic.cmp(&right.diagnostic))
    });
    Some(Arc::new(HeaderDiagnostics::from_entries(entries, true)))
}

/// Returns the resolved header expansion documents of one package.
#[salsa::tracked(returns(clone))]
pub(crate) fn package_header_expansions_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
) -> Option<Arc<ExpansionFiles>> {
    let state = package_header_lowering_query(db, workspace, package)?;
    let mut files = Vec::new();
    state.anchored_expansions.layout_files(&mut files);
    files.sort_unstable();
    files.dedup();
    let mut table = current_anchor_table(db, workspace, files, &state.lengths);
    for (document, _) in state.anchored_expansions.entries() {
        table.insert_length(
            document.file,
            u32::try_from(document.text.len()).unwrap_or(u32::MAX),
        );
    }
    Some(Arc::new(state.anchored_expansions.resolve(&table)))
}

/// Returns every package's resolved header expansions in project order.
#[salsa::tracked(returns(clone))]
pub(crate) fn header_expansions_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
) -> Arc<ExpansionFiles> {
    let Some(model) = workspace.project(db) else {
        return Arc::new(ExpansionFiles::default());
    };
    let mut merged = ExpansionFiles::default();
    for package in 0..model.packages.len() {
        if let Some(expansions) = package_header_expansions_query(db, workspace, package as u32) {
            merged.append(&expansions);
        }
    }
    Arc::new(merged)
}

/// Returns the resolved anchor table for one set of anchored diagnostics.
pub(crate) fn anchor_table_for_diagnostics(
    db: &dyn Db,
    workspace: WorkspaceInput,
    diagnostics: &[AnchoredDiagnostic],
    fallback_lengths: &BTreeMap<FileId, u32>,
) -> AnchorTable {
    let mut files = Vec::new();
    for diagnostic in diagnostics {
        diagnostic.layout_files(&mut files);
    }
    files.sort_unstable();
    files.dedup();
    current_anchor_table(db, workspace, files, fallback_lengths)
}
