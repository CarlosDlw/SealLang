//! Name references inside test-only items that are inactive in this build.
//!
//! `@test`, `@bench`, and `@cfg(test)` items are omitted from a production
//! build, so their bodies do not run name resolution and cannot mark the
//! imports they name. An import that only a test body uses is still a real
//! import of the file, however: `unused_import` must not warn about it.
//!
//! This pass walks the syntax of every inactive test or benchmark item and
//! records the names that resolve in the file's own import table. It does not
//! type check or resolve the inactive code: it only answers whether the name
//! appears as a path root (or as a type or variant name) in that code. A name
//! shadowed by a local binding is skipped, so a local variable with the same
//! spelling as an import does not hide a genuinely unused import.

use seal_ast::{
    Ast, BlockId, BoundKind, CfgExprId, CfgExprKind, ExprId, ExprKind, ForSource, GenericArg,
    GenericArgs, GenericParamKind, GenericParams, ItemId, ItemKind, MacroCall, PatternId,
    PatternKind, StmtKind, TokenTree, TraitPath, TypeId, TypeKind, VariantPatternFields,
    WhereClause,
};
use seal_hash::FxHashSet;
use seal_symbol::{Symbol, SyntaxContextId};

use crate::module::{ImportTable, ImportTarget, Namespace};

use super::Lowering;

impl Lowering<'_> {
    /// Adds to `used` every imported name that an inactive test or benchmark
    /// item of `unit` references.
    pub(super) fn mark_inactive_test_uses(
        &self,
        unit: usize,
        table: &ImportTable,
        used: &mut FxHashSet<Symbol>,
    ) {
        if table.is_empty() {
            return;
        }
        let ast: &Ast = &self.files[unit].ast;
        for item_id in ast.program().items() {
            let item_id = *item_id;
            if !self.is_inactive_test_item(unit, item_id) {
                continue;
            }
            let item = ast.item(item_id);
            let ItemKind::Func(function) = &item.kind else {
                continue;
            };
            let mut walker = UseWalker {
                ast,
                table,
                used,
                scopes: Vec::new(),
            };
            walker.function(function);
        }
    }

    /// Returns whether `item_id` exists only in a test or benchmark build and
    /// is absent from the build being lowered.
    fn is_inactive_test_item(&self, unit: usize, item_id: ItemId) -> bool {
        if self.item_visible(unit, item_id) {
            return false;
        }
        let ast = &self.files[unit].ast;
        let item = ast.item(item_id);
        if self.has_test_attribute(unit, item_id)
            || item.modifiers.is_bench
            || self.has_bench_attribute(unit, item_id)
        {
            return true;
        }
        ast.item_cfg(item_id)
            .is_some_and(|condition| cfg_mentions_test(ast, condition))
    }
}

/// Returns whether a configuration condition depends on `cfg(test)` or
/// `cfg(bench)`.
fn cfg_mentions_test(ast: &Ast, id: CfgExprId) -> bool {
    match &ast.cfg_expr(id).kind {
        CfgExprKind::Test | CfgExprKind::Bench => true,
        CfgExprKind::Feature(_)
        | CfgExprKind::Env(_)
        | CfgExprKind::Target(_)
        | CfgExprKind::DebugAssertions
        | CfgExprKind::Literal(_)
        | CfgExprKind::Error => false,
        CfgExprKind::Compare { lhs, rhs, .. } => {
            cfg_mentions_test(ast, *lhs) || cfg_mentions_test(ast, *rhs)
        }
        CfgExprKind::And { lhs, rhs } | CfgExprKind::Or { lhs, rhs } => {
            cfg_mentions_test(ast, *lhs) || cfg_mentions_test(ast, *rhs)
        }
        CfgExprKind::Not(operand) => cfg_mentions_test(ast, *operand),
    }
}

/// Walks the syntax of one inactive item and marks the file's imports it names.
struct UseWalker<'a> {
    ast: &'a Ast,
    table: &'a ImportTable,
    used: &'a mut FxHashSet<Symbol>,
    /// Lexical value-binding scopes, innermost last.
    scopes: Vec<FxHashSet<Symbol>>,
}

impl UseWalker<'_> {
    /// Walks a function signature and its body.
    fn function(&mut self, function: &seal_ast::FnDecl) {
        self.push_scope();
        self.generic_params(&function.generics);
        for param_id in &function.params {
            let param = self.ast.param(*param_id);
            self.ty(param.ty);
            let mut bindings = Vec::new();
            self.bind_pattern(param.pattern, &mut bindings);
            for binding in bindings {
                self.bind(binding, SyntaxContextId::ROOT);
            }
        }
        if let Some(ret) = function.ret {
            self.ty(ret);
        }
        self.where_clause(&function.where_clause);
        if let Some(body) = function.body {
            self.block(body);
        }
        self.pop_scope();
    }

    /// Records an import binding named `name` as used.
    fn mark_symbol(&mut self, name: Symbol, ctx: SyntaxContextId) {
        if ctx == SyntaxContextId::ROOT && self.table.get(name).is_some() {
            self.used.insert(name);
        }
    }

    /// Records an import binding named `name` as used unless a local value
    /// binding shadows it.
    fn mark_value(&mut self, name: Symbol, ctx: SyntaxContextId) {
        if self.is_local(name) {
            return;
        }
        self.mark_symbol(name, ctx);
    }

    /// Opens a lexical scope.
    fn push_scope(&mut self) {
        self.scopes.push(FxHashSet::default());
    }

    /// Closes the innermost lexical scope.
    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    /// Binds a value name in the innermost scope.
    fn bind(&mut self, name: Symbol, ctx: SyntaxContextId) {
        if ctx == SyntaxContextId::ROOT
            && let Some(scope) = self.scopes.last_mut()
        {
            scope.insert(name);
        }
    }

    /// Returns whether a local value binding named `name` is in scope.
    fn is_local(&self, name: Symbol) -> bool {
        self.scopes.iter().rev().any(|scope| scope.contains(&name))
    }

    /// Binds every name a pattern introduces and marks the imports it names.
    fn bind_pattern(&mut self, pattern: PatternId, out: &mut Vec<Symbol>) {
        let pattern = self.ast.pattern(pattern);
        match &pattern.kind {
            PatternKind::Wildcard | PatternKind::Literal(_) | PatternKind::Range { .. } => {}
            PatternKind::Binding {
                name, ctx, pattern, ..
            } => {
                if *ctx == SyntaxContextId::ROOT {
                    out.push(*name);
                }
                if let Some(inner) = pattern {
                    self.bind_pattern(*inner, out);
                }
            }
            PatternKind::Reference { pattern, .. } => self.bind_pattern(*pattern, out),
            PatternKind::Path {
                name, ctx, fields, ..
            } => {
                let imported = *ctx == SyntaxContextId::ROOT
                    && self.table.get(*name).is_some_and(|binding| {
                        !matches!(fields, VariantPatternFields::Unit)
                            || matches!(
                                binding.target,
                                ImportTarget::Variant { .. }
                                    | ImportTarget::Item {
                                        namespace: Namespace::Type,
                                        ..
                                    }
                            )
                    });
                if imported {
                    self.mark_symbol(*name, *ctx);
                } else if *ctx == SyntaxContextId::ROOT {
                    out.push(*name);
                }
                self.variant_fields(fields, out);
            }
            PatternKind::Variant {
                path,
                type_name,
                type_ctx,
                fields,
                ..
            } => {
                if path.is_empty() {
                    self.mark_symbol(*type_name, *type_ctx);
                } else if let Some(first) = path.first() {
                    self.mark_symbol(first.name, first.ctx);
                    for segment in path {
                        if let Some(args) = &segment.args {
                            self.generic_args(args);
                        }
                    }
                }
                self.variant_fields(fields, out);
            }
            PatternKind::Struct {
                name, ctx, fields, ..
            } => {
                self.mark_symbol(*name, *ctx);
                for field in fields {
                    self.bind_pattern(field.pattern, out);
                }
            }
            PatternKind::Tuple(patterns) | PatternKind::Or(patterns) => {
                for pattern in patterns {
                    self.bind_pattern(*pattern, out);
                }
            }
            PatternKind::Array { prefix, suffix, .. } => {
                for pattern in prefix.iter().chain(suffix) {
                    self.bind_pattern(*pattern, out);
                }
            }
            PatternKind::MacroCall(call) => self.macro_call(call),
            PatternKind::Error => {}
        }
    }

    /// Walks fields of a variant or struct pattern.
    fn variant_fields(&mut self, fields: &VariantPatternFields, out: &mut Vec<Symbol>) {
        match fields {
            VariantPatternFields::Unit => {}
            VariantPatternFields::Positional(patterns) => {
                for pattern in patterns {
                    self.bind_pattern(*pattern, out);
                }
            }
            VariantPatternFields::Named { fields, .. } => {
                for field in fields {
                    self.bind_pattern(field.pattern, out);
                }
            }
        }
    }

    /// Opens a scope for the bindings of a pattern and adds them to it.
    fn push_pattern_scope(&mut self, pattern: PatternId) {
        let mut bindings = Vec::new();
        self.bind_pattern(pattern, &mut bindings);
        self.push_scope();
        for binding in bindings {
            self.bind(binding, SyntaxContextId::ROOT);
        }
    }

    /// Walks a block, its statements, and its trailing expression.
    fn block(&mut self, id: BlockId) {
        self.push_scope();
        let block = self.ast.block(id);
        for statement in &block.statements {
            let statement = self.ast.stmt(*statement);
            match &statement.kind {
                StmtKind::Let(let_stmt) => {
                    if let Some(ty) = let_stmt.ty {
                        self.ty(ty);
                    }
                    if let Some(init) = let_stmt.init {
                        self.expr(init);
                    }
                    if let Some(else_block) = let_stmt.else_block {
                        self.block(else_block);
                    }
                    let mut bindings = Vec::new();
                    self.bind_pattern(let_stmt.pattern, &mut bindings);
                    for binding in bindings {
                        self.bind(binding, SyntaxContextId::ROOT);
                    }
                }
                StmtKind::Const(constant) => {
                    self.ty(constant.ty);
                    self.expr(constant.init);
                    self.bind(constant.name, constant.name_ctx);
                }
                StmtKind::Static(static_item) => {
                    self.ty(static_item.ty);
                    self.expr(static_item.init);
                    self.bind(static_item.name, static_item.name_ctx);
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
                    self.push_pattern_scope(*pattern);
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
                        ForSource::Expr(expr) => self.expr(*expr),
                    }
                    self.push_pattern_scope(*pattern);
                    self.block(*body);
                    self.pop_scope();
                }
                StmtKind::Break | StmtKind::Continue | StmtKind::Error => {}
                StmtKind::Expr(expr) => self.expr(*expr),
            }
        }
        if let Some(tail) = block.tail {
            self.expr(tail);
        }
        self.pop_scope();
    }

    /// Walks an expression.
    fn expr(&mut self, id: ExprId) {
        let expr = self.ast.expr(id);
        match &expr.kind {
            ExprKind::Lit(_) | ExprKind::Error => {}
            ExprKind::Path {
                name, ctx, args, ..
            } => {
                self.mark_value(*name, *ctx);
                if let Some(args) = args {
                    self.generic_args(args);
                }
            }
            ExprKind::PathQualified {
                type_name,
                type_args,
                ctx,
                ..
            } => {
                self.mark_symbol(*type_name, *ctx);
                if let Some(args) = type_args {
                    self.generic_args(args);
                }
            }
            ExprKind::QualifiedPath {
                self_ty,
                trait_path,
                args,
                ..
            } => {
                self.ty(*self_ty);
                self.trait_path(trait_path);
                if let Some(args) = args {
                    self.generic_args(args);
                }
            }
            ExprKind::PathMulti {
                root,
                args,
                segments,
                ..
            } => {
                self.mark_symbol(*root, SyntaxContextId::ROOT);
                if let Some(args) = args {
                    self.generic_args(args);
                }
                for segment in segments {
                    if let Some(args) = &segment.args {
                        self.generic_args(args);
                    }
                }
            }
            ExprKind::Borrow { operand, .. }
            | ExprKind::Deref { operand }
            | ExprKind::Field { base: operand, .. }
            | ExprKind::TupleField { base: operand, .. }
            | ExprKind::Unary { operand, .. }
            | ExprKind::Try { operand, .. }
            | ExprKind::Update { operand, .. }
            | ExprKind::Paren(operand) => self.expr(*operand),
            ExprKind::Tuple { elements } | ExprKind::Array { elements } => {
                for element in elements {
                    self.expr(*element);
                }
            }
            ExprKind::Struct {
                name,
                ctx,
                type_args,
                fields,
                ..
            } => {
                self.mark_symbol(*name, *ctx);
                if let Some(args) = type_args {
                    self.generic_args(args);
                }
                for field in fields {
                    self.expr(field.value);
                }
            }
            ExprKind::StructMulti {
                root,
                args,
                segments,
                fields,
                ..
            } => {
                self.mark_symbol(*root, SyntaxContextId::ROOT);
                if let Some(args) = args {
                    self.generic_args(args);
                }
                for segment in segments {
                    if let Some(args) = &segment.args {
                        self.generic_args(args);
                    }
                }
                for field in fields {
                    self.expr(field.value);
                }
            }
            ExprKind::Variant {
                type_name,
                type_ctx,
                type_args,
                fields,
                ..
            } => {
                self.mark_symbol(*type_name, *type_ctx);
                if let Some(args) = type_args {
                    self.generic_args(args);
                }
                for field in fields {
                    self.expr(field.value);
                }
            }
            ExprKind::ArrayRepeat { value, length, .. }
            | ExprKind::Index {
                base: value,
                index: length,
            }
            | ExprKind::Binary {
                lhs: value,
                rhs: length,
                ..
            }
            | ExprKind::Assign {
                target: value,
                value: length,
                ..
            } => {
                self.expr(*value);
                self.expr(*length);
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
            ExprKind::Cast { operand, ty, .. } => {
                self.expr(*operand);
                self.ty(*ty);
            }
            ExprKind::Call { callee, args } => {
                self.expr(*callee);
                for arg in args {
                    self.expr(*arg);
                }
            }
            ExprKind::MethodCall {
                receiver,
                generic_args,
                args,
                ..
            } => {
                self.expr(*receiver);
                if let Some(args) = generic_args {
                    self.generic_args(args);
                }
                for arg in args {
                    self.expr(*arg);
                }
            }
            ExprKind::Closure {
                params, ret, body, ..
            } => {
                self.push_scope();
                if let Some(ret) = ret {
                    self.ty(*ret);
                }
                for param in params {
                    if let Some(ty) = param.ty {
                        self.ty(ty);
                    }
                    let mut bindings = Vec::new();
                    self.bind_pattern(param.pattern, &mut bindings);
                    for binding in bindings {
                        self.bind(binding, SyntaxContextId::ROOT);
                    }
                }
                self.expr(*body);
                self.pop_scope();
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(*scrutinee);
                for arm in arms {
                    self.push_pattern_scope(arm.pattern);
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
                if let Some(branch) = else_branch {
                    self.block(*branch);
                }
            }
            ExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.expr(*scrutinee);
                self.push_pattern_scope(*pattern);
                self.block(*then_branch);
                self.pop_scope();
                if let Some(branch) = else_branch {
                    self.block(*branch);
                }
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(*value);
                }
            }
            ExprKind::Break | ExprKind::Continue => {}
            ExprKind::MacroCall(call) => self.macro_call(call),
        }
    }

    /// Walks a macro call path's root name and the identifiers in its token
    /// arguments, which the parser does not turn into expressions.
    fn macro_call(&mut self, call: &MacroCall) {
        self.mark_symbol(call.path.root.name, call.path.root.ctx);
        self.tokens(&call.args);
    }

    /// Walks one macro argument token tree for identifier references.
    fn tokens(&mut self, tree: &TokenTree) {
        match tree {
            TokenTree::Token(token) => {
                if let seal_lexer::TokenKind::Ident(name) = token.kind {
                    self.mark_value(name, token.ctx);
                }
            }
            TokenTree::Group { tokens, .. } => {
                for child in tokens {
                    self.tokens(child);
                }
            }
        }
    }

    /// Walks a type.
    fn ty(&mut self, id: TypeId) {
        let ty = self.ast.ty(id);
        match &ty.kind {
            TypeKind::Primitive(_) | TypeKind::Error => {}
            TypeKind::Pointer { pointee, .. } | TypeKind::RawPointer { pointee, .. } => {
                self.ty(*pointee);
            }
            TypeKind::Path(path) => {
                self.mark_symbol(path.name, path.ctx);
                if let Some(args) = &path.args {
                    self.generic_args(args);
                }
            }
            TypeKind::PathMulti {
                root,
                args,
                segments,
                ..
            } => {
                self.mark_symbol(*root, SyntaxContextId::ROOT);
                if let Some(args) = args {
                    self.generic_args(args);
                }
                for segment in segments {
                    if let Some(args) = &segment.args {
                        self.generic_args(args);
                    }
                }
            }
            TypeKind::QualifiedPath {
                self_ty,
                trait_path,
                args,
                ..
            } => {
                self.ty(*self_ty);
                self.trait_path(trait_path);
                if let Some(args) = args {
                    self.generic_args(args);
                }
            }
            TypeKind::Dyn(trait_path) => self.trait_path(trait_path),
            TypeKind::Tuple(elements) => {
                for element in elements {
                    self.ty(*element);
                }
            }
            TypeKind::Array {
                element, length, ..
            } => {
                self.ty(*element);
                self.expr(*length);
            }
            TypeKind::Slice { element } => self.ty(*element),
            TypeKind::FnPtr { params, ret, .. } => {
                for param in params {
                    self.ty(*param);
                }
                if let Some(ret) = ret {
                    self.ty(*ret);
                }
            }
            TypeKind::FnSig { params, ret, .. } => {
                for param in params {
                    self.ty(*param);
                }
                if let Some(ret) = ret {
                    self.ty(*ret);
                }
            }
            TypeKind::MacroCall(call) => self.macro_call(call),
        }
    }

    /// Walks a trait path's root name and arguments.
    fn trait_path(&mut self, path: &TraitPath) {
        if let Some(first) = path.segments.first() {
            self.mark_symbol(first.name, first.ctx);
            for segment in &path.segments {
                if let Some(args) = &segment.args {
                    self.generic_args(args);
                }
            }
        } else {
            self.mark_symbol(path.name, path.ctx);
        }
        if let Some(args) = &path.args {
            self.generic_args(args);
        }
    }

    /// Walks generic arguments, both positional and associated-type bindings.
    fn generic_args(&mut self, args: &GenericArgs) {
        for argument in &args.args {
            match argument {
                GenericArg::Type(ty) => self.ty(*ty),
                GenericArg::Const(expr) => self.expr(*expr),
            }
        }
        for binding in &args.bindings {
            self.ty(binding.ty);
        }
    }

    /// Walks generic parameter bounds and defaults.
    fn generic_params(&mut self, params: &GenericParams) {
        for param_id in &params.params {
            let param = self.ast.generic_param(*param_id);
            match &param.kind {
                GenericParamKind::Type { bounds, default } => {
                    for bound_id in bounds {
                        let bound = self.ast.bound(*bound_id);
                        if let BoundKind::Trait(path) = &bound.kind {
                            self.trait_path(path);
                        }
                    }
                    if let Some(default) = default {
                        self.ty(*default);
                    }
                }
                GenericParamKind::Const { ty, default } => {
                    self.ty(*ty);
                    if let Some(default) = default {
                        self.expr(*default);
                    }
                }
            }
        }
    }

    /// Walks a `where` clause.
    fn where_clause(&mut self, clause: &WhereClause) {
        for predicate in &clause.predicates {
            self.ty(predicate.ty);
            for bound_id in &predicate.bounds {
                let bound = self.ast.bound(*bound_id);
                if let BoundKind::Trait(path) = &bound.kind {
                    self.trait_path(path);
                }
            }
        }
    }
}
