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
    Ast, BlockId, ExprId, ExprKind, ForSource, ItemKind, PatternId, PatternKind, StmtKind, TypeId,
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

/// One binding visible at an offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VisibleBinding {
    /// The declared name.
    pub(crate) name: String,
    /// What the name denotes.
    pub(crate) kind: SemanticTokenKind,
    /// Whether the binding can be reassigned.
    pub(crate) mutable: bool,
    /// The nesting depth, where a larger value is a more local scope.
    pub(crate) depth: usize,
    /// The start of the binding's name.
    pub(crate) declaration_start: u32,
    /// The type written on the declaration, when there is one.
    pub(crate) declared_type: Option<String>,
}

/// One binding recorded for the visibility query.
struct CollectedBinding {
    name: Symbol,
    kind: SemanticTokenKind,
    mutable: bool,
    depth: usize,
    visible_from: u32,
    visible_to: u32,
    declaration_start: u32,
    declared_type: Option<TypeId>,
    /// The name span of a receiver shorthand's synthetic `Self` path.
    synthetic_self: Option<Span>,
}

/// The local bindings and uses of one file, keyed by the start of the name.
#[derive(Default)]
pub(crate) struct LocalScopes {
    definitions: HashMap<u32, LocalRole>,
    uses: HashMap<u32, LocalRole>,
    visible: Vec<CollectedBinding>,
}

impl LocalScopes {
    /// Accounts the heap storage retained by this view.
    pub(crate) fn heap_bytes(&self) -> usize {
        self.definitions.capacity()
            * (std::mem::size_of::<u32>() + std::mem::size_of::<LocalRole>())
            + self.uses.capacity() * (std::mem::size_of::<u32>() + std::mem::size_of::<LocalRole>())
            + self.visible.capacity() * std::mem::size_of::<CollectedBinding>()
            + std::mem::size_of::<Self>()
    }

    /// Collects the bindings and uses of every body in `ast`.
    pub(crate) fn collect(db: &RootDatabase, file: FileId, ast: &Ast) -> Self {
        let mut builder = Builder {
            db,
            file,
            ast,
            scopes: Vec::new(),
            definitions: HashMap::new(),
            uses: HashMap::new(),
            visible: Vec::new(),
        };
        for id in ast.program().items() {
            builder.item(*id);
        }
        Self {
            definitions: builder.definitions,
            uses: builder.uses,
            visible: builder.visible,
        }
    }

    /// Returns the bindings visible at `offset`, innermost and latest first.
    ///
    /// The result resolves names through the interner and renders declared
    /// types from `text`. A name shadowed by a more local binding appears only
    /// once, with the binding that wins.
    pub(crate) fn visible_at(
        &self,
        db: &RootDatabase,
        ast: &Ast,
        text: &str,
        offset: u32,
    ) -> Vec<VisibleBinding> {
        // At the end of the file the last parsed item is the container, so a
        // block whose span ends exactly at EOF still exposes its bindings.
        // A closed block ends before the final brace, so it is not affected.
        let at_eof = offset == text.len() as u32;
        let mut bindings: Vec<&CollectedBinding> = self
            .visible
            .iter()
            .filter(|binding| {
                binding.visible_from <= offset
                    && (offset < binding.visible_to || (at_eof && offset == binding.visible_to))
            })
            .collect();
        bindings.sort_by(|left, right| {
            right
                .depth
                .cmp(&left.depth)
                .then_with(|| right.declaration_start.cmp(&left.declaration_start))
        });
        let mut visible = Vec::with_capacity(bindings.len());
        let mut seen = std::collections::HashSet::new();
        for binding in bindings {
            let name = db.symbol_name(binding.name);
            if !seen.insert(name) {
                continue;
            }
            visible.push(VisibleBinding {
                name: name.to_owned(),
                kind: binding.kind,
                mutable: binding.mutable,
                depth: binding.depth,
                declaration_start: binding.declaration_start,
                declared_type: binding
                    .declared_type
                    .and_then(|id| type_text(ast, text, id, binding.synthetic_self)),
            });
        }
        visible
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
    /// The index in `Builder::visible`, for closing the binding's scope.
    visible: usize,
}

/// Builds [`LocalScopes`] by walking the tree in source order.
struct Builder<'a> {
    db: &'a RootDatabase,
    file: FileId,
    ast: &'a Ast,
    scopes: Vec<Vec<Binding>>,
    definitions: HashMap<u32, LocalRole>,
    uses: HashMap<u32, LocalRole>,
    visible: Vec<CollectedBinding>,
}

impl Builder<'_> {
    fn push_scope(&mut self) {
        self.scopes.push(Vec::new());
    }

    /// Pops the current scope and closes every binding in it at `end`.
    fn pop_scope(&mut self, end: u32) {
        let Some(scope) = self.scopes.pop() else {
            return;
        };
        for binding in scope {
            self.visible[binding.visible].visible_to = end;
        }
    }

    /// Adds a binding to the current scope and records its definition.
    ///
    /// `definition` is `false` for function parameters, whose names the
    /// declaration pass already classifies, and `true` for names introduced by
    /// a body statement or pattern.
    #[allow(clippy::too_many_arguments)]
    fn bind(
        &mut self,
        name: Symbol,
        span: Span,
        ctx: SyntaxContextId,
        kind: SemanticTokenKind,
        modifiers: TokenModifiers,
        definition: bool,
        visible_from: u32,
        declared_type: Option<TypeId>,
        synthetic_self: Option<Span>,
    ) {
        if !ctx.is_root() {
            return;
        }
        let visible = self.visible.len();
        self.visible.push(CollectedBinding {
            name,
            kind,
            mutable: !modifiers.contains(TokenModifiers::READONLY),
            depth: self.scopes.len(),
            visible_from,
            visible_to: u32::MAX,
            declaration_start: span.lo().to_u32(),
            declared_type,
            synthetic_self,
        });
        self.scopes
            .last_mut()
            .expect("every name is bound inside a scope")
            .push(Binding {
                name,
                kind,
                readonly: modifiers.contains(TokenModifiers::READONLY),
                is_static: modifiers.contains(TokenModifiers::STATIC),
                visible,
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
                let end = function.body.map_or_else(
                    || self.ast.item(id).span.hi().to_u32(),
                    |body| self.ast.block(body).span.hi().to_u32(),
                );
                if let Some(body) = function.body {
                    self.block(body);
                }
                self.pop_scope(end);
            }
            ItemKind::TraitMethod(method) => {
                if let Some(body) = method.body {
                    self.push_scope();
                    self.params(&method.params);
                    let end = self.ast.block(body).span.hi().to_u32();
                    self.block(body);
                    self.pop_scope(end);
                }
            }
            ItemKind::Const(constant) => self.expr(constant.init),
            ItemKind::Static(stat) => self.expr(stat.init),
            ItemKind::AssocConst(constant) => {
                if let Some(value) = constant.value {
                    self.expr(value);
                }
            }
            ItemKind::Impl(implementation) => {
                for member in &implementation.functions {
                    self.item(*member);
                }
                for member in &implementation.assoc_types {
                    self.item(*member);
                }
                for member in &implementation.assoc_consts {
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
                for member in &trait_decl.assoc_consts {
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
            if let Some(binding) = self.ast.param_binding(*id) {
                let synthetic_self = resolve::is_synthetic_self_param(self.ast, parameter)
                    .then_some(binding.name_span);
                let mutable = self.binding_mutable(parameter.pattern);
                self.bind(
                    binding.name,
                    binding.name_span,
                    binding.ctx,
                    SemanticTokenKind::Parameter,
                    immutability(mutable),
                    false,
                    binding.name_span.hi().to_u32(),
                    Some(parameter.ty),
                    synthetic_self,
                );
            } else {
                self.pattern_bindings(parameter.pattern, None, None);
            }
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
        let end = block.span.hi().to_u32();
        self.pop_scope(end);
    }

    fn stmt(&mut self, id: seal_ast::StmtId) {
        let statement = self.ast.stmt(id);
        match &statement.kind {
            StmtKind::Let(binding) => {
                if let Some(init) = binding.init {
                    self.expr(init);
                }
                if let Some(else_block) = binding.else_block {
                    self.block(else_block);
                }
                let pattern = self.ast.pattern(binding.pattern);
                let visible_from = match binding.else_block {
                    Some(else_block) => self.ast.block(else_block).span.hi().to_u32(),
                    None => binding.init.map_or_else(
                        || pattern.span.hi().to_u32(),
                        |init| self.ast.expr(init).span.hi().to_u32(),
                    ),
                };
                self.pattern_bindings(binding.pattern, Some(visible_from), binding.ty);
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
                    self.ast.expr(constant.init).span.hi().to_u32(),
                    Some(constant.ty),
                    None,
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
                    self.ast.expr(stat.init).span.hi().to_u32(),
                    Some(stat.ty),
                    None,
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
                let end = self.ast.block(*body).span.hi().to_u32();
                self.block(*body);
                self.pop_scope(end);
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
                let end = self.ast.block(*body).span.hi().to_u32();
                self.block(*body);
                self.pop_scope(end);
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
            | ExprKind::QualifiedPath { .. }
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
                    if let Some(binding) = self.ast.simple_binding(parameter.pattern) {
                        let mutable = self.binding_mutable(parameter.pattern);
                        self.bind(
                            binding.name,
                            binding.name_span,
                            binding.ctx,
                            SemanticTokenKind::Parameter,
                            immutability(mutable),
                            true,
                            binding.name_span.hi().to_u32(),
                            parameter.ty,
                            None,
                        );
                    } else {
                        self.pattern_bindings(parameter.pattern, None, None);
                    }
                }
                self.expr(*body);
                let end = expression.span.hi().to_u32();
                self.pop_scope(end);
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
                    let end = arm.span.hi().to_u32();
                    self.pop_scope(end);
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
                let end = self.ast.block(*then_branch).span.hi().to_u32();
                self.block(*then_branch);
                self.pop_scope(end);
                if let Some(else_branch) = else_branch {
                    self.block(*else_branch);
                }
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(*value);
                }
            }
            ExprKind::Break | ExprKind::Continue => {}
            ExprKind::MacroCall(_) => {}
        }
    }

    fn pattern(&mut self, id: PatternId) {
        self.pattern_bindings(id, None, None);
    }

    /// Records every binding a pattern introduces at the given visibility.
    ///
    /// A `let` statement fixes the visibility of every binding it introduces
    /// after the initializer and the `else` block. A top-level binding
    /// receives the statement's declared type; nested bindings receive none
    /// because their types are inferred by the semantic layer.
    fn pattern_bindings(
        &mut self,
        id: PatternId,
        visible_from: Option<u32>,
        top_declared: Option<TypeId>,
    ) {
        let pattern = self.ast.pattern(id);
        let from = visible_from.unwrap_or_else(|| pattern.span.hi().to_u32());
        match &pattern.kind {
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::MacroCall(_)
            | PatternKind::Error => {}
            PatternKind::Binding {
                name,
                name_span,
                ctx,
                mutable,
                pattern: subpattern,
                ..
            } => {
                self.bind(
                    *name,
                    *name_span,
                    *ctx,
                    SemanticTokenKind::Variable,
                    immutability(*mutable),
                    true,
                    from,
                    top_declared,
                    None,
                );
                if let Some(subpattern) = subpattern {
                    self.pattern_bindings(*subpattern, Some(from), None);
                }
            }
            PatternKind::Reference { pattern, .. } => {
                self.pattern_bindings(*pattern, Some(from), None);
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
                        from,
                        top_declared,
                        None,
                    );
                }
                self.pattern_fields(fields, from);
            }
            PatternKind::Variant { fields, .. } => self.pattern_fields(fields, from),
            PatternKind::Tuple(fields) => {
                for field in fields {
                    self.pattern_bindings(*field, Some(from), None);
                }
            }
            PatternKind::Struct { fields, .. } => {
                for field in fields {
                    self.pattern_bindings(field.pattern, Some(from), None);
                }
            }
            PatternKind::Array { prefix, suffix, .. } => {
                for field in prefix.iter().chain(suffix) {
                    self.pattern_bindings(*field, Some(from), None);
                }
            }
            PatternKind::Or(alternatives) => {
                for alternative in alternatives {
                    self.pattern_bindings(*alternative, Some(from), None);
                }
            }
        }
    }

    fn pattern_fields(&mut self, fields: &VariantPatternFields, visible_from: u32) {
        match fields {
            VariantPatternFields::Unit => {}
            VariantPatternFields::Positional(fields) => {
                for field in fields {
                    self.pattern_bindings(*field, Some(visible_from), None);
                }
            }
            VariantPatternFields::Named { fields, .. } => {
                for field in fields {
                    self.pattern_bindings(field.pattern, Some(visible_from), None);
                }
            }
        }
    }

    /// Returns whether a pattern binding was declared mutable.
    fn binding_mutable(&self, id: PatternId) -> bool {
        match &self.ast.pattern(id).kind {
            PatternKind::Binding { mutable, .. } => *mutable,
            _ => false,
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

/// Renders the declared type written at `id`.
fn type_text(ast: &Ast, text: &str, id: TypeId, synthetic_self: Option<Span>) -> Option<String> {
    let span = ast.ty(id).span;
    let rendered = text.get(span.lo().to_usize()..span.hi().to_usize())?.trim();
    if rendered.is_empty() {
        return None;
    }
    // A receiver shorthand desugars to a synthetic `Self` path whose span is
    // the `self` token. Render that path as `Self`, so `*mut self` resolves
    // like the explicit `self: *mut Self` form.
    if let Some(name_span) = synthetic_self {
        let type_start = span.lo().to_usize();
        let type_end = span.hi().to_usize();
        let name_start = name_span.lo().to_usize();
        let name_end = name_span.hi().to_usize();
        if type_start <= name_start
            && name_end <= type_end
            && let (Some(before), Some(after)) = (
                text.get(type_start..name_start),
                text.get(name_end..type_end),
            )
        {
            return Some(format!("{before}Self{after}").trim().to_owned());
        }
    }
    Some(rendered.to_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_ide_db::RootDatabase;
    use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};

    use super::LocalScopes;

    fn fixture(source: &str) -> (RootDatabase, FileId) {
        let mut db = RootDatabase::new();
        let path = VfsPath::parse("/ws/main.sl").expect("path");
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from(source),
            version: 1,
        });
        let change = Vfs::new().apply(&batch);
        let file = change.vfs.file_id(&path).expect("the path is registered");
        db.set_file_text(file, Arc::from(source));
        (db, file)
    }

    fn names(source: &str, offset: usize) -> Vec<String> {
        let (db, file) = fixture(source);
        let parse = db.parse(file).expect("parse");
        let scopes = LocalScopes::collect(&db, file, &parse.ast);
        scopes
            .visible_at(&db, &parse.ast, source, offset as u32)
            .into_iter()
            .map(|binding| binding.name)
            .collect()
    }

    #[test]
    fn the_latest_binding_wins_shadowing() {
        let source =
            "func main() {\n  let value: i32 = 1;\n  let value: bool = true;\n  value\n}\n";
        let offset = source.rfind("value").expect("the use");
        let (db, file) = fixture(source);
        let parse = db.parse(file).expect("parse");
        let scopes = LocalScopes::collect(&db, file, &parse.ast);
        let visible = scopes.visible_at(&db, &parse.ast, source, offset as u32);
        assert_eq!(
            visible
                .iter()
                .filter(|binding| binding.name == "value")
                .count(),
            1,
            "the inner binding hides the outer one: {visible:?}"
        );
        assert_eq!(
            visible
                .iter()
                .find(|binding| binding.name == "value")
                .and_then(|binding| binding.declared_type.as_deref()),
            Some("bool")
        );
    }

    #[test]
    fn a_block_binding_is_not_visible_after_the_block() {
        let source = "func main() {\n  {\n    let inner = 1;\n  }\n  \n}\n";
        let offset = source.rfind("  \n}").expect("the block end") + 2;
        assert!(!names(source, offset).iter().any(|name| name == "inner"));
    }

    #[test]
    fn a_binding_is_not_visible_in_its_initializer() {
        let source = "func main() {\n  let value = ;\n}\n";
        let offset = source.find(" = ;").expect("the initializer") + 3;
        assert!(!names(source, offset).iter().any(|name| name == "value"));
    }

    #[test]
    fn a_parameter_is_visible_with_its_declared_type() {
        let source = "func main(value: i32) {\n  \n}\n";
        let offset = source.rfind("  \n}").expect("the body end") + 2;
        let (db, file) = fixture(source);
        let parse = db.parse(file).expect("parse");
        let scopes = LocalScopes::collect(&db, file, &parse.ast);
        let visible = scopes.visible_at(&db, &parse.ast, source, offset as u32);
        let parameter = visible
            .iter()
            .find(|binding| binding.name == "value")
            .expect("the parameter is visible");
        assert_eq!(parameter.declared_type.as_deref(), Some("i32"));
    }

    #[test]
    fn a_receiver_shorthand_declares_its_self_type() {
        let source = "struct Person { age: u8 }\nimpl Person {\n  func birthday(*mut self) {\n    \n  }\n}\n";
        let offset = source.rfind("    \n").expect("the body") + 4;
        let (db, file) = fixture(source);
        let parse = db.parse(file).expect("parse");
        let scopes = LocalScopes::collect(&db, file, &parse.ast);
        let visible = scopes.visible_at(&db, &parse.ast, source, offset as u32);
        let receiver = visible
            .iter()
            .find(|binding| binding.name == "self")
            .expect("the receiver is visible");
        assert_eq!(receiver.declared_type.as_deref(), Some("*mut Self"));
    }
}
