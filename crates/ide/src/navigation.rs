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

/// Resolves the name at `offset` to its declaration.
///
/// A declaration the macro generated has no line of its own in a real file:
/// its target is followed back to the template call or the caller token it
/// came from, which is the line the author can change.
pub(crate) fn definition(db: &RootDatabase, file: FileId, offset: u32) -> Option<NavigationTarget> {
    resolve::resolve(db, file, offset).map(|resolved| follow_generated(db, resolved.target))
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
    resolve::resolve(db, file, offset).map(|resolved| follow_generated(db, resolved.target))
}

/// Maps a target in a generated document back to the source it came from.
///
/// The expansion's provenance names the token each generated token came from: a
/// template token points at the macro body call that wrote it, and a captured
/// token points at the caller. Following the chain stops at a real file; the
/// bound is the expansion nesting depth, so a cyclic provenance table cannot
/// loop forever.
fn follow_generated(db: &RootDatabase, mut target: NavigationTarget) -> NavigationTarget {
    const MAX_DEPTH: usize = 64;
    for _ in 0..MAX_DEPTH {
        if !target.file.is_synthetic() {
            break;
        }
        let Some(expansions) = db.expansions() else {
            break;
        };
        let Some(expansion) = expansions.for_file(target.file) else {
            break;
        };
        let Some(origin) = expansion.origin_at(target.selection_range.start) else {
            break;
        };
        let (seal_ide_db::TokenOrigin::Template(origin) | seal_ide_db::TokenOrigin::Caller(origin)) =
            origin;
        if origin.file == target.file {
            break;
        }
        target.file = origin.file;
        target.range = origin.range;
        target.selection_range = origin.range;
    }
    target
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
    if let Some(snapshot) = db.semantic_snapshot(file)
        && let Some((local, _)) = snapshot.file.local_at(offset)
        && let Some(key) = local.ty_key
    {
        let (target_file, range) = crate::hover::declaration::declaration_location(db, key)?;
        let kind = match key.kind {
            seal_ide_db::DeclKind::Item(kind) => SymbolKind::from(kind),
            seal_ide_db::DeclKind::Member(_) => SymbolKind::Other,
        };
        return Some(follow_generated(
            db,
            NavigationTarget {
                file: target_file,
                name: db.symbol_name(key.name).to_owned(),
                range,
                selection_range: range,
                kind,
            },
        ));
    }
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
    .then_some(follow_generated(db, resolved.target))
}
