//! Role collection for semantic tokens.
//!
//! The collector walks the parsed tree once and records, for every name token,
//! the semantic type and modifiers it receives. It is deliberately separate
//! from the token pass: the tree knows what a span means, the lexer knows where
//! the tokens are, and the two are joined by the token's start offset.
//!
//! Names the header phase can bind are resolved through
//! [`crate::resolve::resolve_reference`], the same lookup navigation uses, so a
//! highlighted name and Go to Definition cannot disagree. A name the resolver
//! does not bind still receives the syntactic type its position implies
//! (a type annotation is a type, a field is a property); it is never guessed
//! from its spelling alone.

use std::collections::{HashMap, HashSet};

use seal_ast::{
    Ast, Attribute, GenericArgs, GenericParams, ItemId, ItemKind, TraitPath, TypeId, UsePath,
    UseRoot, UseSegment, VariantFieldList, WhereClause,
};
use seal_ide_db::{DefKind, Namespace, Project, RootDatabase};
use seal_symbol::Symbol;
use seal_vfs::{FileId, TextRange};

use super::{SemanticTokenKind, TokenModifiers};
use crate::resolve::{self, Reference};

/// One semantic role attached to a token start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Role {
    /// What the token denotes.
    pub(super) kind: SemanticTokenKind,
    /// Extra facts attached to the token.
    pub(super) modifiers: TokenModifiers,
}

/// The roles of one file and the generic spans that suppress angle brackets.
#[derive(Default)]
pub(super) struct Roles {
    by_start: HashMap<u32, Role>,
    generic_spans: Vec<TextRange>,
}

impl Roles {
    /// Returns the role of the token starting at `start`.
    pub(super) fn role(&self, start: u32) -> Option<Role> {
        self.by_start.get(&start).copied()
    }

    /// Returns whether `range` lies inside a `<...>` list.
    ///
    /// The comparison operators are emitted; the delimiters around generic
    /// parameters and arguments are not, because a theme already colors them
    /// as punctuation.
    pub(super) fn inside_generic_list(&self, range: TextRange) -> bool {
        self.generic_spans
            .iter()
            .any(|span| span.start <= range.start && range.end <= span.end)
    }

    /// Collects every role of `ast` in the file `file`.
    pub(super) fn collect(db: &RootDatabase, file: FileId, text: &str, ast: &Ast) -> Self {
        let project = db.project();
        let package = project.and_then(|project| project.package_of_file(file));
        let mut roles = Self::default();
        let mut collector = Collector {
            db,
            file,
            text,
            project,
            package,
            cache: HashMap::new(),
            roles: &mut roles,
            package_is_stdlib: package
                .and_then(|package| project?.packages.get(package))
                .is_some_and(|package| package.stdlib),
        };
        collector.unsafe_blocks(ast);
        let inherited = HashSet::new();
        for id in ast.program().items() {
            collector.item(ast, *id, &inherited);
        }
        roles
    }
}

/// Walks one tree and fills [`Roles`].
struct Collector<'a> {
    db: &'a RootDatabase,
    file: FileId,
    text: &'a str,
    project: Option<&'a Project>,
    package: Option<usize>,
    package_is_stdlib: bool,
    cache: HashMap<(Symbol, bool), Option<Reference>>,
    roles: &'a mut Roles,
}

impl Collector<'_> {
    /// Records a role for a non-empty span.
    fn insert(
        &mut self,
        span: seal_span::Span,
        kind: SemanticTokenKind,
        modifiers: TokenModifiers,
    ) {
        let range = resolve::span_range(span);
        if range.is_empty() {
            return;
        }
        self.roles
            .by_start
            .insert(range.start, Role { kind, modifiers });
    }

    /// Resolves `name` through the shared header lookup.
    fn resolve(&mut self, name: Symbol, type_position: bool) -> Option<Reference> {
        if let Some(found) = self.cache.get(&(name, type_position)) {
            return *found;
        }
        let found = if self.package.is_some() {
            let namespaces: &[Namespace] = if type_position {
                &[Namespace::Type, Namespace::Trait]
            } else {
                &[
                    Namespace::Value,
                    Namespace::Type,
                    Namespace::Trait,
                    Namespace::Macro,
                ]
            };
            resolve::resolve_reference(self.db, self.file, name, namespaces)
        } else {
            None
        };
        self.cache.insert((name, type_position), found);
        found
    }

    /// Returns the modifiers of a declared name.
    fn declared(&self, definition: bool, deprecated: bool) -> TokenModifiers {
        let mut modifiers = if definition {
            TokenModifiers::DEFINITION
        } else {
            TokenModifiers::DECLARATION
        };
        if deprecated {
            modifiers |= TokenModifiers::DEPRECATED;
        }
        if self.package_is_stdlib {
            modifiers |= TokenModifiers::DEFAULT_LIBRARY;
        }
        modifiers
    }

    /// Adds the `defaultLibrary` modifier when the target is standard library.
    fn library_modifier(&self, reference: Reference) -> TokenModifiers {
        let standard = self
            .project
            .and_then(|project| project.packages.get(reference.package()))
            .is_some_and(|package| package.stdlib);
        if standard {
            TokenModifiers::DEFAULT_LIBRARY
        } else {
            TokenModifiers::NONE
        }
    }

    /// Marks the `unsafe` keyword of every unsafe block in the file.
    ///
    /// Bodies are otherwise not walked in this milestone, but the marker is a
    /// keyword the language surface defines and the expression arena gives it
    /// away without a scope walk.
    fn unsafe_blocks(&mut self, ast: &Ast) {
        for expression in ast.expr_arena().iter() {
            if matches!(expression.kind, seal_ast::ExprKind::Unsafe(_)) {
                self.insert(
                    expression.span,
                    SemanticTokenKind::Keyword,
                    TokenModifiers::UNSAFE,
                );
            }
        }
    }

    /// Records the roles of one item and everything it declares.
    fn item(&mut self, ast: &Ast, id: ItemId, inherited: &HashSet<Symbol>) {
        let item = ast.item(id);
        self.attributes(&item.attributes);
        let deprecated = item.modifiers.deprecated.is_some()
            || item
                .attributes
                .iter()
                .any(|attribute| self.db.symbol_name(attribute.name) == "deprecated");
        match &item.kind {
            ItemKind::Module(declaration) => {
                self.path_text(declaration.path_span, SemanticTokenKind::Namespace);
            }
            ItemKind::Use(declaration) => self.use_decl(&declaration.path),
            ItemKind::Func(function) => {
                let mut modifiers = self.declared(true, deprecated);
                if function.is_unsafe {
                    modifiers |= TokenModifiers::UNSAFE;
                }
                self.insert(function.name_span, SemanticTokenKind::Function, modifiers);
                let scope = self.generics(ast, &function.generics, inherited);
                self.params(ast, &function.params, &scope);
                if let Some(ret) = function.ret {
                    self.ty(ast, ret, &scope);
                }
                self.where_clause(ast, &function.where_clause, &scope);
            }
            ItemKind::Const(constant) => {
                self.insert(
                    constant.name_span,
                    SemanticTokenKind::Variable,
                    self.declared(true, deprecated) | TokenModifiers::READONLY,
                );
                self.ty(ast, constant.ty, inherited);
            }
            ItemKind::Static(stat) => {
                let mut modifiers = self.declared(true, deprecated) | TokenModifiers::STATIC;
                if !stat.mutable {
                    modifiers |= TokenModifiers::READONLY;
                }
                self.insert(stat.name_span, SemanticTokenKind::Variable, modifiers);
                self.ty(ast, stat.ty, inherited);
            }
            ItemKind::Struct(structure) => {
                self.insert(
                    structure.name_span,
                    SemanticTokenKind::Type,
                    self.declared(true, deprecated),
                );
                let scope = self.generics(ast, &structure.generics, inherited);
                self.where_clause(ast, &structure.where_clause, &scope);
                self.fields(ast, &structure.fields, &scope);
            }
            ItemKind::Union(union) => {
                self.insert(
                    union.name_span,
                    SemanticTokenKind::Type,
                    self.declared(true, deprecated),
                );
                let scope = self.generics(ast, &union.generics, inherited);
                self.where_clause(ast, &union.where_clause, &scope);
                self.fields(ast, &union.fields, &scope);
            }
            ItemKind::OpaqueType(opaque) => {
                self.insert(
                    opaque.name_span,
                    SemanticTokenKind::Type,
                    self.declared(true, deprecated),
                );
            }
            ItemKind::TypeAlias(alias) => {
                self.insert(
                    alias.name_span,
                    SemanticTokenKind::Type,
                    self.declared(true, deprecated),
                );
                let scope = self.generics(ast, &alias.generics, inherited);
                self.where_clause(ast, &alias.where_clause, &scope);
                self.ty(ast, alias.ty, &scope);
            }
            ItemKind::Enum(enumeration) => {
                self.insert(
                    enumeration.name_span,
                    SemanticTokenKind::Type,
                    self.declared(true, deprecated),
                );
                let scope = self.generics(ast, &enumeration.generics, inherited);
                self.where_clause(ast, &enumeration.where_clause, &scope);
                self.variants(ast, &enumeration.variants, &scope);
            }
            ItemKind::Impl(implementation) => {
                let scope = self.generics(ast, &implementation.generics, inherited);
                self.ty(ast, implementation.self_ty, &scope);
                if let Some(trait_ref) = &implementation.trait_ref {
                    self.trait_path(ast, trait_ref, &scope);
                }
                self.where_clause(ast, &implementation.where_clause, &scope);
                for member in &implementation.functions {
                    self.item(ast, *member, &scope);
                }
                for member in &implementation.assoc_types {
                    self.item(ast, *member, &scope);
                }
            }
            ItemKind::Trait(trait_decl) => {
                self.insert(
                    trait_decl.name_span,
                    SemanticTokenKind::Type,
                    self.declared(true, deprecated),
                );
                let scope = self.generics(ast, &trait_decl.generics, inherited);
                for supertrait in &trait_decl.supertraits {
                    self.trait_path(ast, supertrait, &scope);
                }
                self.where_clause(ast, &trait_decl.where_clause, &scope);
                for method in &trait_decl.methods {
                    self.item(ast, *method, &scope);
                }
                for associated in &trait_decl.assoc_types {
                    self.item(ast, *associated, &scope);
                }
            }
            ItemKind::TraitMethod(method) => {
                let mut modifiers =
                    self.declared(method.body.is_some(), method.deprecated.is_some());
                if method.is_unsafe {
                    modifiers |= TokenModifiers::UNSAFE;
                }
                self.insert(method.name_span, SemanticTokenKind::Method, modifiers);
                let scope = self.generics(ast, &method.generics, inherited);
                self.params(ast, &method.params, &scope);
                if let Some(ret) = method.ret {
                    self.ty(ast, ret, &scope);
                }
                self.where_clause(ast, &method.where_clause, &scope);
            }
            ItemKind::AssocTypeDecl(associated) => {
                self.insert(
                    associated.name_span,
                    SemanticTokenKind::Type,
                    self.declared(associated.default.is_some(), false),
                );
                let scope = self.generics(ast, &associated.generics, inherited);
                for bound in &associated.bounds {
                    self.bound(ast, *bound, &scope);
                }
                if let Some(default) = associated.default {
                    self.ty(ast, default, &scope);
                }
            }
            ItemKind::ExternBlock(block) => {
                for member in &block.items {
                    self.item(ast, *member, inherited);
                }
            }
            ItemKind::ExternFunc(function) => {
                self.insert(
                    function.name_span,
                    SemanticTokenKind::Function,
                    self.declared(false, false),
                );
                self.params(ast, &function.params, inherited);
                if let Some(ret) = function.ret {
                    self.ty(ast, ret, inherited);
                }
            }
            ItemKind::ExternStatic(stat) => {
                let mut modifiers = self.declared(false, false) | TokenModifiers::STATIC;
                if !stat.mutable {
                    modifiers |= TokenModifiers::READONLY;
                }
                self.insert(stat.name_span, SemanticTokenKind::Variable, modifiers);
                self.ty(ast, stat.ty, inherited);
            }
            ItemKind::Macro(declaration) => {
                self.insert(
                    declaration.name_span,
                    SemanticTokenKind::Macro,
                    self.declared(true, deprecated),
                );
            }
            ItemKind::MacroCall(_) | ItemKind::Error => {}
        }
    }

    /// Records the attributes of one declaration.
    fn attributes(&mut self, attributes: &[Attribute]) {
        for attribute in attributes {
            self.insert(
                attribute.name_span,
                SemanticTokenKind::Decorator,
                TokenModifiers::NONE,
            );
            if let Some(args) = &attribute.args {
                for arg in &args.args {
                    if let seal_ast::AttributeArg::Named {
                        name_span, value, ..
                    } = arg
                    {
                        self.insert(
                            *name_span,
                            SemanticTokenKind::Property,
                            TokenModifiers::NONE,
                        );
                        if let seal_ast::AttributeValueKind::Path(path) = &value.kind {
                            for segment in &path.segments {
                                self.insert(
                                    segment.name_span,
                                    SemanticTokenKind::Type,
                                    TokenModifiers::NONE,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// Records one import path and the names it introduces.
    fn use_decl(&mut self, path: &UsePath) {
        match path.root {
            UseRoot::Root => self.insert(
                path.root_span,
                SemanticTokenKind::Keyword,
                TokenModifiers::NONE,
            ),
            UseRoot::Name(_) => self.insert(
                path.root_span,
                SemanticTokenKind::Namespace,
                TokenModifiers::NONE,
            ),
        }
        let last = path.segments.len().saturating_sub(1);
        for (index, segment) in path.segments.iter().enumerate() {
            match segment {
                UseSegment::Name { name, span, .. } => {
                    if index == last && path.alias.is_none() {
                        self.binding(*span, *name);
                    } else {
                        self.insert(*span, SemanticTokenKind::Namespace, TokenModifiers::NONE);
                    }
                }
                UseSegment::Group { items, .. } => {
                    for item in items {
                        let binding = item.alias.unwrap_or(item.name);
                        self.binding(item.name_span, binding);
                        if let Some(span) = item.alias_span {
                            self.binding(span, binding);
                        }
                    }
                }
                UseSegment::Glob { .. } => {}
            }
        }
        if let (Some(alias), Some(span)) = (path.alias, path.alias_span) {
            self.binding(span, alias);
        }
    }

    /// Records an imported local name with the kind of its target.
    fn binding(&mut self, span: seal_span::Span, name: Symbol) {
        if let Some(reference) = self.resolve(name, false) {
            let modifiers = self.library_modifier(reference);
            let kind = match reference {
                Reference::Module { .. } => SemanticTokenKind::Namespace,
                Reference::Variant { .. } => SemanticTokenKind::EnumMember,
                Reference::Item { kind, .. } => token_kind(kind),
            };
            self.insert(span, kind, modifiers);
        } else {
            self.insert(span, SemanticTokenKind::Namespace, TokenModifiers::NONE);
        }
    }

    /// Records a module path and its segments.
    fn path_text(&mut self, span: seal_span::Span, kind: SemanticTokenKind) {
        let range = resolve::span_range(span);
        let Some(raw) = self.text.get(range.start as usize..range.end as usize) else {
            return;
        };
        let mut offset = range.start;
        for segment in raw.split("::") {
            let trimmed = segment.trim();
            if !trimmed.is_empty() {
                let start = offset + (segment.len() - segment.trim_start().len()) as u32;
                let end = start + trimmed.len() as u32;
                self.insert_at(TextRange::new(start, end), kind, TokenModifiers::NONE);
            }
            offset += segment.len() as u32 + 2;
        }
    }

    /// Records a role from a byte range.
    fn insert_at(&mut self, range: TextRange, kind: SemanticTokenKind, modifiers: TokenModifiers) {
        if range.is_empty() {
            return;
        }
        self.roles
            .by_start
            .insert(range.start, Role { kind, modifiers });
    }

    /// Records generic parameters and returns the scope of their names.
    fn generics(
        &mut self,
        ast: &Ast,
        generics: &GenericParams,
        inherited: &HashSet<Symbol>,
    ) -> HashSet<Symbol> {
        let mut scope = inherited.clone();
        for id in &generics.params {
            let parameter = ast.generic_param(*id);
            scope.insert(parameter.name);
            self.insert(
                parameter.name_span,
                SemanticTokenKind::TypeParameter,
                TokenModifiers::DEFINITION,
            );
        }
        let range = resolve::span_range(generics.span);
        if !range.is_empty() {
            self.roles.generic_spans.push(range);
        }
        for id in &generics.params {
            let parameter = ast.generic_param(*id);
            let bounds = parameter.bounds.clone();
            for bound in bounds {
                self.bound(ast, bound, &scope);
            }
            if let Some(default) = parameter.default {
                self.ty(ast, default, &scope);
            }
        }
        scope
    }

    /// Records the parameters of a function or method.
    fn params(&mut self, ast: &Ast, params: &[seal_ast::ParamId], scope: &HashSet<Symbol>) {
        for id in params {
            let parameter = ast.param(*id);
            self.insert(
                parameter.name_span,
                SemanticTokenKind::Parameter,
                TokenModifiers::DEFINITION | TokenModifiers::READONLY,
            );
            self.ty(ast, parameter.ty, scope);
        }
    }

    /// Records named fields.
    fn fields(&mut self, ast: &Ast, fields: &[seal_ast::FieldDeclId], scope: &HashSet<Symbol>) {
        for id in fields {
            let field = ast.field(*id);
            let modifiers = self.declared(true, field.deprecated.is_some());
            self.attributes(&field.attributes);
            self.insert(field.name_span, SemanticTokenKind::Property, modifiers);
            self.ty(ast, field.ty, scope);
        }
    }

    /// Records enum variants and their fields.
    fn variants(
        &mut self,
        ast: &Ast,
        variants: &[seal_ast::VariantDeclId],
        scope: &HashSet<Symbol>,
    ) {
        for id in variants {
            let variant = ast.variant(*id);
            let modifiers = self.declared(true, variant.deprecated.is_some());
            self.attributes(&variant.attributes);
            self.insert(variant.name_span, SemanticTokenKind::EnumMember, modifiers);
            match &variant.fields {
                VariantFieldList::Unit => {}
                VariantFieldList::Tuple(fields) => {
                    for field in fields {
                        let declared = ast.tuple_field(*field);
                        self.ty(ast, declared.ty, scope);
                    }
                }
                VariantFieldList::Named(fields) => self.fields(ast, fields, scope),
            }
        }
    }

    /// Records a `where` clause.
    fn where_clause(&mut self, ast: &Ast, clause: &WhereClause, scope: &HashSet<Symbol>) {
        for predicate in &clause.predicates {
            self.ty(ast, predicate.ty, scope);
            for bound in &predicate.bounds {
                self.bound(ast, *bound, scope);
            }
        }
    }

    /// Records one bound.
    fn bound(&mut self, ast: &Ast, id: seal_ast::BoundId, scope: &HashSet<Symbol>) {
        let bound = ast.bound(id);
        match &bound.kind {
            seal_ast::BoundKind::Copy | seal_ast::BoundKind::Sized { .. } => {
                self.insert(bound.span, SemanticTokenKind::Type, TokenModifiers::NONE);
            }
            seal_ast::BoundKind::Trait(path) => self.trait_path(ast, path, scope),
        }
    }

    /// Records a trait path.
    fn trait_path(&mut self, ast: &Ast, path: &TraitPath, scope: &HashSet<Symbol>) {
        self.type_name(path.name, path.name_span, scope);
        if let Some(args) = &path.args {
            self.generic_args(ast, args, scope);
        }
    }

    /// Records the names of a type annotation.
    fn ty(&mut self, ast: &Ast, id: TypeId, scope: &HashSet<Symbol>) {
        let ty = ast.ty(id);
        match &ty.kind {
            seal_ast::TypeKind::Primitive(_) => {
                self.insert(ty.span, SemanticTokenKind::Type, TokenModifiers::NONE);
            }
            seal_ast::TypeKind::Pointer { pointee, .. }
            | seal_ast::TypeKind::RawPointer { pointee, .. } => self.ty(ast, *pointee, scope),
            seal_ast::TypeKind::Path(path) => {
                self.type_name(path.name, path.name_span, scope);
                if let Some(args) = &path.args {
                    self.generic_args(ast, args, scope);
                }
            }
            seal_ast::TypeKind::PathMulti {
                root,
                root_span,
                args,
                segments,
            } => {
                let root_kind = if scope.contains(root) {
                    SemanticTokenKind::TypeParameter
                } else {
                    SemanticTokenKind::Namespace
                };
                self.insert(*root_span, root_kind, TokenModifiers::NONE);
                if let Some(args) = args {
                    self.generic_args(ast, args, scope);
                }
                for (index, segment) in segments.iter().enumerate() {
                    let last = index + 1 == segments.len();
                    let kind = if last {
                        if scope.contains(&segment.name) {
                            SemanticTokenKind::TypeParameter
                        } else {
                            SemanticTokenKind::Type
                        }
                    } else {
                        SemanticTokenKind::Namespace
                    };
                    self.insert(segment.name_span, kind, TokenModifiers::NONE);
                    if let Some(args) = &segment.args {
                        self.generic_args(ast, args, scope);
                    }
                }
            }
            seal_ast::TypeKind::QualifiedPath {
                self_ty,
                trait_path,
                assoc,
                assoc_span,
                args,
            } => {
                self.ty(ast, *self_ty, scope);
                self.trait_path(ast, trait_path, scope);
                let _ = assoc;
                self.insert(*assoc_span, SemanticTokenKind::Type, TokenModifiers::NONE);
                if let Some(args) = args {
                    self.generic_args(ast, args, scope);
                }
            }
            seal_ast::TypeKind::Dyn(path) => self.trait_path(ast, path, scope),
            seal_ast::TypeKind::Tuple(types) => {
                for element in types {
                    self.ty(ast, *element, scope);
                }
            }
            seal_ast::TypeKind::Array { element, .. } | seal_ast::TypeKind::Slice { element } => {
                self.ty(ast, *element, scope)
            }
            seal_ast::TypeKind::FnPtr { params, ret, .. }
            | seal_ast::TypeKind::FnSig { params, ret, .. } => {
                for parameter in params {
                    self.ty(ast, *parameter, scope);
                }
                if let Some(ret) = ret {
                    self.ty(ast, *ret, scope);
                }
            }
            seal_ast::TypeKind::MacroCall(call) => self.macro_path(call),
            seal_ast::TypeKind::Error => {}
        }
    }

    /// Records one name in type position.
    fn type_name(&mut self, name: Symbol, span: seal_span::Span, scope: &HashSet<Symbol>) {
        if scope.contains(&name) {
            self.insert(span, SemanticTokenKind::TypeParameter, TokenModifiers::NONE);
            return;
        }
        if self.db.symbol_name(name) == "Self" {
            self.insert(span, SemanticTokenKind::Type, TokenModifiers::NONE);
            return;
        }
        if seal_ast::PrimitiveType::from_name(self.db.symbol_name(name)).is_some() {
            self.insert(span, SemanticTokenKind::Type, TokenModifiers::NONE);
            return;
        }
        let modifiers = self
            .resolve(name, true)
            .map_or(TokenModifiers::NONE, |reference| {
                self.library_modifier(reference)
            });
        self.insert(span, SemanticTokenKind::Type, modifiers);
    }

    /// Records generic arguments and suppresses their angle brackets.
    fn generic_args(&mut self, ast: &Ast, args: &GenericArgs, scope: &HashSet<Symbol>) {
        let range = resolve::span_range(args.span);
        if !range.is_empty() {
            self.roles.generic_spans.push(range);
        }
        for argument in &args.args {
            self.ty(ast, *argument, scope);
        }
        for binding in &args.bindings {
            self.insert(
                binding.name_span,
                SemanticTokenKind::Type,
                TokenModifiers::NONE,
            );
            self.ty(ast, binding.ty, scope);
        }
    }

    /// Records a macro path.
    fn macro_path(&mut self, call: &seal_ast::MacroCall) {
        let mut segments = call.path.iter().peekable();
        while let Some(segment) = segments.next() {
            let kind = if segments.peek().is_none() {
                SemanticTokenKind::Macro
            } else {
                SemanticTokenKind::Namespace
            };
            self.insert(segment.name_span, kind, TokenModifiers::NONE);
        }
    }
}

/// Maps a definition kind to the token type a reference to it receives.
fn token_kind(kind: DefKind) -> SemanticTokenKind {
    match kind {
        DefKind::Function | DefKind::ExternFunction | DefKind::Closure => {
            SemanticTokenKind::Function
        }
        DefKind::TraitMethod => SemanticTokenKind::Method,
        DefKind::Const | DefKind::Static | DefKind::ExternStatic => SemanticTokenKind::Variable,
        DefKind::Struct
        | DefKind::Union
        | DefKind::Enum
        | DefKind::OpaqueType
        | DefKind::TypeAlias
        | DefKind::Trait
        | DefKind::AssocType
        | DefKind::GenericParam => SemanticTokenKind::Type,
        DefKind::Variant => SemanticTokenKind::EnumMember,
        DefKind::Field => SemanticTokenKind::Property,
        DefKind::Macro => SemanticTokenKind::Macro,
        DefKind::Impl | DefKind::Capture | DefKind::Param | DefKind::Binding => {
            SemanticTokenKind::Variable
        }
    }
}
