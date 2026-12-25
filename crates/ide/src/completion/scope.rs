//! Names in lexical and module scope.
//!
//! Phase 1 covers locals, parameters, captures, block constants and statics,
//! current-module declarations, imports, prelude names, generic parameters, and
//! `Self`. Paths and auto-imports are separate collectors.

use std::collections::HashSet;
use std::sync::Arc;

use seal_ast::{Ast, GenericParams, ItemKind};
use seal_ide_db::{
    Db, DeclKey, DeclKind, DefKind, HeaderFacts, Imported, ModulePath, Namespace, RootDatabase,
};
use seal_vfs::FileId;

use crate::scopes::{self, FileImportTarget};
use crate::{
    Cancellable, CancellationToken, CompletionKind, CompletionLabelDetail, CompletionOrigin,
};

use crate::cache::AnalysisCache;

use super::CompletionOptions;
use super::context::{Cursor, CursorContext};
use super::ranking::{Bucket, Candidate};

/// Adds every name visible at the cursor.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect(
    db: &RootDatabase,
    cache: &AnalysisCache,
    file: FileId,
    parse: &seal_ide_db::Parse,
    text: &str,
    offset: u32,
    cursor: &Cursor<'_>,
    _options: CompletionOptions,
    cancel: &CancellationToken,
    push: &mut impl FnMut(Candidate),
) -> Cancellable<()> {
    cancel.check()?;
    match &cursor.context {
        CursorContext::Expression(_) => {
            collect_locals(db, cache, file, parse, text, offset, push);
            cancel.check()?;
            if let Some(sources) = Sources::new(db, file, offset) {
                let mut seen = Seen::default();
                sources.collect(db, &cursor.context, &mut seen, push);
                collect_generics(db, &parse.ast, text, offset, true, push);
            }
        }
        CursorContext::Type(_) => {
            collect_primitives(push);
            collect_generics(db, &parse.ast, text, offset, false, push);
            cancel.check()?;
            if let Some(sources) = Sources::new(db, file, offset) {
                let mut seen = Seen::default();
                sources.collect(db, &cursor.context, &mut seen, push);
                collect_builtin_traits(db, &parse.ast, offset, &seen, push);
            }
        }
        CursorContext::Pattern(position) if position.bindings => {
            collect_locals(db, cache, file, parse, text, offset, push);
        }
        _ => {}
    }
    cancel.check()?;
    Ok(())
}

/// Names already contributed per namespace, used to apply shadowing.
#[derive(Default)]
struct Seen {
    values: HashSet<String>,
    types: HashSet<String>,
    modules: HashSet<String>,
}

impl Seen {
    /// Marks a name that shadows later sources in the same namespace.
    fn mark(&mut self, namespace: Namespace, name: &str) {
        match namespace {
            Namespace::Value => {
                self.values.insert(name.to_owned());
            }
            Namespace::Type | Namespace::Trait => {
                self.types.insert(name.to_owned());
            }
            Namespace::Macro => {}
        }
    }

    /// Marks a module name and returns whether it is new.
    fn insert_module(&mut self, name: &str) -> bool {
        self.modules.insert(name.to_owned())
    }

    /// Marks a namespace name and returns whether it is new.
    fn insert(&mut self, namespace: Namespace, name: &str) -> bool {
        match namespace {
            Namespace::Value => self.values.insert(name.to_owned()),
            Namespace::Type | Namespace::Trait => self.types.insert(name.to_owned()),
            Namespace::Macro => true,
        }
    }

    /// Returns whether the namespace already has the name.
    fn has(&self, namespace: Namespace, name: &str) -> bool {
        match namespace {
            Namespace::Value => self.values.contains(name),
            Namespace::Type | Namespace::Trait => self.types.contains(name),
            Namespace::Macro => false,
        }
    }
}

/// The package facts an expression or type source walks.
struct Sources {
    file: FileId,
    current: usize,
    facts: Arc<HeaderFacts>,
    module: ModulePath,
    macro_prelude: Option<(usize, Arc<HeaderFacts>, ModulePath)>,
    prelude: Option<(usize, Arc<HeaderFacts>, ModulePath)>,
}

impl Sources {
    fn new(db: &RootDatabase, file: FileId, offset: u32) -> Option<Self> {
        let project = db.project()?;
        let current = db.package_of(file)?;
        let facts = db.package_facts(current)?;
        let module = facts.file_module(file)?.clone();
        let macro_prelude = crate::macros::context(db, file, offset).and_then(|_| {
            let prelude = facts.macro_prelude()?;
            let package_facts = db.package_facts(prelude.package)?;
            Some((prelude.package, package_facts, prelude.path.clone()))
        });
        let prelude = project.packages[current]
            .prelude
            .as_ref()
            .and_then(|prelude| {
                let facts = db.package_facts(prelude.package)?;
                let module = module_path(db, &prelude.module);
                Some((prelude.package, facts, module))
            });
        Some(Self {
            file,
            current,
            facts,
            module,
            macro_prelude,
            prelude,
        })
    }

    fn collect(
        &self,
        db: &RootDatabase,
        context: &CursorContext,
        seen: &mut Seen,
        push: &mut impl FnMut(Candidate),
    ) {
        let wanted = Wanted::for_context(context);
        self.current_scope(db, wanted, seen, push);
        self.root_modules(db, wanted, seen, push);
        self.imports(db, wanted, seen, push);
        self.glob_imports(db, wanted, seen, push);
        if let Some((package, facts, module)) = &self.macro_prelude {
            prelude_scope(
                db,
                self.current,
                *package,
                (facts.as_ref(), module),
                wanted,
                seen,
                push,
            );
        }
        if let Some((package, facts, module)) = &self.prelude {
            prelude_scope(
                db,
                self.current,
                *package,
                (facts.as_ref(), module),
                wanted,
                seen,
                push,
            );
        }
    }

    /// Adds the declarations of the module the file belongs to.
    fn current_scope(
        &self,
        db: &RootDatabase,
        wanted: Wanted,
        seen: &mut Seen,
        push: &mut impl FnMut(Candidate),
    ) {
        let Some(scope) = self.facts.scope(&self.module) else {
            return;
        };
        let description = module_display(db, &self.module);
        for (namespace, name, declaration) in scope.declarations() {
            let label = db.symbol_name(name);
            seen.mark(namespace, label);
            if !wanted.accepts(namespace, Some(declaration.kind)) {
                continue;
            }
            if namespace == Namespace::Value
                && is_bang_macro(db, DeclKey::from_item(declaration.key))
            {
                continue;
            }
            push(
                Candidate::new(
                    label.to_owned(),
                    kind_of(declaration.kind),
                    Bucket::Module,
                    origin_of_file(db, self.file, declaration.key.file),
                )
                .with_key(DeclKey::from_item(declaration.key))
                .with_scope(format!("current:{description}")),
            );
        }
    }

    /// Adds the package's root modules and its dependency aliases.
    ///
    /// These are path roots: `std`, `core`, a local top-level module, or a
    /// module re-exported at the root. They are offered in expressions and in
    /// type positions so a path can start without typing `use first`.
    fn root_modules(
        &self,
        db: &RootDatabase,
        _wanted: Wanted,
        seen: &mut Seen,
        push: &mut impl FnMut(Candidate),
    ) {
        let root = ModulePath::root();
        for module in self.facts.modules() {
            if module.path.segments().len() != 1 {
                continue;
            }
            let Some(name) = module.path.segments().last() else {
                continue;
            };
            let label = db.symbol_name(*name).to_owned();
            if !seen.insert_module(&label) {
                continue;
            }
            push(super::paths::module_candidate(
                db,
                self.current,
                self.current,
                &module.path,
                label,
            ));
        }
        for export in self.facts.exports(&root) {
            if !export.visibility.is_public() && !self.module.starts_with(&root) {
                continue;
            }
            let Imported::Module(module) = export.target else {
                continue;
            };
            let label = db.symbol_name(export.name).to_owned();
            if !seen.insert_module(&label) {
                continue;
            }
            push(super::paths::module_candidate(
                db,
                self.current,
                module.package,
                &module.path,
                label,
            ));
        }
        let Some(project) = db.project() else {
            return;
        };
        for dependency in &project.packages[self.current].dependencies {
            if !seen.insert_module(&dependency.alias) {
                continue;
            }
            push(super::paths::module_candidate(
                db,
                self.current,
                dependency.package,
                &root,
                dependency.alias.clone(),
            ));
        }
    }

    /// Adds the file's imports.
    fn imports(
        &self,
        db: &RootDatabase,
        wanted: Wanted,
        seen: &mut Seen,
        push: &mut impl FnMut(Candidate),
    ) {
        let Some(imports) = scopes::file_imports(db, self.file) else {
            return;
        };
        for import in imports {
            match &import.target {
                FileImportTarget::Module { .. } => {
                    seen.insert_module(&import.name);
                }
                FileImportTarget::Item { namespace, .. } => {
                    seen.mark(*namespace, &import.name);
                }
                FileImportTarget::Variant { .. } => {
                    seen.mark(Namespace::Value, &import.name);
                }
            }
            match &import.target {
                FileImportTarget::Module { package, path } => {
                    let description = path_display(path);
                    push(
                        Candidate::new(
                            import.name,
                            CompletionKind::Module,
                            Bucket::Import,
                            origin_of(db, self.current, *package),
                        )
                        .with_detail(description.clone())
                        .with_label_detail(CompletionLabelDetail {
                            detail: None,
                            description: Some(description.clone()),
                        })
                        .with_scope(format!("import:{description}")),
                    );
                }
                FileImportTarget::Item { namespace, key } => {
                    let Some(definition) = item_definition(key.kind) else {
                        continue;
                    };
                    if !wanted.accepts(*namespace, Some(definition)) {
                        continue;
                    }
                    if *namespace == Namespace::Value && is_bang_macro(db, *key) {
                        continue;
                    }
                    let description =
                        file_scope(db, key.file).unwrap_or_else(|| "import".to_owned());
                    push(
                        Candidate::new(
                            import.name,
                            kind_of_decl(key.kind),
                            Bucket::Import,
                            origin_of_file(db, self.file, key.file),
                        )
                        .with_key(*key)
                        .with_scope(format!("import:{description}")),
                    );
                }
                FileImportTarget::Variant { enum_key, variant } => {
                    if !wanted.values {
                        continue;
                    }
                    let description =
                        file_scope(db, enum_key.file).unwrap_or_else(|| "import".to_owned());
                    let mut candidate = Candidate::new(
                        import.name,
                        CompletionKind::Variant,
                        Bucket::Import,
                        origin_of_file(db, self.file, enum_key.file),
                    )
                    .with_detail(format!("{}::{}", db.symbol_name(enum_key.name), variant))
                    .with_scope(format!("import:{description}"));
                    if let Some(key) = crate::hover::variant_key_in(db, enum_key, variant) {
                        candidate = candidate.with_key(key);
                    }
                    push(candidate);
                }
            }
        }
    }

    /// Adds names brought into scope by a glob import.
    ///
    /// Explicit imports and declarations shadow globs, and a name reached by
    /// two globs is offered once. Namespace rules match the compiler: a module
    /// glob exports modules and items, and an enum variant glob exports values.
    fn glob_imports(
        &self,
        db: &RootDatabase,
        wanted: Wanted,
        seen: &mut Seen,
        push: &mut impl FnMut(Candidate),
    ) {
        let Some(imports) = scopes::file_glob_imports(db, self.file) else {
            return;
        };
        for import in imports {
            match &import.target {
                FileImportTarget::Module { package, path } => {
                    if !seen.insert_module(&import.name) {
                        continue;
                    }
                    let description = path_display(path);
                    push(
                        Candidate::new(
                            import.name,
                            CompletionKind::Module,
                            Bucket::Import,
                            origin_of(db, self.current, *package),
                        )
                        .with_detail(description.clone())
                        .with_label_detail(CompletionLabelDetail {
                            detail: None,
                            description: Some(description.clone()),
                        })
                        .with_scope(format!("glob:{description}")),
                    );
                }
                FileImportTarget::Item { namespace, key } => {
                    let Some(definition) = item_definition(key.kind) else {
                        continue;
                    };
                    if !wanted.accepts(*namespace, Some(definition)) {
                        continue;
                    }
                    if *namespace == Namespace::Value && is_bang_macro(db, *key) {
                        continue;
                    }
                    if !seen.insert(*namespace, &import.name) {
                        continue;
                    }
                    let description =
                        file_scope(db, key.file).unwrap_or_else(|| "import".to_owned());
                    push(
                        Candidate::new(
                            import.name,
                            kind_of_decl(key.kind),
                            Bucket::Import,
                            origin_of_file(db, self.file, key.file),
                        )
                        .with_key(*key)
                        .with_scope(format!("glob:{description}")),
                    );
                }
                FileImportTarget::Variant { enum_key, variant } => {
                    if !wanted.values || !seen.insert(Namespace::Value, &import.name) {
                        continue;
                    }
                    let description =
                        file_scope(db, enum_key.file).unwrap_or_else(|| "import".to_owned());
                    let mut candidate = Candidate::new(
                        import.name,
                        CompletionKind::Variant,
                        Bucket::Import,
                        origin_of_file(db, self.file, enum_key.file),
                    )
                    .with_detail(format!("{}::{}", db.symbol_name(enum_key.name), variant))
                    .with_scope(format!("glob:{description}"));
                    if let Some(key) = crate::hover::variant_key_in(db, enum_key, variant) {
                        candidate = candidate.with_key(key);
                    }
                    push(candidate);
                }
            }
        }
    }
}

/// The namespaces and kinds a context accepts.
#[derive(Clone, Copy)]
struct Wanted {
    values: bool,
    types: bool,
}

impl Wanted {
    fn for_context(context: &CursorContext) -> Self {
        match context {
            CursorContext::Type(_) => Self {
                values: false,
                types: true,
            },
            _ => Self {
                values: true,
                types: true,
            },
        }
    }

    fn accepts(self, namespace: Namespace, kind: Option<DefKind>) -> bool {
        let accepted = match namespace {
            Namespace::Value => self.values,
            Namespace::Type | Namespace::Trait => self.types,
            Namespace::Macro => false,
        };
        accepted && kind.is_some()
    }
}

/// Adds locals, parameters, captures, and block constants/statics.
fn collect_locals(
    db: &RootDatabase,
    cache: &AnalysisCache,
    file: FileId,
    parse: &seal_ide_db::Parse,
    text: &str,
    offset: u32,
    push: &mut impl FnMut(Candidate),
) {
    let Some(locals) = cache.locals(db, file) else {
        return;
    };
    for binding in locals.visible_at(db, &parse.ast, text, offset) {
        let name = binding.name;
        let detail = binding
            .declared_type
            .as_ref()
            .map(|ty| format!("{name}: {ty}"))
            .unwrap_or_else(|| name.clone());
        let description = match binding.kind {
            crate::SemanticTokenKind::Parameter => "parameter",
            _ => "local",
        };
        push(
            Candidate::new(
                name,
                CompletionKind::Variable,
                Bucket::Local,
                CompletionOrigin::CurrentFile,
            )
            .with_detail(detail)
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some(description.to_owned()),
            })
            .with_scope("local")
            .with_depth(binding.depth),
        );
    }
}

/// Adds the primitive type names.
fn collect_primitives(push: &mut impl FnMut(Candidate)) {
    for primitive in seal_ast::PrimitiveType::ALL {
        push(
            Candidate::new(
                primitive.as_str(),
                CompletionKind::Struct,
                Bucket::Builtin,
                CompletionOrigin::Intrinsic,
            )
            .with_detail("primitive type")
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some("primitive".to_owned()),
            })
            .with_scope("primitive"),
        );
    }
}

/// Adds the compiler-provided traits available in type positions.
fn collect_builtin_traits(
    db: &RootDatabase,
    ast: &Ast,
    offset: u32,
    seen: &Seen,
    push: &mut impl FnMut(Candidate),
) {
    let Some(semantics) = db.package_semantics(0) else {
        return;
    };
    for (name, item) in semantics.builtin_traits() {
        if seen.has(Namespace::Trait, name) || generic_param_in_scope(db, ast, offset, name) {
            continue;
        }
        push(
            Candidate::new(
                name.clone(),
                CompletionKind::Trait,
                Bucket::Builtin,
                CompletionOrigin::Intrinsic,
            )
            .with_detail("builtin trait")
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some("builtin trait".to_owned()),
            })
            .with_key(item.key)
            .with_scope("builtin"),
        );
    }
    if !seen.has(Namespace::Trait, "Sized") && !generic_param_in_scope(db, ast, offset, "Sized") {
        push(
            Candidate::new(
                "Sized",
                CompletionKind::Trait,
                Bucket::Builtin,
                CompletionOrigin::Intrinsic,
            )
            .with_detail("builtin trait")
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some("builtin trait".to_owned()),
            })
            .with_scope("builtin"),
        );
    }
}

/// Returns whether a generic parameter with `name` is visible at `offset`.
pub(crate) fn generic_param_in_scope(
    db: &RootDatabase,
    ast: &Ast,
    offset: u32,
    wanted: &str,
) -> bool {
    for (_, item) in ast.item_arena().iter_enumerated() {
        if item.span.lo().to_u32() > offset || offset > item.span.hi().to_u32() {
            continue;
        }
        if let Some(generics) = generics_of(&item.kind) {
            for id in &generics.params {
                if db.symbol_name(ast.generic_param(*id).name) == wanted {
                    return true;
                }
            }
        }
        if wanted == "Self" && matches!(&item.kind, ItemKind::Impl(_) | ItemKind::Trait(_)) {
            return true;
        }
    }
    false
}

/// Adds generic parameters and `Self` visible at the offset.
///
/// In expression context a const parameter is a value, labeled as a constant
/// with its declared scalar type. In type context only type parameters are
/// visible; a const parameter is not a type.
fn collect_generics(
    db: &RootDatabase,
    ast: &Ast,
    text: &str,
    offset: u32,
    expression: bool,
    push: &mut impl FnMut(Candidate),
) {
    let mut seen = HashSet::new();
    for (_, item) in ast.item_arena().iter_enumerated() {
        if item.span.lo().to_u32() > offset || offset > item.span.hi().to_u32() {
            continue;
        }
        if let Some(generics) = generics_of(&item.kind) {
            for id in &generics.params {
                let parameter = ast.generic_param(*id);
                let label = db.symbol_name(parameter.name).to_owned();
                match &parameter.kind {
                    seal_ast::GenericParamKind::Type { .. } => {
                        if !seen.insert(label.clone()) {
                            continue;
                        }
                        push(
                            Candidate::new(
                                label,
                                CompletionKind::TypeParameter,
                                Bucket::Local,
                                CompletionOrigin::CurrentFile,
                            )
                            .with_detail("type parameter")
                            .with_label_detail(CompletionLabelDetail {
                                detail: None,
                                description: Some("type parameter".to_owned()),
                            })
                            .with_scope("generic"),
                        );
                    }
                    seal_ast::GenericParamKind::Const { ty, .. } => {
                        if !expression || !seen.insert(label.clone()) {
                            continue;
                        }
                        let range = crate::resolve::span_range(ast.ty(*ty).span);
                        let type_name = text
                            .get(range.start as usize..range.end as usize)
                            .unwrap_or("_")
                            .trim();
                        push(
                            Candidate::new(
                                label,
                                CompletionKind::Constant,
                                Bucket::Local,
                                CompletionOrigin::CurrentFile,
                            )
                            .with_detail(format!("const parameter: {type_name}"))
                            .with_label_detail(CompletionLabelDetail {
                                detail: Some(type_name.to_owned()),
                                description: Some("const parameter".to_owned()),
                            })
                            .with_scope("generic"),
                        );
                    }
                }
            }
        }
        if matches!(&item.kind, ItemKind::Impl(_) | ItemKind::Trait(_))
            && seen.insert("Self".to_owned())
        {
            push(
                Candidate::new(
                    "Self",
                    CompletionKind::TypeParameter,
                    Bucket::Local,
                    CompletionOrigin::CurrentFile,
                )
                .with_detail("Self")
                .with_label_detail(CompletionLabelDetail {
                    detail: None,
                    description: Some("type parameter".to_owned()),
                })
                .with_scope("generic"),
            );
        }
    }
}

/// Pushes the region names in scope at `offset`.
///
/// A region is written with a leading quote, so the prefix is the only signal
/// the caret gives. The item's own regions come first, then the two names every
/// scope accepts.
pub(crate) fn collect_regions(
    db: &RootDatabase,
    ast: &Ast,
    offset: u32,
    push: &mut impl FnMut(Candidate),
) {
    let mut seen = HashSet::new();
    for (_, item) in ast.item_arena().iter_enumerated() {
        if item.span.lo().to_u32() > offset || offset > item.span.hi().to_u32() {
            continue;
        }
        let Some(generics) = generics_of(&item.kind) else {
            continue;
        };
        for region in &generics.regions {
            let mut label = String::from("'");
            label.push_str(db.symbol_name(region.name));
            if !seen.insert(label.clone()) {
                continue;
            }
            push(
                Candidate::new(
                    label,
                    CompletionKind::TypeParameter,
                    Bucket::Local,
                    CompletionOrigin::CurrentFile,
                )
                .with_detail("region")
                .with_scope("region"),
            );
        }
    }
    for label in ["'static", "'_"] {
        if !seen.insert(label.to_owned()) {
            continue;
        }
        push(
            Candidate::new(
                label.to_owned(),
                CompletionKind::TypeParameter,
                Bucket::Local,
                CompletionOrigin::CurrentFile,
            )
            .with_detail("region")
            .with_scope("region"),
        );
    }
}

/// Returns the generics written on an item.
fn generics_of(kind: &ItemKind) -> Option<&GenericParams> {
    Some(match kind {
        ItemKind::Func(function) => &function.generics,
        ItemKind::Struct(declaration) => &declaration.generics,
        ItemKind::Union(declaration) => &declaration.generics,
        ItemKind::Enum(declaration) => &declaration.generics,
        ItemKind::Impl(declaration) => &declaration.generics,
        ItemKind::Trait(declaration) => &declaration.generics,
        ItemKind::TraitMethod(declaration) => &declaration.generics,
        ItemKind::TypeAlias(declaration) => &declaration.generics,
        ItemKind::AssocTypeDecl(declaration) => &declaration.generics,
        _ => return None,
    })
}

/// Adds the public names of the prelude module.
fn prelude_scope(
    db: &RootDatabase,
    current: usize,
    package: usize,
    (facts, module): (&HeaderFacts, &ModulePath),
    wanted: Wanted,
    seen: &mut Seen,
    push: &mut impl FnMut(Candidate),
) {
    let description = module_display(db, module);
    let origin = origin_of(db, current, package);
    for export in facts.exports(module) {
        if !export.visibility.is_public() {
            continue;
        }
        let label = db.symbol_name(export.name).to_owned();
        match &export.target {
            Imported::Item { namespace, key } => {
                let Some(kind) = crate::facts::declaration_kind(db, *key) else {
                    continue;
                };
                if seen.has(*namespace, &label) {
                    continue;
                }
                if !wanted.accepts(*namespace, Some(kind)) {
                    continue;
                }
                if *namespace == Namespace::Value && is_bang_macro(db, DeclKey::from_item(*key)) {
                    continue;
                }
                seen.insert(*namespace, &label);
                push(
                    Candidate::new(label, kind_of(kind), Bucket::Prelude, origin)
                        .with_key(DeclKey::from_item(*key))
                        .with_scope(format!("prelude:{description}")),
                );
            }
            Imported::Variant { enum_key, variant } => {
                if !wanted.values || !seen.insert(Namespace::Value, &label) {
                    continue;
                }
                let mut candidate =
                    Candidate::new(label, CompletionKind::Variant, Bucket::Prelude, origin)
                        .with_detail(format!(
                            "{}::{}",
                            db.symbol_name(enum_key.name),
                            db.symbol_name(*variant)
                        ))
                        .with_scope(format!("prelude:{description}"));
                let enum_key = DeclKey::from_item(*enum_key);
                if let Some(key) =
                    crate::hover::variant_key_in(db, &enum_key, db.symbol_name(*variant))
                {
                    candidate = candidate.with_key(key);
                }
                push(candidate);
            }
            Imported::Module(module) => {
                if !seen.insert_module(&label) {
                    continue;
                }
                let description = module_display(db, &module.path);
                push(
                    Candidate::new(
                        label,
                        CompletionKind::Module,
                        Bucket::Prelude,
                        origin_of(db, current, module.package),
                    )
                    .with_detail(description.clone())
                    .with_label_detail(CompletionLabelDetail {
                        detail: None,
                        description: Some(description.clone()),
                    })
                    .with_scope(format!("prelude:{description}")),
                );
            }
        }
    }
}

/// Returns the item kind a declaration key names.
/// Returns whether the declaration is a `!` supermacro.
///
/// Such a name belongs to the value namespace but is invoked with a bang, so
/// the macro collector offers it and this scope skips the plain call form.
fn is_bang_macro(db: &RootDatabase, key: DeclKey) -> bool {
    let Some(item) = key.item_key() else {
        return false;
    };
    let Some(package) = db.package_of(key.file) else {
        return false;
    };
    db.package_facts(package)
        .and_then(|facts| facts.macro_facts(item).map(|facts| facts.form == "bang"))
        .unwrap_or(false)
}

fn item_definition(kind: DeclKind) -> Option<DefKind> {
    match kind {
        DeclKind::Item(kind) => Some(kind),
        DeclKind::Member(_) => None,
    }
}

/// Maps a definition kind to a completion kind.
pub(crate) fn kind_of(kind: DefKind) -> CompletionKind {
    match kind {
        DefKind::Function
        | DefKind::ExternFunction
        | DefKind::HostFunction
        | DefKind::TraitMethod => CompletionKind::Function,
        DefKind::Const | DefKind::AssocConst | DefKind::ConstExpr => CompletionKind::Constant,
        DefKind::Static | DefKind::ExternStatic => CompletionKind::Static,
        DefKind::Struct => CompletionKind::Struct,
        DefKind::Union => CompletionKind::Union,
        DefKind::OpaqueType => CompletionKind::OpaqueType,
        DefKind::TypeAlias | DefKind::AssocType => CompletionKind::TypeAlias,
        DefKind::Enum => CompletionKind::Enum,
        DefKind::Variant => CompletionKind::Variant,
        DefKind::Trait => CompletionKind::Trait,
        DefKind::Macro => CompletionKind::Macro,
        DefKind::GenericParam => CompletionKind::TypeParameter,
        DefKind::Field => CompletionKind::Field,
        DefKind::Impl | DefKind::Closure => CompletionKind::Function,
        DefKind::Param | DefKind::Binding | DefKind::Capture => CompletionKind::Variable,
    }
}

/// Maps a declaration key to a completion kind.
fn kind_of_decl(kind: DeclKind) -> CompletionKind {
    match kind {
        DeclKind::Item(kind) => kind_of(kind),
        DeclKind::Member(member) => match member {
            seal_ide_db::MemberKind::Field => CompletionKind::Field,
            seal_ide_db::MemberKind::Variant => CompletionKind::Variant,
            seal_ide_db::MemberKind::TraitMethod | seal_ide_db::MemberKind::ImplMethod => {
                CompletionKind::Method
            }
            seal_ide_db::MemberKind::AssocType => CompletionKind::TypeAlias,
            seal_ide_db::MemberKind::AssocConst => CompletionKind::Constant,
        },
    }
}

/// Returns where a declaration's names rank relative to the request file.
pub(crate) fn origin_of_file(db: &RootDatabase, request: FileId, file: FileId) -> CompletionOrigin {
    if db.project().is_none() {
        return CompletionOrigin::Workspace;
    }
    if file == request {
        return CompletionOrigin::CurrentFile;
    }
    let Some(current) = db.package_of(request) else {
        return CompletionOrigin::Workspace;
    };
    let Some(package) = db.package_of(file) else {
        return CompletionOrigin::Workspace;
    };
    origin_of(db, current, package)
}

/// Returns where a package's names rank.
pub(crate) fn origin_of(db: &RootDatabase, current: usize, package: usize) -> CompletionOrigin {
    let Some(project) = db.project() else {
        return CompletionOrigin::Workspace;
    };
    let Some(target) = project.packages.get(package) else {
        return CompletionOrigin::Workspace;
    };
    if package == current {
        CompletionOrigin::Workspace
    } else if target.stdlib {
        CompletionOrigin::Stdlib
    } else {
        CompletionOrigin::Dependency
    }
}

/// Returns the module path a file belongs to.
pub(crate) fn file_scope(db: &RootDatabase, file: FileId) -> Option<String> {
    let package = db.package_of(file)?;
    let facts = db.package_facts(package)?;
    let module = facts.file_module(file)?;
    Some(module_display(db, module))
}

/// Renders a module path written as strings.
pub(crate) fn path_display(path: &[String]) -> String {
    if path.is_empty() {
        "root".to_owned()
    } else {
        path.join("::")
    }
}

/// Renders a module path for a label detail.
pub(crate) fn module_display(db: &RootDatabase, module: &ModulePath) -> String {
    if module.is_root() {
        return "root".to_owned();
    }
    module
        .segments()
        .iter()
        .map(|segment| db.symbol_name(*segment))
        .collect::<Vec<_>>()
        .join("::")
}

/// Interns a path written as strings.
pub(crate) fn module_path(db: &RootDatabase, segments: &[String]) -> ModulePath {
    ModulePath::new(
        segments
            .iter()
            .map(|segment| db.symbols().intern(segment))
            .collect(),
    )
}
