//! The editor-neutral hover model.
//!
//! Hover is a value, not a formatted string: the analysis returns facts,
//! sections, and actions, and the protocol layer decides how to render them.
//! The model carries no compiler `DefId`, `TyId`, HIR value, or absolute host
//! path, so it is safe to cache across workers of one revision.
//!
//! Declaration facts answer items, modules, and imports; the semantic snapshot
//! answers members, locals, literals, and expressions; the language catalog
//! covers syntax with no declaration. A subject the compiler cannot describe
//! keeps whatever facts its syntax still provides.

mod body;
pub(crate) mod declaration;

pub(crate) use declaration::{
    DeclarationIndex, docs_at_name_range, enum_variant_names, item_docs, variant_key_in,
};

use seal_ide_db::{DeclKey, LocalBindingMode, ModuleRef, Project, RootDatabase, Visibility};
use seal_vfs::{FileId, TextRange, Vfs};
use seal_workspace::Workspace;

use crate::language;
use crate::resolve::{self, span_range};

/// One hover answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    /// The range of the subject the hover describes.
    pub range: TextRange,
    /// What the hover describes.
    pub subject: HoverSubject,
    /// The semantic kind, also emitted as a fact.
    pub kind: HoverKind,
    /// The short title, usually a qualified name.
    pub headline: String,
    /// The syntactic signature, for declarations only.
    pub signature: Option<HoverCode>,
    /// The attached documentation.
    pub docs: Option<HoverDocs>,
    /// Facts in stable enum order.
    pub facts: Vec<HoverFact>,
    /// Additional sections, such as a module's public items.
    pub sections: Vec<HoverSection>,
    /// Actions the protocol layer may expose when the client supports them.
    pub actions: Vec<HoverAction>,
    /// Whether the model or its docs were truncated.
    pub truncated: bool,
}

/// What a hover describes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoverSubject {
    /// A declaration in a workspace, dependency, or the standard library.
    Declaration(DeclKey),
    /// A module.
    Module(ModuleRef),
    /// An import binding.
    Import,
    /// A local binding.
    Local,
    /// An expression without a declaration.
    Expression,
    /// A literal.
    Literal,
    /// A macro call.
    MacroCall,
    /// Language syntax with no declaration.
    Language,
}

/// A code block shown with a signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverCode {
    /// The language identifier used by the client.
    pub language: &'static str,
    /// The code itself.
    pub text: String,
}

/// Documentation attached to a declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverDocs {
    /// The raw Markdown text.
    pub markdown: String,
    /// Whether the docs were truncated before the model was built.
    pub truncated: bool,
}

/// A closed set of hover kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverKind {
    /// A free function.
    Function,
    /// A method in an implementation.
    Method,
    /// A method signature declared by a trait.
    TraitMethod,
    /// A struct.
    Struct,
    /// A union.
    Union,
    /// An enum.
    Enum,
    /// An opaque external type.
    OpaqueType,
    /// A transparent type alias.
    TypeAlias,
    /// A trait.
    Trait,
    /// An implementation block.
    Impl,
    /// A named field.
    Field,
    /// An enum variant.
    Variant,
    /// An associated type.
    AssociatedType,
    /// A constant declared by a trait or an implementation.
    AssociatedConst,
    /// A constant.
    Const,
    /// A const generic parameter.
    ConstParameter,
    /// A static.
    Static,
    /// A module.
    Module,
    /// An import binding.
    Import,
    /// A function parameter.
    Parameter,
    /// A local binding.
    Local,
    /// A captured value.
    Capture,
    /// A macro.
    Macro,
    /// An expression.
    Expression,
    /// A literal.
    Literal,
    /// A keyword.
    Keyword,
    /// An operator.
    Operator,
    /// A language construct such as a primitive type.
    LanguageConstruct,
}

impl HoverKind {
    /// Returns the display label used by the renderer.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::TraitMethod => "trait method",
            Self::Struct => "struct",
            Self::Union => "union",
            Self::Enum => "enum",
            Self::OpaqueType => "opaque type",
            Self::TypeAlias => "type alias",
            Self::Trait => "trait",
            Self::Impl => "implementation",
            Self::Field => "field",
            Self::Variant => "variant",
            Self::AssociatedType => "associated type",
            Self::AssociatedConst => "associated constant",
            Self::Const => "constant",
            Self::ConstParameter => "const parameter",
            Self::Static => "static",
            Self::Module => "module",
            Self::Import => "import",
            Self::Parameter => "parameter",
            Self::Local => "local",
            Self::Capture => "capture",
            Self::Macro => "macro",
            Self::Expression => "expression",
            Self::Literal => "literal",
            Self::Keyword => "keyword",
            Self::Operator => "operator",
            Self::LanguageConstruct => "language construct",
        }
    }
}

/// A fact attached to a hover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoverFact {
    /// The semantic kind.
    Kind(HoverKind),
    /// A type, rendered in source syntax.
    Type(String),
    /// A value that the compiler evaluated.
    Value(String),
    /// A source initializer that was not evaluated.
    Initializer(String),
    /// Whether a place can be written.
    Mutability(Mutability),
    /// How a pattern binding receives its value.
    BindingMode(LocalBindingMode),
    /// The declared visibility.
    Visibility(Visibility),
    /// The owning scope.
    Scope(String),
    /// How many declarations a module owns.
    ItemCount(usize),
    /// The local name an import introduces.
    Alias(String),
    /// The declaration that contains this one.
    DefinedIn(String),
    /// The type an implementation block receives.
    SelfType(String),
    /// The trait an implementation block implements.
    Trait(String),
    /// Supertraits a trait requires of every implementor.
    Supertraits(Vec<String>),
    /// The source file.
    Source(String),
    /// Deprecation metadata.
    Deprecated(HoverDeprecation),
    /// Source attributes, including a configuration gate.
    Attributes(Vec<String>),
    /// Where the declaration comes from.
    Origin(Origin),
    /// Declared generic parameters.
    Generics(Vec<String>),
    /// Inferred arguments recorded by the checker.
    InferredArguments(Vec<String>),
    /// Whether an import resolved.
    Resolution(Resolution),
    /// Layout facts for a concrete type.
    Layout(LayoutFact),
    /// The macro invocation that produced the declaration.
    ExpandedFrom(ExpansionFact),
    /// The expansion document a generated position belongs to.
    GeneratedIn(GeneratedIn),
    /// How a method call reaches its implementation.
    Dispatch(seal_ide_db::Dispatch),
    /// What kind of macro this is.
    Category(String),
    /// The syntactic position a macro produces.
    Output(String),
    /// How many rules a macro declares.
    Rules(usize),
    /// The matcher of each rule, capped as a summary.
    Matchers(Vec<String>),
    /// The rule a selected macro call matched.
    MatchedRule(String),
    /// The invocation form a supermacro declares.
    MacroForm(String),
    /// The grammar a supermacro produces.
    MacroMode(String),
    /// The capabilities a supermacro is granted.
    MacroGrants(Vec<String>),
    /// The effective supermacro budget.
    MacroBudget {
        /// The step limit.
        steps: u64,
        /// The heap limit, in bytes.
        heap: u64,
    },
    /// The helper attributes a supermacro owns.
    MacroHelpers(Vec<String>),
    /// The API version written on a supermacro declaration.
    MacroApi(u32),
    /// What one supermacro invocation spent and where it stood.
    MacroInvocation(String),
    /// Why a supermacro invocation failed.
    MacroFailure(String),
}

/// Whether a value can be assigned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mutability {
    /// The value can be written.
    Mutable,
    /// The value cannot be written.
    Immutable,
}

impl Mutability {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mutable => "mutable",
            Self::Immutable => "immutable",
        }
    }
}

/// The package a declaration comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The package the editor is working in.
    Workspace,
    /// A dependency package.
    Dependency,
    /// The standard library.
    Stdlib,
    /// A compiler-provided intrinsic.
    Intrinsic,
}

impl Origin {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Dependency => "dependency",
            Self::Stdlib => "stdlib",
            Self::Intrinsic => "intrinsic",
        }
    }
}

/// Whether a name resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// The name resolved to a declaration or module.
    Resolved,
    /// The name did not resolve.
    Unresolved,
}

impl Resolution {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Resolved => "resolved",
            Self::Unresolved => "unresolved",
        }
    }
}

/// Deprecation metadata in editor-neutral form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverDeprecation {
    /// The release that deprecated the declaration.
    pub since: String,
    /// Optional migration guidance.
    pub note: Option<String>,
    /// Optional replacement name.
    pub replacement: Option<String>,
}

/// A concrete type's layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutFact {
    /// The size in bytes.
    pub size: u64,
    /// The alignment in bytes.
    pub align: u64,
}

/// The expansion document a generated position belongs to.
///
/// The document has no line of its own in a real file, so the note names the
/// document and the two positions the author can change: the call that
/// produced it and the template line that wrote the code. Each position is
/// `path:line:column`, with lines and columns one-based as an editor shows
/// them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedIn {
    /// The displayed name of the expansion document.
    pub document: String,
    /// The call that produced the expansion, when it lies in a real file.
    pub call: Option<String>,
    /// The template line that wrote the generated code.
    pub template: Option<String>,
}

/// A macro expansion origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionFact {
    /// The macro that produced the code.
    pub macro_name: String,
    /// The source of the call, capped to one short line.
    pub call: String,
    /// The macros whose expansions contain the call, outermost first.
    pub chain: Vec<String>,
}

/// One titled section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverSection {
    /// The section title.
    pub title: SectionTitle,
    /// The entries in display order.
    pub entries: Vec<HoverEntry>,
}

/// The closed set of section titles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionTitle {
    /// A module's declared public items.
    PublicItems,
    /// Fields of an aggregate.
    Fields,
    /// Variants of an enum.
    Variants,
    /// Methods of a type or trait.
    Methods,
    /// Trait methods without a default body.
    RequiredMethods,
    /// Trait methods with a default body.
    DefaultMethods,
    /// Trait implementations of a type.
    TraitImplementations,
    /// Associated types of a trait or implementation.
    AssociatedTypes,
    /// Associated constants of a trait or implementation.
    AssociatedConstants,
    /// Macro rules in declaration order.
    Rules,
}

impl SectionTitle {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::PublicItems => "Public items",
            Self::Fields => "Fields",
            Self::Variants => "Variants",
            Self::Methods => "Methods",
            Self::RequiredMethods => "Required methods",
            Self::DefaultMethods => "Default methods",
            Self::TraitImplementations => "Trait implementations",
            Self::AssociatedTypes => "Associated types",
            Self::AssociatedConstants => "Associated constants",
            Self::Rules => "Rules",
        }
    }
}

/// One entry in a section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverEntry {
    /// The display text.
    pub label: String,
    /// The kind, when the entry names a declaration.
    pub kind: Option<HoverKind>,
    /// The declared visibility, when the entry is a declaration.
    pub visibility: Option<Visibility>,
}

/// A feature the protocol layer may expose as a hover action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverAction {
    /// The feature the action invokes.
    pub kind: HoverActionKind,
    /// The label shown to the user.
    pub label: String,
    /// The subject the action targets.
    pub target: HoverSubject,
    /// The file the action opens, when the target has one.
    pub file: Option<FileId>,
    /// The range the action reveals in `file`.
    pub range: TextRange,
}

/// The closed set of hover actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverActionKind {
    /// Go to declaration.
    Definition,
    /// Go to type definition.
    TypeDefinition,
    /// Find references.
    References,
    /// Find implementations.
    Implementations,
    /// Show a macro expansion.
    MacroExpansion,
    /// Open documentation.
    Documentation,
    /// Show layout.
    Layout,
}

/// Renders the hover of the subject at `offset`.
///
/// A position inside a generated document also names the document and where it
/// came from, so the reader can change the macro or the call that produced the
/// code they are looking at.
pub(crate) fn hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    offset: u32,
) -> Option<Hover> {
    let mut hover = subject_hover(db, workspace, vfs, file, offset)?;
    if file.is_synthetic()
        && let Some(generated) = generated_in(db, vfs, file)
    {
        hover.facts.push(HoverFact::GeneratedIn(generated));
    }
    Some(hover)
}

/// Names the expansion document a generated position belongs to.
pub(crate) fn generated_in(db: &RootDatabase, vfs: &Vfs, file: FileId) -> Option<GeneratedIn> {
    let expansions = db.expansions()?;
    let expansion = expansions.for_file(file)?;
    Some(GeneratedIn {
        document: crate::expansions::name(vfs, expansion),
        call: expansion
            .call_site
            .and_then(|site| crate::expansions::site_text(vfs, site.file, site.range)),
        template: expansion
            .template
            .and_then(|site| crate::expansions::site_text(vfs, site.file, site.range)),
    })
}

/// Renders the hover of the subject itself, without the generated-code note.
fn subject_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    offset: u32,
) -> Option<Hover> {
    let parse = db.parse(file)?;
    let text = db.text(file)?;
    let text = text.as_ref();
    let offset = offset.min(parse.text_len);

    if let Some(hover) =
        declaration::declaration_hover(db, workspace, vfs, file, &parse, text, offset)
    {
        return Some(hover);
    }
    if let Some(hover) = import_hover(db, workspace, vfs, file, &parse, text, offset) {
        return Some(hover);
    }
    if let Some(hover) = module_hover_at(db, workspace, vfs, file, &parse, offset) {
        return Some(hover);
    }
    if let Some(hover) = declaration::macro_call_hover(db, workspace, vfs, file, offset) {
        return Some(hover);
    }
    // A real `Self` token names its enclosing type or trait. Answer it before
    // member hover so `Self::func` hovers the type while `func` still hovers
    // the function.
    if let Some(resolved) = resolve::self_reference(db, file, &parse.ast, offset) {
        if let Some(hover) = declaration::target_hover(db, workspace, vfs, &resolved) {
            return Some(hover);
        }
    }
    if let Some(hover) = declaration::semantic_member_hover(db, workspace, vfs, file, offset) {
        return Some(hover);
    }
    if let Some(hover) = body::local_hover(db, file, text, offset) {
        return Some(hover);
    }
    if let Some(hover) = body::literal_hover(db, file, text, offset) {
        return Some(hover);
    }
    if let Some(resolved) = resolve::resolve(db, file, offset) {
        if let Some(hover) = declaration::target_hover(db, workspace, vfs, &resolved) {
            return Some(hover);
        }
    }
    if let Some((spelling, _)) = token_at(text, offset) {
        let operator = matches!(
            language::lookup(&spelling),
            Some(entry) if entry.kind == HoverKind::Operator
        );
        if operator {
            if let Some(hover) = body::expression_hover(db, file, text, offset) {
                return Some(hover);
            }
            return language_hover(text, offset);
        }
        if let Some(hover) = language_hover(text, offset) {
            return Some(hover);
        }
        return body::expression_hover(db, file, text, offset);
    }
    if is_whitespace_at(text, offset) {
        return body::expression_hover(db, file, text, offset);
    }
    None
}

/// Returns whether the byte at `offset` begins whitespace.
///
/// An offset that is not a UTF-8 boundary is not whitespace, and neither is the
/// end of the file.
fn is_whitespace_at(text: &str, offset: u32) -> bool {
    text.get(offset as usize..)
        .and_then(|rest| rest.chars().next())
        .is_some_and(char::is_whitespace)
}

/// Builds module hover from a stable module reference.
pub(crate) fn module_ref_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    module: &ModuleRef,
    selection: TextRange,
) -> Option<Hover> {
    let project = db.project()?;
    let package = project.packages.get(module.package)?;
    let package_facts = db.package_facts(module.package)?;
    let facts = package_facts
        .modules()
        .iter()
        .find(|candidate| candidate.path == module.path)?;
    let file = *facts.files.first()?;
    let source = source_path(workspace, vfs, file);
    let mut hover = Hover {
        range: selection,
        subject: HoverSubject::Module(module.clone()),
        kind: HoverKind::Module,
        headline: module_label(db, module),
        signature: Some(HoverCode {
            language: "seal",
            text: format!("module {}", module_label(db, module)),
        }),
        docs: None,
        facts: Vec::new(),
        sections: Vec::new(),
        actions: Vec::new(),
        truncated: false,
    };
    if let Some(parse) = db.parse(file) {
        if let Some(text) = db.text(file) {
            hover.docs = module_docs(&parse, text.as_ref(), module.path.segments());
        }
    }
    hover.facts.push(HoverFact::Kind(HoverKind::Module));
    hover
        .facts
        .push(HoverFact::Visibility(Visibility::Internal));
    hover.facts.push(HoverFact::Scope(package.name.clone()));
    hover.facts.push(HoverFact::ItemCount(
        package_facts
            .scope(&module.path)
            .map_or(0, |scope| scope.len()),
    ));
    if let Some(source) = source {
        hover.facts.push(HoverFact::Source(source));
    }
    hover
        .facts
        .push(HoverFact::Origin(origin(project, module.package)));

    push_public_items_for(db, &mut hover, module);
    if let Some((file, range)) = module_declaration_location(db, module) {
        hover.actions.push(HoverAction {
            kind: HoverActionKind::Definition,
            label: "Go to definition".to_owned(),
            target: HoverSubject::Module(module.clone()),
            file: Some(file),
            range,
        });
    }
    Some(hover)
}

/// Appends the capped public-item summary of one module.
fn push_public_items_for(db: &RootDatabase, hover: &mut Hover, module: &seal_ide_db::ModuleRef) {
    let Some(facts) = db.package_facts(module.package) else {
        return;
    };
    let mut public = Vec::new();
    let mut hidden = 0usize;
    if let Some(scope) = facts.scope(&module.path) {
        for (_, name, declaration) in scope.declarations() {
            if declaration.visibility != Visibility::Public {
                continue;
            }
            if public.len() == MAX_MODULE_ITEMS {
                hidden += 1;
                continue;
            }
            public.push(HoverEntry {
                label: db.symbol_name(name).to_owned(),
                kind: Some(kind_of(declaration.kind)),
                visibility: Some(declaration.visibility),
            });
        }
    }
    if public.is_empty() && hidden == 0 {
        return;
    }
    if hidden > 0 {
        public.push(HoverEntry {
            label: format!("+{hidden} more"),
            kind: None,
            visibility: None,
        });
    }
    hover.sections.push(HoverSection {
        title: SectionTitle::PublicItems,
        entries: public,
    });
}

fn import_hover(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    parse: &seal_ide_db::Parse,
    text: &str,
    offset: u32,
) -> Option<Hover> {
    let hit = import_at(db, &parse.ast, text, offset)?;
    let package = db.package_of(file)?;
    let package_facts = db.package_facts(package)?;
    let binding = package_facts
        .imports(file)
        .and_then(|imports| imports.get(hit.binding));
    let glob_target = hit.glob.then(|| {
        package_facts
            .modules()
            .iter()
            .find(|module| module.path.segments() == hit.module_path)
            .map(|module| {
                seal_ide_db::Imported::Module(ModuleRef {
                    package,
                    path: module.path.clone(),
                })
            })
    });
    let target = binding
        .map(|binding| binding.target.clone())
        .or_else(|| glob_target.flatten());
    let mut hover = Hover {
        range: hit.selection,
        subject: HoverSubject::Import,
        kind: HoverKind::Import,
        headline: hit.display,
        signature: Some(HoverCode {
            language: "seal",
            text: format!("use {}", hit.path_text),
        }),
        docs: None,
        facts: Vec::new(),
        sections: Vec::new(),
        actions: Vec::new(),
        truncated: false,
    };
    hover.facts.push(HoverFact::Kind(HoverKind::Import));
    if let Some(alias) = hit.alias {
        hover.facts.push(HoverFact::Alias(alias));
    }
    if let Some(target) = &target {
        if let Some(path) = import_target_label(db, target) {
            hover.facts.push(HoverFact::DefinedIn(path));
        }
        if let Some((target_file, docs)) = target_docs(db, target) {
            hover.docs = docs;
            if let Some(source) = source_path(workspace, vfs, target_file) {
                hover.facts.push(HoverFact::Source(source));
            }
        }
        if let Some(project) = db.project()
            && let Some(package) = import_target_package(db, target)
        {
            hover
                .facts
                .push(HoverFact::Origin(origin(project, package)));
        }
        if let seal_ide_db::Imported::Module(module) = target {
            if let Some(facts) = db.package_facts(module.package) {
                hover.facts.push(HoverFact::ItemCount(
                    facts.scope(&module.path).map_or(0, |scope| scope.len()),
                ));
            }
            push_public_items_for(db, &mut hover, module);
        }
        if let Some((target_file, target_range)) = import_target_location(db, target) {
            hover.actions.push(HoverAction {
                kind: HoverActionKind::Definition,
                label: "Go to definition".to_owned(),
                target: HoverSubject::Import,
                file: Some(target_file),
                range: target_range,
            });
        }
    }
    hover.facts.push(HoverFact::Resolution(if target.is_some() {
        Resolution::Resolved
    } else {
        Resolution::Unresolved
    }));
    Some(hover)
}

fn module_hover_at(
    db: &RootDatabase,
    workspace: &Workspace,
    vfs: &Vfs,
    file: FileId,
    parse: &seal_ide_db::Parse,
    offset: u32,
) -> Option<Hover> {
    let package = db.package_of(file)?;
    let facts = db.package_facts(package)?;
    let path = facts.file_module(file)?.clone();
    for id in parse.ast.program().items() {
        let seal_ast::ItemKind::Module(declaration) = &parse.ast.item(*id).kind else {
            continue;
        };
        if !span_range(declaration.path_span).contains(offset)
            || !declaration.path.eq(path.segments())
        {
            continue;
        }
        let module = ModuleRef {
            package,
            path: path.clone(),
        };
        return module_ref_hover(
            db,
            workspace,
            vfs,
            &module,
            span_range(declaration.path_span),
        );
    }
    None
}

/// The parts of an import hit that hover needs.
struct ImportHit {
    binding: seal_symbol::Symbol,
    selection: TextRange,
    display: String,
    path_text: String,
    alias: Option<String>,
    glob: bool,
    module_path: Vec<seal_symbol::Symbol>,
}

fn import_at(db: &RootDatabase, ast: &seal_ast::Ast, text: &str, offset: u32) -> Option<ImportHit> {
    for id in ast.program().items() {
        let seal_ast::ItemKind::Use(declaration) = &ast.item(*id).kind else {
            continue;
        };
        let path = &declaration.path;
        let path_text = source_text(text, path.span).unwrap_or_default().to_owned();
        if let Some(alias_span) = path.alias_span {
            if span_range(alias_span).contains(offset) {
                let binding = path.alias?;
                return Some(ImportHit {
                    binding,
                    selection: span_range(alias_span),
                    display: db.symbol_name(binding).to_owned(),
                    path_text,
                    alias: Some(db.symbol_name(binding).to_owned()),
                    glob: false,
                    module_path: Vec::new(),
                });
            }
        }
        let last = path.segments.len().checked_sub(1)?;
        for (index, segment) in path.segments.iter().enumerate() {
            match segment {
                seal_ast::UseSegment::Name { name, span, .. } => {
                    if !span_range(*span).contains(offset) {
                        continue;
                    }
                    if index != last {
                        return None;
                    }
                    let binding = path.alias.unwrap_or(*name);
                    return Some(ImportHit {
                        binding,
                        selection: span_range(*span),
                        display: db.symbol_name(binding).to_owned(),
                        path_text,
                        alias: path.alias.map(|alias| db.symbol_name(alias).to_owned()),
                        glob: false,
                        module_path: Vec::new(),
                    });
                }
                seal_ast::UseSegment::Group { items, .. } => {
                    for item in items {
                        if let Some(alias_span) = item.alias_span {
                            if span_range(alias_span).contains(offset) {
                                let binding = item.alias?;
                                return Some(ImportHit {
                                    binding,
                                    selection: span_range(alias_span),
                                    display: db.symbol_name(binding).to_owned(),
                                    path_text,
                                    alias: Some(db.symbol_name(binding).to_owned()),
                                    glob: false,
                                    module_path: Vec::new(),
                                });
                            }
                        }
                        if span_range(item.name_span).contains(offset) {
                            let binding = item.alias.unwrap_or(item.name);
                            return Some(ImportHit {
                                binding,
                                selection: span_range(item.name_span),
                                display: db.symbol_name(binding).to_owned(),
                                path_text,
                                alias: item.alias.map(|alias| db.symbol_name(alias).to_owned()),
                                glob: false,
                                module_path: Vec::new(),
                            });
                        }
                    }
                }
                seal_ast::UseSegment::Glob { span, .. } => {
                    if span_range(*span).contains(offset) {
                        let binding = path.root.name()?;
                        let mut module_path = vec![binding];
                        for prefix in &path.segments[..index] {
                            if let seal_ast::UseSegment::Name { name, .. } = prefix {
                                module_path.push(*name);
                            }
                        }
                        return Some(ImportHit {
                            binding,
                            selection: span_range(*span),
                            display: "*".to_owned(),
                            path_text,
                            alias: None,
                            glob: true,
                            module_path,
                        });
                    }
                }
            }
        }
    }
    None
}

fn source_text(text: &str, span: seal_span::Span) -> Option<&str> {
    text.get(span.lo().to_usize()..span.hi().to_usize())
}

fn language_hover(text: &str, offset: u32) -> Option<Hover> {
    let (spelling, range) = token_at(text, offset)?;
    let entry = language::lookup(&spelling)?;
    Some(Hover {
        range,
        subject: HoverSubject::Language,
        kind: entry.kind,
        headline: spelling,
        signature: None,
        docs: Some(HoverDocs {
            markdown: entry.docs.to_owned(),
            truncated: false,
        }),
        facts: vec![HoverFact::Kind(entry.kind)],
        sections: Vec::new(),
        actions: Vec::new(),
        truncated: false,
    })
}

fn token_at(text: &str, offset: u32) -> Option<(String, TextRange)> {
    let len = u32::try_from(text.len()).ok()?;
    let mut offset = offset.min(len);
    if offset == len {
        if len == 0 {
            return None;
        }
        offset = len - 1;
    }
    let bytes = text.as_bytes();
    if offset as usize >= bytes.len() {
        return None;
    }
    let byte = bytes[offset as usize];
    if byte.is_ascii_whitespace() {
        return None;
    }
    if is_ident_byte(byte) {
        let mut start = offset;
        while start > 0 && is_ident_byte(bytes[start as usize - 1]) {
            start -= 1;
        }
        let mut end = offset;
        while end < len && is_ident_byte(bytes[end as usize]) {
            end += 1;
        }
        return Some((
            text[start as usize..end as usize].to_owned(),
            TextRange::new(start, end),
        ));
    }
    if is_operator_byte(byte) {
        let mut start = offset;
        while start > 0 && is_operator_byte(bytes[start as usize - 1]) {
            start -= 1;
        }
        let mut end = offset;
        while end < len && is_operator_byte(bytes[end as usize]) {
            end += 1;
        }
        let spelling = &text[start as usize..end as usize];
        return Some((spelling.to_owned(), TextRange::new(start, end)));
    }
    None
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_operator_byte(byte: u8) -> bool {
    matches!(
        byte,
        b'+' | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'='
            | b'!'
            | b'<'
            | b'>'
            | b'&'
            | b'|'
            | b'^'
            | b'~'
            | b'?'
            | b':'
            | b'.'
            | b'@'
    )
}

fn module_docs(
    parse: &seal_ide_db::Parse,
    text: &str,
    segments: &[seal_symbol::Symbol],
) -> Option<HoverDocs> {
    for id in parse.ast.program().items() {
        let seal_ast::ItemKind::Module(declaration) = &parse.ast.item(*id).kind else {
            continue;
        };
        if !declaration.path.eq(segments) {
            continue;
        }
        let docs = declaration
            .docs
            .or_else(|| parse.ast.module_docs())
            .and_then(|span| seal_lexer::docs::render(text, span));
        return docs.map(|markdown| HoverDocs {
            markdown,
            truncated: false,
        });
    }
    parse
        .ast
        .module_docs()
        .and_then(|span| seal_lexer::docs::render(text, span))
        .map(|markdown| HoverDocs {
            markdown,
            truncated: false,
        })
}

fn module_label(db: &RootDatabase, module: &ModuleRef) -> String {
    if module.path.segments().is_empty() {
        return db
            .project()
            .and_then(|project| project.packages.get(module.package))
            .map_or_else(String::new, |package| package.name.clone());
    }
    module
        .path
        .segments()
        .iter()
        .map(|segment| db.symbol_name(*segment))
        .collect::<Vec<_>>()
        .join("::")
}

fn source_path(workspace: &Workspace, vfs: &Vfs, file: FileId) -> Option<String> {
    let path = vfs.path(file)?.as_str();
    let roots = workspace.roots();
    if roots.is_empty() {
        return Some(
            path.rsplit('/')
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(path)
                .to_owned(),
        );
    }
    for root in roots {
        let root_path = root.path.as_str();
        if path == root_path {
            continue;
        }
        if let Some(relative) = path.strip_prefix(root_path)
            && let Some(relative) = relative.strip_prefix('/')
            && !relative.is_empty()
        {
            return Some(relative.to_owned());
        }
    }
    None
}

fn origin(project: &Project, package: usize) -> Origin {
    let Some(package) = project.packages.get(package) else {
        return Origin::Dependency;
    };
    if package.stdlib {
        Origin::Stdlib
    } else if package_index_is_primary(project, package) {
        Origin::Workspace
    } else {
        Origin::Dependency
    }
}

fn package_index_is_primary(project: &Project, package: &seal_ide_db::Package) -> bool {
    project
        .packages
        .get(project.primary)
        .is_some_and(|primary| std::ptr::eq(primary, package))
}

fn kind_of(kind: seal_ide_db::DefKind) -> HoverKind {
    match kind {
        seal_ide_db::DefKind::Function => HoverKind::Function,
        seal_ide_db::DefKind::Const | seal_ide_db::DefKind::ConstExpr => HoverKind::Const,
        seal_ide_db::DefKind::AssocConst => HoverKind::AssociatedConst,
        seal_ide_db::DefKind::Static => HoverKind::Static,
        seal_ide_db::DefKind::ExternFunction => HoverKind::Function,
        seal_ide_db::DefKind::ExternStatic => HoverKind::Static,
        seal_ide_db::DefKind::HostFunction => HoverKind::Function,
        seal_ide_db::DefKind::Struct => HoverKind::Struct,
        seal_ide_db::DefKind::Union => HoverKind::Union,
        seal_ide_db::DefKind::OpaqueType => HoverKind::OpaqueType,
        seal_ide_db::DefKind::TypeAlias => HoverKind::TypeAlias,
        seal_ide_db::DefKind::Enum => HoverKind::Enum,
        seal_ide_db::DefKind::Variant => HoverKind::Variant,
        seal_ide_db::DefKind::Trait => HoverKind::Trait,
        seal_ide_db::DefKind::TraitMethod => HoverKind::TraitMethod,
        seal_ide_db::DefKind::AssocType => HoverKind::AssociatedType,
        seal_ide_db::DefKind::Impl => HoverKind::Impl,
        seal_ide_db::DefKind::GenericParam => HoverKind::LanguageConstruct,
        seal_ide_db::DefKind::Closure => HoverKind::Expression,
        seal_ide_db::DefKind::Capture => HoverKind::Capture,
        seal_ide_db::DefKind::Field => HoverKind::Field,
        seal_ide_db::DefKind::Param => HoverKind::Parameter,
        seal_ide_db::DefKind::Binding => HoverKind::Local,
        seal_ide_db::DefKind::Macro => HoverKind::Macro,
    }
}

fn target_docs(
    db: &RootDatabase,
    target: &seal_ide_db::Imported,
) -> Option<(FileId, Option<HoverDocs>)> {
    match target {
        seal_ide_db::Imported::Item { key, .. } => {
            let docs = declaration::item_docs(db, &seal_ide_db::DeclKey::from_item(*key)).map(
                |markdown| HoverDocs {
                    markdown,
                    truncated: false,
                },
            );
            Some((key.file, docs))
        }
        seal_ide_db::Imported::Module(module) => {
            let facts = db.package_facts(module.package)?;
            let module_facts = facts
                .modules()
                .iter()
                .find(|candidate| candidate.path == module.path)?;
            let file = *module_facts.files.first()?;
            let Some(parse) = db.parse(file) else {
                return Some((file, None));
            };
            let Some(text) = db.text(file) else {
                return Some((file, None));
            };
            let text = text.as_ref();
            Some((file, module_docs(&parse, text, module.path.segments())))
        }
        seal_ide_db::Imported::Variant { enum_key, variant } => {
            let Some(parse) = db.parse(enum_key.file) else {
                return Some((enum_key.file, None));
            };
            let Some(text) = db.text(enum_key.file) else {
                return Some((enum_key.file, None));
            };
            let text = text.as_ref();
            let item = declaration::item_at_key(&parse.ast, enum_key)?;
            let seal_ast::ItemKind::Enum(declaration) = &item.kind else {
                return Some((enum_key.file, None));
            };
            let docs = declaration
                .variants
                .iter()
                .map(|id| parse.ast.variant(*id))
                .find(|declaration| declaration.name == *variant)
                .and_then(|declaration| declaration.docs)
                .and_then(|span| seal_lexer::docs::render(text, span));
            Some((
                enum_key.file,
                docs.map(|markdown| HoverDocs {
                    markdown,
                    truncated: false,
                }),
            ))
        }
    }
}

fn import_target_package(db: &RootDatabase, target: &seal_ide_db::Imported) -> Option<usize> {
    match target {
        seal_ide_db::Imported::Module(module) => Some(module.package),
        seal_ide_db::Imported::Item { key, .. } => db.package_of(key.file),
        seal_ide_db::Imported::Variant { enum_key, .. } => db.package_of(enum_key.file),
    }
}

fn import_target_location(
    db: &RootDatabase,
    target: &seal_ide_db::Imported,
) -> Option<(FileId, TextRange)> {
    match target {
        seal_ide_db::Imported::Item { key, .. } => {
            declaration::declaration_location(db, DeclKey::from_item(*key))
        }
        seal_ide_db::Imported::Module(module) => module_declaration_location(db, module),
        seal_ide_db::Imported::Variant { enum_key, variant } => {
            let parse = db.parse(enum_key.file)?;
            let item = declaration::item_at_key(&parse.ast, enum_key)?;
            let seal_ast::ItemKind::Enum(declaration) = &item.kind else {
                return None;
            };
            let variant = declaration
                .variants
                .iter()
                .map(|id| parse.ast.variant(*id))
                .find(|declaration| declaration.name == *variant)?;
            Some((enum_key.file, span_range(variant.name_span)))
        }
    }
}

fn module_declaration_location(
    db: &RootDatabase,
    module: &seal_ide_db::ModuleRef,
) -> Option<(FileId, TextRange)> {
    let facts = db.package_facts(module.package)?;
    let file = *facts
        .modules()
        .iter()
        .find(|candidate| candidate.path == module.path)?
        .files
        .first()?;
    let parse = db.parse(file)?;
    for id in parse.ast.program().items() {
        let seal_ast::ItemKind::Module(declaration) = &parse.ast.item(*id).kind else {
            continue;
        };
        if declaration.path.eq(module.path.segments()) {
            return Some((file, span_range(declaration.path_span)));
        }
    }
    None
}

fn import_target_label(db: &RootDatabase, target: &seal_ide_db::Imported) -> Option<String> {
    match target {
        seal_ide_db::Imported::Item { key, .. } => Some(db.symbol_name(key.name).to_owned()),
        seal_ide_db::Imported::Module(module) => Some(module_label(db, module)),
        seal_ide_db::Imported::Variant { enum_key, variant } => Some(format!(
            "{}::{}",
            db.symbol_name(enum_key.name),
            db.symbol_name(*variant)
        )),
    }
}

const MAX_MODULE_ITEMS: usize = 20;

#[cfg(test)]
mod tests {
    use super::{HoverKind, token_at};

    #[test]
    fn token_at_finds_keywords_and_operators() {
        assert_eq!(
            token_at("func main", 1).expect("identifier"),
            ("func".to_owned(), seal_vfs::TextRange::new(0, 4))
        );
        assert_eq!(
            token_at("a -> b", 3).expect("operator"),
            ("->".to_owned(), seal_vfs::TextRange::new(2, 4))
        );
    }

    #[test]
    fn kinds_have_stable_labels() {
        assert_eq!(HoverKind::TraitMethod.label(), "trait method");
        assert_eq!(HoverKind::LanguageConstruct.label(), "language construct");
    }
}
