//! Item collection and duplicate checks.

use seal_ast::{
    BlockId as AstBlockId, GenericParams, ImplDecl, ItemId, ItemKind, ParamId, PrimitiveType,
    TokenTree, TypeId as AstTypeId, TypeKind, WhereClause,
};
use seal_attributes::AttributeKind;
use seal_def::{DefData, DefId, DefKind, Visibility};
use seal_error_codes as codes;
use seal_hash::FxHashMap;
use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};
use seal_ty::{
    AdtKind, Bound, GenericSignature, NormalizeStatus, ParamEnv, RefKind, TraitRef, TyId, TyKind,
};

use super::{ItemRef, Lowering};
use crate::generics::InherentImpl;
use crate::module::Namespace;
use crate::{Protocol, ReceiverKind};

/// One method signature declared by a trait.
///
/// The parameter and return types stay in the AST because they name `Self`,
/// which only has a meaning per implementation. Validating an impl re-lowers
/// them with the concrete type bound to [`Lowering::self_ty`].
#[derive(Clone, Debug)]
pub(super) struct TraitMethodSig {
    pub(super) def: DefId,
    pub(super) name: Symbol,
    pub(super) name_span: Span,
    /// Whether the declaration is `unsafe func`.
    pub(super) is_unsafe: bool,
    pub(super) receiver: Option<ReceiverKind>,
    /// Whether the declaration had a `self` parameter, even if it was invalid.
    pub(super) has_self_parameter: bool,
    /// Parameter types after the receiver, in declaration order.
    pub(super) params: Vec<(AstTypeId, Span)>,
    /// The declared return type, or `None` for unit.
    pub(super) ret: Option<AstTypeId>,
    /// The default body, or `None` when every implementation must supply one.
    pub(super) body: Option<AstBlockId>,
}

/// One `impl Trait for Type` block waiting for signature validation.
#[derive(Clone)]
pub(super) struct PendingTraitImpl {
    pub(super) impl_def: DefId,
    pub(super) trait_ref: TraitRef,
    pub(super) self_ty: TyId,
    pub(super) span: Span,
    /// The functions in source order, as `(definition, name)`.
    pub(super) functions: Vec<(DefId, Symbol)>,
    /// The associated constants in source order, as `(name, definition)`.
    pub(super) constants: Vec<(Symbol, DefId)>,
}

/// One trait implementation whose associated-type definitions are deferred.
///
/// The definitions are collected with the header but lowered after every type
/// declaration exists, because a right-hand side may name a struct, enum, or
/// alias whose semantic form is only built in a later pass.
#[derive(Clone)]
pub(super) struct PendingImplAssoc {
    /// The implementation the definitions belong to.
    pub(super) impl_def: DefId,
    /// The file that owns the definition syntax.
    pub(super) unit: usize,
    /// The trait the implementation provides.
    pub(super) trait_ref: TraitRef,
    /// The type that plays the role of `Self`.
    pub(super) self_ty: TyId,
    /// The definitions in source order.
    pub(super) entries: Vec<PendingAssocDef>,
}

/// One associated type an implementation supplies, in either spelling.
#[derive(Clone)]
pub(super) struct PendingAssocDef {
    /// The name as written.
    pub(super) name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub(super) name_span: Span,
    /// The body item, when the definition is written as an item.
    pub(super) item: Option<ItemRef>,
    /// The body definition's right-hand side and span.
    pub(super) definition: Option<(seal_ast::TypeId, Span)>,
    /// The header binding's right-hand side and span.
    pub(super) binding: Option<(seal_ast::TypeId, Span)>,
}

/// One implementation function's signature after `Self` substitution.
struct ImplSignature {
    name: Symbol,
    name_span: Span,
    is_unsafe: bool,
    params: Vec<TyId>,
    ret: TyId,
}

/// Maps a semantic trait-method receiver to the HIR receiver form.
fn protocol_receiver(method: &seal_ty::TraitMethodDef) -> Option<ReceiverKind> {
    method.receiver.map(|receiver| match receiver.reference {
        None => ReceiverKind::Value,
        Some(RefKind::Shared) => ReceiverKind::Shared,
        Some(RefKind::Exclusive) => ReceiverKind::Exclusive,
    })
}

impl Lowering<'_> {
    /// Creates a definition for every item before any body is lowered, so calls
    /// and type annotations work regardless of declaration order.
    ///
    /// Collection runs in dependency order: structs, enums, traits, free
    /// functions, and finally impl blocks. An impl needs its target type and,
    /// when it names a trait, the trait declaration; a body that calls
    /// `Point::new` needs the impl registry to be complete, so bodies are
    /// lowered only after every pass.
    pub(super) fn collect_items(&mut self) {
        // An item whose prefix names an attribute macro has no final shape
        // yet. Collecting it here would publish the original declaration and
        // force the attribute pass to take it back out; leaving it for the
        // generated unit means the replacement is the only declaration ever
        // collected.
        let items: Vec<ItemRef> = self
            .top_level_items()
            .into_iter()
            .filter(|item| !self.item_awaits_attribute(*item))
            .collect();
        self.collect_items_of(&items);
    }

    /// Returns whether the item is waiting for an attribute macro.
    pub(super) fn item_awaits_attribute(&self, item: ItemRef) -> bool {
        self.pending_attributes
            .iter()
            .any(|pending| pending.unit == item.unit && pending.item == Some(item.id))
    }

    /// Creates definitions for the given items.
    ///
    /// Item expansion appends a unit and then calls this with the unit's items,
    /// so a generated declaration is defined before the next round resolves the
    /// calls that follow it.
    pub(super) fn collect_items_of(&mut self, items: &[ItemRef]) {
        // Record the passes that would find work before their scans run. The
        // scans are cheap per item but dominate a large package when every
        // item is a function, so a package without impls, externs, or item
        // calls skips them entirely.
        let mut has_structs = false;
        let mut has_unions = false;
        let mut has_opaque_types = false;
        let mut has_enums = false;
        let mut has_aliases = false;
        let mut has_traits = false;
        let mut has_functions = false;
        let mut has_values = false;
        let mut has_macros = false;
        for item in items {
            seal_cancel::checkpoint();
            self.enter_unit(item.unit);
            match &self.ast.item(item.id).kind {
                ItemKind::Struct(_) => has_structs = true,
                ItemKind::Union(_) => has_unions = true,
                ItemKind::OpaqueType(_) => has_opaque_types = true,
                ItemKind::Enum(_) => has_enums = true,
                ItemKind::TypeAlias(_) => has_aliases = true,
                ItemKind::Trait(_) => has_traits = true,
                ItemKind::Func(_) => has_functions = true,
                ItemKind::Const(_) | ItemKind::Static(_) => has_values = true,
                ItemKind::Macro(_) => has_macros = true,
                ItemKind::MacroCall(_) => self.has_item_calls = true,
                ItemKind::Impl(_) => self.has_impls = true,
                ItemKind::ExternFunc(_) | ItemKind::ExternStatic(_) | ItemKind::ExternBlock(_) => {
                    self.has_extern_items = true;
                }
                _ => {}
            }
        }
        // `Module` and `Use` are syntax only here: the module graph already
        // consumed them, and every collection loop below skips them.
        for item in items.iter().filter(|_| has_structs) {
            self.enter_unit(item.unit);
            let item_id = item.id;
            let ItemKind::Struct(declaration) = &self.ast.item(item_id).kind else {
                continue;
            };
            let span = self.ast.item(item_id).span;
            self.collect_struct(
                item_id,
                declaration.name,
                declaration.name_span,
                declaration.name_ctx,
                span,
            );
        }

        for item in items.iter().filter(|_| has_unions) {
            self.enter_unit(item.unit);
            let item_id = item.id;
            let ItemKind::Union(declaration) = &self.ast.item(item_id).kind else {
                continue;
            };
            let span = self.ast.item(item_id).span;
            self.collect_union(
                item_id,
                declaration.name,
                declaration.name_span,
                declaration.name_ctx,
                span,
            );
        }

        for item in items.iter().filter(|_| has_opaque_types) {
            self.enter_unit(item.unit);
            let item_id = item.id;
            let ItemKind::OpaqueType(declaration) = &self.ast.item(item_id).kind else {
                continue;
            };
            let span = self.ast.item(item_id).span;
            self.collect_opaque_type(
                item_id,
                declaration.name,
                declaration.name_span,
                declaration.name_ctx,
                span,
            );
        }

        for item in items.iter().filter(|_| has_enums) {
            self.enter_unit(item.unit);
            let item_id = item.id;
            let ItemKind::Enum(declaration) = &self.ast.item(item_id).kind else {
                continue;
            };
            let span = self.ast.item(item_id).span;
            self.collect_enum(
                item_id,
                declaration.name,
                declaration.name_span,
                declaration.name_ctx,
                span,
            );
        }

        for item in items.iter().filter(|_| has_aliases) {
            self.enter_unit(item.unit);
            let item_id = item.id;
            let ItemKind::TypeAlias(declaration) = &self.ast.item(item_id).kind else {
                continue;
            };
            let span = self.ast.item(item_id).span;
            self.collect_type_alias(
                item_id,
                declaration.name,
                declaration.name_span,
                declaration.name_ctx,
                span,
            );
        }

        for item in items.iter().filter(|_| has_traits) {
            self.enter_unit(item.unit);
            let item_id = item.id;
            let ItemKind::Trait(declaration) = &self.ast.item(item_id).kind else {
                continue;
            };
            let span = self.ast.item(item_id).span;
            self.collect_trait(
                item_id,
                declaration.name,
                declaration.name_span,
                declaration.name_ctx,
                span,
            );
        }

        for item in items.iter().filter(|_| has_functions) {
            self.enter_unit(item.unit);
            let item_id = item.id;
            let ItemKind::Func(declaration) = &self.ast.item(item_id).kind else {
                continue;
            };
            let span = self.ast.item(item_id).span;
            self.collect_function(
                item_id,
                declaration.name,
                declaration.name_span,
                declaration.name_ctx,
                span,
            );
        }

        for item in items.iter().filter(|_| has_values) {
            self.enter_unit(item.unit);
            let item_id = item.id;
            let (kind, name, name_span, name_ctx, mutable, span) =
                match &self.ast.item(item_id).kind {
                    ItemKind::Const(declaration) => (
                        DefKind::Const,
                        declaration.name,
                        declaration.name_span,
                        declaration.name_ctx,
                        false,
                        self.ast.item(item_id).span,
                    ),
                    ItemKind::Static(declaration) => (
                        DefKind::Static,
                        declaration.name,
                        declaration.name_span,
                        declaration.name_ctx,
                        declaration.mutable,
                        self.ast.item(item_id).span,
                    ),
                    _ => continue,
                };
            self.collect_value(item_id, kind, name, name_span, name_ctx, mutable, span);
        }

        for item in items.iter().filter(|_| has_macros) {
            self.enter_unit(item.unit);
            let item_id = item.id;
            let ItemKind::Macro(declaration) = &self.ast.item(item_id).kind else {
                continue;
            };
            let span = self.ast.item(item_id).span;
            let declaration = declaration.clone();
            self.collect_macro(item_id, &declaration, span);
        }
    }

    /// Registers a macro definition and compiles its rules.
    ///
    /// The rules are compiled once, here, because a definition is validated
    /// against its own output grammar rather than per call site. A definition
    /// that fails to compile still exists as a definition, so duplicate checks
    /// and name resolution keep working; only expansion is rejected.
    /// Publishes a `@supermacro` function in its module's macro namespace.
    ///
    /// A macro definition is an item in the macro namespace whatever engine
    /// implements it (D12): the call site writes one name, and two definitions
    /// with that name are `E2001` regardless of kind. The definition stays a
    /// function in the value namespace too, which is what lets the front end
    /// reject a value reference with a precise diagnostic instead of an
    /// unresolved name.
    ///
    /// A declaration whose contract was rejected is not published: the contract
    /// pass already reported it, and a call must not resolve to a macro that
    /// cannot exist.
    fn record_macro_definition(
        &mut self,
        item_id: ItemId,
        definition: DefId,
        name: Symbol,
        name_span: Span,
        ctx: seal_symbol::SyntaxContextId,
    ) {
        if self.supermacro_spec_of(item_id).is_none() {
            return;
        }
        if !self.is_macro_definition(definition) {
            return;
        }
        // The mode is the one the return type names, recorded once here so a
        // compiled definition and a diagnostic read the same answer.
        if let Some(mode) = self.supermacro_mode_of(item_id) {
            self.hir_mut().insert_supermacro_mode(definition, mode);
        }
        if let Some(first) = self.module_name_conflict(Namespace::Macro, name, ctx) {
            self.duplicate(
                first,
                name_span,
                format!(
                    "the macro `{}` is defined twice",
                    self.interner.resolve(name)
                ),
                codes::E2001,
            );
            return;
        }
        self.insert_module_name(Namespace::Macro, name, ctx, definition);
    }

    /// Returns the mode a valid `@supermacro` declaration returns.
    fn supermacro_mode_of(&self, item_id: ItemId) -> Option<Symbol> {
        let ItemKind::Func(declaration) = &self.ast.item(item_id).kind else {
            return None;
        };
        let ret = declaration.ret?;
        self.outcome_mode(&self.ast, ret).map(|(mode, _)| mode)
    }

    fn collect_macro(&mut self, item_id: ItemId, declaration: &seal_ast::MacroDecl, span: Span) {
        let name = declaration.name;
        let name_span = declaration.name_span;
        let ctx = declaration.name_ctx;
        if let Some(first) = self.module_name_conflict(Namespace::Macro, name, ctx) {
            self.duplicate(
                first,
                name_span,
                format!(
                    "the macro `{}` is defined twice",
                    self.interner.resolve(name)
                ),
                codes::E2001,
            );
            return;
        }
        let definition = self.define_item(
            item_id,
            DefData::new(DefKind::Macro, name, name_span, span, None, false),
        );
        self.reject_unspellable_name(definition, item_id, name, name_span, ctx);
        self.insert_module_name(Namespace::Macro, name, ctx, definition);
        let unit = self.current_unit;
        let file = self.files[unit].file;
        let group = self.files[unit].origin.map(|_| unit);
        // A generated macro's template belongs to the expansion that emitted
        // it, so the tokens of its body resolve at that definition site; the
        // unit's own module is where it was declared. A source macro is its own
        // definition site.
        let recorded = self.files[unit].def_site;
        let def_site = recorded.unwrap_or_else(|| {
            self.expander.intern_def_site(seal_expand::DefSite::new(
                self.current_package.index(),
                self.current_instance.index(),
                self.current_module.index(),
                file.index(),
            ))
        });
        let source = seal_expand::MacroSource {
            name,
            kind: declaration.kind,
            def_site,
            def_ctx: self.files[unit].ctx,
            rules: declaration
                .rules
                .iter()
                .map(|rule| seal_expand::RuleSource {
                    matcher: rule.matcher.clone(),
                    // A list template is written as one braced group, and the
                    // list grammar validates its contents, so the group is not
                    // part of the tokens the expander compiles.
                    template: if declaration.kind.is_list() {
                        match rule.template.as_slice() {
                            [TokenTree::Group { tokens, .. }] => tokens.clone(),
                            other => other.to_vec(),
                        }
                    } else {
                        rule.template.clone()
                    },
                    span: rule.span,
                })
                .collect(),
        };
        let compilation =
            match seal_expand::compile(&source, &seal_expand::Limits::LANGUAGE, &self.interner) {
                Ok(compilation) => compilation,
                Err(errors) => {
                    for error in &errors {
                        self.report_expand_error(error);
                    }
                    return;
                }
            };
        for lint in &compilation.lints {
            let detail = match lint {
                seal_expand::Lint::UnusedCapture { name, .. } => format!(
                    "the capture `${}` is never used in the template",
                    self.interner.resolve(*name)
                ),
                seal_expand::Lint::UnreachableRule { rule, previous, .. } => format!(
                    "rule {} can never match: rule {} already accepts every input it can",
                    rule + 1,
                    previous + 1
                ),
            };
            let builder = self
                .dcx
                .warning(format!("{}: {detail}", lint.name()))
                .lint(lint.name())
                .primary(lint.span(), detail.clone());
            // A lint on a macro a call generated names the call, so the reader
            // can see why the definition they never wrote is being reported.
            match self.unit_expansion() {
                Some(expansion) => builder.expansion(expansion).emit(),
                None => builder.emit(),
            };
        }
        let module = self.current_module;
        let interner = self.interner.clone();
        self.hir_mut().insert_macro_def(
            definition,
            crate::MacroDef {
                kind: declaration.kind,
                definition: compilation.definition,
                def_site,
                module,
                file: Some(file),
                group,
                rules: declaration
                    .rules
                    .iter()
                    .map(|rule| crate::MacroRuleText {
                        matcher: seal_expand::print_tree(
                            std::slice::from_ref(&rule.matcher),
                            &interner,
                        ),
                        template: seal_expand::print_tree(&rule.template, &interner),
                    })
                    .collect(),
            },
        );
        if let Some(group) = group {
            self.macro_group.insert((group, name), definition);
        }
    }

    /// Registers impl blocks after every declaration default is lowered.
    ///
    /// An impl header can omit a trait argument that has a default, as in
    /// `impl Add for Point` when `Rhs = Self`. Lowering the header during item
    /// collection would read the default before its semantic type exists.
    pub(super) fn collect_impls(&mut self) {
        let items = self.top_level_items();
        for item in items {
            // A block waiting for an attribute macro has no final shape yet;
            // collecting it here would publish the source declaration and then
            // collect the macro's output as a second one.
            if self.item_awaits_attribute(item) {
                continue;
            }
            if !self.collected_impls.insert((item.unit, item.id)) {
                continue;
            }
            self.enter_unit(item.unit);
            let item_id = item.id;
            let ItemKind::Impl(declaration) = &self.ast.item(item_id).kind else {
                continue;
            };
            let span = self.ast.item(item_id).span;
            let declaration = declaration.clone();
            if declaration.trait_ref.is_some() {
                self.collect_trait_impl(item_id, &declaration, span);
            } else {
                self.collect_inherent_impl(item_id, &declaration, span);
            }
        }
    }

    /// Registers a trait and its method signatures.
    fn collect_trait(
        &mut self,
        item_id: ItemId,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
        span: Span,
    ) {
        if self.reject_reserved_type_name(name, name_span) {
            return;
        }
        if let Some(protocol) = Protocol::from_name(self.interner.resolve(name)) {
            self.error(
                codes::E2066,
                name_span,
                format!(
                    "the trait name `{}` is reserved for a compiler-provided protocol",
                    protocol.name()
                ),
            )
            .help(format!(
                "`{}` is provided by the compiler; implement it instead of declaring it",
                protocol.name()
            ))
            .emit();
            return;
        }
        if let Some(kind) = self.hir.fn_trait_named(name) {
            self.error(
                codes::E3097,
                name_span,
                format!(
                    "the trait name `{}` is reserved for a compiler-provided function trait",
                    kind.as_str()
                ),
            )
            .help(format!(
                "use `{}` as a bound; closures and safe function pointers implement it automatically",
                kind.as_str()
            ))
            .emit();
            return;
        }
        if self.interner.resolve(name) == "Sized" {
            self.error(
                codes::E2099,
                name_span,
                "the trait name `Sized` is reserved for the compiler",
            )
            .help("use `Sized` only as a bound; the compiler derives it from the type structure")
            .emit();
            return;
        }
        if self.hir.definitions().name(self.hir.drop_trait()) == name {
            self.error(
                codes::E2066,
                name_span,
                "the trait name `Drop` is reserved for a compiler-provided trait",
            )
            .help("`Drop` is provided by the compiler; implement it instead of declaring it")
            .emit();
            return;
        }
        if self.hir.definitions().name(self.hir.copy_trait()) == name {
            self.error(
                codes::E2066,
                name_span,
                "the trait name `Copy` is reserved for a compiler-provided trait",
            )
            .help("`Copy` is provided by the compiler; implement it instead of declaring it")
            .emit();
            return;
        }
        if self.hir.definitions().name(self.hir.coerce_unsized_trait()) == name {
            self.error(
                codes::E2066,
                name_span,
                "the trait name `CoerceUnsized` is reserved for a compiler-provided trait",
            )
            .help(
                "`CoerceUnsized` is provided by the compiler; implement it instead of declaring it",
            )
            .emit();
            return;
        }

        let definition = self.define_item(
            item_id,
            DefData::new(DefKind::Trait, name, name_span, span, None, false),
        );
        let (generics, supertraits, where_clause, methods) = {
            let ItemKind::Trait(declaration) = &self.ast.item(item_id).kind else {
                return;
            };
            (
                declaration.generics.clone(),
                declaration.supertraits.clone(),
                declaration.where_clause.clone(),
                declaration.methods.clone(),
            )
        };
        self.register_generics(definition, &generics, None, true);
        self.queue_bounds(definition, &generics, &supertraits, &where_clause, None);
        self.trait_items.push((self.item_ref(item_id), definition));

        self.reject_unspellable_name(definition, item_id, name, name_span, ctx);
        let existing = self
            .module_name_conflict(Namespace::Type, name, ctx)
            .or_else(|| self.module_name_conflict(Namespace::Trait, name, ctx));
        if let Some(first) = existing {
            let first_span = self.hir.definitions().get(first).name_span;
            self.error(
                codes::E2005,
                name_span,
                format!(
                    "the type `{}` is defined twice",
                    self.interner.resolve(name)
                ),
            )
            .secondary(first_span, "first defined here")
            .help("give each struct, enum, and trait a distinct name")
            .emit();
        } else {
            self.insert_module_name(Namespace::Trait, name, ctx, definition);
            if ctx == SyntaxContextId::ROOT {
                self.hir_mut().insert_trait_name(name, definition);
            }
        }

        // Associated types are registered first: a method signature may name
        // `Self::Name`, and resolving that projection reads this registry.
        self.collect_trait_assoc_types(definition, item_id);
        let mut order = Vec::with_capacity(methods.len());
        let mut seen: FxHashMap<Symbol, Span> = FxHashMap::default();
        for method in methods {
            self.collect_trait_method(definition, method, &mut seen, &mut order);
        }
        self.trait_method_order.insert(definition, order);
        // Constants share the value namespace with methods, so they are
        // registered last: a method that already owns the name wins it and the
        // declaration is reported as a duplicate instead of replacing it.
        self.collect_trait_assoc_consts(definition, item_id);
    }

    /// Registers the associated types a trait declares, in declaration order.
    ///
    /// A name is shared with the method namespace: `type Item` and `func Item`
    /// would make `Trait::Item` ambiguous, so one name may be only one of them.
    fn collect_trait_assoc_types(&mut self, trait_def: DefId, item_id: ItemId) {
        let assoc_items = match &self.ast.item(item_id).kind {
            ItemKind::Trait(declaration) => declaration.assoc_types.clone(),
            _ => return,
        };
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(trait_def));
        let mut order = Vec::with_capacity(assoc_items.len());
        let mut seen: FxHashMap<Symbol, Span> = FxHashMap::default();
        for assoc_item in assoc_items {
            // A declaration under a false configuration does not exist: the trait
            // must not require an implementation for it, exactly like an inactive
            // method declaration.
            if !self.item_enabled(assoc_item) {
                continue;
            }
            let item = self.ast.item(assoc_item).clone();
            let ItemKind::AssocTypeDecl(declaration) = &item.kind else {
                continue;
            };
            let (name, name_span) = (declaration.name, declaration.name_span);
            let span = self.ast.item(assoc_item).span;
            if let Some(first) = seen.get(&name).copied() {
                self.error(
                    codes::E3124,
                    name_span,
                    format!(
                        "the trait `{trait_name}` declares `{}` twice",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first, "first declared here")
                .help("give the associated type a distinct name")
                .emit();
                continue;
            }
            if let Some(method) = self.trait_methods.get(&(trait_def, name)) {
                let first_span = self.hir.definitions().get(method.def).name_span;
                self.error(
                    codes::E3124,
                    name_span,
                    format!(
                        "the trait `{trait_name}` already has a method named `{}`",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first_span, "the method is declared here")
                .help("give the associated type a distinct name")
                .emit();
                continue;
            }
            seen.insert(name, name_span);
            let definition = self.define_item(
                assoc_item,
                DefData::new(
                    DefKind::AssocType,
                    name,
                    name_span,
                    span,
                    Some(trait_def),
                    false,
                ),
            );
            self.register_generics(definition, &declaration.generics, Some(trait_def), false);
            // An associated type has no visibility of its own: it is part of the
            // trait's surface, so it is exactly as visible as the trait. A public
            // trait therefore publishes its declarations, and an internal one
            // keeps them inside the package.
            let visibility = self.hir.definitions().visibility(trait_def);
            self.hir_mut()
                .definitions_mut()
                .set_visibility(definition, visibility);
            self.trait_assoc_defs.insert((trait_def, name), definition);
            self.trait_assoc_items
                .insert((trait_def, name), self.item_ref(assoc_item));
            order.push(name);
        }
        self.trait_assoc_types.insert(trait_def, order);
    }

    /// Registers the associated constants a trait declares, in declaration order.
    ///
    /// A method and a constant share the value namespace: two members with one
    /// name would make `Trait::NAME` ambiguous, so the constant is rejected when
    /// a method already owns the name. An associated type is a type and may
    /// share the spelling, exactly as `type Item` and `func Item` differ today.
    fn collect_trait_assoc_consts(&mut self, trait_def: DefId, item_id: ItemId) {
        let assoc_items = match &self.ast.item(item_id).kind {
            ItemKind::Trait(declaration) => declaration.assoc_consts.clone(),
            _ => return,
        };
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(trait_def));
        let mut order = Vec::with_capacity(assoc_items.len());
        let mut seen: FxHashMap<Symbol, Span> = FxHashMap::default();
        for assoc_item in assoc_items {
            // A declaration under a false configuration does not exist: the
            // trait must not require an implementation for it.
            if !self.item_enabled(assoc_item) {
                continue;
            }
            let item = self.ast.item(assoc_item).clone();
            let ItemKind::AssocConst(declaration) = &item.kind else {
                continue;
            };
            let (name, name_span) = (declaration.name, declaration.name_span);
            let span = self.ast.item(assoc_item).span;
            if let Some(first) = seen.get(&name).copied() {
                self.error(
                    codes::E3141,
                    name_span,
                    format!(
                        "the trait `{trait_name}` declares the associated constant `{}` twice",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first, "first declared here")
                .help("give the associated constant a distinct name")
                .emit();
                continue;
            }
            if let Some(method) = self.trait_methods.get(&(trait_def, name)) {
                let first_span = self.hir.definitions().get(method.def).name_span;
                self.error(
                    codes::E3141,
                    name_span,
                    format!(
                        "the trait `{trait_name}` already has a method named `{}`",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first_span, "the method is declared here")
                .help("give the associated constant a distinct name")
                .emit();
                continue;
            }
            seen.insert(name, name_span);
            let definition = self.define_item(
                assoc_item,
                DefData::new(
                    DefKind::AssocConst,
                    name,
                    name_span,
                    span,
                    Some(trait_def),
                    false,
                ),
            );
            self.register_generics(
                definition,
                &GenericParams::empty(span),
                Some(trait_def),
                false,
            );
            // An associated constant has no visibility of its own: it is part of
            // the trait's surface, exactly like an associated type.
            let visibility = self.hir.definitions().visibility(trait_def);
            self.hir_mut()
                .definitions_mut()
                .set_visibility(definition, visibility);
            if declaration.value.is_some() {
                self.hir_mut().insert_trait_const_default(definition);
            }
            self.assoc_const_items
                .push((self.item_ref(assoc_item), definition));
            order.push((name, definition));
        }
        self.hir_mut().insert_trait_consts(trait_def, order);
    }

    /// Registers one trait method signature, rejecting duplicate names.
    fn collect_trait_method(
        &mut self,
        trait_def: DefId,
        item_id: ItemId,
        seen: &mut FxHashMap<Symbol, Span>,
        order: &mut Vec<Symbol>,
    ) {
        let item = self.ast.item(item_id).clone();
        let ItemKind::TraitMethod(declaration) = &item.kind else {
            return;
        };
        let (name, name_span) = (declaration.name, declaration.name_span);
        let params = declaration.params.clone();
        let ret = declaration.ret;
        let body = declaration.body;
        let deprecated = declaration.deprecated;
        let generics_decl = declaration.generics.clone();
        let where_clause = declaration.where_clause.clone();

        if let Some(first_span) = seen.get(&name).copied() {
            self.error(
                codes::E2026,
                name_span,
                format!(
                    "the trait method `{}` is declared twice",
                    self.interner.resolve(name)
                ),
            )
            .secondary(first_span, "first declared here")
            .help("give each method a distinct name")
            .emit();
            return;
        }
        if let Some(assoc) = self.trait_assoc_def(trait_def, name) {
            let first_span = self.hir.definitions().get(assoc).name_span;
            let trait_name = self
                .interner
                .resolve(self.hir.definitions().name(trait_def))
                .to_owned();
            self.error(
                codes::E3124,
                name_span,
                format!(
                    "the trait `{trait_name}` already has an associated type named `{}`",
                    self.interner.resolve(name)
                ),
            )
            .secondary(first_span, "the associated type is declared here")
            .help("give the method a distinct name")
            .emit();
            return;
        }
        seen.insert(name, name_span);

        let definition = self.define_item(
            item_id,
            DefData::new(
                DefKind::TraitMethod,
                name,
                name_span,
                self.ast.item(item_id).span,
                Some(trait_def),
                false,
            ),
        );
        if let Some(deprecated) = deprecated {
            self.hir_mut()
                .definitions_mut()
                .set_deprecated(definition, Some(deprecated));
        }
        self.register_generics(definition, &generics_decl, Some(trait_def), false);
        self.queue_bounds(definition, &generics_decl, &[], &where_clause, None);
        self.trait_method_items
            .push((self.item_ref(item_id), definition));

        let has_self_parameter = params.iter().any(|param| self.is_self_parameter(*param));
        let (receiver, parameters) = self.trait_signature(trait_def, &params);
        self.trait_methods.insert(
            (trait_def, name),
            TraitMethodSig {
                def: definition,
                name,
                name_span,
                is_unsafe: declaration.is_unsafe,
                receiver,
                has_self_parameter,
                params: parameters,
                ret,
                body,
            },
        );
        order.push(name);
    }

    /// Splits a trait method's parameters into its receiver and the rest.
    ///
    /// A trait receiver is always written against `Self`, because the concrete
    /// type is supplied by each implementation.
    fn trait_signature(
        &mut self,
        trait_def: DefId,
        params: &[ParamId],
    ) -> (Option<ReceiverKind>, Vec<(AstTypeId, Span)>) {
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(trait_def))
            .to_owned();
        let mut receiver = None;
        let mut remaining = Vec::new();
        for (index, &param) in params.iter().enumerate() {
            if !self.is_self_parameter(param) {
                let data = self.ast.param(param);
                remaining.push((data.ty, data.span));
                continue;
            }
            if index != 0 {
                let span = self.param_name_span(param);
                self.error(codes::E2016, span, "`self` must be the first parameter")
                    .help("move `self` to the first position, or rename the parameter")
                    .emit();
                continue;
            }
            let receiver_ty = self.ast.param(param).ty;
            match self.trait_receiver_kind(receiver_ty) {
                Some(kind) => receiver = Some(kind),
                None => {
                    let span = self.ast.param(param).span;
                    self.error(
                        codes::E2016,
                        span,
                        format!("this is not a valid receiver for the trait `{trait_name}`"),
                    )
                    .help("write `self`, `*self`, `*mut self`, or the explicit `self: Self`, `self: *Self`, or `self: *mut Self` form")
                    .emit();
                }
            }
        }
        (receiver, remaining)
    }

    fn trait_receiver_kind(&self, ty: AstTypeId) -> Option<ReceiverKind> {
        match &self.ast.ty(ty).kind {
            TypeKind::Path(path) if path.name == self.self_symbol => Some(ReceiverKind::Value),
            TypeKind::Pointer {
                pointee, mutable, ..
            } => {
                let TypeKind::Path(path) = &self.ast.ty(*pointee).kind else {
                    return None;
                };
                if path.name != self.self_symbol {
                    return None;
                }
                Some(if *mutable {
                    ReceiverKind::Exclusive
                } else {
                    ReceiverKind::Shared
                })
            }
            _ => None,
        }
    }

    /// Creates the definition and generic parameter list for one impl block.
    fn begin_impl(&mut self, declaration: &ImplDecl, span: Span) -> DefId {
        let definition = self.define(DefData::new(
            DefKind::Impl,
            self.self_symbol,
            span,
            span,
            None,
            false,
        ));
        self.register_generics(definition, &declaration.generics, None, false);
        self.lower_pending_const_types();
        definition
    }

    /// Lowers the self type of an impl block with the impl parameters in scope.
    fn lower_impl_self_type(&mut self, declaration: &ImplDecl, impl_def: DefId) -> TyId {
        let levels = self.push_generic_scope(impl_def);
        if matches!(self.ast.ty(declaration.self_ty).kind, TypeKind::Dyn(_)) {
            let span = self.ast.ty(declaration.self_ty).span;
            self.error(
                codes::E2056,
                span,
                "a trait object cannot be an impl target",
            )
            .help("implement the trait for the concrete type instead")
            .emit();
            self.pop_generic_scope(levels);
            return self.hir.ty_ctxt().error_ty();
        }
        if matches!(
            self.ast.ty(declaration.self_ty).kind,
            TypeKind::Primitive(PrimitiveType::Str)
        ) {
            let saved = self.self_ty.take();
            let ty = self.lower_type(declaration.self_ty);
            self.self_ty = saved;
            self.pop_generic_scope(levels);
            return ty;
        }
        let path = match &self.ast.ty(declaration.self_ty).kind {
            TypeKind::Path(path) => Some((path.name, path.name_span)),
            _ => None,
        };
        if let Some((name, name_span)) = path {
            if !self.type_exists(name)
                && !self.trait_exists(name)
                && self
                    .generic_scope_param(name, seal_symbol::SyntaxContextId::ROOT)
                    .is_none()
            {
                let display = self.interner.resolve(name);
                let message = if self.value_exists(name) {
                    format!("`{display}` is a value, not a type")
                } else {
                    format!("cannot find type `{display}` for this impl")
                };
                self.error(codes::E2015, name_span, message)
                    .help("declare it with `struct` or `enum`, then implement it")
                    .emit();
                self.pop_generic_scope(levels);
                return self.hir.ty_ctxt().error_ty();
            }
        }
        let saved = self.self_ty.take();
        let ty = self.lower_type(declaration.self_ty);
        self.self_ty = saved;
        // Every implementation is keyed by its target type. A projection would
        // make that key depend on another implementation, so it can never be an
        // impl target.
        let ty = if self.type_contains_projection(ty)
            && !matches!(self.hir.ty_ctxt().kind(ty), TyKind::Error)
        {
            let span = self.ast.ty(declaration.self_ty).span;
            self.error(
                codes::E3127,
                span,
                "an associated type cannot be an impl target",
            )
            .help("implement the trait for the concrete type the projection resolves to")
            .emit();
            self.hir.ty_ctxt().error_ty()
        } else {
            ty
        };
        self.pop_generic_scope(levels);
        ty
    }

    /// Returns the nominal head of an impl target, when it has one.
    fn nominal_impl_target(&self, self_ty: TyId) -> Option<DefId> {
        match self.hir.ty_ctxt().kind(self_ty) {
            TyKind::Adt { adt, .. } => Some(self.hir.ty_ctxt().adt(adt).def),
            _ => None,
        }
    }

    /// Returns the nominal type that decides package ownership for an impl.
    ///
    /// References are fundamental wrappers: `*T` and `*mut T` belong to the
    /// package that declares `T`, including through nested references. Other
    /// composite types do not nominate an owner, so an impl for a reference to
    /// a foreign type stays an orphan.
    fn orphan_impl_target(&self, self_ty: TyId) -> Option<DefId> {
        let mut current = self_ty;
        loop {
            match self.hir.ty_ctxt().kind(current) {
                TyKind::Adt { adt, .. } => return Some(self.hir.ty_ctxt().adt(adt).def),
                TyKind::Ref { pointee, .. } => current = pointee,
                _ => return None,
            }
        }
    }

    /// Registers every function in one inherent impl block under its type.
    fn collect_inherent_impl(&mut self, item_id: ItemId, declaration: &ImplDecl, span: Span) {
        let impl_def = self.begin_impl(declaration, span);
        self.impl_items.push((self.item_ref(item_id), impl_def));
        let self_ty = self.lower_impl_self_type(declaration, impl_def);
        self.queue_bounds(
            impl_def,
            &declaration.generics,
            &[],
            &declaration.where_clause,
            Some(self_ty),
        );

        let is_str = self.is_str_ty(self_ty);
        let is_primitive = self.is_primitive_ty(self_ty);
        // A compiler-owned type may gain inherent methods in any package the
        // plan marks as the standard library, not only in `core`: `std` builds
        // the authoring surface `core` cannot reach, such as the token
        // constructors behind `quote!`'s scalar splices. The flag is a plan
        // fact, so a user package named `std` gains nothing.
        let owned_by_stdlib =
            (is_str || is_primitive) && self.hir.package(self.current_package).stdlib;
        let nominal = self.nominal_impl_target(self_ty);
        let _orphan = if is_str || is_primitive {
            false
        } else {
            self.check_orphan_impl(nominal, None, span)
        };
        if (is_str || is_primitive) && !owned_by_stdlib {
            let display = self.display_ty(self_ty);
            self.error(
                codes::E2082,
                span,
                format!(
                    "inherent implementations for `{display}` may only be declared in a standard-library package"
                ),
            )
            .help(format!(
                "`{display}` is compiler-owned; move this impl into `core` or `std`"
            ))
            .emit();
        }
        if is_str || is_primitive {
            let display = self.display_ty(self_ty);
            if !declaration.generics.is_empty() {
                self.error(
                    codes::E2056,
                    declaration.generics.span,
                    format!("an inherent impl for `{display}` cannot declare generic parameters"),
                )
                .help(format!(
                    "remove the parameters; `{display}` is a single concrete type"
                ))
                .emit();
            }
            if !declaration.where_clause.is_empty() {
                self.error(
                    codes::E2056,
                    declaration.where_clause.span,
                    format!("an inherent impl for `{display}` cannot have a where clause"),
                )
                .help(format!(
                    "remove the predicate; `{display}` has no generic parameters"
                ))
                .emit();
            }
        } else {
            if nominal.is_none() && !matches!(self.hir.ty_ctxt().kind(self_ty), TyKind::Error) {
                let display = self.display_ty(self_ty);
                let ty_span = self.ast.ty(declaration.self_ty).span;
                self.error(
                    codes::E2056,
                    ty_span,
                    format!("the inherent impl target `{display}` is not a nominal type"),
                )
                .help("inherent impls attach methods to a struct or enum declared in this file")
                .emit();
            }
            if !self.hir.ty_ctxt().is_sized(self_ty)
                && !self.hir.ty_ctxt().is_custom_dst(self_ty)
                && !matches!(self.hir.ty_ctxt().kind(self_ty), TyKind::Error)
            {
                let display = self.display_ty(self_ty);
                let ty_span = self.ast.ty(declaration.self_ty).span;
                self.error(
                    codes::E2056,
                    ty_span,
                    format!("the impl target `{display}` has no known size"),
                )
                .help("implement the trait for a sized type instead")
                .emit();
            }
        }

        self.impl_self_tys.insert(impl_def, self_ty);
        let mut methods = Vec::new();
        for &item_id in &declaration.functions {
            if let Some((name, definition)) =
                self.collect_inherent_function(item_id, impl_def, nominal, self_ty)
            {
                methods.push((name, definition));
            }
        }
        let constants =
            self.collect_impl_assoc_consts(declaration, impl_def, nominal, self_ty, None, &methods);
        if let Some(generics) = self.hir.generics(impl_def) {
            self.hir_mut().insert_inherent_impl(InherentImpl {
                def: impl_def,
                self_ty,
                generics,
                methods,
                constants,
            });
        }
    }

    /// Registers every function in one trait impl block.
    fn collect_trait_impl(&mut self, item_id: ItemId, declaration: &ImplDecl, span: Span) {
        let impl_def = self.begin_impl(declaration, span);
        self.impl_items.push((self.item_ref(item_id), impl_def));
        let self_ty = self.lower_impl_self_type(declaration, impl_def);
        self.queue_bounds(
            impl_def,
            &declaration.generics,
            &[],
            &declaration.where_clause,
            Some(self_ty),
        );
        self.impl_self_tys.insert(impl_def, self_ty);

        let levels = self.push_generic_scope(impl_def);
        let saved = self.self_ty.replace(self_ty);
        let lowered = declaration
            .trait_ref
            .as_ref()
            .and_then(|path| self.lower_impl_trait_ref(path, self_ty));
        self.self_ty = saved;
        self.pop_generic_scope(levels);
        let (trait_ref, header_bindings) = match lowered {
            Some((trait_ref, bindings)) => (Some(trait_ref), bindings),
            None => (None, Vec::new()),
        };

        if trait_ref.is_some() {
            self.reject_track_caller_trait_methods(declaration);
        }

        if let Some(trait_ref) = trait_ref
            && !self.hir.is_drop_trait(trait_ref.trait_def)
        {
            self.reject_const_trait_methods(declaration);
        }

        if let Some(trait_ref) = trait_ref
            && let Some(kind) = self.hir.fn_trait_kind(trait_ref.trait_def)
        {
            self.error(
                codes::E3097,
                self.ast
                    .item(item_id)
                    .span,
                format!(
                    "`{}` cannot be implemented explicitly; closures and safe function pointers implement it automatically",
                    kind.as_str()
                ),
            )
            .help("use the trait as a bound instead of implementing it for a type")
            .emit();
            return;
        }

        if let Some(trait_ref) = trait_ref
            && let Some(protocol) = self.hir.protocol_of_trait(trait_ref.trait_def)
            && protocol.is_sequence()
            && crate::builtin::protocols::is_builtin_sequence(self.hir.ty_ctxt(), self_ty)
        {
            let display = self.display_ty(self_ty);
            let ty_span = self.ast.ty(declaration.self_ty).span;
            self.error(
                codes::E2067,
                ty_span,
                format!(
                    "the protocol `{}` cannot be implemented for the compiler-owned type `{display}`",
                    protocol.name()
                ),
            )
            .help("wrap the array or slice in a struct and implement the protocol for the wrapper")
            .emit();
            return;
        }

        if !self.hir.ty_ctxt().is_sized(self_ty)
            && !self.hir.ty_ctxt().is_custom_dst(self_ty)
            && !matches!(self.hir.ty_ctxt().kind(self_ty), TyKind::Error)
        {
            let display = self.display_ty(self_ty);
            let ty_span = self.ast.ty(declaration.self_ty).span;
            self.error(
                codes::E2056,
                ty_span,
                format!("the impl target `{display}` has no known size"),
            )
            .help("implement the trait for a sized type instead")
            .emit();
        }

        let nominal = self.nominal_impl_target(self_ty);
        let orphan_target = self.orphan_impl_target(self_ty);
        let _orphan = self.check_orphan_impl(
            orphan_target,
            trait_ref.map(|trait_ref| trait_ref.trait_def),
            span,
        );

        if let Some(trait_ref) = trait_ref {
            let trait_def = trait_ref.trait_def;
            let concrete = !self.hir.ty_ctxt().contains_param(self_ty)
                && self
                    .hir
                    .ty_ctxt()
                    .substs_args(trait_ref.args)
                    .into_iter()
                    .all(|argument| match argument {
                        seal_ty::GenericArg::Type(ty) => !self.hir.ty_ctxt().contains_param(ty),
                        seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(_)) => false,
                        seal_ty::GenericArg::Const(_) => true,
                    });
            if concrete && let Some(first) = self.hir.ty_ctxt().trait_impl_def(trait_ref) {
                let first_span = self.hir.definitions().get(first).span;
                self.error(
                    codes::E2021,
                    span,
                    format!(
                        "the trait `{}` is already implemented for `{}`",
                        self.interner
                            .resolve(self.hir.definitions().name(trait_def)),
                        self.display_ty(self_ty)
                    ),
                )
                .secondary(first_span, "first implemented here")
                .help("remove this block, or merge its functions into the first one")
                .emit();
            }
        }

        let mut functions: Vec<(Symbol, DefId)> = Vec::new();
        let mut pending = Vec::with_capacity(declaration.functions.len());
        for &function_item in &declaration.functions {
            let Some((name, definition)) =
                self.define_impl_function(function_item, impl_def, nominal, self_ty, true)
            else {
                continue;
            };
            if let Some((_, first)) = functions.iter().find(|(existing, _)| *existing == name) {
                let first_span = self.hir.definitions().get(*first).name_span;
                let name_span = self.hir.definitions().get(definition).name_span;
                self.error(
                    codes::E2017,
                    name_span,
                    format!(
                        "the associated function `{}` is defined twice",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first_span, "first defined here")
                .help("give each function a distinct name")
                .emit();
            } else {
                functions.push((name, definition));
            }
            pending.push((definition, name));
        }

        match trait_ref {
            Some(trait_ref) => {
                for (function, _) in &pending {
                    self.impl_trait_of_member.insert(*function, trait_ref);
                }
                let entries = self.collect_impl_assoc_types(declaration, header_bindings);
                self.pending_assoc_defs.push(PendingImplAssoc {
                    impl_def,
                    unit: self.current_unit,
                    trait_ref,
                    self_ty,
                    entries,
                });
            }
            None => self.reject_inherent_assoc_types(declaration),
        }
        let constants = self.collect_impl_assoc_consts(
            declaration,
            impl_def,
            nominal,
            self_ty,
            trait_ref,
            &functions,
        );

        let Some(trait_ref) = trait_ref else {
            return;
        };
        // The owner decides which qualified reads reach this block: the declared
        // type, the primitive itself, or every type a blanket implementation's
        // parameter unifies with. An implementation over a reference or another
        // composite type has no owner an unqualified read could name, so it stays
        // out of the table.
        let owner = match nominal {
            Some(type_def) => Some(crate::ImplOwner::Type(type_def)),
            None => match self.hir.ty_ctxt().kind(self_ty) {
                seal_ty::TyKind::Param { .. } => Some(crate::ImplOwner::Blanket),
                seal_ty::TyKind::Bool
                | seal_ty::TyKind::Char
                | seal_ty::TyKind::Str
                | seal_ty::TyKind::Int(_)
                | seal_ty::TyKind::Uint(_)
                | seal_ty::TyKind::Float(_) => Some(crate::ImplOwner::Primitive(self_ty)),
                _ => None,
            },
        };
        if let Some(owner) = owner {
            let map: FxHashMap<Symbol, DefId> = functions.iter().copied().collect();
            let constant_map: FxHashMap<Symbol, DefId> = constants.iter().copied().collect();
            self.hir_mut()
                .insert_trait_impl(trait_ref, owner, map, constant_map);
        }
        if let Some(generics) = self.hir.generics(impl_def) {
            self.hir
                .ty_ctxt_mut()
                .push_trait_impl(seal_ty::TraitImplDef::new(
                    impl_def, trait_ref, generics, functions,
                ));
        }
        self.pending_trait_impls.push(PendingTraitImpl {
            impl_def,
            trait_ref,
            self_ty,
            span,
            functions: pending,
            constants,
        });
    }

    /// Rejects a `type` item written in an inherent impl.
    ///
    /// An associated type is part of a trait's contract, so it only exists in a
    /// trait declaration and in the implementations of that trait. An inherent
    /// impl has no trait to declare it.
    fn reject_inherent_assoc_types(&mut self, declaration: &ImplDecl) {
        for &item_id in &declaration.assoc_types {
            if !self.item_enabled(item_id) {
                continue;
            }
            let ItemKind::AssocTypeDecl(assoc) = &self.ast.item(item_id).kind else {
                continue;
            };
            let name = self.interner.resolve(assoc.name);
            self.error(
                codes::E3123,
                assoc.name_span,
                format!("the associated type `{name}` needs a trait"),
            )
            .help(
                "declare it in a trait and define it in `impl Trait for Type`; an inherent impl has no associated types",
            )
            .emit();
        }
    }

    /// Registers the associated constants one impl block declares.
    ///
    /// Unlike an associated type, a constant may be declared by an inherent impl:
    /// it is a value owned by the type, which namespaces its constants exactly as
    /// the trait does. The parent is the target type when the impl names a
    /// nominal one, matching how methods are registered, so a lookup by type
    /// finds the constant the same way. The returned list holds every constant
    /// the block declares, in source order; trait implementations use it as
    /// their override table, while the inherent implementation stores it beside
    /// its methods. An inherent constant is additionally registered with the
    /// type, because no trait owns it.
    fn collect_impl_assoc_consts(
        &mut self,
        declaration: &ImplDecl,
        impl_def: DefId,
        nominal: Option<DefId>,
        self_ty: TyId,
        trait_ref: Option<TraitRef>,
        functions: &[(Symbol, DefId)],
    ) -> Vec<(Symbol, DefId)> {
        let mut constants: Vec<(Symbol, DefId)> = Vec::new();
        let mut seen: FxHashMap<Symbol, Span> = FxHashMap::default();
        for &item_id in &declaration.assoc_consts {
            if !self.item_enabled(item_id) {
                continue;
            }
            let item = self.ast.item(item_id).clone();
            let ItemKind::AssocConst(assoc) = &item.kind else {
                continue;
            };
            let (name, name_span) = (assoc.name, assoc.name_span);
            let display = self.interner.resolve(name);
            let span = self.ast.item(item_id).span;
            if let Some(first) = seen.get(&name).copied() {
                self.error(
                    codes::E3141,
                    name_span,
                    format!("the associated constant `{display}` is defined twice"),
                )
                .secondary(first, "first defined here")
                .help("keep one `const Name: Type = value;` item for each constant")
                .emit();
                continue;
            }
            if let Some((_, function)) = functions.iter().find(|(existing, _)| *existing == name) {
                let first_span = self.hir.definitions().get(*function).name_span;
                self.error(
                    codes::E3141,
                    name_span,
                    format!("this implementation already has a method named `{display}`"),
                )
                .secondary(first_span, "the method is defined here")
                .help("give the associated constant a distinct name")
                .emit();
                continue;
            }
            // An inherent constant and an inherent method share the value
            // namespace of the type, including across two impl blocks.
            if trait_ref.is_none()
                && let Some(type_def) = nominal
                && let Some(function) = self.overlapping_inherent(type_def, name, self_ty)
            {
                let first_span = self.hir.definitions().get(function).name_span;
                self.error(
                    codes::E3141,
                    name_span,
                    format!("this implementation already has a method named `{display}`"),
                )
                .secondary(first_span, "the method is defined here")
                .help("give the associated constant a distinct name")
                .emit();
                continue;
            }
            if assoc.value.is_none() {
                self.error(
                    codes::E3142,
                    name_span,
                    format!(
                        "the associated constant `{display}` needs a value in an implementation"
                    ),
                )
                .help("write `const NAME: Type = value;`")
                .emit();
            }
            seen.insert(name, name_span);
            let definition = self.define_item(
                item_id,
                DefData::new(
                    DefKind::AssocConst,
                    name,
                    name_span,
                    span,
                    Some(nominal.unwrap_or(impl_def)),
                    false,
                ),
            );
            self.register_generics(
                definition,
                &GenericParams::empty(span),
                Some(impl_def),
                false,
            );
            self.impl_self_ty_of_member.insert(definition, self_ty);
            match trait_ref {
                Some(trait_ref) => {
                    self.impl_trait_of_member.insert(definition, trait_ref);
                    constants.push((name, definition));
                }
                // An inherent constant is reachable through the type, so it is
                // registered with the same table methods use. The closure above
                // already rejected a name another block took. Its visibility is
                // the type's visibility: an associated constant has no
                // visibility modifier of its own.
                None => {
                    if let Some(type_def) = nominal {
                        let visibility = self.hir.definitions().visibility(type_def);
                        self.hir_mut()
                            .definitions_mut()
                            .set_visibility(definition, visibility);
                        self.hir_mut()
                            .insert_inherent_const(type_def, name, definition);
                    } else if self.is_primitive_ty(self_ty) && self.current_package_named("core") {
                        // A primitive has no declaration whose visibility an
                        // inherent constant could inherit; its public surface
                        // is the primitive itself, so the member is public.
                        self.hir_mut()
                            .definitions_mut()
                            .set_visibility(definition, Visibility::Public);
                        self.hir_mut()
                            .insert_primitive_member(self_ty, name, definition);
                    }
                }
            }
            constants.push((name, definition));
            self.assoc_const_items
                .push((self.item_ref(item_id), definition));
        }
        constants
    }

    /// Collects the associated types one trait implementation supplies.
    ///
    /// Both spellings are gathered here, without lowering any type: the body item
    /// and the header binding for the same name become one entry, which is what
    /// lets the deferred pass report "specified twice" against one place.
    fn collect_impl_assoc_types(
        &mut self,
        declaration: &ImplDecl,
        header_bindings: Vec<super::paths::HeaderAssocBinding>,
    ) -> Vec<PendingAssocDef> {
        let mut entries: Vec<PendingAssocDef> = Vec::new();
        for &item_id in &declaration.assoc_types {
            if !self.item_enabled(item_id) {
                continue;
            }
            let ItemKind::AssocTypeDecl(assoc) = &self.ast.item(item_id).kind else {
                continue;
            };
            let name = assoc.name;
            let entry = match entries.iter_mut().find(|entry| entry.name == name) {
                Some(entry) => entry,
                None => {
                    entries.push(PendingAssocDef {
                        name,
                        name_span: assoc.name_span,
                        item: None,
                        definition: None,
                        binding: None,
                    });
                    entries.last_mut().expect("the entry was pushed just above")
                }
            };
            if entry.definition.is_some() {
                let first = entry.name_span;
                self.error(
                    codes::E3124,
                    assoc.name_span,
                    format!(
                        "the associated type `{name}` is defined twice",
                        name = self.interner.resolve(name)
                    ),
                )
                .secondary(first, "first defined here")
                .help("keep one `type Name = Type;` item for each associated type")
                .emit();
                continue;
            }
            entry.item = Some(self.item_ref(item_id));
            if let Some(default) = assoc.default {
                let span = self.ast.ty(default).span;
                entry.definition = Some((default, span));
            }
        }
        for binding in header_bindings {
            // The binding carries its own name: the semantic declaration does not
            // exist yet while the impl header is lowered.
            let name = binding.name;
            match entries.iter_mut().find(|entry| entry.name == name) {
                Some(entry) => entry.binding = Some((binding.ty, binding.span)),
                None => entries.push(PendingAssocDef {
                    name,
                    name_span: binding.name_span,
                    item: None,
                    definition: None,
                    binding: Some((binding.ty, binding.span)),
                }),
            }
        }
        entries
    }

    /// Lowers every associated-type definition of every trait implementation.
    ///
    /// Runs after every type declaration is lowered and before the implementation
    /// contract is validated, so the definition has its final semantic type and
    /// the validation can still report a missing or unknown name.
    pub(super) fn lower_impl_assoc_types(&mut self) {
        let pending = std::mem::take(&mut self.pending_assoc_defs);
        for implementation in pending {
            self.lower_one_impl_assoc_types(implementation);
        }
    }

    fn lower_one_impl_assoc_types(&mut self, implementation: PendingImplAssoc) {
        self.enter_unit(implementation.unit);
        let impl_def = implementation.impl_def;
        let trait_ref = implementation.trait_ref;
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(trait_ref.trait_def))
            .to_owned();
        let levels = self.push_generic_scope(impl_def);
        let saved_self = self.self_ty.replace(implementation.self_ty);
        let saved_trait = self.current_impl_trait.replace(trait_ref);

        let mut definitions: Vec<(DefId, TyId)> = Vec::new();
        for entry in &implementation.entries {
            let Some(assoc) = self.assoc_def_of(trait_ref.trait_def, entry.name) else {
                let name = self.interner.resolve(entry.name);
                if let Some(owner) = self.supertrait_declaring(trait_ref.trait_def, entry.name) {
                    let owner = self
                        .interner
                        .resolve(self.hir.definitions().name(owner))
                        .to_owned();
                    self.error(
                        codes::E3125,
                        entry.name_span,
                        format!(
                            "the trait `{trait_name}` does not declare the associated type `{name}`"
                        ),
                    )
                    .help(format!(
                        "`{name}` belongs to the supertrait `{owner}`; implement that trait to \
                         define it"
                    ))
                    .emit();
                } else {
                    self.error(
                        codes::E3125,
                        entry.name_span,
                        format!(
                            "the trait `{trait_name}` does not declare the associated type `{name}`"
                        ),
                    )
                    .help("check the spelling against the trait declaration")
                    .emit();
                }
                continue;
            };
            // Supplying the definition names the declaration, so a deprecated
            // associated type warns once per implementation entry.
            self.warn_deprecated(assoc, entry.name_span);
            match (entry.definition, entry.binding) {
                (Some((definition, _)), Some((_, binding_span))) => {
                    let definition_span = entry
                        .item
                        .map(|item| self.ast_of(item).item(item.id).span)
                        .unwrap_or(entry.name_span);
                    self.error(
                        codes::E3124,
                        definition_span,
                        format!(
                            "the associated type `{}` is specified twice",
                            self.interner.resolve(entry.name)
                        ),
                    )
                    .secondary(binding_span, "the header binding is here")
                    .help("keep the definition or the header binding, not both")
                    .emit();
                    let lowered = self.lower_type(definition);
                    definitions.push((assoc, lowered));
                }
                (Some((definition, _)), None) => {
                    let lowered = self.lower_type(definition);
                    definitions.push((assoc, lowered));
                }
                (None, Some((binding, _))) => {
                    let lowered = self.lower_type(binding);
                    definitions.push((assoc, lowered));
                }
                (None, None) => {}
            }
        }

        self.report_assoc_cycles(&definitions, trait_ref);
        self.self_ty = saved_self;
        self.current_impl_trait = saved_trait;
        self.pop_generic_scope(levels);

        self.hir
            .ty_ctxt()
            .set_trait_impl_assoc_types(impl_def, definitions);
    }

    /// Reports one `E3129` per cycle among one implementation's definitions.
    ///
    /// A definition that reaches itself through another associated type of the
    /// same implementation never has a type, so normalization would only report
    /// the cycle later without a span. The dependency is a `Self`-rooted
    /// projection of the same trait, and the walk is deterministic because the
    /// definitions keep declaration order.
    fn report_assoc_cycles(&mut self, definitions: &[(DefId, TyId)], trait_ref: TraitRef) {
        let mut edges: Vec<Vec<usize>> = vec![Vec::new(); definitions.len()];
        for (index, (_, ty)) in definitions.iter().enumerate() {
            let mut dependencies = Vec::new();
            self.collect_assoc_dependencies(*ty, trait_ref, definitions, &mut dependencies);
            for dependency in dependencies {
                if dependency != index && !edges[index].contains(&dependency) {
                    edges[index].push(dependency);
                } else if dependency == index {
                    // A direct self-reference is the smallest cycle.
                    edges[index].push(dependency);
                }
            }
        }

        let mut reported: Vec<usize> = Vec::new();
        let mut state = vec![0u8; definitions.len()];
        for start in 0..definitions.len() {
            let mut path = Vec::new();
            self.visit_assoc_cycle(
                start,
                &edges,
                &mut state,
                &mut path,
                definitions,
                &mut reported,
            );
        }
    }

    fn visit_assoc_cycle(
        &mut self,
        node: usize,
        edges: &[Vec<usize>],
        state: &mut [u8],
        path: &mut Vec<usize>,
        definitions: &[(DefId, TyId)],
        reported: &mut Vec<usize>,
    ) {
        if state[node] == 2 {
            return;
        }
        if state[node] == 1 {
            return;
        }
        state[node] = 1;
        path.push(node);
        for &next in &edges[node] {
            if state[next] == 1 {
                if let Some(position) = path.iter().position(|entry| *entry == next) {
                    let cycle: Vec<usize> = path[position..].to_vec();
                    let smallest = cycle.iter().copied().min().unwrap_or(next);
                    if !reported.contains(&smallest) {
                        reported.push(smallest);
                        self.report_assoc_cycle(&cycle, definitions);
                    }
                }
                continue;
            }
            self.visit_assoc_cycle(next, edges, state, path, definitions, reported);
        }
        path.pop();
        state[node] = 2;
    }

    fn report_assoc_cycle(&mut self, cycle: &[usize], definitions: &[(DefId, TyId)]) {
        let mut names = Vec::with_capacity(cycle.len());
        for index in cycle {
            let assoc = definitions[*index].0;
            names.push(
                self.interner
                    .resolve(self.hir.definitions().name(assoc))
                    .to_owned(),
            );
        }
        let span = self
            .assoc_declaration_span(definitions[cycle[0]].0)
            .unwrap_or_else(|| {
                self.hir
                    .definitions()
                    .get(definitions[cycle[0]].0)
                    .name_span
            });
        let mut chain = names.join(" -> ");
        chain.push_str(" -> ");
        chain.push_str(&names[0]);
        self.error(
            codes::E3129,
            span,
            format!("the associated type definition is cyclic: {chain}"),
        )
        .help("give at least one of the definitions a type that does not name another associated type")
        .emit();
    }

    /// Returns the trait that declares `assoc` while lowering.
    ///
    /// The semantic association map is published by `build_trait_definitions`,
    /// which runs after the implementations are lowered, so the syntactic
    /// registry is the authority here.
    fn assoc_declaring_trait(&self, assoc: DefId) -> Option<DefId> {
        self.trait_assoc_defs
            .iter()
            .find(|(_, definition)| **definition == assoc)
            .map(|((trait_def, _), _)| *trait_def)
    }

    /// Returns the span of the declaration that introduced `assoc`.
    fn assoc_declaration_span(&self, assoc: DefId) -> Option<Span> {
        self.trait_assoc_defs
            .iter()
            .find(|(_, definition)| **definition == assoc)
            .and_then(|(key, _)| self.trait_assoc_items.get(key).copied())
            .map(|item| self.ast_of(item).item(item.id).span)
    }

    /// Collects the indices of `definitions` that `ty` depends on.
    fn collect_assoc_dependencies(
        &self,
        ty: TyId,
        trait_ref: TraitRef,
        definitions: &[(DefId, TyId)],
        out: &mut Vec<usize>,
    ) {
        let tcx = self.hir.ty_ctxt();
        match tcx.kind(ty) {
            TyKind::Projection {
                assoc,
                self_ty,
                args,
            } => {
                if self_ty == trait_ref.self_ty
                    && self.assoc_declaring_trait(assoc) == Some(trait_ref.trait_def)
                    && let Some(index) = definitions
                        .iter()
                        .position(|(candidate, _)| *candidate == assoc)
                {
                    out.push(index);
                }
                self.collect_assoc_dependencies(self_ty, trait_ref, definitions, out);
                for argument in tcx.type_args(args) {
                    self.collect_assoc_dependencies(argument, trait_ref, definitions, out);
                }
            }
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                self.collect_assoc_dependencies(pointee, trait_ref, definitions, out);
            }
            TyKind::Array { element, .. } | TyKind::Slice { element } => {
                self.collect_assoc_dependencies(element, trait_ref, definitions, out);
            }
            TyKind::Tuple(tuple) => {
                for element in tcx.tuple_elements(tuple) {
                    self.collect_assoc_dependencies(element, trait_ref, definitions, out);
                }
            }
            TyKind::Adt { args, .. } => {
                for argument in tcx.type_args(args) {
                    self.collect_assoc_dependencies(argument, trait_ref, definitions, out);
                }
            }
            TyKind::Dyn { args, bindings, .. } => {
                for argument in tcx.type_args(args) {
                    self.collect_assoc_dependencies(argument, trait_ref, definitions, out);
                }
                for (_, binding) in tcx.bindings_entries(bindings) {
                    self.collect_assoc_dependencies(binding, trait_ref, definitions, out);
                }
            }
            TyKind::FnPtr(id) => {
                let definition = tcx.fn_ptr_def(id);
                for parameter in &definition.params {
                    self.collect_assoc_dependencies(*parameter, trait_ref, definitions, out);
                }
                self.collect_assoc_dependencies(definition.ret, trait_ref, definitions, out);
            }
            _ => {}
        }
    }

    /// Defines one function inside an impl block and records its receiver.
    ///
    /// The caller decides which registry the function belongs to: an inherent
    /// function enters the per-type method map, while a trait function is bound
    /// to the trait implementation.
    fn define_impl_function(
        &mut self,
        item_id: ItemId,
        impl_def: DefId,
        type_def: Option<DefId>,
        self_ty: TyId,
        trait_impl: bool,
    ) -> Option<(Symbol, DefId)> {
        if !self.item_enabled(item_id) {
            return None;
        }
        let item = self.ast.item(item_id).clone();
        let ItemKind::Func(declaration) = &item.kind else {
            return None;
        };
        let (name, name_span) = (declaration.name, declaration.name_span);
        let span = self.ast.item(item_id).span;
        let params = declaration.params.clone();
        let generics = declaration.generics.clone();
        let where_clause = declaration.where_clause.clone();

        let definition = self.define_item(
            item_id,
            DefData::new(
                DefKind::Function,
                name,
                name_span,
                span,
                Some(type_def.unwrap_or(impl_def)),
                false,
            ),
        );
        if !trait_impl {
            self.reject_unsupported_track_caller(item_id, definition, declaration.is_const, span);
        }
        let item = self.item_ref(item_id);
        self.function_item_of.insert(definition, item);
        self.function_items.push((item, definition));
        self.impl_self_ty_of_member.insert(definition, self_ty);
        self.register_generics(definition, &generics, Some(impl_def), false);
        self.lower_pending_const_types();
        self.queue_bounds(definition, &generics, &[], &where_clause, Some(self_ty));

        if self.is_str_ty(self_ty) {
            let Some(receiver_param) = params.first().copied() else {
                self.str_receiver_error(span, "a method on `str` must take `self: *str`");
                return Some((name, definition));
            };
            if !self.is_self_parameter(receiver_param) {
                let span = self.param_name_span(receiver_param);
                self.str_receiver_error(span, "a method on `str` must take `self: *str`");
                return Some((name, definition));
            }
            let levels = self.push_generic_scope(definition);
            let saved = self.self_ty.replace(self_ty);
            let receiver_ty = self.ast.param(receiver_param).ty;
            let receiver = self.receiver_kind(receiver_ty, self_ty);
            self.self_ty = saved;
            self.pop_generic_scope(levels);
            match receiver {
                Some(ReceiverKind::Shared) => {
                    self.hir_mut()
                        .insert_receiver(definition, ReceiverKind::Shared);
                }
                Some(_) | None => {
                    let span = self.ast.param(receiver_param).span;
                    self.str_receiver_error(span, "this is not a valid receiver for `str`");
                }
            }
            return Some((name, definition));
        }

        let Some(receiver_param) = params.first().copied() else {
            return Some((name, definition));
        };
        if self.is_self_parameter(receiver_param) {
            let levels = self.push_generic_scope(definition);
            let saved = self.self_ty.replace(self_ty);
            let receiver_ty = self.ast.param(receiver_param).ty;
            let receiver = self.receiver_kind(receiver_ty, self_ty);
            self.self_ty = saved;
            self.pop_generic_scope(levels);
            match receiver {
                Some(kind) => self.hir_mut().insert_receiver(definition, kind),
                None => self.receiver_error(receiver_param, self_ty),
            }
        } else {
            for &param in params.iter().skip(1) {
                if self.is_self_parameter(param) {
                    let span = self.param_name_span(param);
                    self.error(codes::E2016, span, "`self` must be the first parameter")
                        .help("move `self` to the first position, or rename the parameter")
                        .emit();
                }
            }
        }
        Some((name, definition))
    }

    /// Returns a previously registered inherent function with the same name and
    /// an impl self type that can equal `self_ty`.
    ///
    /// Two impl blocks may declare the same name for disjoint instances, such
    /// as `impl Pair<i32>` and `impl Pair<bool>`. Only overlapping blocks would
    /// make a call ambiguous, so only they are rejected.
    fn overlapping_inherent(&self, type_def: DefId, name: Symbol, self_ty: TyId) -> Option<DefId> {
        self.hir
            .methods(type_def, name)
            .iter()
            .copied()
            .find(|function| {
                self.impl_self_ty_of_member
                    .get(function)
                    .is_some_and(|existing| {
                        seal_ty::unify_templates(self.hir.ty_ctxt(), *existing, self_ty).is_some()
                    })
            })
    }

    /// Registers one inherent impl function under its type.
    fn collect_inherent_function(
        &mut self,
        item_id: ItemId,
        impl_def: DefId,
        type_def: Option<DefId>,
        self_ty: TyId,
    ) -> Option<(Symbol, DefId)> {
        let (name, definition) =
            self.define_impl_function(item_id, impl_def, type_def, self_ty, false)?;
        if self.is_str_ty(self_ty) {
            if !self.current_package_named("core")
                || self.hir.receiver(definition) != Some(ReceiverKind::Shared)
            {
                return Some((name, definition));
            }
            if let Some(first) = self.hir.str_methods(name).first().copied() {
                let first_span = self.hir.definitions().get(first).name_span;
                let name_span = self.hir.definitions().get(definition).name_span;
                self.error(
                    codes::E2017,
                    name_span,
                    format!(
                        "the associated function `{}` is defined twice",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first_span, "first defined here")
                .help("give each impl function a distinct name")
                .emit();
            } else {
                self.hir_mut().insert_str_method(name, definition);
            }
            return Some((name, definition));
        }
        if self.is_primitive_ty(self_ty) {
            // A primitive impl is only legal in `core`, which the impl header
            // already reported; registering outside it would hide the error
            // behind a successful read.
            if !self.current_package_named("core") {
                return Some((name, definition));
            }
            if let Some(first) = self.hir.primitive_members(self_ty, name).first().copied() {
                let first_span = self.hir.definitions().get(first).name_span;
                let name_span = self.hir.definitions().get(definition).name_span;
                self.error(
                    codes::E2017,
                    name_span,
                    format!(
                        "the associated function `{}` is defined twice",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first_span, "first defined here")
                .help("give each impl function a distinct name")
                .emit();
            } else {
                self.hir_mut()
                    .insert_primitive_member(self_ty, name, definition);
            }
            return Some((name, definition));
        }
        let Some(type_def) = type_def else {
            return Some((name, definition));
        };
        if let Some(first) = self.overlapping_inherent(type_def, name, self_ty) {
            let first_span = self.hir.definitions().get(first).name_span;
            let name_span = self.hir.definitions().get(definition).name_span;
            self.error(
                codes::E2017,
                name_span,
                format!(
                    "the associated function `{}` is defined twice",
                    self.interner.resolve(name)
                ),
            )
            .secondary(first_span, "first defined here")
            .help("give each impl function a distinct name")
            .emit();
        } else {
            self.hir_mut().insert_method(type_def, name, definition);
        }
        Some((name, definition))
    }

    /// Rejects a `const func` declared by a trait implementation.
    ///
    /// A trait method's contract is the trait signature, which has no
    /// constness component. Accepting the marker would advertise compile-time
    /// evaluation to callers that the trait never granted. `Drop` is left to
    /// the narrower destructor rules, which report `E3069` on the same
    /// declaration.
    fn reject_const_trait_methods(&mut self, declaration: &ImplDecl) {
        for &item_id in &declaration.functions {
            let item = self.ast.item(item_id);
            let ItemKind::Func(function) = &item.kind else {
                continue;
            };
            if !function.is_const {
                continue;
            }
            self.error(
                codes::E1016,
                function.name_span,
                "a trait implementation cannot declare a `const func`",
            )
            .help("remove `const`; a trait method has no `const` contract")
            .emit();
        }
    }

    /// Rejects `@track_caller` on a function declared by a trait implementation.
    ///
    /// A trait method is dispatched through the trait, and its vtable slot uses
    /// the trait signature. That signature cannot carry the hidden caller
    /// location argument, so accepting the attribute would corrupt the ABI of
    /// every dynamic call.
    fn reject_track_caller_trait_methods(&mut self, declaration: &ImplDecl) {
        for &item_id in &declaration.functions {
            let Some(span) = self.item_attribute_span(self.current_unit, item_id, |kind| {
                matches!(kind, AttributeKind::TrackCaller)
            }) else {
                continue;
            };
            self.error(
                codes::E2120,
                span,
                "`@track_caller` is not allowed on a trait method",
            )
            .help(
                "a trait method is dispatched through the trait, so it cannot carry the hidden caller location; declare the function in an inherent impl instead",
            )
            .emit();
        }
    }

    /// Validates every trait implementation against its declaration.
    ///
    /// A trait is a complete contract: each declared method needs one function
    /// with a matching receiver, parameter types, and return type, and the block
    /// may not define anything else. `Self` in the declaration is replaced with
    /// the implementing struct before each comparison.
    pub(super) fn validate_trait_impls(&mut self) {
        let pending = std::mem::take(&mut self.pending_trait_impls);
        for implementation in pending {
            let trait_def = implementation.trait_ref.trait_def;
            let Some(declaration) = self.hir.trait_definition(trait_def) else {
                continue;
            };
            let protocol = self.hir.protocol_of_trait(trait_def);
            let builtin = protocol.is_some()
                || self.hir.is_drop_trait(trait_def)
                || self.hir.is_copy_trait(trait_def)
                || self.hir.is_coerce_unsized_trait(trait_def);
            let order = if builtin {
                declaration
                    .methods
                    .iter()
                    .map(|method| method.name)
                    .collect()
            } else {
                let Some(order) = self.trait_method_order.get(&trait_def).cloned() else {
                    continue;
                };
                order
            };
            let type_name = self.display_ty(implementation.self_ty);
            let trait_name = self
                .interner
                .resolve(self.hir.definitions().name(trait_def))
                .to_owned();

            let mut implemented: FxHashMap<Symbol, DefId> = FxHashMap::default();
            for &(function, name) in &implementation.functions {
                implemented.entry(name).or_insert(function);
            }

            for name in &order {
                let Some(method) = declaration.method(*name) else {
                    continue;
                };
                let has_default = if builtin {
                    declaration
                        .method(*name)
                        .is_some_and(|method| method.has_body)
                } else {
                    self.trait_methods
                        .get(&(trait_def, *name))
                        .is_some_and(|raw| raw.body.is_some())
                };
                match implemented.get(name) {
                    None if has_default => {}
                    None => {
                        let help = if protocol.is_some() {
                            format!(
                                "add `func {}(...)` to this impl block; compiler-provided protocols have no default body",
                                self.interner.resolve(*name)
                            )
                        } else if self.hir.is_drop_trait(trait_def) {
                            format!(
                                "add `func {}(...)` to this impl block; `Drop` has no default body",
                                self.interner.resolve(*name)
                            )
                        } else {
                            format!(
                                "add `func {}(...)` to this impl block, or give the trait method a default body",
                                self.interner.resolve(*name)
                            )
                        };
                        self.error(
                            codes::E2022,
                            implementation.span,
                            format!(
                                "the trait `{trait_name}` requires `{}`, which `{type_name}` does not implement",
                                self.interner.resolve(*name)
                            ),
                        )
                        .help(help)
                        .emit();
                    }
                    Some(&function) => {
                        if builtin {
                            self.check_protocol_method(
                                method,
                                function,
                                implementation.trait_ref,
                                (&trait_name, &type_name),
                            );
                        } else {
                            let Some(raw) = self.trait_methods.get(&(trait_def, *name)).cloned()
                            else {
                                continue;
                            };
                            self.check_trait_method(
                                &raw,
                                method,
                                function,
                                implementation.trait_ref,
                                implementation.impl_def,
                                (&trait_name, &type_name),
                            );
                        }
                    }
                }
            }

            self.validate_impl_assoc_types(&implementation, &declaration);
            self.validate_impl_assoc_consts(&implementation, &declaration);

            for &(function, name) in &implementation.functions {
                if order.contains(&name) {
                    continue;
                }
                let name_span = self.hir.definitions().get(function).name_span;
                self.error(
                    codes::E2023,
                    name_span,
                    format!(
                        "the trait `{trait_name}` does not declare `{}`",
                        self.interner.resolve(name)
                    ),
                )
                .help("move it into an inherent `impl` block, or declare it in the trait")
                .emit();
            }
        }
    }

    /// Closes the associated-constant contract of one implementation.
    ///
    /// A declaration without a default needs exactly one definition, and a
    /// definition the trait does not declare belongs nowhere: both checks need
    /// the trait's semantic declaration, so they run here, after every trait is
    /// lowered, and next to the same pair of checks for methods and associated
    /// types. The definitions that agree with a declaration are published to the
    /// semantic implementation record, in the trait's declaration order, so
    /// selection and diagnostics are deterministic.
    fn validate_impl_assoc_consts(
        &mut self,
        implementation: &PendingTraitImpl,
        declaration: &seal_ty::TraitDef,
    ) {
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(declaration.def))
            .to_owned();
        let type_name = self.display_ty(implementation.self_ty);
        let mut defined: FxHashMap<Symbol, DefId> = FxHashMap::default();
        for &(name, constant) in &implementation.constants {
            defined.entry(name).or_insert(constant);
        }

        for assoc in &declaration.assoc_consts {
            if defined.contains_key(&assoc.name) || self.hir.trait_const_has_default(assoc.def) {
                continue;
            }
            let name = self.interner.resolve(assoc.name).to_owned();
            self.error(
                codes::E3138,
                implementation.span,
                format!(
                    "the trait `{trait_name}` requires the associated constant `{name}`, which `{type_name}` does not define"
                ),
            )
            .help(format!(
                "add `const {name}: Type = value;` to this impl block, or give the trait constant a default value"
            ))
            .emit();
        }

        for &(name, constant) in &implementation.constants {
            if declaration.assoc_const(name).is_some() {
                continue;
            }
            let name_span = self.hir.definitions().get(constant).name_span;
            self.error(
                codes::E3139,
                name_span,
                format!(
                    "the trait `{trait_name}` does not declare the associated constant `{}`",
                    self.interner.resolve(name)
                ),
            )
            .help("move it into an inherent `impl` block, or declare it in the trait")
            .emit();
        }

        let pairs: Vec<(DefId, DefId)> = declaration
            .assoc_consts
            .iter()
            .filter_map(|assoc| {
                defined
                    .get(&assoc.name)
                    .map(|constant| (assoc.def, *constant))
            })
            .collect();
        self.hir
            .ty_ctxt()
            .set_trait_impl_assoc_consts(implementation.impl_def, pairs);
    }

    /// Reports every associated type the implementation leaves undefined.
    ///
    /// A definition already validated against the trait's bounds is not re-checked
    /// here; this pass closes the contract: each declaration needs exactly one
    /// definition, from either spelling.
    fn validate_impl_assoc_types(
        &mut self,
        implementation: &PendingTraitImpl,
        declaration: &seal_ty::TraitDef,
    ) {
        if declaration.assoc_types.is_empty() {
            return;
        }
        let Some(stored) = self.hir.ty_ctxt().trait_impl_of(implementation.impl_def) else {
            return;
        };
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(declaration.def))
            .to_owned();
        let type_name = self.display_ty(implementation.self_ty);
        for assoc in &declaration.assoc_types {
            if stored.assoc_ty(assoc.def).is_some() {
                continue;
            }
            let name = self.interner.resolve(assoc.name);
            self.error(
                codes::E3126,
                implementation.span,
                format!(
                    "the trait `{trait_name}` requires the associated type `{name}` for `{type_name}`"
                ),
            )
            .help(format!(
                "add `type {name} = Type;` to this impl block, or bind it in the header as \
                 `impl {trait_name}<{name} = Type> for {type_name}`"
            ))
            .emit();
        }
    }

    /// Validates every `impl Drop` and records its destructor.
    ///
    /// `Drop` is narrower than an ordinary trait. A type has at most one
    /// destructor; the implementation must cover exactly the declaration's
    /// parameters, so it cannot be specialized; a `Copy` type has no destructor,
    /// because assignment duplicates it; and the destructor runs at runtime, so
    /// it cannot be a `const func`. A valid implementation is recorded on the
    /// type context, which is the only place later phases look for one.
    pub(super) fn validate_drop_impls(&mut self) {
        let drop_trait = self.hir.drop_trait();
        let drop_method = self.hir.drop_method();
        let method_name = self.hir.definitions().name(drop_method);
        let implementations = self.hir.trait_impls();
        let mut registered: FxHashMap<DefId, Span> = FxHashMap::default();
        for implementation in implementations {
            if implementation.trait_ref.trait_def != drop_trait {
                continue;
            }
            let self_ty = implementation.trait_ref.self_ty;
            if !self.validated_drop_impls.insert(implementation.def) {
                // A source impl validated in the header phase still owns its
                // declaration, so a generated duplicate is reported by
                // coherence and never reaches the destructor slot again.
                if let TyKind::Adt { adt, .. } = self.hir.ty_ctxt().kind(self_ty) {
                    let declaration = self.hir.ty_ctxt().adt(adt).def;
                    let span = self.hir.definitions().get(implementation.def).span;
                    registered.entry(declaration).or_insert(span);
                }
                continue;
            }
            let is_nominal = matches!(self.hir.ty_ctxt().kind(self_ty), TyKind::Adt { .. });
            if !is_nominal {
                let span = self.hir.definitions().get(implementation.def).span;
                let type_name = self.display_ty(self_ty);
                self.error(
                    codes::E2015,
                    span,
                    format!("`{type_name}` is not a nominal type, so it cannot implement `Drop`"),
                )
                .help("implement `Drop` for a struct or enum declared in this file")
                .emit();
                continue;
            }
            let TyKind::Adt { adt, args, .. } = self.hir.ty_ctxt().kind(self_ty) else {
                unreachable!("a nominal implementation target is an ADT");
            };
            let declaration = self.hir.ty_ctxt().adt(adt).def;
            let arguments = self.hir.ty_ctxt().substs_args(args).to_vec();
            let declared_count = self
                .hir
                .generics(declaration)
                .map(|generics| generics.params.len())
                .unwrap_or(0);
            let impl_params = self
                .hir
                .generics(implementation.def)
                .map(|generics| generics.params)
                .unwrap_or_default();
            let span = self.hir.definitions().get(implementation.def).span;
            let type_name = self.display_ty(self_ty);
            if self.hir.ty_ctxt().adt(adt).is_dropless() {
                self.error(
                    codes::E2116,
                    span,
                    format!(
                        "`{type_name}` cannot implement `Drop` because it is a compiler-known dropless wrapper"
                    ),
                )
                .help(
                    "the wrapper never drops the value it stores, so a destructor would never run; remove the implementation",
                )
                .emit();
                continue;
            }
            let Some(function) = implementation
                .methods
                .iter()
                .find_map(|(name, function)| (*name == method_name).then_some(*function))
            else {
                // The missing method was already reported by
                // `validate_trait_impls`.
                continue;
            };

            let covers = {
                let tcx = self.hir.ty_ctxt();
                impl_params.len() == declared_count
                    && arguments.len() == declared_count
                    && arguments
                        .iter()
                        .zip(&impl_params)
                        .all(|(argument, parameter)| match (*argument, parameter.kind) {
                            (
                                seal_ty::GenericArg::Type(ty),
                                seal_ty::GenericParamKind::Type(param),
                            ) => matches!(tcx.kind(ty), TyKind::Param(found) if found == param),
                            (
                                seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(found)),
                                seal_ty::GenericParamKind::Const { param, .. },
                            ) => found == param,
                            (
                                seal_ty::GenericArg::Const(_),
                                seal_ty::GenericParamKind::Const { .. },
                            )
                            | (
                                seal_ty::GenericArg::Type(_),
                                seal_ty::GenericParamKind::Const { .. },
                            )
                            | (
                                seal_ty::GenericArg::Const(_),
                                seal_ty::GenericParamKind::Type(_),
                            ) => false,
                        })
            };
            if !covers {
                self.error(
                    codes::E3067,
                    span,
                    format!(
                        "`impl Drop for {type_name}` does not cover the whole type declaration"
                    ),
                )
                .help(format!(
                    "write `impl Drop for {type_name}` with exactly the declaration's parameters; a destructor cannot be specialized"
                ))
                .emit();
                continue;
            }
            if let Some(previous) = registered.insert(declaration, span) {
                self.error(
                    codes::E3067,
                    span,
                    format!("`{type_name}` implements `Drop` more than once"),
                )
                .secondary(previous, "the first implementation is here")
                .help("a type has exactly one destructor; remove one of the implementations")
                .emit();
                continue;
            }

            let environment = self.hir.param_env(implementation.def);
            if self.hir.ty_ctxt().is_copy_with(self_ty, &environment) {
                self.error(
                    codes::E3068,
                    span,
                    format!("`{type_name}` cannot implement `Drop` because it is `Copy`"),
                )
                .help(
                    "assignment duplicates a `Copy` value, so it cannot own a destructor; remove `Copy` from the type",
                )
                .emit();
                continue;
            }

            // Destructor validation runs before function bodies are lowered, so
            // the marker is read from the declaration. A destructor could never
            // run during compile-time evaluation, which has no scope to leave.
            let is_const = self.function_item_of.get(&function).is_some_and(|item| {
                matches!(
                    &self.ast_of(*item).item(item.id).kind,
                    ItemKind::Func(declaration) if declaration.is_const
                )
            });
            if is_const {
                let name_span = self.hir.definitions().get(function).name_span;
                self.error(
                    codes::E3069,
                    name_span,
                    "a destructor cannot be a `const func`",
                )
                .help("`drop` runs at runtime and may touch mutable state; remove `const`")
                .emit();
                continue;
            }

            let is_unsafe = self.function_item_of.get(&function).is_some_and(|item| {
                matches!(
                    &self.ast_of(*item).item(item.id).kind,
                    ItemKind::Func(declaration) if declaration.is_unsafe
                )
            });
            if is_unsafe {
                let name_span = self.hir.definitions().get(function).name_span;
                self.error(
                    codes::E3072,
                    name_span,
                    "a destructor cannot be an `unsafe func`",
                )
                .help(
                    "keep `drop` safe and move unsafe work into an explicit method that the owner calls",
                )
                .emit();
                continue;
            }

            if self.hir.ty_ctxt().set_drop_method(adt, function).is_some() {
                self.dcx.bug("a validated `impl Drop` was recorded twice");
            }
        }
    }

    /// Lowers an implementation function's parameters and return type with the
    /// impl's `Self` substituted.
    fn lowered_impl_signature(&mut self, function: DefId, self_ty: TyId) -> Option<ImplSignature> {
        let item = *self.function_item_of.get(&function)?;
        let saved_unit = self.saved_unit();
        self.enter_unit(item.unit);
        let item_id = item.id;
        let (name, params, ret, name_span, is_unsafe) = {
            let ItemKind::Func(declaration) = &self.ast.item(item_id).kind else {
                self.restore_unit(saved_unit);
                return None;
            };
            (
                declaration.name,
                declaration.params.clone(),
                declaration.ret,
                declaration.name_span,
                declaration.is_unsafe,
            )
        };

        let levels = self.push_generic_scope(function);
        let saved = self.self_ty.replace(self_ty);
        let saved_trait = std::mem::replace(
            &mut self.current_impl_trait,
            self.impl_trait_of_member.get(&function).copied(),
        );
        let mut implemented = Vec::with_capacity(params.len());
        for &param in &params {
            if self.is_self_parameter(param) {
                continue;
            }
            let data = self.ast.param(param);
            implemented.push(self.lower_type(data.ty));
        }
        let found_ret = match ret {
            Some(ty) => self.lower_type(ty),
            None => self.hir.ty_ctxt().unit_ty(),
        };
        self.self_ty = saved;
        self.current_impl_trait = saved_trait;
        self.pop_generic_scope(levels);
        self.restore_unit(saved_unit);

        Some(ImplSignature {
            name,
            name_span,
            is_unsafe,
            params: implemented,
            ret: found_ret,
        })
    }

    /// Builds the environment that normalizes associated types in a method
    /// signature.
    ///
    /// For a generic self type, `Self::Assoc` resolves through the implicit
    /// `Self: Trait` bound of the implementation being checked. The bound is
    /// local to signature validation: method bodies keep their declared
    /// bounds, so unrelated traits with the same method name stay resolvable.
    fn signature_normalization_env(
        &self,
        function: DefId,
        trait_ref: TraitRef,
        impl_def: DefId,
    ) -> ParamEnv {
        let mut env = self.hir.param_env(function);
        let TyKind::Param(self_param) = self.hir.ty_ctxt().kind(trait_ref.self_ty) else {
            return env;
        };
        let Some(implementation) = self
            .hir
            .trait_impls()
            .into_iter()
            .find(|implementation| implementation.def == impl_def)
        else {
            return env;
        };
        let already = env.bounds(self_param).iter().any(|bound| {
            matches!(
                bound,
                Bound::Trait(existing)
                    if existing.trait_def == trait_ref.trait_def
                        && existing.self_ty == trait_ref.self_ty
            )
        });
        if !already {
            let bindings = self.hir.ty_ctxt().bindings(&implementation.assoc_types);
            let bound_ref = TraitRef::new(trait_ref.trait_def, trait_ref.self_ty, trait_ref.args)
                .with_bindings(bindings);
            env.insert(self_param, vec![Bound::Trait(bound_ref)]);
        }
        env
    }

    /// Compares one implementation function with its source trait method.
    fn check_trait_method(
        &mut self,
        raw: &TraitMethodSig,
        declared: &seal_ty::TraitMethodDef,
        function: DefId,
        trait_ref: TraitRef,
        impl_def: DefId,
        names: (&str, &str),
    ) {
        let (trait_name, type_name) = names;
        let Some(implemented) = self.lowered_impl_signature(function, trait_ref.self_ty) else {
            return;
        };

        let receiver = self.hir.receiver(function);
        let env = self.signature_normalization_env(function, trait_ref, impl_def);
        let mut difference = if implemented.is_unsafe != declared.is_unsafe {
            Some("the `unsafe` marker does not match the trait declaration".to_owned())
        } else if raw.receiver != receiver {
            Some("the receiver does not match the trait declaration".to_owned())
        } else if declared.signature.params.len() != implemented.params.len() {
            Some(format!(
                "the trait declares {} parameter(s), but this function has {}",
                declared.signature.params.len(),
                implemented.params.len()
            ))
        } else {
            match self.instantiate_trait_signature(declared, trait_ref, function) {
                Err(difference) => Some(difference),
                Ok(expected) => {
                    self.compare_parameter_types(&expected.params, &implemented.params, &env)
                }
            }
        };
        if difference.is_none() {
            if let Ok(expected) = self.instantiate_trait_signature(declared, trait_ref, function) {
                difference = self.compare_return_type(expected.ret, implemented.ret, &env);
            }
        }

        let Some(difference) = difference else {
            self.check_method_regions(raw, declared, trait_ref, function, &implemented, &env);
            return;
        };
        self.error(
            codes::E2024,
            implemented.name_span,
            format!(
                "`{}` does not match its declaration in the trait `{trait_name}`: {difference}",
                self.interner.resolve(implemented.name)
            ),
        )
        .secondary(raw.name_span, "declared here")
        .help(format!(
            "align the receiver, parameters, and return type; `{type_name}` plays the role of `Self`"
        ))
        .emit();
    }

    /// Compares one implementation function with a compiler-provided protocol
    /// method. Built-in declarations have no source span, so the primary
    /// diagnostic points at the implementation and never at a synthetic span.
    fn check_protocol_method(
        &mut self,
        method: &seal_ty::TraitMethodDef,
        function: DefId,
        trait_ref: TraitRef,
        names: (&str, &str),
    ) {
        let (trait_name, type_name) = names;
        let Some(implemented) = self.lowered_impl_signature(function, trait_ref.self_ty) else {
            return;
        };
        if self.hir.is_drop_trait(trait_ref.trait_def) && implemented.is_unsafe != method.is_unsafe
        {
            // `validate_drop_impls` reports the dedicated E3072 diagnostic.
            return;
        }
        let receiver = self.hir.receiver(function);
        let env = self.hir.param_env(function);
        let expected_receiver = protocol_receiver(method);
        let mut difference = if implemented.is_unsafe != method.is_unsafe {
            Some("the `unsafe` marker does not match the compiler-provided declaration".to_owned())
        } else if expected_receiver != receiver {
            Some("the receiver does not match the compiler-provided declaration".to_owned())
        } else if method.signature.params.len() != implemented.params.len() {
            Some(format!(
                "the compiler provides {} parameter(s), but this function has {}",
                method.signature.params.len(),
                implemented.params.len()
            ))
        } else {
            match self.instantiate_trait_signature(method, trait_ref, function) {
                Err(difference) => Some(difference),
                Ok(expected) => {
                    self.compare_parameter_types(&expected.params, &implemented.params, &env)
                }
            }
        };
        if difference.is_none() {
            if let Ok(expected) = self.instantiate_trait_signature(method, trait_ref, function) {
                difference = self.compare_return_type(expected.ret, implemented.ret, &env);
            }
        }

        let Some(difference) = difference else {
            return;
        };
        self.error(
            codes::E2024,
            implemented.name_span,
            format!(
                "`{}` does not match its compiler-provided declaration in the trait `{trait_name}`: {difference}",
                self.interner.resolve(implemented.name)
            ),
        )
        .help(format!(
            "align the receiver, parameters, and return type; `{type_name}` plays the role of `Self`"
        ))
        .emit();
    }

    /// Replaces the trait method's `Self`, trait, and method parameters with the
    /// implementation's header and the function's own parameters.
    ///
    /// The impl header already lowered its trait arguments, so `impl<A, B>
    /// Trait<B> for Pair<A, B>` maps the trait's argument to `B` regardless of
    /// declaration order. The method's own parameters map to the function's own
    /// parameters positionally, which is the only order they have.
    fn instantiate_trait_signature(
        &self,
        method: &seal_ty::TraitMethodDef,
        trait_ref: TraitRef,
        function: DefId,
    ) -> Result<GenericSignature, String> {
        let parameters = self.hir.ty_ctxt().flattened_generics(method.def);
        let trait_generics = self
            .hir
            .generics(trait_ref.trait_def)
            .map(|generics| generics.params.len())
            .unwrap_or(1);
        let method_params = self
            .hir
            .generics(function)
            .map(|generics| generics.params)
            .unwrap_or_default();
        if method_params.len() != method.generics.params.len() {
            return Err(format!(
                "the implementation declares {} generic parameter(s), but the trait declares {}",
                method_params.len(),
                method.generics.params.len()
            ));
        }
        let mut args: Vec<seal_ty::GenericArg> = Vec::with_capacity(parameters.len());
        args.push(seal_ty::GenericArg::Type(trait_ref.self_ty));
        args.extend(self.hir.ty_ctxt().substs_args(trait_ref.args));
        if args.len() != trait_generics {
            return Err(format!(
                "the implementation names {} trait argument(s), but the trait declares {}",
                args.len().saturating_sub(1),
                trait_generics.saturating_sub(1)
            ));
        }
        args.extend(method_params.iter().map(|parameter| match parameter.kind {
            seal_ty::GenericParamKind::Type(param) => {
                seal_ty::GenericArg::Type(self.hir.ty_ctxt().param_ty(param))
            }
            seal_ty::GenericParamKind::Const { param, .. } => {
                seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(param))
            }
        }));
        if args.len() != parameters.len() {
            return Err(format!(
                "the trait method has {} generic parameter(s), but this implementation provides {}",
                parameters.len().saturating_sub(trait_generics),
                method_params.len()
            ));
        }
        let substs = self.hir.ty_ctxt().generic_substs(&args);
        // The declared signature names the trait's own region parameters, so the
        // regions the implementation writes for the trait take their place. After
        // this, both sides name the same parameters and a region difference is
        // the implementation's, not an artefact of two declarations.
        let regions = trait_ref.regions;
        let resolve = |ty: TyId| {
            let ty = self.hir.ty_ctxt().substitute(ty, substs);
            self.hir
                .ty_ctxt()
                .apply_region_list(trait_ref.trait_def, ty, regions)
        };
        let params = method
            .signature
            .params
            .iter()
            .map(|ty| resolve(*ty))
            .collect();
        let ret = resolve(method.signature.ret);
        Ok(GenericSignature::new(params, ret))
    }

    /// Reports a method that names a different region than its declaration.
    ///
    /// The comparison above erases regions, because a region is never part of
    /// type identity. The contract is a second question: the implementation must
    /// name, at every position, the region the trait declares there, or a caller
    /// that trusts the trait would receive a value borrowed from another owner.
    ///
    /// The two sides name their own declarations, so a region is compared by the
    /// position of its parameter, not by its identity: the trait's first region
    /// and the implementation's first region are the same promise. `'static` and
    /// an erased region compare by themselves.
    fn check_method_regions(
        &mut self,
        raw: &TraitMethodSig,
        declared: &seal_ty::TraitMethodDef,
        trait_ref: TraitRef,
        function: DefId,
        implemented: &ImplSignature,
        env: &ParamEnv,
    ) {
        let Ok(expected) = self.instantiate_trait_signature(declared, trait_ref, function) else {
            return;
        };
        let mut offending = None;
        for (index, (expected, found)) in
            expected.params.iter().zip(&implemented.params).enumerate()
        {
            if self.region_contract_differs(*expected, *found, env) {
                offending = Some((format!("parameter {}", index + 1), *expected, *found));
                break;
            }
        }
        if offending.is_none() && self.region_contract_differs(expected.ret, implemented.ret, env) {
            offending = Some(("the result".to_owned(), expected.ret, implemented.ret));
        }
        let Some((place, expected, found)) = offending else {
            return;
        };
        let name = self.interner.resolve(implemented.name).to_owned();
        self.error(
            codes::E5022,
            implemented.name_span,
            format!(
                "`{name}` names a different region than the trait: {place} is `{}`, but the \
                 trait declares `{}`",
                self.display_ty(found),
                self.display_ty(expected)
            ),
        )
        .secondary(raw.name_span, "declared here")
        .help("write the region the trait declares for this position")
        .emit();
    }

    /// Returns `true` when two signature types agree structurally but name
    /// different regions at the same position.
    fn region_contract_differs(&self, expected: TyId, found: TyId, env: &ParamEnv) -> bool {
        if !self.trait_types_compatible(expected, found, env) {
            return false;
        }
        let expected = self.hir.ty_ctxt().regions_of(expected);
        let found = self.hir.ty_ctxt().regions_of(found);
        if expected.len() != found.len() {
            return true;
        }
        expected.iter().zip(&found).any(|(expected, found)| {
            match (expected.param(), found.param()) {
                (Some(expected), Some(found)) => expected.index != found.index,
                _ => expected != found,
            }
        })
    }

    fn compare_parameter_types(
        &self,
        expected: &[TyId],
        found: &[TyId],
        env: &ParamEnv,
    ) -> Option<String> {
        for (index, (expected, found)) in expected.iter().zip(found).enumerate() {
            if !self.trait_types_compatible(*expected, *found, env) {
                return Some(format!(
                    "parameter {} has type `{}`, but the trait declares `{}`",
                    index + 1,
                    self.normalized_display(*found, env),
                    self.normalized_display(*expected, env)
                ));
            }
        }
        None
    }

    fn compare_return_type(&self, expected: TyId, found: TyId, env: &ParamEnv) -> Option<String> {
        if self.trait_types_compatible(expected, found, env) {
            None
        } else {
            Some(format!(
                "the return type is `{}`, but the trait declares `{}`",
                self.normalized_display(found, env),
                self.normalized_display(expected, env)
            ))
        }
    }

    /// Compares two signature types after normalization.
    ///
    /// A trait signature may name `Self::Name`, and an implementation may write
    /// the concrete type it chooses. Both describe the same type once the
    /// projection is resolved, so the comparison normalizes first; the diagnostic
    /// shows the normalized types, which is what the author needs to see.
    fn trait_types_compatible(&self, expected: TyId, found: TyId, env: &ParamEnv) -> bool {
        let expected = self.hir.ty_ctxt().normalize(expected, env);
        let found = self.hir.ty_ctxt().normalize(found, env);
        // A projection with several candidate impls has no single chosen type
        // to compare here. The impl-level associated-type check reports the real
        // problem once, so this comparison must not cascade into a second
        // diagnostic for every duplicate implementation. A missing projection
        // still reports the mismatch, as it did before associated types.
        if expected.status == NormalizeStatus::Ambiguous
            || found.status == NormalizeStatus::Ambiguous
        {
            return true;
        }
        self.hir.ty_ctxt().same_type(expected.ty, found.ty)
            || matches!(self.hir.ty_ctxt().kind(expected.ty), TyKind::Error)
            || matches!(self.hir.ty_ctxt().kind(found.ty), TyKind::Error)
    }

    /// Displays a type after resolving every associated-type projection.
    ///
    /// A signature mismatch shows what each side means, not the spelling the
    /// source used; the projection is only interesting where it stays unresolved.
    fn normalized_display(&self, ty: TyId, env: &ParamEnv) -> String {
        let normalized = self.hir.ty_ctxt().normalize(ty, env).ty;
        self.display_ty(normalized)
    }

    pub(super) fn display_ty(&self, ty: TyId) -> String {
        self.hir
            .ty_ctxt()
            .display_with(ty, &self.interner)
            .to_string()
    }

    fn is_self_parameter(&self, param: ParamId) -> bool {
        self.ast
            .param_binding(param)
            .is_some_and(|binding| self.interner.resolve(binding.name) == "self")
    }

    /// Returns the source span of a parameter's own name, or the whole parameter
    /// when the parameter writes a structural pattern.
    fn param_name_span(&self, param: ParamId) -> Span {
        let declaration = self.ast.param(param);
        self.ast
            .simple_binding(declaration.pattern)
            .map_or(declaration.span, |binding| binding.name_span)
    }

    fn is_str_ty(&self, ty: TyId) -> bool {
        matches!(self.hir.ty_ctxt().kind(ty), TyKind::Str)
    }

    /// Whether `ty` is a built-in scalar or `str`.
    ///
    /// Primitives are compiler-owned types without a declaration, so an inherent
    /// impl on one needs a registry of its own; the check covers every kind the
    /// language spells as a primitive name.
    fn is_primitive_ty(&self, ty: TyId) -> bool {
        matches!(
            self.hir.ty_ctxt().kind(ty),
            TyKind::Bool
                | TyKind::Char
                | TyKind::Str
                | TyKind::Int(_)
                | TyKind::Uint(_)
                | TyKind::Float(_)
        )
    }

    fn current_package_named(&self, name: &str) -> bool {
        self.interner
            .resolve(self.hir.package(self.current_package).name)
            == name
    }

    fn str_receiver_error(&mut self, span: Span, message: &str) {
        self.error(codes::E2016, span, message)
            .help("write `self: *str`; `str` methods borrow the string immutably")
            .emit();
    }

    fn receiver_kind(&mut self, ty: seal_ast::TypeId, self_ty: TyId) -> Option<ReceiverKind> {
        let receiver = self.lower_type(ty);
        let tcx = self.hir.ty_ctxt();
        if tcx.same_type(receiver, self_ty) {
            return Some(ReceiverKind::Value);
        }
        match tcx.kind(receiver) {
            TyKind::Ref {
                kind: RefKind::Shared,
                pointee,
                ..
            } if tcx.same_type(pointee, self_ty) => Some(ReceiverKind::Shared),
            TyKind::Ref {
                kind: RefKind::Exclusive,
                pointee,
                ..
            } if tcx.same_type(pointee, self_ty) => Some(ReceiverKind::Exclusive),
            _ => None,
        }
    }

    fn receiver_error(&mut self, param: ParamId, self_ty: TyId) {
        let name = self.display_ty(self_ty);
        let span = self.ast.param(param).span;
        self.error(
            codes::E2016,
            span,
            format!("this is not a valid receiver for `{name}`"),
        )
        .help(format!(
            "write `self`, `*self`, `*mut self`, or the explicit `self: {name}`, `self: *{name}`, or `self: *mut {name}` form"
        ))
        .emit();
    }

    /// Rejects `@track_caller` where no caller location can reach the function.
    ///
    /// The attribute extends the function's ABI with the hidden caller
    /// location, so a `const func` evaluated during compilation and a function
    /// exported through the C ABI cannot carry it.
    fn reject_unsupported_track_caller(
        &mut self,
        item_id: ItemId,
        definition: DefId,
        is_const: bool,
        span: Span,
    ) {
        if !self.hir.is_track_caller(definition) {
            return;
        }
        let attribute_span = self
            .item_attribute_span(self.current_unit, item_id, |kind| {
                matches!(kind, AttributeKind::TrackCaller)
            })
            .unwrap_or(span);
        if is_const {
            self.error(
                codes::E2120,
                attribute_span,
                "`@track_caller` is not allowed on a `const func`",
            )
            .help(
                "a compile-time function has no runtime caller; remove the attribute or make the function callable at run time",
            )
            .emit();
        }
        if self.ast.item(item_id).modifiers.export.is_some() {
            self.error(
                codes::E2120,
                attribute_span,
                "`@track_caller` is not allowed on an exported function",
            )
            .help(
                "an exported function uses the C ABI, which cannot carry the hidden caller location; export a wrapper that calls the annotated function",
            )
            .emit();
        }
    }

    fn collect_function(
        &mut self,
        item_id: ItemId,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
        span: Span,
    ) {
        // A `@host` declaration is a function whose implementation the compiler
        // supplies, so it is collected under its own kind: that is what makes a
        // call lower to a host-call operation instead of a missing body.
        let host = self.item_attribute(self.current_unit, item_id, |kind| {
            matches!(kind, AttributeKind::Host(_))
        });
        let kind = if host.is_some() {
            DefKind::HostFunction
        } else {
            DefKind::Function
        };
        let definition = self.define_item(
            item_id,
            DefData::new(kind, name, name_span, span, None, false),
        );
        let item = self.item_ref(item_id);
        self.function_items.push((item, definition));
        if kind == DefKind::HostFunction {
            self.host_items.push((item, definition));
        }
        self.record_macro_definition(item_id, definition, name, name_span, ctx);
        let (generics, where_clause, is_const) = match &self.ast.item(item_id).kind {
            ItemKind::Func(declaration) => (
                declaration.generics.clone(),
                declaration.where_clause.clone(),
                declaration.is_const,
            ),
            _ => (GenericParams::empty(span), WhereClause::empty(span), false),
        };
        self.reject_unsupported_track_caller(item_id, definition, is_const, span);
        self.register_generics(definition, &generics, None, false);
        self.queue_bounds(definition, &generics, &[], &where_clause, None);

        let modifiers = self.ast.item(item_id).modifiers;
        if let Some(spelling) = modifiers.export {
            let abi_name = self.interner.resolve(spelling);
            let export = match seal_ty::Abi::from_name(abi_name) {
                Some(abi) => crate::Export {
                    abi,
                    span: modifiers.export_span.unwrap_or(span),
                },
                None => {
                    self.error(
                        codes::E3080,
                        modifiers.export_span.unwrap_or(span),
                        format!("unknown or unavailable ABI `{abi_name}`"),
                    )
                    .help("exported functions currently support `\"c\"`, `\"cdecl\"`, or `\"system\"`")
                    .emit();
                    crate::Export {
                        abi: seal_ty::Abi::C,
                        span: modifiers.export_span.unwrap_or(span),
                    }
                }
            };
            if !generics.params.is_empty() {
                self.error(
                    codes::E3084,
                    modifiers.export_span.unwrap_or(span),
                    "an exported function cannot be generic",
                )
                .help("export a concrete function and call the generic one from it")
                .emit();
            } else {
                self.hir_mut().insert_export(definition, export);
            }
        }

        self.reject_unspellable_name(definition, item_id, name, name_span, ctx);
        if let Some(first) = self.module_name_conflict(Namespace::Value, name, ctx) {
            self.duplicate(
                first,
                name_span,
                format!(
                    "the function `{}` is defined twice",
                    self.interner.resolve(name)
                ),
                codes::E2001,
            );
        } else {
            self.insert_module_name(Namespace::Value, name, ctx, definition);
        }
    }

    fn collect_struct(
        &mut self,
        item_id: ItemId,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
        span: Span,
    ) {
        if self.reject_reserved_type_name(name, name_span) {
            return;
        }
        let definition = self.define_item(
            item_id,
            DefData::new(DefKind::Struct, name, name_span, span, None, false),
        );
        self.reject_unspellable_name(definition, item_id, name, name_span, ctx);
        let is_extern = matches!(
            &self.ast.item(item_id).kind,
            ItemKind::Struct(declaration) if declaration.is_extern
        );
        let repr = if is_extern {
            seal_ty::AdtRepr::C
        } else {
            seal_ty::AdtRepr::Rust
        };
        let adt = self
            .hir
            .ty_ctxt()
            .push_adt_with_repr(definition, name, AdtKind::Struct, repr);
        self.hir_mut().insert_adt(definition, adt);
        if is_extern {
            self.hir_mut().push_extern_struct(adt);
        }
        self.struct_items.push((self.item_ref(item_id), definition));
        let item = self.ast.item(item_id).clone();
        if let ItemKind::Struct(declaration) = &item.kind {
            self.register_generics(definition, &declaration.generics, None, false);
            let count = self.own_generic_count(definition) as u32;
            self.hir.ty_ctxt().set_generic_count(adt, count);
            self.queue_bounds(
                definition,
                &declaration.generics,
                &[],
                &declaration.where_clause,
                None,
            );
        }

        if let Some(first) = self.module_name_conflict(Namespace::Type, name, ctx) {
            self.duplicate(
                first,
                name_span,
                format!(
                    "the type `{}` is defined twice",
                    self.interner.resolve(name)
                ),
                codes::E2005,
            );
        } else {
            self.insert_module_name(Namespace::Type, name, ctx, definition);
        }
    }

    fn collect_opaque_type(
        &mut self,
        item_id: ItemId,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
        span: Span,
    ) {
        if self.reject_reserved_type_name(name, name_span) {
            return;
        }
        let definition = self.define_item(
            item_id,
            DefData::new(DefKind::OpaqueType, name, name_span, span, None, false),
        );
        self.reject_unspellable_name(definition, item_id, name, name_span, ctx);
        self.opaque_items.push((self.item_ref(item_id), definition));
        if let Some(first) = self.module_name_conflict(Namespace::Type, name, ctx) {
            self.duplicate(
                first,
                name_span,
                format!(
                    "the type `{}` is defined twice",
                    self.interner.resolve(name)
                ),
                codes::E2005,
            );
        } else {
            self.insert_module_name(Namespace::Type, name, ctx, definition);
        }
    }

    /// Registers a transparent type alias before any target is lowered.
    ///
    /// The target may name an alias declared later, so only the definition and
    /// its generic parameters are created here. [`Lowering::lower_type_aliases`]
    /// fills the target once every type definition exists.
    fn collect_type_alias(
        &mut self,
        item_id: ItemId,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
        span: Span,
    ) {
        if self.reject_reserved_type_name(name, name_span) {
            return;
        }
        let definition = self.define_item(
            item_id,
            DefData::new(DefKind::TypeAlias, name, name_span, span, None, false),
        );
        self.reject_unspellable_name(definition, item_id, name, name_span, ctx);
        let declaration = match &self.ast.item(item_id).kind {
            ItemKind::TypeAlias(declaration) => Some(declaration.clone()),
            _ => None,
        };
        if let Some(declaration) = declaration {
            self.register_generics(definition, &declaration.generics, None, false);
            let bound_span = declaration
                .generics
                .params
                .iter()
                .find_map(|param| {
                    let param = self.ast.generic_param(*param);
                    (!param.bounds().is_empty()).then_some(param.span)
                })
                .or_else(|| {
                    (!declaration.where_clause.is_empty()).then_some(declaration.where_clause.span)
                });
            if let Some(bound_span) = bound_span {
                self.error(
                    codes::E2096,
                    bound_span,
                    "a type alias cannot constrain its generic parameters",
                )
                .secondary(name_span, "in this alias")
                .help("remove the bound; a transparent alias has no operations that could use it")
                .emit();
            }
        }
        self.type_alias_items
            .push((self.item_ref(item_id), definition));
        self.type_alias_decl
            .insert(definition, self.item_ref(item_id));

        let existing = self
            .module_name_conflict(Namespace::Type, name, ctx)
            .or_else(|| self.module_name_conflict(Namespace::Trait, name, ctx));
        if let Some(first) = existing {
            self.duplicate(
                first,
                name_span,
                format!(
                    "the type `{}` is defined twice",
                    self.interner.resolve(name)
                ),
                codes::E2005,
            );
        } else {
            self.insert_module_name(Namespace::Type, name, ctx, definition);
        }
    }

    fn collect_union(
        &mut self,
        item_id: ItemId,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
        span: Span,
    ) {
        if self.reject_reserved_type_name(name, name_span) {
            return;
        }
        let definition = self.define_item(
            item_id,
            DefData::new(DefKind::Union, name, name_span, span, None, false),
        );
        self.reject_unspellable_name(definition, item_id, name, name_span, ctx);
        let adt = self
            .hir
            .ty_ctxt()
            .push_adt(definition, name, AdtKind::Union);
        self.hir_mut().insert_adt(definition, adt);
        self.union_items.push((self.item_ref(item_id), definition));
        let item = self.ast.item(item_id).clone();
        if let ItemKind::Union(declaration) = &item.kind {
            self.register_generics(definition, &declaration.generics, None, false);
            let count = self.own_generic_count(definition) as u32;
            self.hir.ty_ctxt().set_generic_count(adt, count);
            self.queue_bounds(
                definition,
                &declaration.generics,
                &[],
                &declaration.where_clause,
                None,
            );
        }

        if let Some(first) = self.module_name_conflict(Namespace::Type, name, ctx) {
            self.duplicate(
                first,
                name_span,
                format!(
                    "the type `{}` is defined twice",
                    self.interner.resolve(name)
                ),
                codes::E2005,
            );
        } else {
            self.insert_module_name(Namespace::Type, name, ctx, definition);
        }
    }

    fn collect_enum(
        &mut self,
        item_id: ItemId,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
        span: Span,
    ) {
        if self.reject_reserved_type_name(name, name_span) {
            return;
        }
        let definition = self.define_item(
            item_id,
            DefData::new(DefKind::Enum, name, name_span, span, None, false),
        );
        self.reject_unspellable_name(definition, item_id, name, name_span, ctx);
        let adt = self.hir.ty_ctxt().push_adt(definition, name, AdtKind::Enum);
        self.hir_mut().insert_adt(definition, adt);
        self.enum_items.push((self.item_ref(item_id), definition));
        let item = self.ast.item(item_id).clone();
        if let ItemKind::Enum(declaration) = &item.kind {
            self.register_generics(definition, &declaration.generics, None, false);
            let count = self.own_generic_count(definition) as u32;
            self.hir.ty_ctxt().set_generic_count(adt, count);
            self.queue_bounds(
                definition,
                &declaration.generics,
                &[],
                &declaration.where_clause,
                None,
            );
        }

        if let Some(first) = self.module_name_conflict(Namespace::Type, name, ctx) {
            self.duplicate(
                first,
                name_span,
                format!(
                    "the type `{}` is defined twice",
                    self.interner.resolve(name)
                ),
                codes::E2005,
            );
        } else {
            self.insert_module_name(Namespace::Type, name, ctx, definition);
        }
    }

    /// Rejects a source declaration that reuses a compiler-provided type name.
    ///
    /// `ControlFlow` is installed before user items, so a source declaration
    /// would either collide with the built-in or shadow it depending on lookup
    /// order. Rejecting the declaration keeps one meaning for the name.
    fn reject_reserved_type_name(&mut self, name: Symbol, name_span: Span) -> bool {
        if self.interner.resolve(name) != "ControlFlow" {
            return false;
        }
        self.error(
            codes::E2118,
            name_span,
            "`ControlFlow` is a built-in type and cannot be redeclared",
        )
        .help("rename the declaration; the compiler provides `ControlFlow` for every file")
        .emit();
        true
    }
}
