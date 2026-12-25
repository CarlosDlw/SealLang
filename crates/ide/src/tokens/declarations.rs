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
    Ast, Attribute, BlockId, ExprId, ExprKind, ForSource, GenericArgs, GenericParams, ItemId,
    ItemKind, PathSegment, PatternId, PatternKind, StmtKind, TraitPath, TypeId, UsePath, UseRoot,
    UseSegment, VariantFieldList, VariantPatternFields, WhereClause,
};
use seal_ide_db::{DefKind, Namespace, Project, RootDatabase};
use seal_symbol::Symbol;
use seal_vfs::{FileId, TextRange};

use super::{SemanticTokenKind, TokenModifiers};
use crate::local_scopes::LocalScopes;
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
        let package = db.package_of(file);
        let locals = LocalScopes::collect(db, file, ast);
        let mut roles = Self::default();
        for (start, role) in locals.definitions() {
            roles.by_start.insert(
                start,
                Role {
                    kind: role.kind,
                    modifiers: role.modifiers,
                },
            );
        }
        for (start, role) in locals.uses() {
            roles.by_start.entry(start).or_insert(Role {
                kind: role.kind,
                modifiers: role.modifiers,
            });
        }
        let mut collector = Collector {
            db,
            file,
            text,
            project,
            package,
            locals,
            cache: HashMap::new(),
            const_params: HashSet::new(),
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
    locals: LocalScopes,
    cache: HashMap<(Symbol, bool), Option<Reference>>,
    const_params: HashSet<Symbol>,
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
                let kind = if item
                    .attributes
                    .iter()
                    .any(|attribute| self.db.symbol_name(attribute.name) == "supermacro")
                {
                    SemanticTokenKind::Macro
                } else {
                    SemanticTokenKind::Function
                };
                self.insert(function.name_span, kind, modifiers);
                let scope = self.generics(ast, &function.generics, inherited);
                self.params(ast, &function.params, &scope);
                if let Some(ret) = function.ret {
                    self.ty(ast, ret, &scope);
                }
                self.where_clause(ast, &function.where_clause, &scope);
                if let Some(body) = function.body {
                    self.body(ast, body, &scope);
                }
            }
            ItemKind::Const(constant) => {
                self.insert(
                    constant.name_span,
                    SemanticTokenKind::Variable,
                    self.declared(true, deprecated) | TokenModifiers::READONLY,
                );
                self.ty(ast, constant.ty, inherited);
                self.expr(ast, constant.init, inherited);
            }
            ItemKind::AssocConst(constant) => {
                self.insert(
                    constant.name_span,
                    SemanticTokenKind::Variable,
                    self.declared(true, deprecated) | TokenModifiers::READONLY,
                );
                self.ty(ast, constant.ty, inherited);
                if let Some(value) = constant.value {
                    self.expr(ast, value, inherited);
                }
            }
            ItemKind::Static(stat) => {
                let mut modifiers = self.declared(true, deprecated) | TokenModifiers::STATIC;
                if !stat.mutable {
                    modifiers |= TokenModifiers::READONLY;
                }
                self.insert(stat.name_span, SemanticTokenKind::Variable, modifiers);
                self.ty(ast, stat.ty, inherited);
                self.expr(ast, stat.init, inherited);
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
                for member in &implementation.assoc_consts {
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
                for associated in &trait_decl.assoc_consts {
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
                if let Some(body) = method.body {
                    self.body(ast, body, &scope);
                }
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

    /// Walks one body and classifies every name it uses.
    fn body(&mut self, ast: &Ast, block: BlockId, scope: &HashSet<Symbol>) {
        self.block(ast, block, scope);
    }

    /// Walks a block's statements and tail expression.
    fn block(&mut self, ast: &Ast, id: BlockId, scope: &HashSet<Symbol>) {
        let block = ast.block(id);
        for statement in &block.statements {
            self.stmt(ast, *statement, scope);
        }
        if let Some(tail) = block.tail {
            self.expr(ast, tail, scope);
        }
    }

    /// Walks one statement.
    fn stmt(&mut self, ast: &Ast, id: seal_ast::StmtId, scope: &HashSet<Symbol>) {
        let statement = ast.stmt(id);
        match &statement.kind {
            StmtKind::Let(binding) => {
                if let Some(ty) = binding.ty {
                    self.ty(ast, ty, scope);
                }
                if let Some(init) = binding.init {
                    self.expr(ast, init, scope);
                }
                if let Some(else_block) = binding.else_block {
                    self.block(ast, else_block, scope);
                }
                self.pattern(ast, binding.pattern, scope);
            }
            StmtKind::Const(constant) => {
                self.ty(ast, constant.ty, scope);
                self.expr(ast, constant.init, scope);
            }
            StmtKind::Static(stat) => {
                self.ty(ast, stat.ty, scope);
                self.expr(ast, stat.init, scope);
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(ast, *value, scope);
                }
            }
            StmtKind::While { condition, body } => {
                self.expr(ast, *condition, scope);
                self.block(ast, *body, scope);
            }
            StmtKind::WhileLet {
                pattern,
                scrutinee,
                body,
            } => {
                self.expr(ast, *scrutinee, scope);
                self.pattern(ast, *pattern, scope);
                self.block(ast, *body, scope);
            }
            StmtKind::For {
                pattern,
                source,
                body,
            } => {
                match source {
                    ForSource::Range { start, end, .. } => {
                        self.expr(ast, *start, scope);
                        self.expr(ast, *end, scope);
                    }
                    ForSource::Expr(source) => self.expr(ast, *source, scope),
                }
                self.pattern(ast, *pattern, scope);
                self.block(ast, *body, scope);
            }
            StmtKind::Expr(expression) => self.expr(ast, *expression, scope),
            StmtKind::Break | StmtKind::Continue | StmtKind::Error => {}
        }
    }

    /// Walks one expression and records the names it denotes.
    fn expr(&mut self, ast: &Ast, id: ExprId, scope: &HashSet<Symbol>) {
        let expression = ast.expr(id);
        match &expression.kind {
            ExprKind::Lit(_) | ExprKind::Error => {}
            ExprKind::Path {
                name,
                name_span,
                ctx,
                args,
            } => self.path(ast, *name, *name_span, *ctx, args.as_ref(), scope),
            ExprKind::PathQualified {
                type_name,
                type_span,
                type_args,
                name,
                name_span,
                ctx,
            } => {
                let segments = [PathSegment {
                    name: *name,
                    name_span: *name_span,
                    ctx: *ctx,
                    args: None,
                }];
                self.qualified(
                    ast,
                    QualifiedPath {
                        root: *type_name,
                        root_span: *type_span,
                        root_args: type_args.as_ref(),
                        segments: &segments,
                        final_role: FinalRole::Associated { called: false },
                    },
                    scope,
                );
            }
            // `<Type as Trait>::NAME` names the trait as its root and the member
            // as its last segment, so the same walker records both.
            ExprKind::QualifiedPath {
                self_ty,
                trait_path,
                name,
                name_span,
                name_ctx,
                ..
            } => {
                let segments = [PathSegment {
                    name: *name,
                    name_span: *name_span,
                    ctx: *name_ctx,
                    args: None,
                }];
                self.qualified(
                    ast,
                    QualifiedPath {
                        root: trait_path.name,
                        root_span: trait_path.name_span,
                        root_args: trait_path.args.as_ref(),
                        segments: &segments,
                        final_role: FinalRole::Associated { called: false },
                    },
                    scope,
                );
                self.ty(ast, *self_ty, scope);
            }
            ExprKind::PathMulti {
                root,
                root_span,
                args,
                segments,
            } => self.qualified(
                ast,
                QualifiedPath {
                    root: *root,
                    root_span: *root_span,
                    root_args: args.as_ref(),
                    segments,
                    final_role: FinalRole::Associated { called: false },
                },
                scope,
            ),
            ExprKind::Borrow { operand, .. } | ExprKind::Deref { operand } => {
                self.expr(ast, *operand, scope);
            }
            ExprKind::Field {
                base, name_span, ..
            } => {
                self.expr(ast, *base, scope);
                self.insert(
                    *name_span,
                    SemanticTokenKind::Property,
                    TokenModifiers::NONE,
                );
            }
            ExprKind::TupleField { base, .. } => self.expr(ast, *base, scope),
            ExprKind::Tuple { elements } | ExprKind::Array { elements } => {
                for element in elements {
                    self.expr(ast, *element, scope);
                }
            }
            ExprKind::Struct {
                name,
                name_span,
                type_args,
                fields,
                ..
            } => {
                self.type_name(*name, *name_span, scope);
                if let Some(args) = type_args {
                    self.generic_args(ast, args, scope);
                }
                self.field_inits(ast, fields, scope);
            }
            ExprKind::StructMulti {
                root,
                root_span,
                args,
                segments,
                fields,
            } => {
                self.qualified(
                    ast,
                    QualifiedPath {
                        root: *root,
                        root_span: *root_span,
                        root_args: args.as_ref(),
                        segments,
                        final_role: FinalRole::Type,
                    },
                    scope,
                );
                self.field_inits(ast, fields, scope);
            }
            ExprKind::Variant {
                type_name,
                type_span,
                type_args,
                name_span,
                fields,
                ..
            } => {
                self.type_name(*type_name, *type_span, scope);
                if let Some(args) = type_args {
                    self.generic_args(ast, args, scope);
                }
                let reference = self.resolve(*type_name, true);
                let modifiers = self.reference_modifiers(reference);
                self.insert(*name_span, SemanticTokenKind::EnumMember, modifiers);
                self.field_inits(ast, fields, scope);
            }
            ExprKind::ArrayRepeat { value, length, .. } => {
                self.expr(ast, *value, scope);
                self.expr(ast, *length, scope);
            }
            ExprKind::Index { base, index } => {
                self.expr(ast, *base, scope);
                self.expr(ast, *index, scope);
            }
            ExprKind::Slice { base, start, end } => {
                self.expr(ast, *base, scope);
                if let Some(start) = start {
                    self.expr(ast, *start, scope);
                }
                if let Some(end) = end {
                    self.expr(ast, *end, scope);
                }
            }
            ExprKind::Unary { operand, .. } => self.expr(ast, *operand, scope),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(ast, *lhs, scope);
                self.expr(ast, *rhs, scope);
            }
            ExprKind::Cast { operand, ty, .. } => {
                self.expr(ast, *operand, scope);
                self.ty(ast, *ty, scope);
            }
            ExprKind::Try { operand, .. } => self.expr(ast, *operand, scope),
            ExprKind::Assign { target, value, .. } => {
                self.expr(ast, *target, scope);
                self.expr(ast, *value, scope);
            }
            ExprKind::Update { operand, .. } => self.expr(ast, *operand, scope),
            ExprKind::Call { callee, args } => {
                let callee_kind = ast.expr(*callee).kind.clone();
                match &callee_kind {
                    ExprKind::PathQualified {
                        type_name,
                        type_span,
                        type_args,
                        name,
                        name_span,
                        ctx,
                    } => {
                        let segments = [PathSegment {
                            name: *name,
                            name_span: *name_span,
                            ctx: *ctx,
                            args: None,
                        }];
                        self.qualified(
                            ast,
                            QualifiedPath {
                                root: *type_name,
                                root_span: *type_span,
                                root_args: type_args.as_ref(),
                                segments: &segments,
                                final_role: FinalRole::Associated { called: true },
                            },
                            scope,
                        );
                    }
                    ExprKind::PathMulti {
                        root,
                        root_span,
                        args,
                        segments,
                    } => self.qualified(
                        ast,
                        QualifiedPath {
                            root: *root,
                            root_span: *root_span,
                            root_args: args.as_ref(),
                            segments,
                            final_role: FinalRole::Associated { called: true },
                        },
                        scope,
                    ),
                    _ => self.expr(ast, *callee, scope),
                }
                for argument in args {
                    self.expr(ast, *argument, scope);
                }
            }
            ExprKind::MethodCall {
                receiver,
                name_span,
                generic_args,
                args,
                ..
            } => {
                self.expr(ast, *receiver, scope);
                self.insert(*name_span, SemanticTokenKind::Method, TokenModifiers::NONE);
                if let Some(args) = generic_args {
                    self.generic_args(ast, args, scope);
                }
                for argument in args {
                    self.expr(ast, *argument, scope);
                }
            }
            ExprKind::Paren(inner) => self.expr(ast, *inner, scope),
            ExprKind::Closure {
                params, ret, body, ..
            } => {
                for parameter in params {
                    self.pattern(ast, parameter.pattern, scope);
                    if let Some(ty) = parameter.ty {
                        self.ty(ast, ty, scope);
                    }
                }
                if let Some(ret) = ret {
                    self.ty(ast, *ret, scope);
                }
                self.expr(ast, *body, scope);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(ast, *scrutinee, scope);
                for arm in arms {
                    self.pattern(ast, arm.pattern, scope);
                    if let Some(guard) = arm.guard {
                        self.expr(ast, guard, scope);
                    }
                    self.expr(ast, arm.body, scope);
                }
            }
            ExprKind::Block(block) | ExprKind::Unsafe(block) => self.block(ast, *block, scope),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.expr(ast, *condition, scope);
                self.block(ast, *then_branch, scope);
                if let Some(else_branch) = else_branch {
                    self.block(ast, *else_branch, scope);
                }
            }
            ExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.expr(ast, *scrutinee, scope);
                self.pattern(ast, *pattern, scope);
                self.block(ast, *then_branch, scope);
                if let Some(else_branch) = else_branch {
                    self.block(ast, *else_branch, scope);
                }
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(ast, *value, scope);
                }
            }
            ExprKind::Break | ExprKind::Continue => {}
            ExprKind::MacroCall(call) => self.macro_path(call),
        }
    }

    /// Records a use of a `Path` expression.
    fn path(
        &mut self,
        ast: &Ast,
        name: Symbol,
        span: seal_span::Span,
        ctx: seal_symbol::SyntaxContextId,
        args: Option<&GenericArgs>,
        scope: &HashSet<Symbol>,
    ) {
        if ctx.is_root() && self.locals.usage(span.lo().to_u32()).is_none() {
            if scope.contains(&name) {
                let (kind, modifiers) = if self.const_params.contains(&name) {
                    (SemanticTokenKind::ConstParameter, TokenModifiers::READONLY)
                } else {
                    (SemanticTokenKind::TypeParameter, TokenModifiers::NONE)
                };
                self.insert(span, kind, modifiers);
            } else if let Some(reference) = self.resolve(name, false) {
                let kind = match reference {
                    Reference::Module { .. } => SemanticTokenKind::Namespace,
                    Reference::Variant { .. } => SemanticTokenKind::EnumMember,
                    Reference::Item { kind, .. } => token_kind(kind),
                };
                let modifiers = self.library_modifier(reference);
                self.insert(span, kind, modifiers);
            }
        }
        if let Some(args) = args {
            self.generic_args(ast, args, scope);
        }
    }

    /// Records a qualified path whose root is a type or a module.
    fn qualified(&mut self, ast: &Ast, path: QualifiedPath<'_>, scope: &HashSet<Symbol>) {
        let reference = if scope.contains(&path.root) {
            None
        } else {
            self.resolve(path.root, true)
        };
        let root_kind = if scope.contains(&path.root) {
            SemanticTokenKind::TypeParameter
        } else {
            match reference {
                Some(Reference::Module { .. }) => SemanticTokenKind::Namespace,
                Some(Reference::Variant { .. }) => SemanticTokenKind::EnumMember,
                Some(Reference::Item { .. }) | None => SemanticTokenKind::Type,
            }
        };
        let root_modifiers = self.reference_modifiers(reference);
        self.insert(path.root_span, root_kind, root_modifiers);
        if let Some(args) = path.root_args {
            self.generic_args(ast, args, scope);
        }
        let (last_kind, last_modifiers) = match path.final_role {
            FinalRole::Type => (SemanticTokenKind::Type, root_modifiers),
            FinalRole::Associated { called } => self.associated(reference, called),
        };
        let last = path.segments.len().saturating_sub(1);
        for (index, segment) in path.segments.iter().enumerate() {
            let (kind, modifiers) = if index == last {
                (last_kind, last_modifiers)
            } else {
                (SemanticTokenKind::Namespace, TokenModifiers::NONE)
            };
            self.insert(segment.name_span, kind, modifiers);
            if let Some(args) = &segment.args {
                self.generic_args(ast, args, scope);
            }
        }
    }

    /// Returns the kind and modifiers of an associated name after `root::`.
    fn associated(
        &self,
        reference: Option<Reference>,
        called: bool,
    ) -> (SemanticTokenKind, TokenModifiers) {
        match reference {
            Some(
                reference @ Reference::Item {
                    kind: DefKind::Enum,
                    ..
                },
            ) => (
                SemanticTokenKind::EnumMember,
                self.library_modifier(reference),
            ),
            Some(reference @ Reference::Item { .. }) => (
                if called {
                    SemanticTokenKind::Method
                } else {
                    SemanticTokenKind::Property
                },
                self.library_modifier(reference),
            ),
            Some(reference @ Reference::Module { .. }) => (
                if called {
                    SemanticTokenKind::Function
                } else {
                    SemanticTokenKind::Variable
                },
                self.library_modifier(reference),
            ),
            Some(reference @ Reference::Variant { .. }) => (
                SemanticTokenKind::EnumMember,
                self.library_modifier(reference),
            ),
            None => (
                if called {
                    SemanticTokenKind::Function
                } else {
                    SemanticTokenKind::Variable
                },
                TokenModifiers::NONE,
            ),
        }
    }

    /// Returns the modifiers a reference to the target carries.
    fn reference_modifiers(&self, reference: Option<Reference>) -> TokenModifiers {
        reference.map_or(TokenModifiers::NONE, |reference| {
            self.library_modifier(reference)
        })
    }

    /// Records the field names of a struct literal and their values.
    fn field_inits(&mut self, ast: &Ast, fields: &[seal_ast::FieldInit], scope: &HashSet<Symbol>) {
        for field in fields {
            self.expr(ast, field.value, scope);
            self.insert(
                field.name_span,
                SemanticTokenKind::Property,
                TokenModifiers::NONE,
            );
        }
    }

    /// Records the names of one pattern.
    fn pattern(&mut self, ast: &Ast, id: PatternId, scope: &HashSet<Symbol>) {
        let pattern = ast.pattern(id);
        match &pattern.kind {
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::MacroCall(_)
            | PatternKind::Error => {}
            PatternKind::Binding {
                pattern: subpattern,
                ..
            } => {
                if let Some(subpattern) = subpattern {
                    self.pattern(ast, *subpattern, scope);
                }
            }
            PatternKind::Reference { pattern, .. } => {
                self.pattern(ast, *pattern, scope);
            }
            PatternKind::Path {
                name,
                name_span,
                fields,
                ..
            } => {
                if self.locals.definition(name_span.lo().to_u32()).is_none() {
                    if let Some(reference) = self.resolve(*name, false) {
                        if matches!(reference, Reference::Variant { .. }) {
                            self.insert(
                                *name_span,
                                SemanticTokenKind::EnumMember,
                                self.library_modifier(reference),
                            );
                        }
                    }
                }
                self.pattern_fields(ast, fields, scope);
            }
            PatternKind::Variant {
                type_name,
                type_span,
                name_span,
                fields,
                ..
            } => {
                self.type_name(*type_name, *type_span, scope);
                let reference = self.resolve(*type_name, true);
                let modifiers = self.reference_modifiers(reference);
                self.insert(*name_span, SemanticTokenKind::EnumMember, modifiers);
                self.pattern_fields(ast, fields, scope);
            }
            PatternKind::Struct {
                name,
                name_span,
                fields,
                ..
            } => {
                self.type_name(*name, *name_span, scope);
                for field in fields {
                    if self
                        .locals
                        .definition(field.name_span.lo().to_u32())
                        .is_none()
                    {
                        self.insert(
                            field.name_span,
                            SemanticTokenKind::Property,
                            TokenModifiers::NONE,
                        );
                    }
                    self.pattern(ast, field.pattern, scope);
                }
            }
            PatternKind::Tuple(fields) => {
                for field in fields {
                    self.pattern(ast, *field, scope);
                }
            }
            PatternKind::Array { prefix, suffix, .. } => {
                for field in prefix.iter().chain(suffix) {
                    self.pattern(ast, *field, scope);
                }
            }
            PatternKind::Or(alternatives) => {
                for alternative in alternatives {
                    self.pattern(ast, *alternative, scope);
                }
            }
        }
    }

    /// Records the names of a variant pattern's field list.
    fn pattern_fields(
        &mut self,
        ast: &Ast,
        fields: &VariantPatternFields,
        scope: &HashSet<Symbol>,
    ) {
        match fields {
            VariantPatternFields::Unit => {}
            VariantPatternFields::Positional(fields) => {
                for field in fields {
                    self.pattern(ast, *field, scope);
                }
            }
            VariantPatternFields::Named { fields, .. } => {
                for field in fields {
                    self.insert(
                        field.name_span,
                        SemanticTokenKind::Property,
                        TokenModifiers::NONE,
                    );
                    self.pattern(ast, field.pattern, scope);
                }
            }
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
            let (kind, modifiers) = match &parameter.kind {
                seal_ast::GenericParamKind::Type { .. } => {
                    (SemanticTokenKind::TypeParameter, TokenModifiers::DEFINITION)
                }
                seal_ast::GenericParamKind::Const { .. } => {
                    self.const_params.insert(parameter.name);
                    (
                        SemanticTokenKind::ConstParameter,
                        TokenModifiers::DEFINITION | TokenModifiers::READONLY,
                    )
                }
            };
            self.insert(parameter.name_span, kind, modifiers);
        }
        let range = resolve::span_range(generics.span);
        if !range.is_empty() {
            self.roles.generic_spans.push(range);
        }
        for id in &generics.params {
            let parameter = ast.generic_param(*id);
            match &parameter.kind {
                seal_ast::GenericParamKind::Type { bounds, default } => {
                    for bound in bounds {
                        self.bound(ast, *bound, &scope);
                    }
                    if let Some(default) = default {
                        self.ty(ast, *default, &scope);
                    }
                }
                seal_ast::GenericParamKind::Const { ty, default } => {
                    self.ty(ast, *ty, &scope);
                    if let Some(default) = default {
                        self.expr(ast, *default, &scope);
                    }
                }
            }
        }
        scope
    }

    /// Records the parameters of a function or method.
    fn params(&mut self, ast: &Ast, params: &[seal_ast::ParamId], scope: &HashSet<Symbol>) {
        for id in params {
            let parameter = ast.param(*id);
            if let Some(binding) = ast.param_binding(*id) {
                let mutable = matches!(
                    ast.pattern(parameter.pattern).kind,
                    seal_ast::PatternKind::Binding { mutable: true, .. }
                );
                let modifiers = TokenModifiers::DEFINITION
                    | if mutable {
                        TokenModifiers::NONE
                    } else {
                        TokenModifiers::READONLY
                    };
                self.insert(binding.name_span, SemanticTokenKind::Parameter, modifiers);
                if !resolve::is_synthetic_self_param(ast, parameter) {
                    self.ty(ast, parameter.ty, scope);
                }
            } else {
                self.pattern(ast, parameter.pattern, scope);
                self.ty(ast, parameter.ty, scope);
            }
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
            seal_ast::TypeKind::Array {
                element, length, ..
            } => {
                self.ty(ast, *element, scope);
                self.expr(ast, *length, scope);
            }
            seal_ast::TypeKind::Slice { element } => self.ty(ast, *element, scope),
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
            match argument {
                seal_ast::GenericArg::Type(ty) => self.ty(ast, *ty, scope),
                seal_ast::GenericArg::Const(expr) => self.expr(ast, *expr, scope),
            }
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

/// What a qualified path's last segment denotes.
#[derive(Clone, Copy)]
enum FinalRole {
    /// A type, as in a struct literal written through a module path.
    Type,
    /// An associated name, with whether the source calls it.
    Associated {
        /// Whether a call follows the path.
        called: bool,
    },
}

/// The parts of a qualified path, borrowed from the tree.
struct QualifiedPath<'a> {
    /// The first segment, a type or a module.
    root: Symbol,
    /// The span of the first segment.
    root_span: seal_span::Span,
    /// Explicit arguments on the first segment.
    root_args: Option<&'a GenericArgs>,
    /// Every following segment.
    segments: &'a [PathSegment],
    /// What the last segment denotes.
    final_role: FinalRole,
}

/// Maps a definition kind to the token type a reference to it receives.
fn token_kind(kind: DefKind) -> SemanticTokenKind {
    match kind {
        DefKind::Function | DefKind::ExternFunction | DefKind::HostFunction | DefKind::Closure => {
            SemanticTokenKind::Function
        }
        DefKind::TraitMethod => SemanticTokenKind::Method,
        DefKind::Const
        | DefKind::AssocConst
        | DefKind::ConstExpr
        | DefKind::Static
        | DefKind::ExternStatic => SemanticTokenKind::Variable,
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
