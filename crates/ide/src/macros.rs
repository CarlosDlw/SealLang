//! Macro-declaration context for the editor.
//!
//! A `@supermacro` declaration is one function whose signature and body see the
//! authoring prelude. The editor needs the same boundary: a name in the
//! signature or body is a macro name, while a name in an ordinary function is
//! not. This module maps an offset to that context once, so completion, hover,
//! navigation, and signature help cannot disagree about where the prelude is
//! visible.

use seal_ast::{Ast, ItemKind};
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
    let text = db.text(file)?;
    let text = text.as_ref();
    let ast = &parse.ast;
    if let Some(current) = ast_context(db, ast, text, offset) {
        return current;
    }
    unfinished_context(db, ast, text, offset)
}

/// Returns the context of an offset inside a parsed item or its attributes.
///
/// The outer `Option` distinguishes "no item contains the offset" (`None`) from
/// "an item does, but the prelude is not visible there" (`Some(None)`).
fn ast_context(
    db: &RootDatabase,
    ast: &Ast,
    text: &str,
    offset: u32,
) -> Option<Option<MacroContext>> {
    let position = BytePos::from_u32(offset);
    for item in ast.program().items() {
        let item = ast.item(*item);
        if !item.span.contains(position) {
            continue;
        }
        if item
            .attributes
            .iter()
            .any(|attribute| attribute.span.contains(position))
        {
            return Some(None);
        }
        let ItemKind::Func(decl) = &item.kind else {
            continue;
        };
        if !is_supermacro(db, item) {
            continue;
        }
        let region = match decl.body {
            Some(body) if real_body(ast, text, body) && ast.block(body).span.contains(position) => {
                MacroRegion::Body
            }
            _ => MacroRegion::Signature,
        };
        return Some(Some(MacroContext { region }));
    }
    None
}

/// Returns the signature context after an unfinished macro declaration.
///
/// The parser synthesizes an empty body for a declaration that ends after its
/// return type. A caret after the last real token is still in that signature
/// when only whitespace separates it from the token. A completed body, a `}`,
/// a `;`, or the next declaration stops the scan, so the prelude never leaks
/// into the item that follows.
fn unfinished_context(
    db: &RootDatabase,
    ast: &Ast,
    text: &str,
    offset: u32,
) -> Option<MacroContext> {
    let mut best: Option<&seal_ast::Item> = None;
    for item in ast.program().items() {
        let item = ast.item(*item);
        let ItemKind::Func(decl) = &item.kind else {
            continue;
        };
        if !is_supermacro(db, item) || item.span.hi().to_u32() > offset {
            continue;
        }
        if decl.body.is_some_and(|body| real_body(ast, text, body)) {
            continue;
        }
        let Some(written) = text.get(item.span.lo().to_usize()..item.span.hi().to_usize()) else {
            continue;
        };
        let written = written.trim_end();
        if written.ends_with(';') || written.ends_with('}') {
            continue;
        }
        let Some(between) = text.get(item.span.hi().to_usize()..offset as usize) else {
            continue;
        };
        if !between.trim().is_empty() {
            continue;
        }
        if best.is_none_or(|best| best.span.hi() < item.span.hi()) {
            best = Some(item);
        }
    }
    best.map(|_| MacroContext {
        region: MacroRegion::Signature,
    })
}

/// Returns the macro call whose delimiters contain `offset`.
///
/// The call is found in every position a macro can occupy, because the argument
/// tree is what the editor reads to describe a call: the path, the delimiters,
/// and the written arguments all come from the same node.
pub(crate) fn call_at(ast: &Ast, offset: u32) -> Option<&seal_ast::MacroCall> {
    let position = BytePos::from_u32(offset);
    let mut calls: Vec<&seal_ast::MacroCall> = Vec::new();
    for expression in ast.expr_arena().iter() {
        if let seal_ast::ExprKind::MacroCall(call) = &expression.kind {
            calls.push(call);
        }
    }
    for item in ast.item_arena().iter() {
        if let seal_ast::ItemKind::MacroCall(call) = &item.kind {
            calls.push(call);
        }
    }
    for ty in ast.type_arena().iter() {
        if let seal_ast::TypeKind::MacroCall(call) = &ty.kind {
            calls.push(call);
        }
    }
    for pattern in ast.pattern_arena().iter() {
        if let seal_ast::PatternKind::MacroCall(call) = &pattern.kind {
            calls.push(call);
        }
    }
    // A call written inside another call's arguments is the inner one, so the
    // narrowest span that contains the offset answers.
    calls
        .into_iter()
        .filter(|call| call.span.contains(position))
        .min_by_key(|call| call.span.len())
}

/// Returns whether the function carries the `@supermacro` marker.
fn is_supermacro(db: &RootDatabase, item: &seal_ast::Item) -> bool {
    item.attributes
        .iter()
        .any(|attribute| db.symbol_name(attribute.name) == "supermacro")
}

/// Returns whether a block was written with braces instead of synthesized.
fn real_body(ast: &Ast, text: &str, body: seal_ast::BlockId) -> bool {
    let span = ast.block(body).span;
    text.get(span.lo().to_usize()..span.hi().to_usize())
        .is_some_and(|source| source.contains('{'))
}
