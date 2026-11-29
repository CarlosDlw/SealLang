//! Header-level navigation: definition, declaration, type definition, hover.
//!
//! A request resolves one name at one offset. The header phase binds three
//! kinds of name: a declaration's own name, the name an import introduces, and
//! a module declaration. Bodies and expressions are not part of this graph;
//! resolving a use inside a body belongs to inference (G3), so this module
//! answers nothing there instead of guessing.
//!
//! The lookup itself lives in [`crate::resolve`], because semantic tokens
//! classify the same names and the two features must never disagree. This
//! module only turns a resolved name into the value each request returns.

use seal_ide_db::RootDatabase;
use seal_vfs::{FileId, TextRange};

use crate::SymbolKind;
use crate::resolve::{self, ResolvedDetail};

/// Where a name is declared, in editor terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigationTarget {
    /// The file that declares the name.
    pub file: FileId,
    /// The declared name, as written in its package.
    pub name: String,
    /// The range of the whole declaration.
    pub range: TextRange,
    /// The range of the declared name.
    pub selection_range: TextRange,
    /// What the declaration introduces.
    pub kind: SymbolKind,
}

/// The information a hover request shows for a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    /// The markdown shown to the user.
    pub contents: String,
    /// The range of the name the hover describes.
    pub range: TextRange,
}

/// Resolves the name at `offset` to its declaration.
pub(crate) fn definition(db: &RootDatabase, file: FileId, offset: u32) -> Option<NavigationTarget> {
    resolve::resolve(db, file, offset).map(|resolved| resolved.target)
}

/// Resolves the name at `offset` to the item that declares it.
///
/// A declaration and a definition coincide in the header phase: the trait and
/// implementation distinctions that would separate them are not resolved yet,
/// so the two features answer the same target and the protocol advertises both.
pub(crate) fn declaration(
    db: &RootDatabase,
    file: FileId,
    offset: u32,
) -> Option<NavigationTarget> {
    resolve::resolve(db, file, offset).map(|resolved| resolved.target)
}

/// Resolves the name at `offset` to the declaration of its type.
///
/// Only names that denote a type answer: a struct, union, enum, or type alias.
/// A value or function name needs inference to name its type, which the header
/// phase does not have.
pub(crate) fn type_definition(
    db: &RootDatabase,
    file: FileId,
    offset: u32,
) -> Option<NavigationTarget> {
    let resolved = resolve::resolve(db, file, offset)?;
    let ResolvedDetail::Item { def, .. } = resolved.detail else {
        return None;
    };
    matches!(
        def,
        seal_ide_db::DefKind::Struct
            | seal_ide_db::DefKind::Union
            | seal_ide_db::DefKind::Enum
            | seal_ide_db::DefKind::TypeAlias
            | seal_ide_db::DefKind::OpaqueType
    )
    .then_some(resolved.target)
}

/// Renders the hover of the name at `offset`.
pub(crate) fn hover(db: &RootDatabase, file: FileId, offset: u32) -> Option<Hover> {
    let resolved = resolve::resolve(db, file, offset)?;
    let mut contents = match &resolved.detail {
        ResolvedDetail::Item { def, visibility } => format!(
            "{} {} {}",
            visibility.as_str(),
            def.description(),
            resolved.target.name
        ),
        ResolvedDetail::Module => format!("module {}", resolved.target.name),
        ResolvedDetail::Variant { of } => {
            format!("enum variant {}::{}", of, resolved.target.name)
        }
    };
    if let Some(docs) = &resolved.docs {
        contents.push_str("\n\n");
        contents.push_str(docs);
    }
    Some(Hover {
        contents,
        range: resolved.selection,
    })
}
