//! JSON API snapshots for `--emit=api`.
//!
//! The snapshot is intentionally data, not a stable ABI: it lists the package's
//! modules, public items, signatures, struct fields, and enum variants so an
//! IDE, a project tool, or the registry can inspect a library without loading
//! the compiler again. The document is the same one `seal-api` hashes and
//! compares for compatibility.

use std::path::Path;

use seal_api::{
    ApiAssociatedConst, ApiAssociatedType, ApiDeprecation, ApiField, ApiGenericParam,
    ApiImplementation, ApiItem, ApiLayout, ApiMacroRule, ApiModule, ApiSnapshot, ApiVariant,
};
use seal_def::{DefId, DefKind, Visibility};
use seal_hir::Hir;
use seal_session::Session;
use seal_ty::{AdtId, AdtKind, Bound, GenericParamKind, TraitRef, TyId, TyKind};

use crate::cli::plan::path_string;

/// Writes the API snapshot for `hir` to `output`.
pub(crate) fn write(
    session: &Session,
    hir: &Hir,
    package_version: &str,
    output: &Path,
) -> Result<(), String> {
    let package = hir
        .packages()
        .get(hir.primary_package())
        .map(|package| session.interner().resolve(package.name).to_owned())
        .unwrap_or_else(|| "package".to_owned());
    let mut modules: Vec<ApiModule> = hir
        .modules()
        .iter()
        .filter(|module| module.package == hir.primary_package())
        .map(|module| ApiModule {
            path: path_string(&module.path, session.interner()),
            exposed: module.exposed,
            // A snapshot describes one package; using a project-wide index
            // would make the same package hash differently in a workspace and
            // when built alone.
            package: 0,
            docs: crate::doc_text::render(session.source_map(), module.docs, session.interner()),
        })
        .collect();
    for alias in hir.api().module_aliases() {
        if alias.package != hir.primary_package() {
            continue;
        }
        let path = path_string(&alias.path, session.interner());
        if modules.iter().any(|module| module.path == path) {
            continue;
        }
        let target = hir.module(alias.module);
        modules.push(ApiModule {
            path,
            exposed: true,
            package: 0,
            docs: crate::doc_text::render(session.source_map(), target.docs, session.interner()),
        });
    }
    let mut items = Vec::new();
    for def in hir.public_items() {
        let data = hir.definitions().get(*def);
        if data.package != hir.primary_package() {
            continue;
        }
        // Enum variants belong to their enum's `variants` list. Only variant
        // aliases become standalone items, and the alias loop below emits
        // them. Emitting the canonical variants here would give two enums in
        // the same module whose variants share a name duplicate API keys.
        if data.kind == DefKind::Variant {
            continue;
        }
        if let Some(item) = item(session, hir, *def) {
            items.push(item);
        }
    }
    for alias in hir.api().aliases() {
        if alias.package != hir.primary_package() {
            continue;
        }
        let Some(mut aliased) = item(session, hir, alias.def) else {
            continue;
        };
        let canonical = Some(format!("{}::{}", aliased.module, aliased.name));
        aliased.module = path_string(&alias.path, session.interner());
        aliased.name = session.interner().resolve(alias.name).to_owned();
        aliased.canonical = canonical;
        let duplicate = items
            .iter()
            .any(|item| item.module == aliased.module && item.name == aliased.name);
        if !duplicate {
            items.push(aliased);
        }
    }
    let mut snapshot = ApiSnapshot {
        version: seal_api::FORMAT,
        package,
        package_version: package_version.to_owned(),
        target: session.target().triple().as_str().to_owned(),
        modules,
        items,
    };
    snapshot.normalize();
    snapshot
        .validate()
        .map_err(|error| format!("the compiler produced an invalid API snapshot: {error}"))?;
    let text = serde_json::to_string_pretty(&snapshot)
        .map_err(|error| format!("cannot serialize the API snapshot: {error}"))?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "cannot create the API snapshot directory `{}`: {error}",
                parent.display()
            )
        })?;
    }
    let temporary = output.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&temporary, text)
        .map_err(|error| format!("cannot write `{}`: {error}", temporary.display()))?;
    std::fs::rename(&temporary, output)
        .map_err(|error| format!("cannot replace `{}`: {error}", output.display()))?;
    Ok(())
}

fn item(session: &Session, hir: &Hir, def: DefId) -> Option<ApiItem> {
    let data = hir.definitions().get(def);
    let kind = kind_name(data.kind)?;
    let module = path_string(&hir.module(data.module).path, session.interner());
    let name = session.interner().resolve(data.name).to_owned();
    let visibility = format!("{:?}", data.visibility).to_lowercase();
    let cfg = data
        .cfg
        .map(|cfg| session.interner().resolve(cfg).to_owned());
    let mut item = ApiItem {
        name,
        kind: kind.to_owned(),
        module,
        canonical: None,
        visibility,
        cfg,
        signature: None,
        macro_output: None,
        macro_fingerprint: None,
        macro_rules: Vec::new(),
        generics: generics(session, hir, def),
        associated_types: Vec::new(),
        associated_consts: Vec::new(),
        fields: Vec::new(),
        variants: Vec::new(),
        docs: crate::doc_text::render(session.source_map(), data.doc_span, session.interner()),
        deprecated: deprecated(session, data.deprecated),
        layout: None,
        implementations: Vec::new(),
    };
    match data.kind {
        DefKind::Function | DefKind::ExternFunction => {
            item.signature = Some(signature(session, hir, def));
        }
        DefKind::Const | DefKind::Static | DefKind::ExternStatic => {
            item.signature = hir
                .body_ret(def)
                .map(|ty| format!(": {}", display(session, hir, ty)));
        }
        DefKind::TypeAlias => {
            item.signature = hir
                .type_alias_target(def)
                .map(|ty| format!("= {}", display(session, hir, ty)));
        }
        DefKind::Macro => {
            // A macro whose definition did not compile has no meaning to
            // expose; the compiler already reported the reason.
            let macro_def = hir.macro_def(def)?;
            item.macro_output = Some(macro_def.kind.as_str().to_owned());
            item.macro_rules = macro_def
                .rules
                .iter()
                .map(|rule| ApiMacroRule {
                    matcher: rule.matcher.clone(),
                    // The template fingerprint covers the printed template, so
                    // a span or a comment cannot change it.
                    template_fingerprint: fingerprint(&[&rule.template]),
                })
                .collect();
            item.macro_fingerprint = Some(fingerprint(&[
                macro_def.kind.as_str(),
                &item.name,
                &item.visibility,
                &item
                    .macro_rules
                    .iter()
                    .map(|rule| format!("{} {}", rule.matcher, rule.template_fingerprint))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ]));
        }
        DefKind::Trait => {
            item.associated_types = associated_types(session, hir, def);
            item.associated_consts = associated_consts(session, hir, def);
        }
        DefKind::Variant => {
            let parent = data
                .parent
                .expect("every variant is owned by its enum definition");
            let enum_data = hir.definitions().get(parent);
            item.visibility = format!("{:?}", enum_data.visibility).to_lowercase();
            item.signature = Some(format!(
                "{}::{}",
                session.interner().resolve(enum_data.name),
                session.interner().resolve(data.name)
            ));
        }
        DefKind::Struct | DefKind::Union | DefKind::Enum => {
            let adt = hir.adt(def)?;
            let definition = hir.ty_ctxt().adt(adt);
            match definition.kind {
                AdtKind::Struct | AdtKind::Union => {
                    item.fields = fields(session, hir, &definition.fields, true);
                }
                AdtKind::Enum => {
                    item.variants = definition
                        .variants
                        .iter()
                        .map(|variant| ApiVariant {
                            name: session.interner().resolve(variant.name).to_owned(),
                            // Enum variant fields are part of the variant's
                            // public constructor even without a `public`
                            // modifier in the source.
                            fields: fields(session, hir, &variant.fields, false),
                            docs: crate::doc_text::render(
                                session.source_map(),
                                hir.definitions().get(variant.def).doc_span,
                                session.interner(),
                            ),
                            deprecated: deprecated(
                                session,
                                hir.definitions().get(variant.def).deprecated,
                            ),
                        })
                        .collect();
                }
                AdtKind::Closure => return None,
            }
            item.layout = layout(session, hir, adt);
            item.implementations = implementations(session, hir, def);
        }
        _ => {}
    }
    Some(item)
}

fn associated_types(session: &Session, hir: &Hir, def: DefId) -> Vec<ApiAssociatedType> {
    let Some(trait_def) = hir.trait_definition(def) else {
        return Vec::new();
    };
    trait_def
        .assoc_types
        .iter()
        .map(|assoc_type| ApiAssociatedType {
            name: session.interner().resolve(assoc_type.name).to_owned(),
            bounds: assoc_type
                .bounds
                .iter()
                .map(|bound| bound_text(session, hir, *bound))
                .collect(),
        })
        .collect()
}

fn associated_consts(session: &Session, hir: &Hir, def: DefId) -> Vec<ApiAssociatedConst> {
    let Some(trait_def) = hir.trait_definition(def) else {
        return Vec::new();
    };
    trait_def
        .assoc_consts
        .iter()
        .map(|constant| {
            let definition = hir.definitions().get(constant.def);
            ApiAssociatedConst {
                name: session.interner().resolve(constant.name).to_owned(),
                ty: display(session, hir, constant.ty),
                has_default: hir.trait_const_has_default(constant.def),
                docs: crate::doc_text::render(
                    session.source_map(),
                    definition.doc_span,
                    session.interner(),
                ),
                deprecated: deprecated(session, definition.deprecated),
            }
        })
        .collect()
}

/// Renders one declared bound without the parameter name.
fn bound_text(session: &Session, hir: &Hir, bound: Bound) -> String {
    match bound {
        Bound::Copy => "Copy".to_owned(),
        Bound::Sized { relaxed: false } => "Sized".to_owned(),
        Bound::Sized { relaxed: true } => "?Sized".to_owned(),
        Bound::Trait(trait_ref) => trait_ref_text(session, hir, trait_ref),
    }
}

/// Renders a trait reference with its arguments and equality bindings.
fn trait_ref_text(session: &Session, hir: &Hir, trait_ref: TraitRef) -> String {
    let ty_ctxt = hir.ty_ctxt();
    let name = session
        .interner()
        .resolve(hir.definitions().get(trait_ref.trait_def).name);
    let mut arguments: Vec<String> = ty_ctxt
        .substs_args(trait_ref.args)
        .into_iter()
        .map(|argument| ty_ctxt.display_generic_arg_with(argument, session.interner()))
        .collect();
    arguments.extend(
        ty_ctxt
            .bindings_entries(trait_ref.bindings)
            .into_iter()
            .map(|(assoc, ty)| {
                format!(
                    "{} = {}",
                    session
                        .interner()
                        .resolve(hir.definitions().get(assoc).name),
                    display(session, hir, ty)
                )
            }),
    );
    if arguments.is_empty() {
        name.to_owned()
    } else {
        format!("{name}<{}>", arguments.join(", "))
    }
}

fn generics(session: &Session, hir: &Hir, def: DefId) -> Vec<ApiGenericParam> {
    let Some(generics) = hir.generics(def) else {
        return Vec::new();
    };
    generics
        .explicit_params()
        .iter()
        .map(|parameter| {
            let (kind, ty) = match parameter.kind {
                GenericParamKind::Type(_) => ("type".to_owned(), None),
                GenericParamKind::Const { ty, .. } => {
                    ("const".to_owned(), Some(display(session, hir, ty)))
                }
            };
            ApiGenericParam {
                name: session.interner().resolve(parameter.name).to_owned(),
                kind,
                ty,
                default: parameter.default.map(|default| {
                    hir.ty_ctxt()
                        .display_generic_arg_with(default, session.interner())
                }),
            }
        })
        .collect()
}

fn fields(
    session: &Session,
    hir: &Hir,
    fields: &[seal_ty::FieldDef],
    public_only: bool,
) -> Vec<ApiField> {
    fields
        .iter()
        .filter_map(|field| {
            let data = hir.definitions().get(field.def);
            if public_only && data.visibility != Visibility::Public {
                return None;
            }
            Some(ApiField {
                name: field
                    .name
                    .map(|name| session.interner().resolve(name).to_owned()),
                ty: display(session, hir, field.ty),
                visibility: format!("{:?}", data.visibility).to_lowercase(),
                docs: crate::doc_text::render(
                    session.source_map(),
                    data.doc_span,
                    session.interner(),
                ),
                deprecated: deprecated(session, data.deprecated),
            })
        })
        .collect()
}

fn deprecated(
    session: &Session,
    deprecation: Option<seal_def::Deprecation>,
) -> Option<ApiDeprecation> {
    deprecation.map(|deprecation| ApiDeprecation {
        since: session.interner().resolve(deprecation.since).to_owned(),
        note: deprecation
            .note
            .map(|note| session.interner().resolve(note).to_owned()),
        replacement: deprecation
            .replacement
            .map(|replacement| session.interner().resolve(replacement).to_owned()),
    })
}

fn layout(session: &Session, hir: &Hir, adt: AdtId) -> Option<ApiLayout> {
    // A generic aggregate has one layout per instantiation; the snapshot has
    // no type environment in which to choose one.
    if hir.ty_ctxt().adt(adt).generic_count != 0 {
        return None;
    }
    let ty = hir.ty_ctxt().adt_ty(adt);
    let layout = seal_layout::LayoutCtxt::new(hir.ty_ctxt(), session.target().pointer_width())
        .layout_of(ty)
        .ok()?;
    Some(ApiLayout {
        size: layout.size(),
        align: layout.align(),
    })
}

fn implementations(session: &Session, hir: &Hir, def: DefId) -> Vec<ApiImplementation> {
    let mut implementations = Vec::new();
    let matches = |ty: TyId| match hir.ty_ctxt().kind(ty) {
        TyKind::Adt { adt, .. } => hir.ty_ctxt().adt(adt).def == def,
        _ => false,
    };
    for implementation in hir.inherent_impls() {
        if !matches(implementation.self_ty) {
            continue;
        }
        let methods: Vec<String> = implementation
            .methods
            .iter()
            .filter(|(_, method)| hir.definitions().get(*method).visibility == Visibility::Public)
            .map(|(name, _)| session.interner().resolve(*name).to_owned())
            .collect();
        if methods.is_empty() {
            continue;
        }
        implementations.push(ApiImplementation {
            trait_name: None,
            methods,
            associated_types: Vec::new(),
        });
    }
    for implementation in hir.trait_impls() {
        if !matches(implementation.trait_ref.self_ty) {
            continue;
        }
        let trait_name = session
            .interner()
            .resolve(
                hir.definitions()
                    .get(implementation.trait_ref.trait_def)
                    .name,
            )
            .to_owned();
        implementations.push(ApiImplementation {
            trait_name: Some(trait_name),
            methods: implementation
                .methods
                .iter()
                .map(|(name, _)| session.interner().resolve(*name).to_owned())
                .collect(),
            associated_types: implementation
                .assoc_types
                .iter()
                .map(|(assoc, ty)| {
                    format!(
                        "{} = {}",
                        session
                            .interner()
                            .resolve(hir.definitions().get(*assoc).name),
                        display(session, hir, *ty)
                    )
                })
                .collect(),
        });
    }
    implementations
}

fn signature(session: &Session, hir: &Hir, def: DefId) -> String {
    let data = hir.definitions().get(def);
    let Some(body) = hir.body_of(def) else {
        return format!("func {}", session.interner().resolve(data.name));
    };
    let mut text = String::new();
    if body.is_const {
        text.push_str("const ");
    }
    if body.is_unsafe {
        text.push_str("unsafe ");
    }
    text.push_str("func ");
    text.push_str(session.interner().resolve(data.name));
    text.push('(');
    for (index, param) in body.params.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        let name = session
            .interner()
            .resolve(hir.definitions().get(param.def).name);
        text.push_str(name);
        text.push_str(": ");
        text.push_str(&display(session, hir, param.ty));
    }
    text.push(')');
    if let Some(ret) = hir.body_ret(body.owner) {
        text.push_str(" -> ");
        text.push_str(&display(session, hir, ret));
    }
    text
}

fn display(session: &Session, hir: &Hir, ty: TyId) -> String {
    hir.ty_ctxt()
        .display_with(ty, session.interner())
        .to_string()
}

fn kind_name(kind: DefKind) -> Option<&'static str> {
    match kind {
        DefKind::Function => Some("function"),
        DefKind::Struct => Some("struct"),
        // A union is a nominal aggregate with named fields and no variants, so
        // the snapshot reports it like a struct except for `kind`.
        DefKind::Union => Some("union"),
        DefKind::Enum => Some("enum"),
        DefKind::Trait => Some("trait"),
        DefKind::Const => Some("const"),
        DefKind::Static => Some("static"),
        DefKind::ExternFunction => Some("extern-function"),
        DefKind::ExternStatic => Some("extern-static"),
        DefKind::OpaqueType => Some("opaque-type"),
        DefKind::TypeAlias => Some("type-alias"),
        DefKind::Variant => Some("variant"),
        DefKind::Macro => Some("macro"),
        _ => None,
    }
}

/// Returns a stable hex fingerprint over the given parts.
///
/// Each part is length-prefixed, so two different splits of the same text never
/// collide.
fn fingerprint(parts: &[&str]) -> String {
    let mut hasher = seal_hash::StableHasher::new();
    for part in parts {
        hasher.write_u32(part.len() as u32);
        hasher.write(part.as_bytes());
    }
    format!("{:032x}", hasher.finish().as_u128())
}
