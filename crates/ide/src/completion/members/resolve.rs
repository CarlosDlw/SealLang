use seal_ide_db::{
    Db, DeclKey, DefKind, Imported, ItemFacts, ModulePath, ModuleRef, Namespace, RootDatabase,
};
use seal_vfs::{FileId, TextRange};

use crate::local_scopes::LocalScopes;
use crate::scopes::{self, FileImportTarget};

use super::fallback;
use super::types::{primitive_or_intrinsic, strip_references, strip_regions};

/// A resolved receiver type and its rendered source form.
pub(crate) struct TypeInfo {
    pub(crate) key: Option<DeclKey>,
    pub(crate) display: String,
}

impl TypeInfo {
    /// Resolves a receiver type as written at `offset`.
    ///
    /// The offset lets a source fallback see the macro prelude when the
    /// receiver is inside a `@supermacro` declaration. Completion runs on an
    /// invalid buffer, so a chain such as `input.tokens().` has no checked type
    /// and has to be resolved from the written text.
    pub(crate) fn new_at(
        db: &RootDatabase,
        file: FileId,
        ty: &str,
        offset: Option<u32>,
    ) -> Option<Self> {
        let ty = ty.trim();
        if ty.is_empty() {
            return None;
        }
        Some(Self {
            key: resolve_type_key_at(db, file, ty, offset),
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
    cancel: &crate::CancellationToken,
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
        // A macro call is replaced by its expansion, so the call has no
        // expression fact of its own: the type is the one the produced node
        // received, which is what `pair!().field` needs to resolve.
        if let Some(expansion) = snapshot
            .file
            .expansions()
            .iter()
            .find(|expansion| expansion.call_range == range)
            && let Some(produced) = &expansion.produced
            && let Some(ty) = &produced.ty
        {
            return Some(TypeInfo {
                key: produced.ty_key,
                display: ty.clone(),
            });
        }
    }
    fallback::resolve(db, file, text, range, cancel)
}

/// Resolves a type name written in source to a declaration.
pub(super) fn resolve_type_key(db: &RootDatabase, file: FileId, ty: &str) -> Option<DeclKey> {
    resolve_type_key_at(db, file, ty, None)
}

pub(super) fn resolve_type_key_at(
    db: &RootDatabase,
    file: FileId,
    ty: &str,
    offset: Option<u32>,
) -> Option<DeclKey> {
    let ty = ty.trim();
    let (ty, namespace) = if let Some(name) = ty.strip_prefix("dyn ") {
        (name, Namespace::Trait)
    } else {
        (ty, Namespace::Type)
    };
    let ty = match ty.split_once('+') {
        Some((head, _)) if namespace == Namespace::Trait => head,
        _ => ty,
    };
    let ty = strip_references(ty);
    let ty = strip_regions(ty);
    let ty = strip_references(ty);
    if ty.starts_with('[') || ty.starts_with('(') {
        return None;
    }
    let path = clean_type_path(ty);
    let name = path.last()?;
    if primitive_or_intrinsic(name) {
        return None;
    }
    let key = if path.len() > 1 {
        let segments: Vec<&str> = path.iter().map(String::as_str).collect();
        super::super::paths::resolve_type_path(db, file, offset, &segments)?
    } else {
        resolve_named_at(db, file, name, namespace, offset)
            .or_else(|| resolve_named_at(db, file, name, Namespace::Type, offset))
            .or_else(|| resolve_named_at(db, file, name, Namespace::Trait, offset))
            .or_else(|| {
                let semantics = db.package_semantics(0)?;
                semantics
                    .builtin_type(name)
                    .map(|item| item.key)
                    .or_else(|| semantics.builtin_trait(name).map(|item| item.key))
            })?
    };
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

/// Splits a written type path into clean attribute-free segments.
///
/// References, regions, generic argument lists, and trait bounds are dropped
/// so `std::fmt::Spec` and `Option::<u8>` both resolve through their path.
fn clean_type_path(ty: &str) -> Vec<String> {
    let mut without_generics = String::with_capacity(ty.len());
    let mut depth = 0usize;
    for character in ty.chars() {
        match character {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => without_generics.push(character),
            _ => {}
        }
    }
    without_generics
        .split("::")
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// Resolves an item visible from `file` by name and namespace.
pub(crate) fn resolve_named_item(
    db: &RootDatabase,
    file: FileId,
    name: &str,
    namespace: Namespace,
) -> Option<DeclKey> {
    resolve_named_item_with(db, file, name, namespace, false)
}

fn resolve_named_at(
    db: &RootDatabase,
    file: FileId,
    name: &str,
    namespace: Namespace,
    offset: Option<u32>,
) -> Option<DeclKey> {
    match offset {
        Some(offset) => resolve_named_item_at(db, file, name, namespace, offset),
        None => resolve_named_item(db, file, name, namespace),
    }
}

/// Resolves an item as written at `offset`, including the macro prelude when the
/// offset belongs to a `@supermacro` declaration.
///
/// The macro prelude belongs to one declaration, so resolution needs the
/// position. It sits after the module scope and imports and before the package
/// prelude, which is the same precedence the compiler uses for the declaration.
pub(crate) fn resolve_named_item_at(
    db: &RootDatabase,
    file: FileId,
    name: &str,
    namespace: Namespace,
    offset: u32,
) -> Option<DeclKey> {
    let in_macro = crate::macros::context(db, file, offset).is_some();
    resolve_named_item_with(db, file, name, namespace, in_macro)
}

fn resolve_named_item_with(
    db: &RootDatabase,
    file: FileId,
    name: &str,
    namespace: Namespace,
    macro_visible: bool,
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
    if let Some(imports) = scopes::file_glob_imports(db, file) {
        let mut found: Option<DeclKey> = None;
        let mut ambiguous = false;
        for import in imports {
            if import.name != name {
                continue;
            }
            let candidate = match import.target {
                FileImportTarget::Item {
                    namespace: imported,
                    key,
                } if imported == namespace => Some(key),
                FileImportTarget::Variant { enum_key, variant }
                    if namespace == Namespace::Value && variant == name =>
                {
                    crate::hover::variant_key_in(db, &enum_key, name)
                }
                _ => None,
            };
            let Some(candidate) = candidate else {
                continue;
            };
            if found.is_some_and(|existing| existing != candidate) {
                ambiguous = true;
            }
            found = Some(found.unwrap_or(candidate));
        }
        if ambiguous {
            return None;
        }
        if let Some(found) = found {
            return Some(found);
        }
    }
    if macro_visible
        && let Some(prelude) = facts.macro_prelude()
        && let Some(key) = exported_name(db, prelude, symbol, name, namespace)
    {
        return Some(key);
    }
    if let Some(prelude) = project.packages.get(package)?.prelude.as_ref() {
        let prelude = ModuleRef {
            package: prelude.package,
            path: ModulePath::new(
                prelude
                    .module
                    .iter()
                    .map(|segment| db.symbols().intern(segment))
                    .collect(),
            ),
        };
        if let Some(key) = exported_name(db, &prelude, symbol, name, namespace) {
            return Some(key);
        }
    }
    let semantics = db.package_semantics(0)?;
    match namespace {
        Namespace::Trait => semantics.builtin_trait(name).map(|item| item.key),
        Namespace::Type => semantics.builtin_type(name).map(|item| item.key),
        _ => None,
    }
}

/// Looks one public alias up in a prelude's export table.
///
/// A prelude usually re-exports its names instead of declaring them, so the
/// export table is the only place a prelude alias exists.
fn exported_name(
    db: &RootDatabase,
    prelude: &ModuleRef,
    symbol: seal_symbol::Symbol,
    name: &str,
    namespace: Namespace,
) -> Option<DeclKey> {
    let facts = db.package_facts(prelude.package)?;
    for export in facts.exports(&prelude.path) {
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
    crate::facts::item_facts(db, &key)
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
