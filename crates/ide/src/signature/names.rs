//! Written parameter names recovered from a declaration's syntax.
//!
//! The semantic layer reads a parameter name from the declaration's body, so a
//! declaration without a body (a required trait method, an `extern` function)
//! has no names and the stored signature keeps a stand-in. Names are syntax,
//! though, and the declaration always spells them, so the call-site label reads
//! them from the parsed declaration.

use seal_ast::{Item, ItemKind, ParamId};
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
    let text = text.as_ref();
    let Some(declaration::Found::Item { item, .. }) =
        declaration::find_decl_by_key(db, &parse.ast, key.file, text, key)
    else {
        return Vec::new();
    };
    params_of(item)
        .unwrap_or_default()
        .into_iter()
        .map(|id| {
            if let Some(binding) = parse.ast.param_binding(id) {
                return Some(db.symbol_name(binding.name).to_owned());
            }
            let pattern = parse.ast.param(id).pattern;
            let span = parse.ast.pattern(pattern).span;
            let text = text.get(span.lo().to_usize()..span.hi().to_usize())?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        })
        .collect()
}

/// Returns the parameter list of a callable item, and `None` for anything else.
pub(crate) fn params_of(item: &Item) -> Option<Vec<ParamId>> {
    Some(match &item.kind {
        ItemKind::Func(function) => function.params.clone(),
        ItemKind::TraitMethod(method) => method.params.clone(),
        ItemKind::ExternFunc(function) => function.params.clone(),
        _ => return None,
    })
}
