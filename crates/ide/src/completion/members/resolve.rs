use seal_ide_db::{Db, DeclKey, DefKind, Imported, ItemFacts, ModulePath, Namespace, RootDatabase};
use seal_vfs::{FileId, TextRange};

use crate::local_scopes::LocalScopes;
use crate::scopes::{self, FileImportTarget};

use super::fallback;
use super::types::{primitive_or_intrinsic, simple_type_name, strip_references};

/// A resolved receiver type and its rendered source form.
pub(crate) struct TypeInfo {
    pub(crate) key: Option<DeclKey>,
    pub(crate) display: String,
}

impl TypeInfo {
    pub(crate) fn new(db: &RootDatabase, file: FileId, ty: &str) -> Option<Self> {
        let ty = ty.trim();
        if ty.is_empty() {
            return None;
        }
        Some(Self {
            key: resolve_type_key(db, file, ty),
            display: ty.to_owned(),
        })
    }
}

/// Resolves the receiver range through semantic facts, then its written form.
///
/// Completion runs on an invalid buffer. A trailing token can leave the
/// receiver's subtree unchecked, in which case the snapshot holds no type even
/// though the receiver is well formed; the fallback resolves it from source.
pub(crate) fn receiver_info(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    range: TextRange,
) -> Option<TypeInfo> {
    if range.start >= range.end {
        return None;
    }
    if let Some(snapshot) = db.semantic_snapshot(file) {
        let expression = snapshot
            .file
            .expressions()
            .iter()
            .find(|expression| expression.range == range);
        if let Some(expression) = expression {
            if let Some(ty) = expression.ty.as_deref() {
                return Some(TypeInfo {
                    key: expression.ty_key,
                    display: ty.to_owned(),
                });
            }
        }
    }
    fallback::resolve(db, file, text, range)
}

/// Resolves a type name written in source to a declaration.
pub(super) fn resolve_type_key(db: &RootDatabase, file: FileId, ty: &str) -> Option<DeclKey> {
    let ty = ty.trim();
    if let Some(name) = ty.strip_prefix("dyn ") {
        return resolve_named_item(db, file, simple_type_name(name).as_str(), Namespace::Trait);
    }
    if ty.starts_with('[') || ty.starts_with('(') {
        return None;
    }
    let ty = strip_references(ty);
    let name = simple_type_name(ty);
    if name.is_empty() || primitive_or_intrinsic(&name) {
        return None;
    }
    let key = resolve_named_item(db, file, &name, Namespace::Type)
        .or_else(|| resolve_named_item(db, file, &name, Namespace::Trait))?;
    let mut current = key;
    for _ in 0..8 {
        let Some(item) = item_facts(db, current) else {
            return Some(current);
        };
        if item.kind != DefKind::TypeAlias {
            return Some(current);
        }
        current = item.type_target?;
    }
    Some(current)
}

/// Resolves an item visible from `file` by name and namespace.
pub(crate) fn resolve_named_item(
    db: &RootDatabase,
    file: FileId,
    name: &str,
    namespace: Namespace,
) -> Option<DeclKey> {
    if name.is_empty() {
        return None;
    }
    let project = db.project()?;
    let package = project.package_of_file(file)?;
    let facts = db.package_facts(package)?;
    let module = facts.file_module(file)?;
    let symbol = db.symbols().intern(name);
    if let Some(scope) = facts.scope(module) {
        if let Some(declaration) = scope.get(namespace, symbol) {
            return Some(DeclKey::from_item(declaration.key));
        }
    }
    if let Some(imports) = scopes::file_imports(db, file) {
        for import in imports {
            if import.name != name {
                continue;
            }
            match import.target {
                FileImportTarget::Item {
                    namespace: imported,
                    key,
                } if imported == namespace => return Some(key),
                FileImportTarget::Variant { enum_key, variant }
                    if namespace == Namespace::Value && variant == name =>
                {
                    return crate::hover::variant_key_in(db, &enum_key, name);
                }
                _ => {}
            }
        }
    }
    let prelude = project.packages.get(package)?.prelude.as_ref()?;
    let prelude_facts = db.package_facts(prelude.package)?;
    let prelude_module = ModulePath::new(
        prelude
            .module
            .iter()
            .map(|segment| db.symbols().intern(segment))
            .collect(),
    );
    // The prelude usually re-exports its names instead of declaring them, so
    // the export table is the only place a prelude alias exists.
    for export in prelude_facts.exports(&prelude_module) {
        if export.name != symbol || !export.visibility.is_public() {
            continue;
        }
        match export.target {
            Imported::Item {
                namespace: exported,
                key,
            } if exported == namespace => return Some(DeclKey::from_item(key)),
            Imported::Variant { enum_key, variant }
                if namespace == Namespace::Value && variant == symbol =>
            {
                return crate::hover::variant_key_in(db, &DeclKey::from_item(enum_key), name);
            }
            _ => {}
        }
    }
    None
}

/// Returns the package facts of one declaration.
pub(crate) fn item_facts(db: &RootDatabase, key: DeclKey) -> Option<ItemFacts> {
    let package = db.project()?.package_of_file(key.file)?;
    let semantics = db.package_semantics(package)?;
    semantics.item(&key).cloned()
}

/// Returns the declaration's facts, following type aliases to their target.
pub(super) fn resolved_item_facts(db: &RootDatabase, key: DeclKey) -> Option<ItemFacts> {
    let mut current = key;
    for _ in 0..8 {
        let item = item_facts(db, current)?;
        if item.kind != DefKind::TypeAlias {
            return Some(item);
        }
        current = item.type_target?;
    }
    item_facts(db, current)
}

/// Returns the visible bindings at `offset` in the current file.
pub(crate) fn visible_bindings(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    offset: u32,
) -> Option<Vec<crate::local_scopes::VisibleBinding>> {
    let parse = db.parse(file)?;
    let scopes = LocalScopes::collect(db, file, &parse.ast);
    Some(scopes.visible_at(db, &parse.ast, text, offset))
}
