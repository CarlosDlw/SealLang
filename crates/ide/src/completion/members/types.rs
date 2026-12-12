use seal_ast::{GenericParams, ItemKind, PrimitiveType, WhereClause};
use seal_ide_db::{DeclKey, MemberFacts, RootDatabase, Visibility};
use seal_vfs::FileId;

/// Strips shared and exclusive reference spellings.
pub(super) fn strip_references(mut ty: &str) -> &str {
    loop {
        if let Some(rest) = ty.strip_prefix("*mut ") {
            ty = rest.trim();
        } else if let Some(rest) = ty.strip_prefix("*raw mut ") {
            ty = rest.trim();
        } else if let Some(rest) = ty.strip_prefix("*raw ") {
            ty = rest.trim();
        } else if let Some(rest) = ty.strip_prefix('*') {
            ty = rest.trim();
        } else if let Some(rest) = ty.strip_prefix("&mut ") {
            ty = rest.trim();
        } else if let Some(rest) = ty.strip_prefix('&') {
            ty = rest.trim();
        } else {
            return ty;
        }
    }
}

/// Strips leading region names, such as the `'a` of `*'a dyn Fetch + 'a`.
pub(super) fn strip_regions(mut ty: &str) -> &str {
    ty = ty.trim();
    while let Some(rest) = ty.strip_prefix('\'') {
        let name = rest
            .find(|character: char| !(character == '_' || character.is_alphanumeric()))
            .unwrap_or(rest.len());
        ty = rest[name..].trim();
    }
    ty
}

/// Returns the final identifier of a type path.
pub(super) fn simple_type_name(ty: &str) -> String {
    // The arguments are dropped first, which leaves the separator of a
    // turbofish behind (`Pair::<i32>` becomes `Pair::`), so the trailing
    // separator is trimmed before the last segment is read.
    let ty = ty.split('<').next().unwrap_or(ty).trim();
    let ty = ty.strip_suffix("::").unwrap_or(ty).trim();
    ty.rsplit("::").next().unwrap_or(ty).trim().to_owned()
}

pub(super) fn is_integer(ty: &str) -> bool {
    matches!(
        ty,
        "i8" | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
    )
}

pub(crate) fn primitive_or_intrinsic(name: &str) -> bool {
    is_integer(name)
        || matches!(name, "bool" | "char" | "str" | "f32" | "f64")
        || PrimitiveType::ALL
            .iter()
            .any(|primitive| primitive.as_str() == name)
}

/// Returns whether the current file may name `member`.
pub(crate) fn member_visible(db: &RootDatabase, file: FileId, member: &MemberFacts) -> bool {
    match member.effective_visibility {
        Visibility::Public => true,
        Visibility::Internal => same_package(db, file, member.key),
        Visibility::Private => same_module(db, file, member.key),
    }
}

fn same_package(db: &RootDatabase, file: FileId, key: DeclKey) -> bool {
    let Some(project) = db.project() else {
        return true;
    };
    project.package_of_file(key.file) == project.package_of_file(file)
}

fn same_module(db: &RootDatabase, file: FileId, key: DeclKey) -> bool {
    let Some(project) = db.project() else {
        return true;
    };
    let Some(package) = project.package_of_file(key.file) else {
        return true;
    };
    if Some(package) != project.package_of_file(file) {
        return false;
    }
    let Some(facts) = db.package_facts(package) else {
        return true;
    };
    let Some(current) = facts.file_module(file) else {
        return true;
    };
    let Some(owner) = facts.file_module(key.file) else {
        return true;
    };
    current.starts_with(owner)
}

/// Returns the `where` clause a declaration kind carries, when it has one.
pub(super) fn item_where_clause(kind: &ItemKind) -> Option<&WhereClause> {
    Some(match kind {
        ItemKind::Func(function) => &function.where_clause,
        ItemKind::Struct(declaration) => &declaration.where_clause,
        ItemKind::Union(declaration) => &declaration.where_clause,
        ItemKind::Enum(declaration) => &declaration.where_clause,
        ItemKind::Impl(declaration) => &declaration.where_clause,
        ItemKind::Trait(declaration) => &declaration.where_clause,
        ItemKind::TraitMethod(declaration) => &declaration.where_clause,
        ItemKind::TypeAlias(declaration) => &declaration.where_clause,
        _ => return None,
    })
}

pub(super) fn item_generics(kind: &ItemKind) -> Option<&GenericParams> {
    Some(match kind {
        ItemKind::Func(function) => &function.generics,
        ItemKind::Struct(declaration) => &declaration.generics,
        ItemKind::Union(declaration) => &declaration.generics,
        ItemKind::Enum(declaration) => &declaration.generics,
        ItemKind::Impl(declaration) => &declaration.generics,
        ItemKind::Trait(declaration) => &declaration.generics,
        ItemKind::TraitMethod(declaration) => &declaration.generics,
        ItemKind::TypeAlias(declaration) => &declaration.generics,
        ItemKind::AssocTypeDecl(declaration) => &declaration.generics,
        _ => return None,
    })
}
