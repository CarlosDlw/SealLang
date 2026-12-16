//! Module scopes as an editor sees them.
//!
//! The database keys a scope by [`ModulePath`](seal_hir::ModulePath) and by a
//! [`Symbol`](seal_symbol::Symbol), which are compact but not usable by a
//! client that does not hold the interner. A feature resolves both once, at the
//! boundary, and returns plain strings. The conversion is not cached: it is a
//! cheap walk of one scope, and the values it reads are already memoized.

use seal_ide_db::{Db, DeclKey, Imported, RootDatabase, Visibility};
use seal_vfs::FileId;

use crate::SymbolKind;

pub use seal_ide_db::Namespace;

/// The declarations of the module one file belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleScope {
    /// The module path inside its package, outermost first. Empty is the root.
    pub path: Vec<String>,
    /// The names the module declares, in namespace and name order.
    ///
    /// Imports, re-exports, the prelude, and names an expansion emitted are not
    /// entries here; only declarations written in the module's own files are.
    pub entries: Vec<ScopeEntry>,
}

/// One name a module declares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeEntry {
    /// The declared name.
    pub name: String,
    /// What the name introduces.
    pub kind: SymbolKind,
    /// The namespace the name occupies.
    pub namespace: Namespace,
    /// Whether the declaration is private, internal, or public.
    pub visibility: Visibility,
    /// The stable identity of the declaration, for joining it with its
    /// semantic facts.
    pub key: DeclKey,
}

/// What one import binding introduces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileImportKind {
    /// A module, usable as the first segment of a path.
    Module,
    /// One item of a module.
    Item,
    /// One enum variant, imported as a value.
    Variant,
}

/// What the local name of an import denotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileImportTarget {
    /// A module of another package or of this one.
    Module {
        /// The package that declares the module.
        package: usize,
        /// The module path inside that package.
        path: Vec<String>,
    },
    /// One item of a module.
    Item {
        /// The namespace the item occupies.
        namespace: Namespace,
        /// The stable identity of the item.
        key: DeclKey,
    },
    /// One enum variant imported as a value.
    Variant {
        /// The stable identity of the declaring enum.
        enum_key: DeclKey,
        /// The variant's declared name.
        variant: String,
    },
}

/// One resolved import binding of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileImport {
    /// The local name the binding introduces.
    pub name: String,
    /// What the binding introduces.
    pub kind: FileImportKind,
    /// What the local name denotes.
    pub target: FileImportTarget,
    /// The visibility written on the import.
    pub visibility: Visibility,
}

/// Builds the scope of the module `file` belongs to.
///
/// Returns `None` when the file is not part of the project, or the package's
/// header facts are unavailable because one of its inputs is missing.
pub(crate) fn module_scope(db: &RootDatabase, file: FileId) -> Option<ModuleScope> {
    let package = db.package_of(file)?;
    let facts = db.package_facts(package)?;
    let module = facts.file_module(file)?;
    let scope = facts.scope(module)?;
    let interner = db.symbols();
    Some(ModuleScope {
        path: module
            .segments()
            .iter()
            .map(|segment| interner.resolve(*segment).to_owned())
            .collect(),
        entries: scope
            .declarations()
            .into_iter()
            .map(|(namespace, name, declaration)| ScopeEntry {
                name: interner.resolve(name).to_owned(),
                kind: declaration.kind.into(),
                namespace,
                visibility: declaration.visibility,
                key: DeclKey::from_item(declaration.key),
            })
            .collect(),
    })
}

/// Returns the resolved imports of `file`, in name order.
///
/// Returns `None` when the file is not part of the project, the package facts
/// are unavailable, or the file has no input.
pub(crate) fn file_imports(db: &RootDatabase, file: FileId) -> Option<Vec<FileImport>> {
    let package = db.package_of(file)?;
    let facts = db.package_facts(package)?;
    let imports = facts.imports(file)?;
    Some(convert_imports(db, imports.bindings()))
}

/// Returns the names the file's glob imports contribute, in name order.
///
/// A glob binding is a candidate: explicit imports and declarations shadow it,
/// and two globs can contribute the same name. Consumers apply those
/// precedence rules; this function only translates the compiler facts.
pub(crate) fn file_glob_imports(db: &RootDatabase, file: FileId) -> Option<Vec<FileImport>> {
    let package = db.package_of(file)?;
    let facts = db.package_facts(package)?;
    let imports = facts.imports(file)?;
    Some(convert_imports(db, imports.glob_bindings()))
}

/// Converts one binding slice into editor-facing imports.
fn convert_imports(db: &RootDatabase, bindings: &[seal_ide_db::Import]) -> Vec<FileImport> {
    let interner = db.symbols();
    bindings
        .iter()
        .map(|binding| {
            let (kind, target) = match &binding.target {
                Imported::Module(module) => (
                    FileImportKind::Module,
                    FileImportTarget::Module {
                        package: module.package,
                        path: module
                            .path
                            .segments()
                            .iter()
                            .map(|segment| interner.resolve(*segment).to_owned())
                            .collect(),
                    },
                ),
                Imported::Item { namespace, key } => (
                    FileImportKind::Item,
                    FileImportTarget::Item {
                        namespace: *namespace,
                        key: DeclKey::from_item(*key),
                    },
                ),
                Imported::Variant { enum_key, variant } => (
                    FileImportKind::Variant,
                    FileImportTarget::Variant {
                        enum_key: DeclKey::from_item(*enum_key),
                        variant: interner.resolve(*variant).to_owned(),
                    },
                ),
            };
            FileImport {
                name: interner.resolve(binding.name).to_owned(),
                kind,
                target,
                visibility: binding.visibility,
            }
        })
        .collect()
}
