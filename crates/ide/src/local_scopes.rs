//! Lexical scopes for body names.
//!
//! The header phase binds declarations and imports, not locals. Semantic tokens
//! still need to color a parameter, a `let` binding, a loop pattern, a match
//! binding, and a closure parameter, and they need to know which binding a use
//! refers to when names shadow each other.
//!
//! This module answers that syntactically: it walks function bodies, closures,
//! blocks, loops, and match arms in source order, keeps a stack of scopes, and
//! records the role of every binding definition and every use that resolves to
//! one. No types are involved; a name that is not bound in the visible scopes
//! is left to the header resolver and ultimately to the editor's grammar.
//!
//! The walk follows the language's scoping rules:
//!
//! - a function's parameters are visible in its body;
//! - a `let` name is visible after its initializer, never inside it;
//! - a block-scoped `const` or `static` is visible after its initializer;
//! - a `for`, `while let`, `if let`, or match-arm pattern introduces names that
//!   live only in the construct's body (and, for a match arm, in its guard);
//! - a closure sees its parameters and everything visible where it is written;
//! - a binding in a nested block is invisible after the block ends;
//! - the nearest binding that is already visible wins, so shadowing needs no
//!   separate pass.
//!
//! Names written through macro expansion (`ctx != ROOT`) are ignored: their
//! hygiene context, not their spelling, decides what they mean, and the header
//! phase does not resolve them either.

use std::collections::HashMap;

use seal_ast::{
    Ast, BlockId, ExprId, ExprKind, ForSource, ItemKind, PatternId, PatternKind, StmtKind,
    VariantPatternFields,
};
use seal_ide_db::{Namespace, RootDatabase};
use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};
use seal_vfs::FileId;

use crate::resolve::{self, Reference};
use crate::tokens::{SemanticTokenKind, TokenModifiers};

/// The role of one local binding or use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LocalRole {
    /// What the name denotes.
    pub(crate) kind: SemanticTokenKind,
    /// The modifiers attached to it.
    pub(crate) modifiers: TokenModifiers,
}

/// The local bindings and uses of one file, keyed by the start of the name.
#[derive(Default)]
pub(crate) struct LocalScopes {
    definitions: HashMap<u32, LocalRole>,
    uses: HashMap<u32, LocalRole>,
}

impl LocalScopes {
    /// Collects the bindings and uses of every body in `ast`.
    pub(crate) fn collect(db: &RootDatabase, file: FileId, ast: &Ast) -> Self {
        let mut builder = Builder {
            db,
            file,
            ast,
            scopes: Vec::new(),
            definitions: HashMap::new(),
            uses: HashMap::new(),
        };
        for id in ast.program().items() {
            builder.item(*id);
        }
        Self {
            definitions: builder.definitions,
            uses: builder.uses,
        }
    }

    /// Returns the role of the binding declared at `start`.
    pub(crate) fn definition(&self, start: u32) -> Option<LocalRole> {
        self.definitions.get(&start).copied()
    }

    /// Returns the role of the use at `start`, when it resolves to a binding.
    pub(crate) fn usage(&self, start: u32) -> Option<LocalRole> {
        self.uses.get(&start).copied()
    }

    /// Iterates over every recorded definition.
    pub(crate) fn definitions(&self) -> impl Iterator<Item = (u32, LocalRole)> + '_ {
        self.definitions.iter().map(|(start, role)| (*start, *role))
    }

    /// Iterates over every recorded use.
    pub(crate) fn uses(&self) -> impl Iterator<Item = (u32, LocalRole)> + '_ {
        self.uses.iter().map(|(start, role)| (*start, *role))
    }
}

/// Returns the `readonly` modifier of a binding with the given mutability.
fn immutability(mutable: bool) -> TokenModifiers {
    if mutable {
        TokenModifiers::NONE
    } else {
        TokenModifiers::READONLY
    }
}

/// One name visible in the current scope chain.
struct Binding {
    name: Symbol,
    kind: SemanticTokenKind,
    readonly: bool,
    /// Whether a use also carries the `static` modifier.
    is_static: bool,
}

/// Builds [`LocalScopes`] by walking the tree in source order.
struct Builder<'a> {
    db: &'a RootDatabase,
    file: FileId,
    ast: &'a Ast,
    scopes: Vec<Vec<Binding>>,
    definitions: HashMap<u32, LocalRole>,
    uses: HashMap<u32, LocalRole>,
}

impl Builder<'_> {
    fn push_scope(&mut self) {
        self.scopes.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    /// Adds a binding to the current scope and records its definition.
    ///
    /// `definition` is `false` for function parameters, whose names the
    /// declaration pass already classifies, and `true` for names introduced by
    /// a body statement or pattern.
    fn bind(
        &mut self,
        name: Symbol,
        span: Span,
        ctx: SyntaxContextId,
        kind: SemanticTokenKind,
        modifiers: TokenModifiers,
        definition: bool,
    ) {
        if !ctx.is_root() {
            return;
        }
        self.scopes
            .last_mut()
            .expect("every name is bound inside a scope")
            .push(Binding {
                name,
                kind,
                readonly: modifiers.contains(TokenModifiers::READONLY),
                is_static: modifiers.contains(TokenModifiers::STATIC),
            });
        if definition {
            self.definitions.insert(
                span.lo().to_u32(),
                LocalRole {
                    kind,
                    modifiers: modifiers | TokenModifiers::DEFINITION,
                },
            );
        }
    }

    /// Records a use when the visible scopes bind the name.
    fn use_name(&mut self, name: Symbol, span: Span, ctx: SyntaxContextId) {
        if !ctx.is_root() {
            return;
        }
        let Some(binding) = self
            .scopes
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev())
            .find(|binding| binding.name == name)
        else {
            return;
        };
        let mut modifiers = TokenModifiers::NONE;
        if binding.readonly {
            modifiers |= TokenModifiers::READONLY;
        }
        if binding.is_static {
            modifiers |= TokenModifiers::STATIC;
        }
        self.uses.insert(
            span.lo().to_u32(),
            LocalRole {
                kind: binding.kind,
                modifiers,
            },
        );
    }

    /// Walks one item and the bodies it owns.
    fn item(&mut self, id: seal_ast::ItemId) {
        match &self.ast.item(id).kind {
            ItemKind::Func(function) => {
                self.push_scope();
                self.params(&function.params);
                self.block(function.body);
                self.pop_scope();
            }
            ItemKind::TraitMethod(method) => {
                if let Some(body) = method.body {
                    self.push_scope();
                    self.params(&method.params);
                    self.block(body);
                    self.pop_scope();
                }
            }
            ItemKind::Const(constant) => self.expr(constant.init),
            ItemKind::Static(stat) => self.expr(stat.init),
            ItemKind::Impl(implementation) => {
                for member in &implementation.functions {
                    self.item(*member);
                }
                for member in &implementation.assoc_types {
                    self.item(*member);
                }
            }
            ItemKind::Trait(trait_decl) => {
                for member in &trait_decl.methods {
                    self.item(*member);
                }
                for member in &trait_decl.assoc_types {
                    self.item(*member);
                }
            }
            ItemKind::ExternBlock(block) => {
                for member in &block.items {
                    self.item(*member);
                }
            }
            ItemKind::Module(_)
            | ItemKind::Use(_)
            | ItemKind::Struct(_)
            | ItemKind::Union(_)
            | ItemKind::OpaqueType(_)
            | ItemKind::TypeAlias(_)
            | ItemKind::Enum(_)
            | ItemKind::AssocTypeDecl(_)
            | ItemKind::ExternFunc(_)
            | ItemKind::ExternStatic(_)
            | ItemKind::Macro(_)
            | ItemKind::MacroCall(_)
            | ItemKind::Error => {}
        }
    }

    fn params(&mut self, params: &[seal_ast::ParamId]) {
        for id in params {
            let parameter = self.ast.param(*id);
            self.bind(
                parameter.name,
                parameter.name_span,
                parameter.name_ctx,
                SemanticTokenKind::Parameter,
                TokenModifiers::READONLY,
                false,
            );
        }
    }

    fn block(&mut self, id: BlockId) {
        self.push_scope();
        let block = self.ast.block(id);
        for statement in &block.statements {
            self.stmt(*statement);
        }
        if let Some(tail) = block.tail {
            self.expr(tail);
        }
        self.pop_scope();
    }

    fn stmt(&mut self, id: seal_ast::StmtId) {
        let statement = self.ast.stmt(id);
        match &statement.kind {
            StmtKind::Let(binding) => {
                if let Some(init) = binding.init {
                    self.expr(init);
                }
                self.bind(
                    binding.name,
                    binding.name_span,
                    binding.ctx,
                    SemanticTokenKind::Variable,
                    immutability(binding.mutable),
                    true,
                );
            }
            StmtKind::Const(constant) => {
                self.expr(constant.init);
                self.bind(
                    constant.name,
                    constant.name_span,
                    constant.name_ctx,
                    SemanticTokenKind::Variable,
                    TokenModifiers::READONLY,
                    true,
                );
            }
            StmtKind::Static(stat) => {
                self.expr(stat.init);
                self.bind(
                    stat.name,
                    stat.name_span,
                    stat.name_ctx,
                    SemanticTokenKind::Variable,
                    immutability(stat.mutable) | TokenModifiers::STATIC,
                    true,
                );
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(*value);
                }
            }
            StmtKind::While { condition, body } => {
                self.expr(*condition);
                self.block(*body);
            }
            StmtKind::WhileLet {
                pattern,
                scrutinee,
                body,
            } => {
                self.expr(*scrutinee);
                self.push_scope();
                self.pattern(*pattern);
                self.block(*body);
                self.pop_scope();
            }
            StmtKind::For {
                pattern,
                source,
                body,
            } => {
                match source {
                    ForSource::Range { start, end, .. } => {
                        self.expr(*start);
                        self.expr(*end);
                    }
                    ForSource::Expr(source) => self.expr(*source),
                }
                self.push_scope();
                self.pattern(*pattern);
                self.block(*body);
                self.pop_scope();
            }
            StmtKind::Expr(expression) => self.expr(*expression),
            StmtKind::Break | StmtKind::Continue | StmtKind::Error => {}
        }
    }

    fn expr(&mut self, id: ExprId) {
        let expression = self.ast.expr(id);
        match &expression.kind {
            ExprKind::Lit(_) | ExprKind::Error => {}
            ExprKind::Path {
                name,
                name_span,
                ctx,
                ..
            } => self.use_name(*name, *name_span, *ctx),
            ExprKind::PathQualified { .. }
            | ExprKind::PathMulti { .. }
            | ExprKind::StructMulti { .. } => {}
            ExprKind::Field { base, .. } => self.expr(*base),
            ExprKind::TupleField { base, .. } => self.expr(*base),
            ExprKind::Borrow { operand, .. } | ExprKind::Deref { operand } => self.expr(*operand),
            ExprKind::Tuple { elements } | ExprKind::Array { elements } => {
                for element in elements {
                    self.expr(*element);
                }
            }
            ExprKind::Struct { fields, .. } | ExprKind::Variant { fields, .. } => {
                for field in fields {
                    self.expr(field.value);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => self.expr(*value),
            ExprKind::Index { base, index } => {
                self.expr(*base);
                self.expr(*index);
            }
            ExprKind::Slice { base, start, end } => {
                self.expr(*base);
                if let Some(start) = start {
                    self.expr(*start);
                }
                if let Some(end) = end {
                    self.expr(*end);
                }
            }
            ExprKind::Unary { operand, .. } => self.expr(*operand),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(*lhs);
                self.expr(*rhs);
            }
            ExprKind::Cast { operand, .. } => self.expr(*operand),
            ExprKind::Try { operand, .. } => self.expr(*operand),
            ExprKind::Assign { target, value, .. } => {
                self.expr(*target);
                self.expr(*value);
            }
            ExprKind::Update { operand, .. } => self.expr(*operand),
            ExprKind::Call { callee, args } => {
                self.expr(*callee);
                for argument in args {
                    self.expr(*argument);
                }
            }
            ExprKind::MethodCall { receiver, args, .. } => {
                self.expr(*receiver);
                for argument in args {
                    self.expr(*argument);
                }
            }
            ExprKind::Paren(inner) => self.expr(*inner),
            ExprKind::Closure { params, body, .. } => {
                self.push_scope();
                for parameter in params {
                    self.bind(
                        parameter.name,
                        parameter.name_span,
                        parameter.name_ctx,
                        SemanticTokenKind::Parameter,
                        TokenModifiers::READONLY,
                        true,
                    );
                }
                self.expr(*body);
                self.pop_scope();
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(*scrutinee);
                for arm in arms {
                    self.push_scope();
                    self.pattern(arm.pattern);
                    if let Some(guard) = arm.guard {
                        self.expr(guard);
                    }
                    self.expr(arm.body);
                    self.pop_scope();
                }
            }
            ExprKind::Block(block) | ExprKind::Unsafe(block) => self.block(*block),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.expr(*condition);
                self.block(*then_branch);
                if let Some(else_branch) = else_branch {
                    self.block(*else_branch);
                }
            }
            ExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.expr(*scrutinee);
                self.push_scope();
                self.pattern(*pattern);
                self.block(*then_branch);
                self.pop_scope();
                if let Some(else_branch) = else_branch {
                    self.block(*else_branch);
                }
            }
            ExprKind::MacroCall(_) => {}
        }
    }

    fn pattern(&mut self, id: PatternId) {
        let pattern = self.ast.pattern(id);
        match &pattern.kind {
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::MacroCall(_)
            | PatternKind::Error => {}
            PatternKind::Binding {
                name,
                ctx,
                pattern: subpattern,
            } => {
                self.bind(
                    *name,
                    pattern.span,
                    *ctx,
                    SemanticTokenKind::Variable,
                    TokenModifiers::READONLY,
                    true,
                );
                if let Some(subpattern) = subpattern {
                    self.pattern(*subpattern);
                }
            }
            PatternKind::Path {
                name,
                name_span,
                ctx,
                fields,
            } => {
                if !self.is_variant(*name) {
                    self.bind(
                        *name,
                        *name_span,
                        *ctx,
                        SemanticTokenKind::Variable,
                        TokenModifiers::READONLY,
                        true,
                    );
                }
                self.pattern_fields(fields);
            }
            PatternKind::Variant { fields, .. } => self.pattern_fields(fields),
            PatternKind::Tuple(fields) => {
                for field in fields {
                    self.pattern(*field);
                }
            }
            PatternKind::Struct { fields, .. } => {
                for field in fields {
                    self.pattern(field.pattern);
                }
            }
            PatternKind::Array { prefix, suffix, .. } => {
                for pattern in prefix.iter().chain(suffix) {
                    self.pattern(*pattern);
                }
            }
            PatternKind::Or(alternatives) => {
                for alternative in alternatives {
                    self.pattern(*alternative);
                }
            }
        }
    }

    fn pattern_fields(&mut self, fields: &VariantPatternFields) {
        match fields {
            VariantPatternFields::Unit => {}
            VariantPatternFields::Positional(fields) => {
                for field in fields {
                    self.pattern(*field);
                }
            }
            VariantPatternFields::Named { fields, .. } => {
                for field in fields {
                    self.pattern(field.pattern);
                }
            }
        }
    }

    /// Returns whether a bare pattern path names an enum variant.
    ///
    /// The header resolver is the same one navigation uses. Only a variant keeps
    /// the name from binding: any other path in a pattern is a binding, and an
    /// unbound path is a binding too.
    fn is_variant(&self, name: Symbol) -> bool {
        matches!(
            resolve::resolve_reference(self.db, self.file, name, &[Namespace::Value]),
            Some(Reference::Variant { .. })
        )
    }
}
