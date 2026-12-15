//! Supermacro names in attribute positions.
//!
//! `@derive(...)` lists derive-form supermacros, an `@name` prefix accepts
//! attribute-form supermacros and the helper attributes their active group
//! declares, and a helper is valid only on the position its declaration
//! covers. All three read the package header facts, so completion never lowers
//! a macro body.

use std::collections::HashSet;

use seal_ast::{Ast, Attribute, AttributeArg, ItemKind, VariantFieldList};
use seal_ide_db::{DeclKey, Imported, ItemKey, MacroFacts, Namespace, RootDatabase};
use seal_vfs::FileId;

use crate::{CompletionInsert, CompletionKind, CompletionLabelDetail, CompletionOrigin};

use super::ranking::{Bucket, Candidate};
use super::scope::{module_path, origin_of, origin_of_file};

/// One supermacro visible from a file.
struct VisibleSupermacro {
    name: String,
    facts: MacroFacts,
    key: DeclKey,
    bucket: Bucket,
    origin: CompletionOrigin,
}

/// Adds the derive supermacros visible at the cursor.
pub(crate) fn derive_names(
    db: &RootDatabase,
    file: FileId,
    written: &[String],
    push: &mut impl FnMut(Candidate),
) {
    for supermacro in visible(db, file) {
        if supermacro.facts.form != "derive" || written.contains(&supermacro.name) {
            continue;
        }
        push(supermacro_candidate(supermacro, "derive"));
    }
}

/// Adds the attribute-form supermacros visible at the cursor.
pub(crate) fn attribute_names(db: &RootDatabase, file: FileId, push: &mut impl FnMut(Candidate)) {
    for supermacro in visible(db, file) {
        if supermacro.facts.form != "attribute" {
            continue;
        }
        push(supermacro_candidate(supermacro, "attribute"));
    }
}

/// Adds the helper attributes the target's active macros declare.
///
/// `at_start` is the start offset of the `@` being typed, which identifies the
/// attribute on the target that the caret is editing. That incomplete attribute
/// is skipped because its whole point is the completion.
pub(crate) fn helper_names(
    db: &RootDatabase,
    file: FileId,
    ast: &Ast,
    offset: u32,
    at_start: Option<u32>,
    push: &mut impl FnMut(Candidate),
) {
    let Some((member, attributes)) = helper_target(ast, offset, at_start) else {
        return;
    };
    let supermacros = visible(db, file);
    let mut seen = HashSet::new();
    for attribute in attributes {
        if at_start.is_some_and(|start| attribute.span.lo().to_u32() == start) {
            continue;
        }
        let written = db.symbol_name(attribute.name);
        if written.is_empty() {
            continue;
        }
        if written == "derive" {
            for name in derive_arguments(db, attribute) {
                let Some(owner) = supermacros.iter().find(|supermacro| {
                    supermacro.name == name && supermacro.facts.form == "derive"
                }) else {
                    continue;
                };
                push_helpers(owner, member, &mut seen, push);
            }
            continue;
        }
        if let Some(owner) = supermacros
            .iter()
            .find(|supermacro| supermacro.name == written && supermacro.facts.form == "attribute")
        {
            push_helpers(owner, member, &mut seen, push);
        }
    }
}

/// Adds the helpers one active macro declares for the target position.
fn push_helpers(
    owner: &VisibleSupermacro,
    member: bool,
    seen: &mut HashSet<String>,
    push: &mut impl FnMut(Candidate),
) {
    let helpers = if member {
        &owner.facts.member_helpers
    } else {
        &owner.facts.item_helpers
    };
    for helper in helpers {
        if !seen.insert(helper.clone()) {
            continue;
        }
        let detail = format!("helper attribute of {}", owner.name);
        push(
            Candidate::new(
                helper.clone(),
                CompletionKind::Keyword,
                owner.bucket,
                owner.origin,
            )
            .with_insert(CompletionInsert::Text(helper.clone()))
            .with_detail("helper attribute")
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some(detail),
            })
            .with_scope("helper-attribute"),
        );
    }
}

/// Returns the target's attributes and whether the caret decorates a member.
///
/// The `@` being typed locates the owning item, field, or variant directly in
/// the parsed attributes. When recovery did not attach that incomplete
/// attribute, the enclosing aggregate or the next item supplies the prefix.
fn helper_target(ast: &Ast, offset: u32, at_start: Option<u32>) -> Option<(bool, &[Attribute])> {
    if let Some(start) = at_start {
        for (_, item) in ast.item_arena().iter_enumerated() {
            if item
                .attributes
                .iter()
                .any(|attribute| attribute.span.lo().to_u32() == start)
            {
                return Some((false, &item.attributes));
            }
            match &item.kind {
                ItemKind::Struct(declaration) => {
                    if declaration.fields.iter().any(|field| {
                        ast.field(*field)
                            .attributes
                            .iter()
                            .any(|attribute| attribute.span.lo().to_u32() == start)
                    }) {
                        return Some((true, &item.attributes));
                    }
                }
                ItemKind::Union(declaration) => {
                    if declaration.fields.iter().any(|field| {
                        ast.field(*field)
                            .attributes
                            .iter()
                            .any(|attribute| attribute.span.lo().to_u32() == start)
                    }) {
                        return Some((true, &item.attributes));
                    }
                }
                ItemKind::Enum(declaration) => {
                    for variant in &declaration.variants {
                        let variant = ast.variant(*variant);
                        if variant
                            .attributes
                            .iter()
                            .any(|attribute| attribute.span.lo().to_u32() == start)
                        {
                            return Some((true, &item.attributes));
                        }
                        if let VariantFieldList::Named(fields) = &variant.fields
                            && fields.iter().any(|field| {
                                ast.field(*field)
                                    .attributes
                                    .iter()
                                    .any(|attribute| attribute.span.lo().to_u32() == start)
                            })
                        {
                            return Some((true, &item.attributes));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    for (_, item) in ast.item_arena().iter_enumerated() {
        let span = item.span;
        if span.lo().to_u32() <= offset
            && offset <= span.hi().to_u32()
            && matches!(
                item.kind,
                ItemKind::Struct(_) | ItemKind::Union(_) | ItemKind::Enum(_)
            )
        {
            return Some((true, &item.attributes));
        }
    }
    ast.item_arena()
        .iter_enumerated()
        .filter(|(_, item)| item.span.lo().to_u32() > offset)
        .min_by_key(|(_, item)| item.span.lo().to_u32())
        .map(|(_, item)| (false, item.attributes.as_slice()))
}

/// Returns the last path segment of each derive argument, in source order.
fn derive_arguments(db: &RootDatabase, attribute: &Attribute) -> Vec<String> {
    let Some(args) = &attribute.args else {
        return Vec::new();
    };
    args.args
        .iter()
        .filter_map(|argument| match argument {
            AttributeArg::Positional(value) => value
                .path()
                .and_then(|path| path.segments.last())
                .map(|segment| db.symbol_name(segment.name).to_owned()),
            AttributeArg::Named { .. } => None,
        })
        .collect()
}

/// Builds the candidate for a derive or attribute supermacro.
fn supermacro_candidate(supermacro: VisibleSupermacro, scope: &str) -> Candidate {
    let detail = match supermacro.facts.mode.as_deref() {
        Some(mode) => format!("supermacro · {} · {mode}", supermacro.facts.form),
        None => format!("supermacro · {}", supermacro.facts.form),
    };
    Candidate::new(
        supermacro.name.clone(),
        CompletionKind::Macro,
        supermacro.bucket,
        supermacro.origin,
    )
    .with_insert(CompletionInsert::Text(supermacro.name))
    .with_detail(detail)
    .with_label_detail(CompletionLabelDetail {
        detail: None,
        description: Some(format!("{} macro", supermacro.facts.form)),
    })
    .with_scope(scope)
    .with_key(supermacro.key)
}

/// Collects every supermacro visible from `file` in precedence order.
///
/// The module's own declarations come first, then the file's resolved imports,
/// then the package prelude. A name is kept once so a local declaration hides
/// an import or prelude entry with the same name, matching name resolution.
fn visible(db: &RootDatabase, file: FileId) -> Vec<VisibleSupermacro> {
    let Some(project) = db.project() else {
        return Vec::new();
    };
    let Some(current) = db.package_of(file) else {
        return Vec::new();
    };
    let Some(facts) = db.package_facts(current) else {
        return Vec::new();
    };
    let Some(module) = facts.file_module(file) else {
        return Vec::new();
    };
    let mut visible = Vec::new();
    let mut seen = HashSet::new();
    if let Some(scope) = facts.scope(module) {
        for namespace in [Namespace::Macro, Namespace::Value] {
            for (name, declaration) in scope.names(namespace) {
                let Some(macro_facts) = facts.macro_facts(declaration.key) else {
                    continue;
                };
                let name = db.symbol_name(name).to_owned();
                if !seen.insert(name.clone()) {
                    continue;
                }
                visible.push(VisibleSupermacro {
                    name,
                    facts: macro_facts.clone(),
                    key: DeclKey::from_item(declaration.key),
                    bucket: Bucket::Module,
                    origin: origin_of_file(db, file, declaration.key.file),
                });
            }
        }
    }
    if let Some(imports) = facts.imports(file) {
        for import in imports.bindings().iter().chain(imports.glob_bindings()) {
            let Imported::Item { namespace, key } = &import.target else {
                continue;
            };
            if !matches!(*namespace, Namespace::Macro | Namespace::Value) {
                continue;
            }
            let Some(macro_facts) = macro_facts_for_item(db, *key) else {
                continue;
            };
            let name = db.symbol_name(import.name).to_owned();
            if !seen.insert(name.clone()) {
                continue;
            }
            visible.push(VisibleSupermacro {
                name,
                facts: macro_facts,
                key: DeclKey::from_item(*key),
                bucket: Bucket::Import,
                origin: origin_of_file(db, file, key.file),
            });
        }
    }
    let Some(prelude) = &project.packages[current].prelude else {
        return visible;
    };
    let Some(prelude_facts) = db.package_facts(prelude.package) else {
        return visible;
    };
    let prelude_module = module_path(db, &prelude.module);
    for export in prelude_facts.exports(&prelude_module) {
        if !export.visibility.is_public() {
            continue;
        }
        let Imported::Item { namespace, key } = export.target else {
            continue;
        };
        if !matches!(namespace, Namespace::Macro | Namespace::Value) {
            continue;
        }
        let Some(macro_facts) = prelude_facts.macro_facts(key) else {
            continue;
        };
        let name = db.symbol_name(export.name).to_owned();
        if !seen.insert(name.clone()) {
            continue;
        }
        visible.push(VisibleSupermacro {
            name,
            facts: macro_facts.clone(),
            key: DeclKey::from_item(key),
            bucket: Bucket::Prelude,
            origin: origin_of(db, current, prelude.package),
        });
    }
    visible
}

/// Returns the header macro facts of one item from its declaring package.
fn macro_facts_for_item(db: &RootDatabase, key: ItemKey) -> Option<MacroFacts> {
    let package = db.package_of(key.file)?;
    let facts = db.package_facts(package)?;
    facts.macro_facts(key).cloned()
}
