//! Declaration hover: stable keys, syntactic signatures, and attached docs.
//!
//! The header phase knows names and syntax, not inferred types. Every signature
//! here is therefore the source spelling of the declaration header. Members are
//! found by walking the arena, including fields, variants, trait methods,
//! associated types, and implementation methods.

use std::collections::{HashMap, HashSet};

use seal_ast::{
    Ast, AttributeArg, AttributeValueKind, FieldDecl, Item, ItemKind, Literal, TypeId, VariantDecl,
    VariantFieldList, Visibility as AstVisibility,
};
use seal_ide_db::{
    Db, DeclKey, DefKind, Deprecation, ItemFacts, ItemKey, MacroFacts, MemberFacts, MemberKind,
    Parse, RootDatabase, Visibility,
};
use seal_span::Span;
use seal_vfs::{FileId, TextRange, Vfs};
use seal_workspace::Workspace;

use crate::resolve::{self, Resolved, ResolvedDetail, span_range};

use super::{
    ExpansionFact, Hover, HoverAction, HoverActionKind, HoverCode, HoverDeprecation, HoverDocs,
    HoverEntry, HoverFact, HoverKind, HoverSection, HoverSubject, LayoutFact, Mutability, Origin,
    SectionTitle, kind_of, origin, source_path,
};

/// Builds hover for the declaration name at `offset`.
pub(crate) fn declaration_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    parse: &Parse,
    text: &str,
    offset: u32,
) -> Option<Hover> {
    if let Some(hover) = impl_hover(db, workspace, vfs, file, parse, text, offset) {
        return Some(hover);
    }
    let found = find_decl_at(db, &parse.ast, file, text, offset)?;
    let selection = span_range(found.selection_span());
    build_found(db, workspace, vfs, file, text, found, selection)
}

/// Builds hover for a name that resolved through a use or import.
pub(crate) fn target_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    resolved: &Resolved,
) -> Option<Hover> {
    let target_file = resolved.target.file;
    let parse = db.parse(target_file)?;
    let text = db.text(target_file)?;
    let text = text.as_ref();
    match &resolved.detail {
        ResolvedDetail::Module => {
            let package = db.package_of(target_file)?;
            let facts = db.package_facts(package)?;
            let path = facts.file_module(target_file)?.clone();
            let module = seal_ide_db::ModuleRef { package, path };
            super::module_ref_hover(db, workspace, vfs, &module, resolved.selection)
        }
        ResolvedDetail::Local => None,
        ResolvedDetail::Item { .. } | ResolvedDetail::Variant => {
            let found = find_decl_at(
                db,
                &parse.ast,
                target_file,
                text,
                resolved.target.selection_range.start,
            )?;
            build_found(
                db,
                workspace,
                vfs,
                target_file,
                text,
                found,
                resolved.selection,
            )
        }
    }
}

/// Builds hover for a macro call path.
///
/// The declaration supplies docs and the definition action; the expansion
/// supplies the selected rule and the original token range. A generated macro
/// whose declaration has no source still answers with the expansion facts it
/// does know.
pub(crate) fn macro_call_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    offset: u32,
) -> Option<Hover> {
    let snapshot = db.semantic_snapshot(file)?;
    let expansion = snapshot.file.expansion_at(offset)?;
    let range = expansion.range;
    let mut hover = hover_at_key(db, workspace, vfs, expansion.target, range)
        .unwrap_or_else(|| macro_call_fallback(expansion));
    hover.range = range;
    hover.subject = HoverSubject::MacroCall;
    hover.kind = HoverKind::Macro;
    set_fact(&mut hover, HoverFact::Kind(HoverKind::Macro));
    set_fact(
        &mut hover,
        HoverFact::MatchedRule(format!("rule {}: {}", expansion.rule_index, expansion.rule)),
    );
    // What the call evaluates to: the type checking gave the node the expansion
    // became, including whatever the surrounding code inferred.
    if let Some(produced) = &expansion.produced
        && let Some(ty) = &produced.ty
    {
        set_fact(&mut hover, HoverFact::Type(ty.clone()));
        if let Some(layout) = produced.layout {
            set_fact(
                &mut hover,
                HoverFact::Layout(LayoutFact {
                    size: layout.size,
                    align: layout.align,
                }),
            );
        }
    }
    if expansion.chain.len() > 1 {
        hover.facts.push(HoverFact::ExpandedFrom(ExpansionFact {
            macro_name: expansion.macro_name.clone(),
            call: call_excerpt(db, file, expansion.call_range),
            chain: expansion.chain.clone(),
        }));
    }
    if !hover
        .actions
        .iter()
        .any(|action| action.kind == HoverActionKind::Definition)
        && let Some((target_file, target_range)) = declaration_location(db, expansion.target)
    {
        hover.actions.push(HoverAction {
            kind: HoverActionKind::Definition,
            label: "Go to definition".to_owned(),
            target: HoverSubject::Declaration(expansion.target),
            file: Some(target_file),
            range: target_range,
        });
    }
    hover.facts.sort_by_key(fact_rank);
    Some(hover)
}

fn macro_call_fallback(expansion: &seal_ide_db::CallExpansionFacts) -> Hover {
    Hover {
        range: expansion.range,
        subject: HoverSubject::MacroCall,
        kind: HoverKind::Macro,
        headline: expansion.macro_name.clone(),
        signature: None,
        docs: None,
        facts: vec![
            HoverFact::Kind(HoverKind::Macro),
            HoverFact::Category("declarative".to_owned()),
            HoverFact::Output(expansion.output.clone()),
        ],
        sections: Vec::new(),
        actions: Vec::new(),
        truncated: false,
    }
}

pub(crate) fn declaration_location(db: &RootDatabase, key: DeclKey) -> Option<(FileId, TextRange)> {
    let parse = db.parse(key.file)?;
    let text = db.text(key.file)?;
    let text = text.as_ref();
    let found = find_decl_by_key(db, &parse.ast, key.file, text, &key)?;
    Some((key.file, span_range(found.selection_span())))
}

/// Resolves a declaration key to its navigation target: the whole declaration
/// range, the name range, and what the declaration introduces.
///
/// Unlike [`declaration_location`], which names only the declaration's own name
/// for a hover action, this also resolves members such as fields, variants, and
/// implementation methods, and it reports the kind the editor shows.
pub(crate) fn declaration_target(
    db: &RootDatabase,
    key: DeclKey,
) -> Option<(FileId, TextRange, TextRange, DefKind)> {
    let parse = db.parse(key.file)?;
    let text = db.text(key.file)?;
    let text = text.as_ref();
    let found = find_decl_by_key(db, &parse.ast, key.file, text, &key)?;
    let (kind, range, selection) = match &found {
        Found::Item { item, .. } => {
            let (kind, _, name) = item_identity(item)?;
            (kind, item.span, name)
        }
        Found::Field { field, .. } => (DefKind::Field, field.span, field.name_span),
        Found::Variant { variant, .. } => (DefKind::Variant, variant.span, variant.name_span),
    };
    Some((
        key.file,
        span_range(range).clamp(parse.text_len),
        span_range(selection).clamp(parse.text_len),
        kind,
    ))
}

/// A declaration's completion metadata: its name range, signature, and
/// deprecation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeclarationSummary {
    /// The range of the declared name in its file.
    pub name_range: TextRange,
    /// The first source line of the declaration's header.
    pub signature: Option<String>,
    /// The deprecation the declaration carries, when it is deprecated.
    pub deprecated: Option<HoverDeprecation>,
}

/// Builds the summary of one declaration the index located.
fn summarize(
    db: &RootDatabase,
    parse: &Parse,
    text: &str,
    found: &Found<'_>,
) -> DeclarationSummary {
    let name_range = span_range(found.selection_span());
    let signature = match found {
        Found::Item { item, .. } => Some(item_signature(db, parse, text, item)),
        Found::Field { field, .. } => Some(field_signature(text, field)),
        Found::Variant { variant, .. } => Some(variant_signature(text, variant)),
    };
    let deprecated = match found {
        Found::Item { item, .. } => deprecation(db, item.modifiers.deprecated, &item.attributes),
        Found::Field { field, .. } => deprecation(db, field.deprecated, &field.attributes),
        Found::Variant { variant, .. } => deprecation(db, variant.deprecated, &variant.attributes),
    };
    DeclarationSummary {
        name_range,
        signature,
        deprecated,
    }
}

/// The arena node a declaration key names inside one file.
#[derive(Clone, Copy, Debug)]
enum FoundId {
    /// A top-level or nested item.
    Item(seal_ast::ItemId),
    /// A struct, union, or variant field.
    Field(seal_ast::FieldDeclId),
    /// An enum variant.
    Variant(seal_ast::VariantDeclId),
}

/// A per-file index from declaration keys to their arena nodes.
///
/// Completion enriches every matching candidate, and looking a key up by
/// scanning the whole tree once per candidate is quadratic on a large module.
/// The index scans each file once and answers in constant time; the signature
/// is still rendered only for the keys the caller asks about.
pub(crate) struct DeclarationIndex {
    entries: HashMap<DeclKey, FoundId>,
}

impl DeclarationIndex {
    /// Accounts the heap storage retained by this index.
    pub(crate) fn heap_bytes(&self) -> usize {
        self.entries.capacity() * (std::mem::size_of::<DeclKey>() + std::mem::size_of::<FoundId>())
            + std::mem::size_of::<Self>()
    }

    /// Indexes every declaration of `file`.
    pub(crate) fn build(db: &RootDatabase, file: FileId) -> Option<Self> {
        let parse = db.parse(file)?;
        let ast = &parse.ast;
        let top_level: HashSet<seal_ast::ItemId> = ast.program().items().iter().copied().collect();
        let mut entries = HashMap::new();
        for id in ast.program().items() {
            let item = ast.item(*id);
            if item_identity(item).is_none() {
                continue;
            }
            if let Some(key) = item_key(ast, file, item) {
                entries.insert(DeclKey::from_item(key), FoundId::Item(*id));
            }
        }
        for (id, field) in ast.field_arena().iter_enumerated() {
            entries
                .entry(field_key(ast, file, field))
                .or_insert(FoundId::Field(id));
        }
        for (id, variant) in ast.variant_arena().iter_enumerated() {
            entries
                .entry(variant_key(ast, file, variant))
                .or_insert(FoundId::Variant(id));
        }
        for (id, item) in ast.item_arena().iter_enumerated() {
            if top_level.contains(&id) {
                continue;
            }
            let Some((kind, _, _)) = item_identity(item) else {
                continue;
            };
            let Some(key) = nested_item_key(ast, file, item, kind) else {
                continue;
            };
            entries.entry(key).or_insert(FoundId::Item(id));
        }
        Some(Self { entries })
    }

    /// Returns the summary of the declaration the key names in `file`.
    pub(crate) fn summary(
        &self,
        db: &RootDatabase,
        file: FileId,
        key: &DeclKey,
    ) -> Option<DeclarationSummary> {
        let parse = db.parse(file)?;
        let text = db.text(file)?;
        let text = text.as_ref();
        let ast = &parse.ast;
        let found = match self.entries.get(key)? {
            FoundId::Item(id) => {
                let item = ast.item(*id);
                let owner = if ast.program().items().contains(id) {
                    None
                } else {
                    Some(nested_owner(db, ast, text, item)?)
                };
                Found::Item {
                    item,
                    key: *key,
                    owner,
                }
            }
            FoundId::Field(id) => {
                let field = ast.field(*id);
                Found::Field {
                    field,
                    key: *key,
                    owner: field_owner(db, ast, field)?,
                    visibility: field.visibility,
                }
            }
            FoundId::Variant(id) => {
                let variant = ast.variant(*id);
                let (owner, visibility) = variant_owner(db, ast, variant)?;
                Found::Variant {
                    variant,
                    key: *key,
                    owner,
                    visibility,
                }
            }
        };
        Some(summarize(db, &parse, text, &found))
    }
}

/// Returns the documentation of the declaration whose name occupies `range`.
///
/// The lookup is an exact name-range match in the item, field, and variant
/// arenas, so a stale or edited range answers `None` instead of another
/// declaration's docs.
pub(crate) fn docs_at_name_range(
    db: &RootDatabase,
    file: FileId,
    range: TextRange,
) -> Option<String> {
    let parse = db.parse(file)?;
    let text = db.text(file)?;
    let text = text.as_ref();
    let found = find_decl_at(db, &parse.ast, file, text, range.start)?;
    if span_range(found.selection_span()) != range {
        return None;
    }
    found
        .docs_span()
        .and_then(|span| seal_lexer::docs::render(text, span))
}

/// Returns the stable key of the variant `name` of the enum `enum_key`.
pub(crate) fn variant_key_in(db: &RootDatabase, enum_key: &DeclKey, name: &str) -> Option<DeclKey> {
    let parse = db.parse(enum_key.file)?;
    let text = db.text(enum_key.file)?;
    let text = text.as_ref();
    let Found::Item { item, .. } = find_decl_by_key(db, &parse.ast, enum_key.file, text, enum_key)?
    else {
        return None;
    };
    let ItemKind::Enum(enumeration) = &item.kind else {
        return None;
    };
    for id in &enumeration.variants {
        let variant = parse.ast.variant(*id);
        if db.symbol_name(variant.name) == name {
            return Some(variant_key(&parse.ast, enum_key.file, variant));
        }
    }
    None
}

/// Returns the names of an enum's variants, in declaration order.
pub(crate) fn enum_variant_names(db: &RootDatabase, enum_key: &DeclKey) -> Option<Vec<String>> {
    let parse = db.parse(enum_key.file)?;
    let text = db.text(enum_key.file)?;
    let text = text.as_ref();
    let Found::Item { item, .. } = find_decl_by_key(db, &parse.ast, enum_key.file, text, enum_key)?
    else {
        return None;
    };
    let ItemKind::Enum(enumeration) = &item.kind else {
        return None;
    };
    Some(
        enumeration
            .variants
            .iter()
            .map(|id| db.symbol_name(parse.ast.variant(*id).name).to_owned())
            .collect(),
    )
}

/// Returns the documentation attached to a stable declaration key.
pub(crate) fn item_docs(db: &RootDatabase, key: &DeclKey) -> Option<String> {
    let parse = db.parse(key.file)?;
    let text = db.text(key.file)?;
    let text = text.as_ref();
    let found = find_decl_by_key(db, &parse.ast, key.file, text, key)?;
    found
        .docs_span()
        .and_then(|span| seal_lexer::docs::render(text, span))
}

/// Returns the item a stable module-level key names.
pub(crate) fn item_at_key<'a>(ast: &'a Ast, key: &ItemKey) -> Option<&'a Item> {
    resolve::item_at_key(ast, key)
}

/// A declaration found in the syntax tree.
pub(crate) enum Found<'a> {
    /// A module-level or nested item.
    Item {
        item: &'a Item,
        key: DeclKey,
        owner: Option<String>,
    },
    /// A struct, union, or variant field.
    Field {
        field: &'a FieldDecl,
        key: DeclKey,
        owner: String,
        visibility: AstVisibility,
    },
    /// An enum variant.
    Variant {
        variant: &'a VariantDecl,
        key: DeclKey,
        owner: String,
        visibility: AstVisibility,
    },
}

impl Found<'_> {
    fn name_span(&self) -> Span {
        match self {
            Self::Item { item, .. } => item_identity(item).map_or(item.span, |(_, _, span)| span),
            Self::Field { field, .. } => field.name_span,
            Self::Variant { variant, .. } => variant.name_span,
        }
    }

    fn selection_span(&self) -> Span {
        self.name_span()
    }

    fn docs_span(&self) -> Option<Span> {
        match self {
            Self::Item { item, .. } => item.docs,
            Self::Field { field, .. } => field.docs,
            Self::Variant { variant, .. } => variant.docs,
        }
    }
}

fn find_decl_at<'a>(
    db: &RootDatabase,
    ast: &'a Ast,
    file: FileId,
    text: &str,
    offset: u32,
) -> Option<Found<'a>> {
    for id in ast.program().items() {
        let item = ast.item(*id);
        let Some((_, _, name_span)) = item_identity(item) else {
            continue;
        };
        if span_range(name_span).contains(offset) {
            return Some(Found::Item {
                item,
                key: DeclKey::from_item(item_key(ast, file, item)?),
                owner: None,
            });
        }
    }
    for field in ast.field_arena().iter() {
        if span_range(field.name_span).contains(offset) {
            let owner = field_owner(db, ast, field)?;
            return Some(Found::Field {
                field,
                key: field_key(ast, file, field),
                owner,
                visibility: field.visibility,
            });
        }
    }
    for variant in ast.variant_arena().iter() {
        if span_range(variant.name_span).contains(offset) {
            let (owner, visibility) = variant_owner(db, ast, variant)?;
            return Some(Found::Variant {
                variant,
                key: variant_key(ast, file, variant),
                owner,
                visibility,
            });
        }
    }
    let top_level: HashSet<seal_ast::ItemId> = ast.program().items().iter().copied().collect();
    for (id, item) in ast.item_arena().iter_enumerated() {
        let Some((kind, _, name_span)) = item_identity(item) else {
            continue;
        };
        // Top-level items were already considered, and skipping them keeps a
        // nested item's key from counting itself twice.
        if top_level.contains(&id) {
            continue;
        }
        if !span_range(name_span).contains(offset) {
            continue;
        }
        let key = nested_item_key(ast, file, item, kind)?;
        let owner = nested_owner(db, ast, text, item)?;
        return Some(Found::Item {
            item,
            key,
            owner: Some(owner),
        });
    }
    None
}

/// Returns the declaration `key` names, across items and nested members.
pub(crate) fn find_decl_by_key<'a>(
    db: &RootDatabase,
    ast: &'a Ast,
    file: FileId,
    text: &str,
    key: &DeclKey,
) -> Option<Found<'a>> {
    for id in ast.program().items() {
        let item = ast.item(*id);
        if item_identity(item).is_none() {
            continue;
        };
        if DeclKey::from_item(item_key(ast, file, item)?) == *key {
            return Some(Found::Item {
                item,
                key: *key,
                owner: None,
            });
        }
    }
    for field in ast.field_arena().iter() {
        if field_key(ast, file, field) == *key {
            return Some(Found::Field {
                field,
                key: *key,
                owner: field_owner(db, ast, field)?,
                visibility: field.visibility,
            });
        }
    }
    for variant in ast.variant_arena().iter() {
        if variant_key(ast, file, variant) == *key {
            let (owner, visibility) = variant_owner(db, ast, variant)?;
            return Some(Found::Variant {
                variant,
                key: *key,
                owner,
                visibility,
            });
        }
    }
    let top_level: HashSet<seal_ast::ItemId> = ast.program().items().iter().copied().collect();
    for (id, item) in ast.item_arena().iter_enumerated() {
        if top_level.contains(&id) {
            continue;
        }
        let Some((kind, _, _)) = item_identity(item) else {
            continue;
        };
        let Some(candidate) = nested_item_key(ast, file, item, kind) else {
            continue;
        };
        if candidate == *key {
            return Some(Found::Item {
                item,
                key: *key,
                owner: Some(nested_owner(db, ast, text, item)?),
            });
        }
    }
    None
}

/// Builds the model from a found declaration.
fn build_found(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    text: &str,
    found: Found<'_>,
    selection: TextRange,
) -> Option<Hover> {
    let parse = db.parse(file)?;
    let project = db.project();
    let package = db.package_of(file);
    let module_owner =
        package.map_or_else(String::new, |package| module_owner(db, &parse, package));
    let source = source_path(workspace, vfs, file);
    let owner = match &found {
        Found::Item { owner, .. } => owner.clone().unwrap_or_else(|| module_owner.clone()),
        Found::Field { owner, .. } | Found::Variant { owner, .. } => owner.clone(),
    };
    let nested = matches!(
        &found,
        Found::Item { owner: Some(_), .. } | Found::Field { .. } | Found::Variant { .. }
    );
    let owner = if nested {
        qualify_owner(&module_owner, &owner)
    } else {
        owner
    };
    let selection_span = span_range(found.selection_span());
    let macro_rules = match &found {
        Found::Item { item, .. } => match &item.kind {
            ItemKind::Macro(declaration) => Some(macro_presentation(declaration, text)),
            _ => None,
        },
        Found::Field { .. } | Found::Variant { .. } => None,
    };

    let (key, name, kind, signature, docs, visibility, attributes, deprecated, ty, init, mutable) =
        match found {
            Found::Item { item, key, .. } => {
                let (def, name, _) = item_identity(item)?;
                let kind = if def == DefKind::Function && owner != module_owner {
                    HoverKind::Method
                } else {
                    kind_of(def)
                };
                let signature = item_signature(db, &parse, text, item);
                (
                    key,
                    db.symbol_name(name).to_owned(),
                    kind,
                    signature,
                    item.docs,
                    ast_visibility(item.modifiers.visibility),
                    attributes(&parse, text, &item.attributes, item_cfg(item)),
                    deprecation(db, item.modifiers.deprecated, &item.attributes),
                    item_type(&parse, text, item),
                    item_initializer(&parse, text, item),
                    item_mutability(item),
                )
            }
            Found::Field {
                field,
                key,
                visibility,
                ..
            } => (
                key,
                db.symbol_name(field.name).to_owned(),
                HoverKind::Field,
                field_signature(text, field),
                field.docs,
                ast_visibility(visibility),
                attributes(&parse, text, &field.attributes, field.cfg),
                deprecation(db, field.deprecated, &field.attributes),
                Some(type_text(&parse, text, field.ty)),
                None,
                false,
            ),
            Found::Variant {
                variant,
                key,
                visibility,
                ..
            } => (
                key,
                db.symbol_name(variant.name).to_owned(),
                HoverKind::Variant,
                variant_signature(text, variant),
                variant.docs,
                ast_visibility(visibility),
                attributes(&parse, text, &variant.attributes, variant.cfg),
                deprecation(db, variant.deprecated, &variant.attributes),
                None,
                None,
                false,
            ),
        };
    let qualified = if owner.is_empty() {
        name.clone()
    } else {
        format!("{owner}::{name}")
    };
    let mut hover = Hover {
        range: selection,
        subject: HoverSubject::Declaration(key),
        kind,
        headline: qualified,
        signature: Some(HoverCode {
            language: "seal",
            text: signature,
        }),
        docs: None,
        facts: Vec::new(),
        sections: Vec::new(),
        actions: Vec::<HoverAction>::new(),
        truncated: false,
    };
    hover.docs = docs
        .and_then(|span| seal_lexer::docs::render(text, span))
        .map(|markdown| HoverDocs {
            markdown,
            truncated: false,
        });
    hover.facts.push(HoverFact::Kind(kind));
    if let Some(ty) = ty {
        hover.facts.push(HoverFact::Type(ty));
    }
    if let Some(init) = init {
        hover.facts.push(HoverFact::Initializer(init));
    }
    if mutable {
        hover.facts.push(HoverFact::Mutability(Mutability::Mutable));
    }
    if !matches!(
        kind,
        HoverKind::Method
            | HoverKind::TraitMethod
            | HoverKind::AssociatedType
            | HoverKind::AssociatedConst
            | HoverKind::Impl
    ) {
        hover.facts.push(HoverFact::Visibility(visibility));
    }
    hover.facts.push(HoverFact::DefinedIn(owner));
    if let Some(source) = source {
        hover.facts.push(HoverFact::Source(source));
    }
    if let Some(deprecated) = deprecated {
        hover.facts.push(HoverFact::Deprecated(deprecated));
    }
    if !attributes.is_empty() {
        hover.facts.push(HoverFact::Attributes(attributes));
    }
    if let (Some(project), Some(package)) = (project.as_ref(), package) {
        hover
            .facts
            .push(HoverFact::Origin(origin(project, package)));
    }
    if let Some(facts) = semantic_item(db, &key) {
        apply_semantics(db, &mut hover, &facts);
    } else if let Some(member) = semantic_member(db, &key) {
        apply_member_semantics(&mut hover, &member);
    }
    if let Some(rules) = macro_rules {
        apply_macro_rules(&mut hover, rules);
    }
    add_declaration_actions(&mut hover, key, kind, file, selection_span);
    if matches!(
        kind,
        HoverKind::Const | HoverKind::Static | HoverKind::AssociatedConst
    ) && !mutable
        && let Some(value) = db.declaration_value(file, key)
    {
        hover
            .facts
            .retain(|fact| !matches!(fact, HoverFact::Initializer(_)));
        set_fact(&mut hover, HoverFact::Value(value));
    }
    hover.facts.sort_by_key(fact_rank);
    Some(hover)
}

/// Builds hover for the `impl` keyword of an implementation block.
fn impl_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    parse: &Parse,
    text: &str,
    offset: u32,
) -> Option<Hover> {
    for id in parse.ast.program().items() {
        let item = parse.ast.item(*id);
        let ItemKind::Impl(declaration) = &item.kind else {
            continue;
        };
        let span = span_range(item.span);
        if offset < span.start || offset >= span.start.saturating_add(4) {
            continue;
        }
        if text.get(span.start as usize..span.start as usize + 4) != Some("impl") {
            continue;
        }
        let key = impl_key(db, &parse.ast, file, item);
        return Some(build_impl_hover(
            db,
            workspace,
            vfs,
            file,
            parse,
            text,
            item,
            declaration,
            key,
            TextRange::new(span.start, span.start + 4),
        ));
    }
    None
}

fn impl_key(db: &RootDatabase, ast: &Ast, file: FileId, item: &Item) -> DeclKey {
    let ordinal = ast
        .program()
        .items()
        .iter()
        .filter(|candidate| {
            let candidate = ast.item(**candidate);
            matches!(&candidate.kind, ItemKind::Impl(_)) && candidate.span.lo() < item.span.lo()
        })
        .count() as u32;
    DeclKey::from_item(ItemKey {
        file,
        kind: DefKind::Impl,
        name: db.symbols().intern("impl"),
        ordinal,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_impl_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    parse: &Parse,
    text: &str,
    item: &Item,
    declaration: &seal_ast::ImplDecl,
    key: DeclKey,
    selection: TextRange,
) -> Hover {
    let project = db.project();
    let package = db.package_of(file);
    let module_owner = package.map_or_else(String::new, |package| module_owner(db, parse, package));
    let self_ty = span_text(text, parse.ast.ty(declaration.self_ty).span)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let trait_ty = declaration.trait_ref.as_ref().and_then(|trait_ref| {
        span_text(text, trait_ref.span)
            .map(str::trim)
            .map(str::to_owned)
    });
    let owner = match &trait_ty {
        Some(trait_ty) => format!("impl {trait_ty} for {self_ty}"),
        None => format!("impl {self_ty}"),
    };
    let headline = qualify_owner(&module_owner, &owner);
    let mut hover = Hover {
        range: selection,
        subject: HoverSubject::Declaration(key),
        kind: HoverKind::Impl,
        headline,
        signature: Some(HoverCode {
            language: "seal",
            text: item_signature(db, parse, text, item),
        }),
        docs: item
            .docs
            .and_then(|span| seal_lexer::docs::render(text, span))
            .map(|markdown| HoverDocs {
                markdown,
                truncated: false,
            }),
        facts: Vec::new(),
        sections: Vec::new(),
        actions: Vec::new(),
        truncated: false,
    };
    hover.facts.push(HoverFact::Kind(HoverKind::Impl));
    hover.facts.push(HoverFact::SelfType(self_ty));
    if let Some(trait_ty) = trait_ty {
        hover.facts.push(HoverFact::Trait(trait_ty));
    }
    if let Some(deprecated) = deprecation(db, item.modifiers.deprecated, &item.attributes) {
        hover.facts.push(HoverFact::Deprecated(deprecated));
    }
    let attributes = attributes(parse, text, &item.attributes, item_cfg(item));
    if !attributes.is_empty() {
        hover.facts.push(HoverFact::Attributes(attributes));
    }
    hover.facts.push(HoverFact::DefinedIn(module_owner));
    if let Some(source) = source_path(workspace, vfs, file) {
        hover.facts.push(HoverFact::Source(source));
    }
    if let (Some(project), Some(package)) = (project.as_ref(), package) {
        hover
            .facts
            .push(HoverFact::Origin(origin(project, package)));
    }

    let mut methods = Vec::new();
    let mut hidden_methods = 0;
    for id in &declaration.functions {
        if methods.len() == MAX_MEMBER_ITEMS {
            hidden_methods += 1;
            continue;
        }
        let member = parse.ast.item(*id);
        methods.push(HoverEntry {
            label: item_signature(db, parse, text, member),
            kind: Some(HoverKind::Method),
            visibility: Some(ast_visibility(member.modifiers.visibility)),
        });
    }
    let mut assoc = Vec::new();
    let mut hidden_assoc = 0;
    for id in &declaration.assoc_types {
        if assoc.len() == MAX_MEMBER_ITEMS {
            hidden_assoc += 1;
            continue;
        }
        let member = parse.ast.item(*id);
        assoc.push(HoverEntry {
            label: item_signature(db, parse, text, member),
            kind: Some(HoverKind::AssociatedType),
            visibility: Some(ast_visibility(member.modifiers.visibility)),
        });
    }
    push_section(&mut hover, SectionTitle::Methods, methods, hidden_methods);
    push_section(
        &mut hover,
        SectionTitle::AssociatedTypes,
        assoc,
        hidden_assoc,
    );
    hover.facts.sort_by_key(fact_rank);
    hover
}

fn qualify_owner(module: &str, owner: &str) -> String {
    if module.is_empty() {
        owner.to_owned()
    } else if owner.is_empty() {
        module.to_owned()
    } else {
        format!("{module}::{owner}")
    }
}

/// Returns the code block that describes a macro declaration.
///
/// The shape comes from `signature(...)`; a macro that declares none takes raw
/// tokens, and the block says so instead of inventing a parameter list.
fn macro_signature_block(name: &str, facts: &MacroFacts) -> String {
    match &facts.signature {
        Some(signature) => format!("macro {name}({})", signature.text),
        None => format!("macro {name}(tokens)"),
    }
}

fn semantic_item(db: &RootDatabase, key: &DeclKey) -> Option<ItemFacts> {
    crate::facts::item_facts(db, key)
}

fn semantic_member(db: &RootDatabase, key: &DeclKey) -> Option<MemberFacts> {
    let package = db.package_of(key.file)?;
    db.package_semantics(package)?.member(key).cloned()
}

fn apply_member_semantics(hover: &mut Hover, member: &MemberFacts) {
    if let Some(signature) = &member.signature
        && !signature.contains("<error>")
    {
        hover.signature = Some(HoverCode {
            language: "seal",
            text: signature.clone(),
        });
    }
    if let Some(ty) = &member.ty {
        set_fact(hover, HoverFact::Type(ty.clone()));
    }
    if let Some(deprecation) = &member.deprecation {
        set_fact(
            hover,
            HoverFact::Deprecated(HoverDeprecation {
                since: deprecation.since.clone(),
                note: deprecation.note.clone(),
                replacement: deprecation.replacement.clone(),
            }),
        );
    }
    if let Some(cfg) = &member.cfg
        && !hover
            .facts
            .iter()
            .any(|fact| matches!(fact, HoverFact::Attributes(_)))
    {
        set_fact(hover, HoverFact::Attributes(vec![cfg.clone()]));
    }
}

fn apply_semantics(db: &RootDatabase, hover: &mut Hover, facts: &ItemFacts) {
    if let Some(signature) = &facts.signature {
        // A declaration whose package cannot resolve every parameter keeps the
        // syntactic signature: mixing a resolved return type with an error
        // parameter would describe a different declaration.
        if !signature.contains("<error>") {
            hover.signature = Some(HoverCode {
                language: "seal",
                text: signature.clone(),
            });
        }
    }
    if let Some(ty) = &facts.ty {
        set_fact(hover, HoverFact::Type(ty.clone()));
    }
    if let Some(deprecation) = &facts.deprecation {
        set_fact(
            hover,
            HoverFact::Deprecated(HoverDeprecation {
                since: deprecation.since.clone(),
                note: deprecation.note.clone(),
                replacement: deprecation.replacement.clone(),
            }),
        );
    }
    if let Some(cfg) = &facts.cfg {
        if !hover
            .facts
            .iter()
            .any(|fact| matches!(fact, HoverFact::Attributes(_)))
        {
            set_fact(hover, HoverFact::Attributes(vec![cfg.clone()]));
        }
    }
    if !facts.generics.is_empty() {
        set_fact(hover, HoverFact::Generics(facts.generics.clone()));
    }
    if let Some(layout) = facts.layout {
        set_fact(
            hover,
            HoverFact::Layout(LayoutFact {
                size: layout.size,
                align: layout.align,
            }),
        );
    }
    if let Some(macro_facts) = &facts.macro_facts {
        hover.kind = HoverKind::Macro;
        // The declaration is described by the shape a caller writes, never by
        // the implementation signature: `input: Invocation` is the macro's own
        // binding, not something anyone types at a call site.
        hover.signature = Some(HoverCode {
            language: "seal",
            text: macro_signature_block(&facts.name, macro_facts),
        });
        set_fact(hover, HoverFact::Kind(HoverKind::Macro));
        set_fact(hover, HoverFact::Category("supermacro".to_owned()));
        set_fact(hover, HoverFact::MacroForm(macro_facts.form.clone()));
        if let Some(mode) = &macro_facts.mode {
            set_fact(hover, HoverFact::MacroMode(mode.clone()));
        }
        set_fact(hover, HoverFact::MacroGrants(macro_facts.grants.clone()));
        set_fact(
            hover,
            HoverFact::MacroBudget {
                steps: macro_facts.step_limit,
                heap: macro_facts.heap_bytes,
            },
        );
        if !macro_facts.helpers.is_empty() {
            set_fact(hover, HoverFact::MacroHelpers(macro_facts.helpers.clone()));
        }
        if let Some(api) = macro_facts.api {
            set_fact(hover, HoverFact::MacroApi(api));
        }
    }
    if !matches!(
        hover.kind,
        HoverKind::Struct | HoverKind::Union | HoverKind::Enum | HoverKind::Trait | HoverKind::Impl
    ) {
        return;
    }
    if !facts.supertraits.is_empty() {
        set_fact(hover, HoverFact::Supertraits(facts.supertraits.clone()));
    }
    let mut fields = Vec::new();
    let mut variants = Vec::new();
    let mut methods = Vec::new();
    let mut required = Vec::new();
    let mut defaults = Vec::new();
    let mut assoc = Vec::new();
    let mut assoc_consts = Vec::new();
    let mut hidden_fields = 0;
    let mut hidden_variants = 0;
    let mut hidden_methods = 0;
    let mut hidden_required = 0;
    let mut hidden_defaults = 0;
    let mut hidden_assoc = 0;
    let mut hidden_assoc_consts = 0;
    for member in &facts.members {
        let entry = HoverEntry {
            label: member_label(member),
            kind: Some(member_hover_kind(member.kind)),
            visibility: Some(member.visibility),
        };
        match member.kind {
            MemberKind::Field if fields.len() < MAX_MEMBER_ITEMS => fields.push(entry),
            MemberKind::Field => hidden_fields += 1,
            MemberKind::Variant if variants.len() < MAX_MEMBER_ITEMS => variants.push(entry),
            MemberKind::Variant => hidden_variants += 1,
            MemberKind::TraitMethod if hover.kind == HoverKind::Trait && !member.has_body => {
                if required.len() < MAX_MEMBER_ITEMS {
                    required.push(entry);
                } else {
                    hidden_required += 1;
                }
            }
            MemberKind::TraitMethod if hover.kind == HoverKind::Trait => {
                if defaults.len() < MAX_MEMBER_ITEMS {
                    defaults.push(entry);
                } else {
                    hidden_defaults += 1;
                }
            }
            MemberKind::TraitMethod | MemberKind::ImplMethod
                if methods.len() < MAX_MEMBER_ITEMS =>
            {
                methods.push(entry);
            }
            MemberKind::TraitMethod | MemberKind::ImplMethod => hidden_methods += 1,
            MemberKind::AssocType if assoc.len() < MAX_MEMBER_ITEMS => assoc.push(entry),
            MemberKind::AssocType => hidden_assoc += 1,
            MemberKind::AssocConst if assoc_consts.len() < MAX_MEMBER_ITEMS => {
                assoc_consts.push(entry);
            }
            MemberKind::AssocConst => hidden_assoc_consts += 1,
        }
    }
    push_section(hover, SectionTitle::Fields, fields, hidden_fields);
    push_section(hover, SectionTitle::Variants, variants, hidden_variants);
    push_section(hover, SectionTitle::Methods, methods, hidden_methods);
    push_section(
        hover,
        SectionTitle::RequiredMethods,
        required,
        hidden_required,
    );
    push_section(
        hover,
        SectionTitle::DefaultMethods,
        defaults,
        hidden_defaults,
    );
    push_section(hover, SectionTitle::AssociatedTypes, assoc, hidden_assoc);
    push_section(
        hover,
        SectionTitle::AssociatedConstants,
        assoc_consts,
        hidden_assoc_consts,
    );
    if let Some(expanded) = &facts.expanded_from {
        hover.facts.push(HoverFact::ExpandedFrom(ExpansionFact {
            macro_name: expanded.macro_name.clone(),
            call: call_excerpt(db, expanded.call_file, expanded.call_range),
            chain: expanded.chain.clone(),
        }));
    }
    if !facts.traits.is_empty() {
        let entries = facts
            .traits
            .iter()
            .take(MAX_MEMBER_ITEMS)
            .map(|name| HoverEntry {
                label: name.clone(),
                kind: Some(HoverKind::Trait),
                visibility: None,
            })
            .collect();
        let hidden = facts.traits.len().saturating_sub(MAX_MEMBER_ITEMS);
        push_section(hover, SectionTitle::TraitImplementations, entries, hidden);
    }
}

const MAX_MEMBER_ITEMS: usize = 20;

const MAX_MACRO_RULES: usize = 8;

/// The parts of a macro declaration that hover presents.
struct MacroPresentation {
    output: String,
    rules: usize,
    matchers: Vec<String>,
    entries: Vec<HoverEntry>,
    hidden: usize,
}

fn macro_presentation(declaration: &seal_ast::MacroDecl, text: &str) -> MacroPresentation {
    let mut matchers = Vec::new();
    let mut entries = Vec::new();
    let mut hidden = 0usize;
    for (index, rule) in declaration.rules.iter().enumerate() {
        let matcher = span_text(text, rule.matcher.span())
            .map(one_line)
            .unwrap_or_default();
        let template = match (rule.template.first(), rule.template.last()) {
            (Some(first), Some(last)) => span_text(text, first.span().cover(last.span()))
                .map(one_line)
                .unwrap_or_default(),
            _ => String::new(),
        };
        if matchers.len() < MAX_MACRO_RULES {
            matchers.push(matcher.clone());
        }
        if entries.len() < MAX_MACRO_RULES {
            entries.push(HoverEntry {
                label: format!("rule {index}: {matcher} => {template}"),
                kind: None,
                visibility: None,
            });
        } else {
            hidden += 1;
        }
    }
    if declaration.rules.len() > MAX_MACRO_RULES {
        matchers.push(format!(
            "+{} more",
            declaration.rules.len() - MAX_MACRO_RULES
        ));
    }
    MacroPresentation {
        output: declaration.kind.as_str().to_owned(),
        rules: declaration.rules.len(),
        matchers,
        entries,
        hidden,
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns a one-line excerpt of a macro call for the `Expanded from` fact.
fn call_excerpt(db: &RootDatabase, file: FileId, range: TextRange) -> String {
    let Some(text) = db.text(file) else {
        return String::new();
    };
    let text = text.as_ref();
    let Some(call) = text.get(range.start as usize..range.end as usize) else {
        return String::new();
    };
    let mut excerpt = call.split_whitespace().collect::<Vec<_>>().join(" ");
    const MAX_CALL_CHARS: usize = 120;
    if excerpt.chars().count() > MAX_CALL_CHARS {
        excerpt = excerpt.chars().take(MAX_CALL_CHARS).collect();
        excerpt.push('…');
    }
    excerpt
}

fn apply_macro_rules(hover: &mut Hover, presentation: MacroPresentation) {
    hover
        .facts
        .push(HoverFact::Category("declarative".to_owned()));
    hover.facts.push(HoverFact::Output(presentation.output));
    hover.facts.push(HoverFact::Rules(presentation.rules));
    if !presentation.matchers.is_empty() {
        hover.facts.push(HoverFact::Matchers(presentation.matchers));
    }
    push_section(
        hover,
        SectionTitle::Rules,
        presentation.entries,
        presentation.hidden,
    );
}

fn add_declaration_actions(
    hover: &mut Hover,
    key: DeclKey,
    kind: HoverKind,
    file: FileId,
    range: TextRange,
) {
    if range.is_empty() {
        return;
    }
    let target = HoverSubject::Declaration(key);
    hover.actions.push(HoverAction {
        kind: HoverActionKind::Definition,
        label: "Go to definition".to_owned(),
        target: target.clone(),
        file: Some(file),
        range,
    });
    if matches!(
        kind,
        HoverKind::Struct
            | HoverKind::Union
            | HoverKind::Enum
            | HoverKind::OpaqueType
            | HoverKind::TypeAlias
    ) {
        hover.actions.push(HoverAction {
            kind: HoverActionKind::TypeDefinition,
            label: "Go to type definition".to_owned(),
            target,
            file: Some(file),
            range,
        });
    }
}

fn push_section(
    hover: &mut Hover,
    title: SectionTitle,
    mut entries: Vec<HoverEntry>,
    hidden: usize,
) {
    if entries.is_empty() {
        return;
    }
    if hidden > 0 {
        entries.push(HoverEntry {
            label: format!("+{hidden} more"),
            kind: None,
            visibility: None,
        });
    }
    hover.sections.push(HoverSection { title, entries });
}

fn member_label(member: &seal_ide_db::MemberFacts) -> String {
    if let Some(signature) = &member.signature {
        if !signature.contains("<error>") {
            return signature.clone();
        }
    }
    match &member.ty {
        Some(ty) => format!("{}: {ty}", member.name),
        None => member.name.clone(),
    }
}

fn member_hover_kind(kind: MemberKind) -> HoverKind {
    match kind {
        MemberKind::Field => HoverKind::Field,
        MemberKind::Variant => HoverKind::Variant,
        MemberKind::TraitMethod => HoverKind::TraitMethod,
        MemberKind::AssocType => HoverKind::AssociatedType,
        MemberKind::AssocConst => HoverKind::AssociatedConst,
        MemberKind::ImplMethod => HoverKind::Method,
    }
}

fn set_fact(hover: &mut Hover, fact: HoverFact) {
    let rank = fact_rank(&fact);
    if let Some(position) = hover
        .facts
        .iter()
        .position(|current| fact_rank(current) == rank)
    {
        hover.facts[position] = fact;
    } else {
        hover.facts.push(fact);
    }
}

fn fact_rank(fact: &HoverFact) -> usize {
    match fact {
        HoverFact::Kind(_) => 0,
        HoverFact::Type(_) => 1,
        HoverFact::Value(_) => 2,
        HoverFact::Initializer(_) => 3,
        HoverFact::Mutability(_) => 4,
        HoverFact::BindingMode(_) => 5,
        HoverFact::Visibility(_) => 6,
        HoverFact::Scope(_) => 7,
        HoverFact::ItemCount(_) => 8,
        HoverFact::Alias(_) => 9,
        HoverFact::DefinedIn(_) => 10,
        HoverFact::Source(_) => 11,
        HoverFact::Deprecated(_) => 12,
        HoverFact::Attributes(_) => 13,
        HoverFact::Origin(_) => 14,
        HoverFact::Generics(_) => 15,
        HoverFact::InferredArguments(_) => 16,
        HoverFact::Resolution(_) => 17,
        HoverFact::Layout(_) => 18,
        HoverFact::ExpandedFrom(_) => 19,
        HoverFact::SelfType(_) => 20,
        HoverFact::Trait(_) => 21,
        HoverFact::Supertraits(_) => 22,
        HoverFact::Dispatch(_) => 23,
        HoverFact::Category(_) => 24,
        HoverFact::Output(_) => 25,
        HoverFact::Rules(_) => 26,
        HoverFact::Matchers(_) => 27,
        HoverFact::MatchedRule(_) => 28,
        HoverFact::MacroForm(_) => 29,
        HoverFact::MacroMode(_) => 30,
        HoverFact::MacroGrants(_) => 31,
        HoverFact::MacroBudget { .. } => 32,
        HoverFact::MacroHelpers(_) => 33,
        HoverFact::MacroFailure(_) => 34,
        HoverFact::MacroApi(_) => 35,
        HoverFact::MacroInvocation(_) => 36,
        HoverFact::GeneratedIn(_) => 37,
    }
}

pub(crate) fn semantic_member_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    offset: u32,
) -> Option<Hover> {
    let snapshot = db.semantic_snapshot(file)?;
    if let Some(method) = snapshot.file.method_at(offset) {
        let mut hover = match method.target {
            Some(target) => hover_at_key(db, workspace, vfs, target, method.range)
                .unwrap_or_else(|| synthetic_method_hover(method)),
            None => synthetic_method_hover(method),
        };
        if let Some(receiver) = &method.receiver {
            set_fact(&mut hover, HoverFact::Type(receiver.clone()));
        }
        if !method.substitutions.is_empty() {
            set_fact(
                &mut hover,
                HoverFact::InferredArguments(method.substitutions.clone()),
            );
        }
        set_fact(&mut hover, HoverFact::Dispatch(method.dispatch));
        set_fact(
            &mut hover,
            HoverFact::Origin(match method.origin {
                seal_ide_db::Origin::Workspace => Origin::Workspace,
                seal_ide_db::Origin::Dependency => Origin::Dependency,
                seal_ide_db::Origin::Stdlib => Origin::Stdlib,
                seal_ide_db::Origin::Intrinsic => Origin::Intrinsic,
            }),
        );
        hover.facts.sort_by_key(fact_rank);
        return Some(hover);
    }
    if let Some(field) = snapshot.file.field_at(offset) {
        let mut hover = hover_at_key(db, workspace, vfs, field.target, field.range)?;
        set_fact(&mut hover, HoverFact::Type(field.ty.clone()));
        if let Some(layout) = field.owner_layout {
            set_fact(
                &mut hover,
                HoverFact::Layout(LayoutFact {
                    size: layout.size,
                    align: layout.align,
                }),
            );
        }
        hover.headline = format!("{}::{}", field.owner, field.name);
        hover.facts.sort_by_key(fact_rank);
        return Some(hover);
    }
    if let Some(variant) = snapshot.file.variant_at(offset) {
        return hover_at_key(db, workspace, vfs, variant.target, variant.range);
    }
    if let Some(constant) = snapshot.file.const_at(offset) {
        return constant_use_hover(db, workspace, vfs, constant);
    }
    if let Some(call) = snapshot.file.supermacro_call_at(offset) {
        let mut hover = hover_at_key(db, workspace, vfs, call.target, call.range)?;
        hover.subject = HoverSubject::MacroCall;
        hover.kind = HoverKind::Macro;
        if let Some(item) = semantic_item(db, &call.target)
            && let Some(macro_facts) = &item.macro_facts
        {
            hover.signature = Some(HoverCode {
                language: "seal",
                text: macro_signature_block(&item.name, macro_facts),
            });
        }
        set_fact(&mut hover, HoverFact::Kind(HoverKind::Macro));
        set_fact(&mut hover, HoverFact::Category("supermacro".to_owned()));
        set_fact(&mut hover, HoverFact::MacroForm(call.form.clone()));
        set_fact(&mut hover, HoverFact::MacroMode(call.mode.clone()));
        set_fact(&mut hover, HoverFact::MacroGrants(call.grants.clone()));
        set_fact(
            &mut hover,
            HoverFact::MacroBudget {
                steps: call.step_limit,
                heap: call.heap_limit,
            },
        );
        set_fact(
            &mut hover,
            HoverFact::MacroInvocation(format!(
                "{} · spent {} steps, {} tokens, {} host calls, {} expansions",
                call.position, call.steps, call.tokens, call.host_calls, call.expansions
            )),
        );
        if call.failed {
            set_fact(
                &mut hover,
                HoverFact::MacroFailure("the invocation refused the call".to_owned()),
            );
        }
        if call.diagnostics > 0 {
            hover.facts.push(HoverFact::MacroFailure(format!(
                "{} diagnostics",
                call.diagnostics
            )));
        }
        hover.facts.sort_by_key(fact_rank);
        return Some(hover);
    }
    if let Some(call) = snapshot.file.call_at(offset) {
        let mut hover = hover_at_key(db, workspace, vfs, call.target, call.range)?;
        if !call.substitutions.is_empty() {
            set_fact(
                &mut hover,
                HoverFact::InferredArguments(call.substitutions.clone()),
            );
        }
        set_fact(
            &mut hover,
            HoverFact::Origin(match call.origin {
                seal_ide_db::Origin::Workspace => Origin::Workspace,
                seal_ide_db::Origin::Dependency => Origin::Dependency,
                seal_ide_db::Origin::Stdlib => Origin::Stdlib,
                seal_ide_db::Origin::Intrinsic => Origin::Intrinsic,
            }),
        );
        hover.facts.sort_by_key(fact_rank);
        return Some(hover);
    }
    None
}

/// Builds hover for one read of an associated constant.
///
/// The read resolves to the implementation that answers it, so the declaration
/// hover already carries the value when one exists, and the trait's declaration
/// when the read is still open over a parameter.
fn constant_use_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    constant: &seal_ide_db::ConstUseFacts,
) -> Option<Hover> {
    let mut hover = hover_at_key(db, workspace, vfs, constant.target, constant.range)?;
    if let Some(ty) = &constant.ty {
        set_fact(&mut hover, HoverFact::Type(ty.clone()));
    }
    hover.facts.sort_by_key(fact_rank);
    Some(hover)
}

fn synthetic_method_hover(method: &seal_ide_db::MethodFacts) -> Hover {
    Hover {
        range: method.range,
        subject: HoverSubject::Expression,
        kind: HoverKind::Method,
        headline: method.name.clone(),
        signature: method_signature(method),
        docs: None,
        facts: vec![HoverFact::Kind(HoverKind::Method)],
        sections: Vec::new(),
        actions: Vec::new(),
        truncated: false,
    }
}

fn method_signature(method: &seal_ide_db::MethodFacts) -> Option<HoverCode> {
    let mut parameters = Vec::new();
    if let Some(receiver) = &method.receiver {
        parameters.push(format!("self: {receiver}"));
    }
    parameters.extend(method.arguments.iter().cloned());
    let parameters = parameters.join(", ");
    let ret = method
        .return_ty
        .as_ref()
        .map_or(String::new(), |ret| format!(" -> {ret}"));
    Some(HoverCode {
        language: "seal",
        text: format!("func {}({parameters}){ret}", method.name),
    })
}

fn hover_at_key(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    key: DeclKey,
    selection: TextRange,
) -> Option<Hover> {
    let parse = db.parse(key.file)?;
    let text = db.text(key.file)?;
    let text = text.as_ref();
    let found = find_decl_by_key(db, &parse.ast, key.file, text, &key)?;
    build_found(db, workspace, vfs, key.file, text, found, selection)
}

fn module_owner(db: &RootDatabase, parse: &Parse, package: usize) -> String {
    let path = parse.ast.program().items().iter().find_map(|id| {
        let seal_ast::ItemKind::Module(declaration) = &parse.ast.item(*id).kind else {
            return None;
        };
        Some(&declaration.path)
    });
    let Some(path) = path.filter(|path| !path.is_empty()) else {
        return db
            .project()
            .and_then(|project| project.packages.get(package))
            .map_or_else(String::new, |package| package.name.clone());
    };
    path.iter()
        .map(|segment| db.symbol_name(*segment))
        .collect::<Vec<_>>()
        .join("::")
}

fn item_identity(item: &Item) -> Option<(DefKind, seal_symbol::Symbol, Span)> {
    let (kind, name, span) = match &item.kind {
        ItemKind::Func(function) => (DefKind::Function, function.name, function.name_span),
        ItemKind::Const(constant) => (DefKind::Const, constant.name, constant.name_span),
        ItemKind::Static(stat) => (DefKind::Static, stat.name, stat.name_span),
        ItemKind::Struct(structure) => (DefKind::Struct, structure.name, structure.name_span),
        ItemKind::Union(union) => (DefKind::Union, union.name, union.name_span),
        ItemKind::OpaqueType(opaque) => (DefKind::OpaqueType, opaque.name, opaque.name_span),
        ItemKind::TypeAlias(alias) => (DefKind::TypeAlias, alias.name, alias.name_span),
        ItemKind::Enum(enumeration) => (DefKind::Enum, enumeration.name, enumeration.name_span),
        ItemKind::Trait(trait_decl) => (DefKind::Trait, trait_decl.name, trait_decl.name_span),
        ItemKind::TraitMethod(method) => (DefKind::TraitMethod, method.name, method.name_span),
        ItemKind::AssocTypeDecl(associated) => {
            (DefKind::AssocType, associated.name, associated.name_span)
        }
        ItemKind::AssocConst(associated) => {
            (DefKind::AssocConst, associated.name, associated.name_span)
        }
        ItemKind::ExternFunc(function) => {
            (DefKind::ExternFunction, function.name, function.name_span)
        }
        ItemKind::ExternStatic(stat) => (DefKind::ExternStatic, stat.name, stat.name_span),
        ItemKind::Macro(declaration) => (DefKind::Macro, declaration.name, declaration.name_span),
        ItemKind::Module(_)
        | ItemKind::Use(_)
        | ItemKind::Impl(_)
        | ItemKind::ExternBlock(_)
        | ItemKind::MacroCall(_)
        | ItemKind::Error => return None,
    };
    Some((kind, name, span))
}

fn item_name(item: &Item) -> Option<seal_symbol::Symbol> {
    item_identity(item).map(|(_, name, _)| name)
}

fn item_key(ast: &Ast, file: FileId, item: &Item) -> Option<ItemKey> {
    let (kind, name, _) = item_identity(item)?;
    let mut ordinal = 0u32;
    for id in ast.program().items() {
        let candidate = ast.item(*id);
        let Some((candidate_kind, candidate_name, _)) = item_identity(candidate) else {
            continue;
        };
        if candidate_kind != kind || candidate_name != name {
            continue;
        }
        if std::ptr::eq(candidate, item) {
            return Some(ItemKey {
                file,
                kind,
                name,
                ordinal,
            });
        }
        ordinal += 1;
    }
    None
}

fn nested_item_key(ast: &Ast, file: FileId, item: &Item, kind: DefKind) -> Option<DeclKey> {
    let name = item_name(item)?;
    if let Some(member) = member_kind(kind) {
        return Some(DeclKey::member(
            file,
            member,
            name,
            member_ordinal(ast, item, member),
        ));
    }
    if !matches!(kind, DefKind::ExternFunction | DefKind::ExternStatic) {
        return None;
    }
    let ordinal = ast
        .item_arena()
        .iter()
        .filter_map(item_identity)
        .filter(|(candidate_kind, candidate_name, span)| {
            *candidate_kind == kind && *candidate_name == name && span.lo() < item.span.lo()
        })
        .count() as u32;
    Some(DeclKey::from_item(ItemKey {
        file,
        kind,
        name,
        ordinal,
    }))
}

fn member_kind(kind: DefKind) -> Option<MemberKind> {
    match kind {
        DefKind::TraitMethod => Some(MemberKind::TraitMethod),
        DefKind::AssocType => Some(MemberKind::AssocType),
        DefKind::AssocConst => Some(MemberKind::AssocConst),
        DefKind::Function => Some(MemberKind::ImplMethod),
        _ => None,
    }
}

fn member_ordinal(ast: &Ast, item: &Item, kind: MemberKind) -> u32 {
    let Some(name) = item_name(item) else {
        return 0;
    };
    let top_level: HashSet<seal_ast::ItemId> = ast.program().items().iter().copied().collect();
    let mut ordinal = 0u32;
    for (id, candidate) in ast.item_arena().iter_enumerated() {
        if kind == MemberKind::ImplMethod && top_level.contains(&id) {
            continue;
        }
        let Some((candidate_kind, candidate_name, _)) = item_identity(candidate) else {
            continue;
        };
        if candidate_kind == def_kind(kind)
            && candidate_name == name
            && candidate.span.lo() < item.span.lo()
        {
            ordinal += 1;
        }
    }
    ordinal
}

fn def_kind(kind: MemberKind) -> DefKind {
    match kind {
        MemberKind::Field => DefKind::Field,
        MemberKind::Variant => DefKind::Variant,
        MemberKind::TraitMethod => DefKind::TraitMethod,
        MemberKind::AssocType => DefKind::AssocType,
        MemberKind::AssocConst => DefKind::AssocConst,
        MemberKind::ImplMethod => DefKind::Function,
    }
}

fn field_key(ast: &Ast, file: FileId, field: &FieldDecl) -> DeclKey {
    let ordinal = ast
        .field_arena()
        .iter()
        .filter(|candidate| candidate.name == field.name && candidate.span.lo() < field.span.lo())
        .count() as u32;
    DeclKey::member(file, MemberKind::Field, field.name, ordinal)
}

fn variant_key(ast: &Ast, file: FileId, variant: &VariantDecl) -> DeclKey {
    let ordinal = ast
        .variant_arena()
        .iter()
        .filter(|candidate| {
            candidate.name == variant.name && candidate.span.lo() < variant.span.lo()
        })
        .count() as u32;
    DeclKey::member(file, MemberKind::Variant, variant.name, ordinal)
}

fn field_owner(db: &RootDatabase, ast: &Ast, field: &FieldDecl) -> Option<String> {
    for id in ast.program().items() {
        let item = ast.item(*id);
        match &item.kind {
            ItemKind::Struct(structure)
                if structure
                    .fields
                    .iter()
                    .any(|id| std::ptr::eq(ast.field(*id), field)) =>
            {
                return Some(db.symbol_name(structure.name).to_owned());
            }
            ItemKind::Union(union)
                if union
                    .fields
                    .iter()
                    .any(|id| std::ptr::eq(ast.field(*id), field)) =>
            {
                return Some(db.symbol_name(union.name).to_owned());
            }
            ItemKind::Enum(enumeration) => {
                for variant_id in &enumeration.variants {
                    let variant = ast.variant(*variant_id);
                    if let VariantFieldList::Named(fields) = &variant.fields {
                        if fields.iter().any(|id| std::ptr::eq(ast.field(*id), field)) {
                            return Some(format!(
                                "{}::{}",
                                db.symbol_name(enumeration.name),
                                db.symbol_name(variant.name)
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn variant_owner(
    db: &RootDatabase,
    ast: &Ast,
    variant: &VariantDecl,
) -> Option<(String, AstVisibility)> {
    for id in ast.program().items() {
        let item = ast.item(*id);
        if let ItemKind::Enum(enumeration) = &item.kind {
            if enumeration
                .variants
                .iter()
                .any(|id| std::ptr::eq(ast.variant(*id), variant))
            {
                return Some((
                    db.symbol_name(enumeration.name).to_owned(),
                    item.modifiers.visibility,
                ));
            }
        }
    }
    None
}

fn nested_owner(db: &RootDatabase, ast: &Ast, text: &str, item: &Item) -> Option<String> {
    for id in ast.program().items() {
        let parent = ast.item(*id);
        match &parent.kind {
            ItemKind::Trait(trait_decl) => {
                if trait_decl
                    .methods
                    .iter()
                    .any(|id| std::ptr::eq(ast.item(*id), item))
                    || trait_decl
                        .assoc_types
                        .iter()
                        .any(|id| std::ptr::eq(ast.item(*id), item))
                    || trait_decl
                        .assoc_consts
                        .iter()
                        .any(|id| std::ptr::eq(ast.item(*id), item))
                {
                    return Some(db.symbol_name(trait_decl.name).to_owned());
                }
            }
            ItemKind::Impl(implementation) => {
                if implementation
                    .functions
                    .iter()
                    .any(|id| std::ptr::eq(ast.item(*id), item))
                    || implementation
                        .assoc_types
                        .iter()
                        .any(|id| std::ptr::eq(ast.item(*id), item))
                    || implementation
                        .assoc_consts
                        .iter()
                        .any(|id| std::ptr::eq(ast.item(*id), item))
                {
                    let self_ty = span_text(text, ast.ty(implementation.self_ty).span)
                        .map(str::trim)
                        .unwrap_or_default();
                    let owner = match &implementation.trait_ref {
                        Some(trait_ref) => {
                            let trait_ty = span_text(text, trait_ref.span)
                                .map(str::trim)
                                .unwrap_or_default();
                            format!("impl {trait_ty} for {self_ty}")
                        }
                        None => format!("impl {self_ty}"),
                    };
                    return Some(owner);
                }
            }
            ItemKind::ExternBlock(block)
                if block
                    .items
                    .iter()
                    .any(|id| std::ptr::eq(ast.item(*id), item)) =>
            {
                return Some(format!("extern \"{}\"", db.symbol_name(block.abi)));
            }
            _ => {}
        }
    }
    None
}

fn item_cfg(item: &Item) -> Option<seal_ast::CfgExprId> {
    item.attributes
        .iter()
        .find_map(seal_ast::Attribute::cfg_expression)
        .or(item.modifiers.cfg)
}

fn attributes(
    parse: &Parse,
    text: &str,
    attributes: &[seal_ast::Attribute],
    cfg: Option<seal_ast::CfgExprId>,
) -> Vec<String> {
    let mut result: Vec<String> = attributes
        .iter()
        .filter_map(|attribute| span_text(text, attribute.span))
        .map(str::trim)
        .filter(|attribute| !attribute.is_empty() && !attribute.starts_with("@cfg"))
        .map(str::to_owned)
        .collect();
    if let Some(cfg) = cfg {
        if let Some(snippet) = span_text(text, parse.ast.cfg_expr(cfg).span) {
            let value = format!("cfg({})", snippet.trim());
            if !result.iter().any(|entry| entry == &value) {
                result.push(value);
            }
        }
    }
    result
}

fn deprecation(
    db: &RootDatabase,
    value: Option<Deprecation>,
    attributes: &[seal_ast::Attribute],
) -> Option<HoverDeprecation> {
    if let Some(value) = value {
        return Some(HoverDeprecation {
            since: db.symbol_name(value.since).to_owned(),
            note: value.note.map(|note| db.symbol_name(note).to_owned()),
            replacement: value
                .replacement
                .map(|replacement| db.symbol_name(replacement).to_owned()),
        });
    }
    let attribute = attributes
        .iter()
        .find(|attribute| db.symbol_name(attribute.name) == "deprecated")?;
    let mut since = String::new();
    let mut note = None;
    let mut replacement = None;
    for argument in &attribute.args.as_ref()?.args {
        let AttributeArg::Named { name, value, .. } = argument else {
            continue;
        };
        let AttributeValueKind::Literal(Literal::Str(text)) = value.kind else {
            continue;
        };
        let text = db.symbol_name(text).to_owned();
        match db.symbol_name(*name) {
            "since" => since = text,
            "note" => note = Some(text),
            "replacement" => replacement = Some(text),
            _ => {}
        }
    }
    (!since.is_empty() || note.is_some() || replacement.is_some()).then_some(HoverDeprecation {
        since,
        note,
        replacement,
    })
}

/// Returns the declaration's source spelling, without its body.
///
/// Hover and signature help share it: the text is the declaration's own syntax,
/// so it stays readable exactly when the semantic signature is not.
pub(crate) fn item_signature(db: &RootDatabase, parse: &Parse, text: &str, item: &Item) -> String {
    let mut prefix = String::new();
    if item.modifiers.has_visibility && allows_visibility(&item.kind) {
        prefix.push_str(item.modifiers.visibility.as_str());
        prefix.push(' ');
    }
    if let Some(export) = item.modifiers.export {
        prefix.push_str(&format!("export \"{}\" ", db.symbol_name(export)));
    }
    let source = match &item.kind {
        ItemKind::Func(function) => {
            let end = function.body.map_or(item.span.hi().to_u32(), |body| {
                parse.ast.block(body).span.lo().to_u32()
            });
            slice(text, item.span.lo().to_u32(), end)
        }
        ItemKind::Const(constant) => {
            let end = parse.ast.expr(constant.init).span.lo().to_u32();
            slice(text, item.span.lo().to_u32(), end)
        }
        ItemKind::Static(stat) => {
            let end = parse.ast.expr(stat.init).span.lo().to_u32();
            slice(text, item.span.lo().to_u32(), end)
        }
        ItemKind::Struct(_)
        | ItemKind::Union(_)
        | ItemKind::Enum(_)
        | ItemKind::Trait(_)
        | ItemKind::Impl(_) => header_before_brace(text, item.span),
        ItemKind::TypeAlias(alias) => {
            let end = parse.ast.ty(alias.ty).span.lo().to_u32();
            slice(text, item.span.lo().to_u32(), end)
        }
        ItemKind::OpaqueType(_) => slice(text, item.span.lo().to_u32(), item.span.hi().to_u32()),
        ItemKind::TraitMethod(method) => {
            let end = method.body.map_or(item.span.hi().to_u32(), |body| {
                parse.ast.block(body).span.lo().to_u32()
            });
            slice(text, item.span.lo().to_u32(), end)
        }
        ItemKind::AssocTypeDecl(_) => slice(text, item.span.lo().to_u32(), item.span.hi().to_u32()),
        // A constant's declaration ends at its type: the initializer is a
        // separate fact, and the value replaces it when evaluation succeeds.
        ItemKind::AssocConst(constant) => {
            let end = parse.ast.ty(constant.ty).span.hi().to_u32();
            slice(text, item.span.lo().to_u32(), end)
        }
        ItemKind::ExternFunc(function) => slice(
            text,
            function.span.lo().to_u32(),
            function.span.hi().to_u32(),
        ),
        ItemKind::ExternStatic(stat) => {
            slice(text, stat.span.lo().to_u32(), stat.span.hi().to_u32())
        }
        ItemKind::Macro(_) => header_before_brace(text, item.span),
        ItemKind::Module(_)
        | ItemKind::Use(_)
        | ItemKind::ExternBlock(_)
        | ItemKind::MacroCall(_)
        | ItemKind::Error => slice(text, item.span.lo().to_u32(), item.span.hi().to_u32()),
    };
    format!("{prefix}{}", clean_signature(source))
}

fn allows_visibility(kind: &ItemKind) -> bool {
    !matches!(
        kind,
        ItemKind::Impl(_)
            | ItemKind::TraitMethod(_)
            | ItemKind::AssocTypeDecl(_)
            | ItemKind::AssocConst(_)
            | ItemKind::ExternFunc(_)
            | ItemKind::ExternStatic(_)
            | ItemKind::ExternBlock(_)
            | ItemKind::Module(_)
            | ItemKind::Use(_)
            | ItemKind::MacroCall(_)
            | ItemKind::Error
    )
}

fn field_signature(text: &str, field: &FieldDecl) -> String {
    let mut prefix = String::new();
    if field.visibility != AstVisibility::Private {
        prefix.push_str(field.visibility.as_str());
        prefix.push(' ');
    }
    format!(
        "{prefix}{}",
        clean_signature(span_text(text, field.span).unwrap_or_default())
    )
}

fn variant_signature(text: &str, variant: &VariantDecl) -> String {
    clean_signature(span_text(text, variant.span).unwrap_or_default())
}

fn item_type(parse: &Parse, text: &str, item: &Item) -> Option<String> {
    let ty = match &item.kind {
        ItemKind::Const(constant) => constant.ty,
        ItemKind::AssocConst(constant) => constant.ty,
        ItemKind::Static(stat) => stat.ty,
        ItemKind::ExternStatic(stat) => stat.ty,
        _ => return None,
    };
    Some(type_text(parse, text, ty))
}

fn type_text(parse: &Parse, text: &str, ty: TypeId) -> String {
    span_text(text, parse.ast.ty(ty).span)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned()
}

fn item_initializer(parse: &Parse, text: &str, item: &Item) -> Option<String> {
    let expr = match &item.kind {
        ItemKind::Const(constant) => constant.init,
        ItemKind::Static(stat) => stat.init,
        _ => return None,
    };
    Some(clean_signature(
        span_text(text, parse.ast.expr(expr).span).unwrap_or_default(),
    ))
}

fn ast_visibility(visibility: AstVisibility) -> Visibility {
    match visibility {
        AstVisibility::Private => Visibility::Private,
        AstVisibility::Internal => Visibility::Internal,
        AstVisibility::Public => Visibility::Public,
    }
}

fn item_mutability(item: &Item) -> bool {
    matches!(&item.kind, ItemKind::Static(stat) if stat.mutable)
        || matches!(&item.kind, ItemKind::ExternStatic(stat) if stat.mutable)
}

fn header_before_brace(text: &str, span: Span) -> &str {
    let start = span.lo().to_u32();
    let end = span.hi().to_u32();
    let source = slice(text, start, end);
    source.split_once('{').map_or(source, |(header, _)| header)
}

fn slice(text: &str, start: u32, end: u32) -> &str {
    let start = start as usize;
    let end = end as usize;
    text.get(start..end).unwrap_or_default()
}

fn span_text(text: &str, span: Span) -> Option<&str> {
    text.get(span.lo().to_usize()..span.hi().to_usize())
}

fn clean_signature(source: &str) -> String {
    let mut value = source.trim();
    loop {
        let trimmed = value.trim_end_matches(|character: char| {
            character.is_whitespace() || character == ';' || character == '=' || character == '{'
        });
        if trimmed == value {
            break;
        }
        value = trimmed;
    }
    value.trim().to_owned()
}
