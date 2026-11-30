use seal_ide_db::{
    Db, DeclKey, DefKind, ItemFacts, MemberKind, ModulePath, Namespace, RootDatabase,
};
use seal_vfs::{FileId, TextRange};

use crate::local_scopes::LocalScopes;
use crate::scopes::{self, FileImportTarget};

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

/// Resolves the receiver range through semantic facts, then declared types.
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
            .find(|expression| expression.range == range)
            .or_else(|| snapshot.file.expression_at(range.end - 1));
        if let Some(expression) = expression {
            if let Some(ty) = expression.ty.as_deref() {
                return Some(TypeInfo {
                    key: expression.ty_key,
                    display: ty.to_owned(),
                });
            }
        }
    }
    let raw = text.get(range.start as usize..range.end as usize)?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(info) = call_return_info(db, file, raw) {
        return Some(info);
    }
    let name = raw;
    if name.chars().all(seal_unicode::is_ident_continue) {
        let parse = db.parse(file)?;
        let scopes = LocalScopes::collect(db, file, &parse.ast);
        if let Some(binding) = scopes
            .visible_at(db, &parse.ast, text, range.start)
            .into_iter()
            .find(|binding| binding.name == name)
        {
            if let Some(ty) = binding.declared_type {
                return TypeInfo::new(db, file, &ty);
            }
        }
    }
    TypeInfo::new(db, file, raw)
}

/// Resolves the return type of an associated call written before an incomplete
/// field access, where type checking has no concrete type for the expression.
fn call_return_info(db: &RootDatabase, file: FileId, raw: &str) -> Option<TypeInfo> {
    if !raw.ends_with(')') {
        return None;
    }
    let mut depth = 0usize;
    let mut open = None;
    for (index, character) in raw.char_indices().rev() {
        match character {
            ')' => depth += 1,
            '(' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    open = Some(index);
                    break;
                }
            }
            _ => {}
        }
    }
    let callee = raw.get(..open?)?.trim();
    if let Some((owner, function)) = callee.rsplit_once("::") {
        let key = resolve_named_item(db, file, owner.trim(), Namespace::Type)?;
        let item = item_facts(db, key)?;
        let member = item.members.iter().find(|member| {
            member.name == function.trim()
                && !member.has_receiver
                && matches!(
                    member.kind,
                    MemberKind::ImplMethod | MemberKind::TraitMethod
                )
        })?;
        return TypeInfo::new(db, file, member.return_ty.as_deref()?);
    }
    let (owner, function) = callee.rsplit_once('.')?;
    let owner = owner.trim();
    let key = db
        .semantic_snapshot(file)
        .and_then(|snapshot| {
            snapshot
                .file
                .locals()
                .iter()
                .find(|local| local.name == owner)
                .and_then(|local| local.ty_key)
        })
        .or_else(|| resolve_named_item(db, file, owner, Namespace::Type))?;
    let item = item_facts(db, key)?;
    let member = item.members.iter().find(|member| {
        member.name == function.trim()
            && member.has_receiver
            && matches!(
                member.kind,
                MemberKind::ImplMethod | MemberKind::TraitMethod
            )
    })?;
    TypeInfo::new(db, file, member.return_ty.as_deref()?)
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
pub(super) fn resolve_named_item(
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
            if let FileImportTarget::Item {
                namespace: imported,
                key,
            } = import.target
            {
                if imported == namespace {
                    return Some(key);
                }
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
    let scope = prelude_facts.scope(&prelude_module)?;
    let declaration = scope.get(namespace, symbol)?;
    declaration
        .visibility
        .is_public()
        .then(|| DeclKey::from_item(declaration.key))
}

/// Returns the package facts of one declaration.
pub(crate) fn item_facts(db: &RootDatabase, key: DeclKey) -> Option<ItemFacts> {
    let package = db.project()?.package_of_file(key.file)?;
    let semantics = db.package_semantics(package)?;
    semantics.item(&key).cloned()
}
