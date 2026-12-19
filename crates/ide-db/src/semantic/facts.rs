//! The position-free facts of a package's header phase.
//!
//! The header phase of `seal-hir` produces the module tree, the imports, the
//! signatures, and one `ModuleScope` per module. The analysis consumes that
//! value and translates it into data that survives a revision: module paths,
//! file membership, declarations keyed by [`ItemKey`], and resolved imports.
//! No span, `DefId`, `ModuleId`, or `TyId` crosses the boundary, because all of
//! them are tied to the lowering that produced them.
//!
//! Equality is the invalidation contract. If an edit changes only a body, the
//! facts compare equal and salsa backdates them, so every consumer of the module
//! scopes stays valid. If an edit changes a name, a kind, a visibility, a module
//! declaration, or an import, the facts differ and the consumers re-run.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use seal_def::{DefId, DefKind, PackageId};
use seal_hir::{ExportTarget, Hir, ImportTarget, ModulePath, Namespace};
use seal_index::Idx;
use seal_symbol::{Interner, Symbol};
use seal_vfs::FileId;

use super::{Declaration, ItemKey, MacroFacts, ModuleScope};

/// The module each file belongs to and the declarations of every module of
/// one package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderFacts {
    modules: Vec<ModuleFacts>,
    file_modules: BTreeMap<FileId, ModulePath>,
    scopes: BTreeMap<ModulePath, ModuleScope>,
    items: BTreeMap<ItemKey, Declaration>,
    imports: BTreeMap<FileId, FileImports>,
    reexports: BTreeMap<ModulePath, Vec<Export>>,
    macro_prelude: Option<ModuleRef>,
    supermacros: BTreeMap<ItemKey, Arc<MacroFacts>>,
    complete: bool,
}

/// One module of the package tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleFacts {
    /// The absolute path of the module inside its package.
    pub path: ModulePath,
    /// Whether the module is part of the package's public API.
    pub exposed: bool,
    /// The files that contribute items to the module, sorted by file id.
    pub files: Vec<FileId>,
}

/// A module named across package boundaries.
///
/// Module paths are package-relative, so an import of a dependency's module
/// needs both values to name one module.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ModuleRef {
    /// The index of the package that declares the module.
    pub package: usize,
    /// The path inside that package.
    pub path: ModulePath,
}

/// What one import brings into a file's scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Imported {
    /// A module, usable as the first segment of a path.
    Module(ModuleRef),
    /// One item of a module.
    Item {
        /// The namespace the name occupies.
        namespace: Namespace,
        /// The stable identity of the item.
        key: ItemKey,
    },
    /// One enum variant, imported as a value.
    Variant {
        /// The stable identity of the enum.
        enum_key: ItemKey,
        /// The variant's declared name.
        variant: Symbol,
    },
}

/// One resolved import binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// The local name the binding introduces.
    pub name: Symbol,
    /// What the name denotes.
    pub target: Imported,
    /// The visibility written on the import.
    pub visibility: seal_def::Visibility,
}

/// One name a module exports.
///
/// An export is either a declaration of the module or a visible `use` binding
/// of one of its files. Re-exports carry the visibility written on the import,
/// so a consumer can keep only the names that are visible at its own layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    /// The exported name.
    pub name: Symbol,
    /// What the name denotes.
    pub target: Imported,
    /// The visibility the export was declared with.
    pub visibility: seal_def::Visibility,
}

/// The imports of one file, in name order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileImports {
    bindings: Vec<Import>,
    globs: Vec<Import>,
}

impl FileImports {
    /// Returns every binding in name order.
    pub fn bindings(&self) -> &[Import] {
        &self.bindings
    }

    /// Returns every name a glob import of this file contributes.
    ///
    /// A glob binding is a candidate, not a declaration: an explicit import or
    /// module declaration with the same name shadows it, and two globs can
    /// contribute the same name. Consumers that complete or resolve names use
    /// the normal precedence rules instead of treating the list as one map.
    pub fn glob_bindings(&self) -> &[Import] {
        &self.globs
    }

    /// Returns the binding for `name`, when the file imports it.
    pub fn get(&self, name: Symbol) -> Option<&Import> {
        self.bindings
            .binary_search_by_key(&name, |binding| binding.name)
            .ok()
            .map(|index| &self.bindings[index])
    }

    /// Returns the number of bindings.
    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    /// Returns whether the file imports nothing.
    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }
}

impl HeaderFacts {
    /// Creates facts with no modules, used when a package cannot be lowered.
    pub(crate) fn empty(complete: bool) -> Self {
        Self {
            modules: Vec::new(),
            file_modules: BTreeMap::new(),
            scopes: BTreeMap::new(),
            items: BTreeMap::new(),
            imports: BTreeMap::new(),
            reexports: BTreeMap::new(),
            macro_prelude: None,
            supermacros: BTreeMap::new(),
            complete,
        }
    }

    /// Returns whether every file the project names had an input.
    ///
    /// A partial package is not lowered: the facts of a package that is missing
    /// a file would describe a program the project never named. The database
    /// method returns `None` instead of these facts.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// Returns every module, in path order.
    pub fn modules(&self) -> &[ModuleFacts] {
        &self.modules
    }

    /// Returns the module `file` contributes to, when the file is part of the
    /// package.
    pub fn file_module(&self, file: FileId) -> Option<&ModulePath> {
        self.file_modules.get(&file)
    }

    /// Returns the imports of `file`, when it has an input and belongs to the
    /// package.
    pub fn imports(&self, file: FileId) -> Option<&FileImports> {
        self.imports.get(&file)
    }

    /// Returns the declarations of `module`, when it declares anything.
    ///
    /// A module with no declarations has no entry, so "no scope" and "empty
    /// scope" stay distinguishable.
    pub fn scope(&self, module: &ModulePath) -> Option<&ModuleScope> {
        self.scopes.get(module)
    }

    /// Returns the declaration an item key names, when the package declares
    /// it. The kind and visibility travel with the key, so a consumer can
    /// describe an imported item without lowering the package's bodies.
    pub fn declaration(&self, key: ItemKey) -> Option<&Declaration> {
        self.items.get(&key)
    }

    /// Returns the authoring contract of a `@supermacro` declaration.
    ///
    /// The contract is part of the header phase, so an editor can offer a
    /// supermacro with its bang without lowering the package's bodies.
    pub fn macro_facts(&self, key: ItemKey) -> Option<&MacroFacts> {
        self.supermacros.get(&key).map(|facts| facts.as_ref())
    }

    /// Returns every module that declares at least one name, in path order.
    pub fn scopes(&self) -> impl Iterator<Item = (&ModulePath, &ModuleScope)> + '_ {
        self.scopes.iter()
    }

    /// Returns the names `module` exports: its declarations and the visible
    /// `use` bindings of its files.
    ///
    /// This is the module API a path completes from. `scope` alone misses
    /// `public use Option::{Some, None}` and every re-exported item, so the two
    /// sources are merged here (D-C8). Declarations come first, then re-exports
    /// in file and name order.
    ///
    /// A private `use` is not part of the answer. The compiler resolves
    /// `module::Name` through the export table, which holds the declaration
    /// itself plus the `public` and `internal` re-exports; a private binding
    /// only names the item inside the file that wrote it. Listing one here
    /// offered a path the compiler rejects, with the imported item's own
    /// visibility standing in for the import's.
    pub fn exports(&self, module: &ModulePath) -> Vec<Export> {
        let mut exports = Vec::new();
        if let Some(scope) = self.scope(module) {
            for (namespace, name, declaration) in scope.declarations() {
                exports.push(Export {
                    name,
                    target: Imported::Item {
                        namespace,
                        key: declaration.key,
                    },
                    visibility: declaration.visibility,
                });
            }
        }
        if let Some(reexports) = self.reexports.get(module) {
            exports.extend(reexports.iter().cloned());
        }
        exports
    }

    /// Returns the module a `@supermacro` declaration sees unqualified.
    ///
    /// The module lives in the standard library and is found by the lowering,
    /// so its package and path are stable facts. An ordinary body never reads
    /// this fact: the macro-declaration context decides where the names are
    /// offered.
    pub fn macro_prelude(&self) -> Option<&ModuleRef> {
        self.macro_prelude.as_ref()
    }

    /// Returns the modules declared directly below `module`, in path order.
    pub fn children<'a>(
        &'a self,
        module: &'a ModulePath,
    ) -> impl Iterator<Item = &'a ModuleFacts> + 'a {
        self.modules
            .iter()
            .filter(move |facts| facts.path.parent().as_ref() == Some(module))
    }
}

/// The span file ids of one package plan and the file each one denotes.
///
/// The analysis uses the VFS id as the span id (D-G2.1), so this is a lookup
/// from the numeric id to the VFS handle. Every span a lowering produces names
/// one of these files; a span that does not is a compiler bug, and the release
/// path keeps answering with the primary file rather than panicking.
#[derive(Clone, Debug)]
pub(crate) struct SpanFiles {
    by_span: BTreeMap<usize, FileId>,
    primary: FileId,
}

impl SpanFiles {
    pub(crate) fn new(
        files: impl IntoIterator<Item = (seal_span::FileId, FileId)>,
        primary: FileId,
    ) -> Self {
        let by_span = files
            .into_iter()
            .map(|(span, file)| (span.as_usize(), file))
            .collect();
        Self { by_span, primary }
    }

    /// Returns the file a diagnostic without a location belongs to.
    pub(crate) fn primary(&self) -> FileId {
        self.primary
    }

    /// Adds a generated file: the span-space id a lowering used for it and the
    /// editor id the analysis publishes it under.
    ///
    /// The lowering registers the project's files first, so a span-space id
    /// outside the project is a generated document; without this mapping a
    /// translated diagnostic on generated code would fall back to the primary
    /// file and point at the wrong text.
    pub(crate) fn insert_synthetic(&mut self, span: seal_span::FileId, file: FileId) {
        self.by_span.insert(span.as_usize(), file);
    }

    /// Returns whether `span` names a file the lowering knows.
    pub(crate) fn contains(&self, span: seal_span::FileId) -> bool {
        self.by_span.contains_key(&span.as_usize())
    }

    /// Returns the VFS file a span names, when the mapping contains it.
    pub(crate) fn try_get(&self, span: seal_span::FileId) -> Option<FileId> {
        self.by_span.get(&span.as_usize()).copied()
    }

    /// Returns the VFS file a span names.
    pub(crate) fn get(&self, span: seal_span::FileId) -> FileId {
        match self.by_span.get(&span.as_usize()) {
            Some(file) => *file,
            None => {
                debug_assert!(
                    false,
                    "a lowering produced a span in file {span:?}, which the plan does not name"
                );
                self.primary
            }
        }
    }
}

/// Translates a lowered tree into position-free header facts for one package.
///
/// The plan may carry dependency packages, and two packages can declare the
/// same module path (both have a root). The facts are therefore scoped to
/// `package`: only its modules, files, and scopes enter the value, so a path
/// names exactly one module. An import may still name a dependency's item; its
/// target is a key, which carries the file and is unique across the plan.
pub(crate) fn build(
    hir: &Hir,
    files: &SpanFiles,
    expansions: &super::ExpansionFiles,
    symbols: &Interner,
    package: usize,
    complete: bool,
) -> HeaderFacts {
    let owner = PackageId::from_usize(package);
    let keys = collect_keys(hir, files);

    let mut file_modules = BTreeMap::new();
    let mut module_files: HashMap<ModulePath, Vec<FileId>> = HashMap::new();
    for span_file in hir.source_files() {
        let Some(module) = hir.module_of_file(span_file) else {
            continue;
        };
        if hir.module(module).package != owner {
            continue;
        }
        let path = hir.module(module).path.clone();
        let file = files.get(span_file);
        module_files.entry(path.clone()).or_default().push(file);
        file_modules.insert(file, path);
    }
    // A generated document contributes to the module whose call produced it, so
    // a name inside generated code resolves in the same scope the call did.
    for expansion in expansions.files() {
        if expansion.package != package {
            continue;
        }
        module_files
            .entry(expansion.module.clone())
            .or_default()
            .push(expansion.file);
        file_modules.insert(expansion.file, expansion.module.clone());
    }

    let mut modules: Vec<ModuleFacts> = hir
        .modules()
        .iter()
        .filter(|module| module.package == owner)
        .map(|module| {
            let mut files = module_files.get(&module.path).cloned().unwrap_or_default();
            files.sort();
            ModuleFacts {
                path: module.path.clone(),
                exposed: module.exposed,
                files,
            }
        })
        .collect();
    modules.sort_by(|left, right| left.path.cmp(&right.path));

    let TranslatedScopes {
        scopes,
        items,
        supermacros,
    } = translate_scopes(hir, owner, &keys, symbols);
    let imports = collect_imports(hir, owner, files, &keys);
    let reexports = collect_reexports(hir, owner, &keys);
    let macro_prelude = hir.macro_prelude().map(|module| {
        let data = hir.module(module);
        ModuleRef {
            package: data.package.as_usize(),
            path: data.path.clone(),
        }
    });
    HeaderFacts {
        modules,
        file_modules,
        scopes,
        items,
        imports,
        reexports,
        macro_prelude,
        supermacros,
        complete,
    }
}

/// Assigns one `ItemKey` to every declaration that appears in a module scope.
///
/// Keys are assigned in definition order, which is the order the compiler
/// created the declarations. The ordinal counts same-named declarations of one
/// kind in one file, so an unrelated insertion moves no key. Keys are collected
/// for every package: an import of a dependency's item still needs one.
pub(crate) fn collect_keys(hir: &Hir, files: &SpanFiles) -> HashMap<DefId, ItemKey> {
    let mut declared = HashSet::new();
    for (_, scope) in hir.module_scopes() {
        for namespace in NAMESPACES {
            for (_, def) in scope.names(namespace) {
                declared.insert(def);
            }
        }
    }

    let mut ordinals: HashMap<(FileId, DefKind, Symbol), u32> = HashMap::new();
    let mut keys = HashMap::new();
    for (def, data) in hir.definitions().iter_enumerated() {
        if !declared.contains(&def) {
            continue;
        }
        let file = files.get(data.span.file());
        let ordinal = ordinals.entry((file, data.kind, data.name)).or_insert(0);
        keys.insert(
            def,
            ItemKey {
                file,
                kind: data.kind,
                name: data.name,
                ordinal: *ordinal,
            },
        );
        *ordinal += 1;
    }
    keys
}

/// Translates every module scope of `owner`, keyed by module path.
/// The module scopes of one package, with the declarations they name.
struct TranslatedScopes {
    scopes: BTreeMap<ModulePath, ModuleScope>,
    items: BTreeMap<ItemKey, Declaration>,
    supermacros: BTreeMap<ItemKey, Arc<MacroFacts>>,
}

fn translate_scopes(
    hir: &Hir,
    owner: PackageId,
    keys: &HashMap<DefId, ItemKey>,
    symbols: &Interner,
) -> TranslatedScopes {
    let mut scopes = BTreeMap::new();
    let mut items = BTreeMap::new();
    let mut supermacros = BTreeMap::new();
    for (module, scope) in hir.module_scopes() {
        if hir.module(module).package != owner {
            continue;
        }
        let mut translated = ModuleScope::default();
        for namespace in NAMESPACES {
            for (name, def) in scope.names(namespace) {
                let data = hir.definitions().get(def);
                debug_assert_eq!(data.name, name, "a scope entry names its definition");
                let Some(&key) = keys.get(&def) else {
                    debug_assert!(false, "every scope entry receives a key");
                    continue;
                };
                let declaration = Declaration {
                    key,
                    kind: data.kind,
                    visibility: data.visibility,
                    macro_kind: hir.macro_def(def).map(|definition| definition.kind),
                };
                translated.insert(namespace, name, declaration);
                items.insert(key, declaration);
                if let Some(facts) = super::snapshot::macro_facts(hir, def, symbols) {
                    supermacros.insert(key, Arc::new(facts));
                }
            }
        }
        scopes.insert(hir.module(module).path.clone(), translated);
    }
    TranslatedScopes {
        scopes,
        items,
        supermacros,
    }
}

/// Translates the imports of the owner's files.
fn collect_imports(
    hir: &Hir,
    owner: PackageId,
    files: &SpanFiles,
    keys: &HashMap<DefId, ItemKey>,
) -> BTreeMap<FileId, FileImports> {
    let mut imports = BTreeMap::new();
    for span_file in hir.source_files() {
        let Some(module) = hir.module_of_file(span_file) else {
            continue;
        };
        if hir.module(module).package != owner {
            continue;
        }
        let Some(table) = hir.imports(span_file) else {
            continue;
        };
        let mut bindings = Vec::new();
        for (name, binding) in table.iter() {
            let Some(target) = translate_import_target(hir, keys, binding.target) else {
                continue;
            };
            bindings.push(Import {
                name,
                target,
                visibility: binding.visibility,
            });
        }
        bindings.sort_by_key(|binding| binding.name);
        let mut globs = Vec::new();
        for (name, target) in table.glob_targets() {
            let Some(target) = translate_import_target(hir, keys, target) else {
                continue;
            };
            globs.push(Import {
                name,
                target,
                visibility: seal_def::Visibility::Private,
            });
        }
        globs.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| import_kind_rank(&left.target).cmp(&import_kind_rank(&right.target)))
        });
        imports.insert(files.get(span_file), FileImports { bindings, globs });
    }
    imports
}

/// Translates one resolved HIR import target into a stable header key.
fn translate_import_target(
    hir: &Hir,
    keys: &HashMap<DefId, ItemKey>,
    target: ImportTarget,
) -> Option<Imported> {
    Some(match target {
        ImportTarget::Module { module } => {
            let module = &hir.modules()[module];
            Imported::Module(ModuleRef {
                package: module.package.index() as usize,
                path: module.path.clone(),
            })
        }
        ImportTarget::Item {
            module,
            name: target,
            namespace,
        } => {
            let Some(key) = item_key(hir, keys, module, namespace, target) else {
                debug_assert!(false, "a resolved import names a declared item");
                return None;
            };
            Imported::Item { namespace, key }
        }
        ImportTarget::Variant {
            module,
            enum_name,
            variant_name,
        } => {
            let Some(enum_key) = item_key(hir, keys, module, Namespace::Type, enum_name) else {
                debug_assert!(false, "a resolved variant import names an enum");
                return None;
            };
            Imported::Variant {
                enum_key,
                variant: variant_name,
            }
        }
    })
}

/// Orders namespace candidates under one glob name deterministically.
fn import_kind_rank(target: &Imported) -> u8 {
    match target {
        Imported::Module(_) => 0,
        Imported::Item {
            namespace: Namespace::Value,
            ..
        } => 1,
        Imported::Item {
            namespace: Namespace::Type,
            ..
        } => 2,
        Imported::Item {
            namespace: Namespace::Trait,
            ..
        } => 3,
        Imported::Item {
            namespace: Namespace::Macro,
            ..
        } => 4,
        Imported::Variant { .. } => 5,
    }
}

/// Translates the re-exports of the owner's modules.
///
/// A `public use` or `internal use` binding is not an import of the declaring
/// file: the compiler records it in the module's export table, so it reaches
/// this value from there rather than from [`collect_imports`].
fn collect_reexports(
    hir: &Hir,
    owner: PackageId,
    keys: &HashMap<DefId, ItemKey>,
) -> BTreeMap<ModulePath, Vec<Export>> {
    let mut reexports: BTreeMap<ModulePath, Vec<Export>> = BTreeMap::new();
    for (module_id, module) in hir.modules().iter_enumerated() {
        if module.package != owner {
            continue;
        }
        let mut reexports_of_module: Vec<_> = hir
            .module_exports()
            .filter(|(parent, _, _)| *parent == module_id)
            .map(|(_, name, binding)| (name, binding))
            .collect();
        reexports_of_module.sort_by_key(|(name, _)| *name);
        for (name, binding) in reexports_of_module {
            let target = match binding.target {
                ExportTarget::Module {
                    module: target_module,
                } => {
                    let target = &hir.modules()[target_module];
                    Imported::Module(ModuleRef {
                        package: target.package.index() as usize,
                        path: target.path.clone(),
                    })
                }
                ExportTarget::Item {
                    module,
                    name: target,
                    namespace,
                } => {
                    let Some(key) = item_key(hir, keys, module, namespace, target) else {
                        debug_assert!(false, "a resolved re-export names a declared item");
                        continue;
                    };
                    Imported::Item { namespace, key }
                }
                ExportTarget::Variant {
                    module,
                    enum_name,
                    variant_name,
                } => {
                    let Some(enum_key) = item_key(hir, keys, module, Namespace::Type, enum_name)
                    else {
                        debug_assert!(false, "a resolved variant re-export names an enum");
                        continue;
                    };
                    Imported::Variant {
                        enum_key,
                        variant: variant_name,
                    }
                }
            };
            reexports
                .entry(module.path.clone())
                .or_default()
                .push(Export {
                    name,
                    target,
                    visibility: binding.visibility,
                });
        }
    }
    reexports
}

/// Returns the key of `name` declared in `module` under `namespace`.
fn item_key(
    hir: &Hir,
    keys: &HashMap<DefId, ItemKey>,
    module: seal_def::ModuleId,
    namespace: Namespace,
    name: Symbol,
) -> Option<ItemKey> {
    let def = hir.module_scope(module)?.get(namespace, name)?;
    keys.get(&def).copied()
}

/// The namespaces, in the order a scope iterates them.
const NAMESPACES: [Namespace; 4] = [
    Namespace::Value,
    Namespace::Type,
    Namespace::Trait,
    Namespace::Macro,
];
