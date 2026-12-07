//! Macro-declaration context for the editor.
//!
//! A `@supermacro` declaration is one function whose signature and body see the
//! authoring prelude. The editor needs the same boundary: a name in the
//! signature or body is a macro name, while a name in an ordinary function is
//! not. This module maps an offset to that context once, so completion, hover,
//! navigation, and signature help cannot disagree about where the prelude is
//! visible.

use seal_ast::ItemKind;
use seal_ide_db::RootDatabase;
use seal_span::BytePos;
use seal_vfs::FileId;

/// Which part of a macro declaration contains an offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MacroRegion {
    /// The parameter list, return type, or where clause.
    Signature,
    /// The function body.
    Body,
}

/// One offset inside a macro declaration.
pub(crate) struct MacroContext {
    /// The part of the declaration the offset belongs to.
    pub(crate) region: MacroRegion,
}

/// Returns the macro declaration containing `offset`, when there is one.
///
/// An attribute's own range is excluded: `@supermacro` there is the declaration
/// marker, not a name in the authoring scope. A declaration whose contract was
/// rejected still has a form and an optional API, and the editor keeps offering
/// the prelude so the author can fix the rest of the declaration.
pub(crate) fn context(db: &RootDatabase, file: FileId, offset: u32) -> Option<MacroContext> {
    let parse = db.parse(file)?;
    let ast = &parse.ast;
    for item in ast.program().items() {
        let item = ast.item(*item);
        let ItemKind::Func(decl) = &item.kind else {
            continue;
        };
        if !item.span.contains(BytePos::from_u32(offset)) {
            continue;
        }
        let is_supermacro = item
            .attributes
            .iter()
            .any(|attribute| db.symbol_name(attribute.name) == "supermacro");
        if !is_supermacro {
            continue;
        }
        if item
            .attributes
            .iter()
            .any(|attribute| attribute.span.contains(BytePos::from_u32(offset)))
        {
            return None;
        }
        let region = match decl.body {
            Some(body) if ast.block(body).span.contains(BytePos::from_u32(offset)) => {
                MacroRegion::Body
            }
            _ => MacroRegion::Signature,
        };
        return Some(MacroContext { region });
    }
    None
}
