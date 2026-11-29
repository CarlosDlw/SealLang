//! Module scopes as an editor sees them.
//!
//! The database keys a scope by [`ModulePath`](seal_hir::ModulePath) and by a
//! [`Symbol`](seal_symbol::Symbol), which are compact but not usable by a
//! client that does not hold the interner. A feature resolves both once, at the
//! boundary, and returns plain strings. The conversion is not cached: it is a
//! cheap walk of one scope, and the values it reads are already memoized.

use seal_ide_db::{Db, RootDatabase, Visibility};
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
}

/// Builds the scope of the module `file` belongs to.
///
/// Returns `None` when the file is not part of the project, or the package's
/// header facts are unavailable because one of its inputs is missing.
pub(crate) fn module_scope(db: &RootDatabase, file: FileId) -> Option<ModuleScope> {
    let project = db.project()?;
    let package = project.package_of_file(file)?;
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
            })
            .collect(),
    })
}
