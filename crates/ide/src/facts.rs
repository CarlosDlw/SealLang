//! Item facts of any package.
//!
//! A name in one file may resolve to a declaration of a dependency package: the
//! standard library publishes its macros through the prelude, so a call in the
//! workspace names a declaration whose facts live in the standard library's
//! package. Consumers ask for the facts of the package that declares the key,
//! never of the file's own package.

use seal_ide_db::{DeclKey, ItemFacts, MacroFacts, RootDatabase};

/// Returns the facts of the declaration `key` names.
pub(crate) fn item_facts(db: &RootDatabase, key: &DeclKey) -> Option<ItemFacts> {
    let package = db.project()?.package_of_file(key.file)?;
    db.package_semantics(package)?.item(key).cloned()
}

/// Returns the macro contract of the declaration `key` names, when it is one.
pub(crate) fn macro_facts(db: &RootDatabase, key: &DeclKey) -> Option<MacroFacts> {
    item_facts(db, key)?.macro_facts
}
