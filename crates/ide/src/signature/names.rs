//! Written parameter names recovered from a declaration's syntax.
//!
//! The semantic layer reads a parameter name from the declaration's body, so a
//! declaration without a body (a required trait method, an `extern` function)
//! has no names and the stored signature keeps a stand-in. Names are syntax,
//! though, and the declaration always spells them, so the call-site label reads
//! them from the parsed declaration.

use seal_ast::ItemKind;
use seal_ide_db::{DeclKey, RootDatabase};

use crate::hover::declaration;

/// Returns the written parameter names of `key`'s declaration, receiver first.
///
/// The result is aligned with the declaration's parameters. An empty list means
/// the declaration could not be found or is not callable, and the label keeps
/// the signature's own names.
pub(crate) fn parameter_names(db: &RootDatabase, key: &DeclKey) -> Vec<Option<String>> {
    let Some(parse) = db.parse(key.file) else {
        return Vec::new();
    };
    let Some(text) = db.text(key.file) else {
        return Vec::new();
    };
    let Some(declaration::Found::Item { item, .. }) =
        declaration::find_decl_by_key(db, &parse.ast, key.file, text, key)
    else {
        return Vec::new();
    };
    params_of(item)
        .into_iter()
        .map(|id| Some(db.symbol_name(parse.ast.param(id).name).to_owned()))
        .collect()
}

/// Returns the parameter list of a callable item.
fn params_of(item: &seal_ast::Item) -> Vec<seal_ast::ParamId> {
    match &item.kind {
        ItemKind::Func(function) => function.params.clone(),
        ItemKind::TraitMethod(method) => method.params.clone(),
        ItemKind::ExternFunc(function) => function.params.clone(),
        _ => Vec::new(),
    }
}
