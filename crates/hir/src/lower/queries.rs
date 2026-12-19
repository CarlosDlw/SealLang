//! Answering a macro's type query from the live lowering pass.
//!
//! A query is asked while an expansion runs, which means the pass is suspended
//! in the middle of lowering the call site. That position is exactly the one a
//! written type needs: the current module, file, imports, and generic scopes are
//! the enclosing item's, and the context-to-site table maps a macro-built token
//! back to the definition site it resolves in.
//!
//! The pass therefore answers the query itself instead of a second resolver.
//! There is one implementation of every type rule, so a resolved type cannot
//! disagree with the type the pass would lower for the same annotation at the
//! same place. The query is the only part that differs: diagnostics are captured
//! and turned into a value, and the records a source type would add to the tree
//! are skipped, because the type exists only inside the invocation.

use std::io;
use std::sync::{Arc, Mutex};

use seal_ast::{Ast, CaptureKind, Literal, PathFragment, TraitPath};
use seal_def::{DefId, DefKind, ModuleId};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_error_codes as codes;
use seal_lexer::Token;
use seal_parser::{FragmentKind, FragmentRoot, StopSet, try_parse_fragment};
use seal_span::{SourceMap, Span};
use seal_symbol::SyntaxContextId;
use seal_ty::TraitRef;

use super::Lowering;
use super::ValueRes;
use super::ast_ref::AstRef;
use crate::expr::ExprKind;
use crate::module::Namespace;
use crate::{ConstValue, ContextError, TypeQueries, TypeQueryError, TypeQueryKind};

/// Collects the diagnostics one query emits.
///
/// The emitter is shared so the caller keeps a handle after the context that
/// owns it moves into the pass. A query never re-emits these: they are the
/// reason its answer is a value.
#[derive(Clone, Default)]
struct Collector(Arc<Mutex<Vec<Diagnostic>>>);

impl Collector {
    fn diagnostics(&self) -> Vec<Diagnostic> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

impl Emitter for Collector {
    fn emit(&mut self, diagnostic: &Diagnostic, _source_map: &SourceMap) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(diagnostic.clone());
        Ok(())
    }
}

impl TypeQueries for Lowering<'_> {
    fn resolve_type(
        &mut self,
        tokens: &[Token],
        span: Span,
    ) -> Result<seal_ty::TyId, TypeQueryError> {
        let fragment = match try_parse_fragment(
            FragmentKind::Capture(CaptureKind::Ty),
            tokens,
            StopSet::new(),
            &self.interner,
        ) {
            Ok(fragment) => fragment,
            Err(error) => {
                return Err(TypeQueryError::new(
                    TypeQueryKind::NotAType,
                    error.message,
                    error.span,
                ));
            }
        };
        let FragmentRoot::Type(ty) = fragment.root else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotAType,
                "the tokens do not form one type",
                span,
            ));
        };
        // The probe parser tolerates trailing tokens so a capture can stop at
        // its matcher's boundary. A query is the whole view, so a token after
        // the type means the view is not a type.
        if let Some(extra) = tokens.get(fragment.consumed) {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotAType,
                "unexpected token after the type",
                extra.span,
            ));
        }

        let collector = Collector::default();
        let captured = Arc::new(DiagCtxt::new(
            Box::new(collector.clone()),
            Arc::new(SourceMap::new()),
        ));
        let previous_ast = std::mem::replace(&mut self.ast, AstRef::owned(fragment.ast));
        let previous_suppress = std::mem::replace(&mut self.suppress_projection_errors, false);
        let previous_query = self.query_dcx.replace(captured);
        debug_assert!(
            previous_query.is_none(),
            "a type query cannot start while another one runs"
        );
        let lowered = self.lower_type(ty);
        self.query_dcx = previous_query;
        self.suppress_projection_errors = previous_suppress;
        self.ast = previous_ast;

        let diagnostics = collector.diagnostics();
        if let Some(diagnostic) = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.level().is_error())
        {
            return Err(refusal(diagnostic, span));
        }
        // A failure that was already reported at its declaration (a poisoned
        // import, for example) returns the error type without a new diagnostic.
        if lowered == self.hir.ty_ctxt().error_ty() {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                "the type did not resolve",
                span,
            ));
        }
        Ok(lowered)
    }

    fn resolve_trait(
        &mut self,
        self_ty: seal_ty::TyId,
        tokens: &[Token],
        span: Span,
    ) -> Result<TraitRef, TypeQueryError> {
        let (trait_path, ast) = self.parse_trait_query(tokens, span)?;

        let collector = Collector::default();
        let captured = Arc::new(DiagCtxt::new(
            Box::new(collector.clone()),
            Arc::new(SourceMap::new()),
        ));
        let previous_ast = std::mem::replace(&mut self.ast, AstRef::owned(ast));
        let previous_suppress = std::mem::replace(&mut self.suppress_projection_errors, false);
        let previous_query = self.query_dcx.replace(captured);
        debug_assert!(
            previous_query.is_none(),
            "a trait query cannot start while another one runs"
        );
        let lowered = self.lower_bound_trait_path(&trait_path, Some(self_ty));
        self.query_dcx = previous_query;
        self.suppress_projection_errors = previous_suppress;
        self.ast = previous_ast;

        let diagnostics = collector.diagnostics();
        if let Some(diagnostic) = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.level().is_error())
        {
            return Err(refusal(diagnostic, span));
        }
        let lowered = lowered.ok_or_else(|| {
            TypeQueryError::new(TypeQueryKind::NotFound, "the trait did not resolve", span)
        })?;
        Ok(TraitRef::new(lowered.trait_def, self_ty, lowered.args)
            .with_bindings(lowered.bindings)
            .with_regions(lowered.regions))
    }

    fn resolve_trait_definition(
        &mut self,
        tokens: &[Token],
        span: Span,
    ) -> Result<DefId, TypeQueryError> {
        let (trait_path, _ast) = self.parse_trait_query(tokens, span)?;
        if trait_path.args.is_some() {
            return Err(TypeQueryError::new(
                TypeQueryKind::Unsupported,
                "this question takes a trait name without arguments",
                trait_path.span,
            ));
        }

        let collector = Collector::default();
        let captured = Arc::new(DiagCtxt::new(
            Box::new(collector.clone()),
            Arc::new(SourceMap::new()),
        ));
        let previous_query = self.query_dcx.replace(captured);
        debug_assert!(
            previous_query.is_none(),
            "a trait query cannot start while another one runs"
        );
        let trait_def = match self.trait_def(trait_path.name, trait_path.name_span, trait_path.ctx)
        {
            Some(trait_def) => Some(trait_def),
            None => {
                let name = self.interner.resolve(trait_path.name);
                if self.type_exists(trait_path.name) || self.value_exists(trait_path.name) {
                    self.error(
                        codes::E2060,
                        trait_path.name_span,
                        format!("`{name}` is not a trait"),
                    )
                    .help("declare the requirement as a trait, then implement it")
                    .emit();
                } else {
                    self.error(
                        codes::E2057,
                        trait_path.name_span,
                        format!("cannot find trait `{name}` in this scope"),
                    )
                    .help("declare the trait, or check its spelling")
                    .emit();
                }
                None
            }
        };
        self.query_dcx = previous_query;

        let diagnostics = collector.diagnostics();
        if let Some(diagnostic) = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.level().is_error())
        {
            return Err(refusal(diagnostic, span));
        }
        trait_def.ok_or_else(|| {
            TypeQueryError::new(TypeQueryKind::NotFound, "the trait did not resolve", span)
        })
    }

    fn resolve_definition(
        &mut self,
        tokens: &[Token],
        span: Span,
    ) -> Result<DefId, TypeQueryError> {
        let path = self.parse_path_query(tokens, span)?;
        let ctx = tokens
            .first()
            .map_or(seal_symbol::SyntaxContextId::ROOT, |token| token.ctx);

        let collector = Collector::default();
        let captured = Arc::new(DiagCtxt::new(
            Box::new(collector.clone()),
            Arc::new(SourceMap::new()),
        ));
        let previous_query = self.query_dcx.replace(captured);
        debug_assert!(
            previous_query.is_none(),
            "a path query cannot start while another one runs"
        );
        let resolved = self.resolve_definition_inner(&path, ctx);
        self.query_dcx = previous_query;

        let diagnostics = collector.diagnostics();
        if let Some(diagnostic) = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.level().is_error())
        {
            return Err(refusal(diagnostic, span));
        }
        resolved
    }

    fn fresh_expansion_context(&mut self, definition: DefId) -> Option<SyntaxContextId> {
        let site = self.hir.supermacro_site(definition)?;
        Some(self.expander.hygiene_mut().fresh(site).0)
    }

    fn supermacro_handle(&mut self, definition: DefId) -> Option<crate::MacroDefId> {
        self.supermacro_id(definition)
    }

    fn context_session(&self) -> u32 {
        self.expander.hygiene().session()
    }

    fn context_definition(
        &mut self,
        ctx: SyntaxContextId,
    ) -> Result<SyntaxContextId, ContextError> {
        let hygiene = self.expander.hygiene_mut();
        if !hygiene.known(ctx) {
            return Err(ContextError::Stale);
        }
        let site = hygiene.def_site_of(ctx);
        Ok(hygiene.definition_context(site))
    }

    fn context_fresh(&mut self, ctx: SyntaxContextId) -> Result<SyntaxContextId, ContextError> {
        let hygiene = self.expander.hygiene_mut();
        hygiene.fresh_over(ctx).ok_or(ContextError::Stale)
    }

    fn context_join(
        &mut self,
        left: SyntaxContextId,
        right: SyntaxContextId,
    ) -> Result<SyntaxContextId, ContextError> {
        self.expander
            .hygiene_mut()
            .join_contexts(left, right)
            .map_err(|error| match error {
                seal_expand::HygieneError::Stale => ContextError::Stale,
                seal_expand::HygieneError::Foreign => ContextError::Foreign,
            })
    }

    fn context_strip(
        &mut self,
        owned: SyntaxContextId,
        ctx: SyntaxContextId,
    ) -> Result<SyntaxContextId, ContextError> {
        self.expander
            .hygiene_mut()
            .strip_context(owned, ctx)
            .map_err(|error| match error {
                seal_expand::HygieneError::Stale => ContextError::Stale,
                seal_expand::HygieneError::Foreign => ContextError::Foreign,
            })
    }

    fn context_key(&self, ctx: SyntaxContextId) -> Option<seal_expand::ContextKey> {
        self.expander.hygiene().name_context(ctx)
    }

    fn intern_context(&mut self, key: seal_expand::ContextKey) -> Option<SyntaxContextId> {
        Some(self.expander.hygiene_mut().intern_named(key))
    }

    fn context_scopes(&self, ctx: SyntaxContextId) -> Result<Vec<u32>, ContextError> {
        self.expander
            .hygiene()
            .scopes_of(ctx)
            .ok_or(ContextError::Stale)
    }

    fn context_def_sites(&self, ctx: SyntaxContextId) -> Result<Vec<u32>, ContextError> {
        Ok(self
            .expander
            .hygiene()
            .def_sites_of(ctx)
            .ok_or(ContextError::Stale)?
            .into_iter()
            .map(|site| site.as_u32())
            .collect())
    }

    fn expand_declarative(
        &mut self,
        definition: DefId,
        tokens: &[Token],
        span: Span,
    ) -> Result<Vec<Token>, TypeQueryError> {
        let Some(macro_def) = self.hir.macro_def(definition).cloned() else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                "the definition is not a declarative macro",
                span,
            ));
        };
        let trees = seal_expand::build(tokens).map_err(|error| {
            TypeQueryError::new(TypeQueryKind::Unsupported, error.message(), span)
        })?;
        let caller_ctx = tokens
            .first()
            .map_or(seal_symbol::SyntaxContextId::ROOT, |token| token.ctx);
        let parent = self
            .expansion_traces
            .last()
            .copied()
            .or_else(|| self.item_call_trace(self.current_unit));
        let mut budget = seal_expand::Budget::new(seal_expand::Limits::LANGUAGE);
        let expansion = self
            .expander
            .expand(
                &macro_def.definition,
                &trees,
                caller_ctx,
                span,
                parent,
                &mut budget,
            )
            .map_err(|error| {
                TypeQueryError::new(TypeQueryKind::Unsupported, error.message(), span)
            })?;
        Ok(expansion.tokens)
    }

    fn resolve_macro(
        &mut self,
        module: ModuleId,
        tokens: &[Token],
        span: Span,
    ) -> Result<DefId, TypeQueryError> {
        let path = self.parse_path_query(tokens, span).map_err(|error| {
            TypeQueryError::new(TypeQueryKind::NotFound, error.message, error.span)
        })?;
        let ctx = tokens
            .first()
            .map_or(seal_symbol::SyntaxContextId::ROOT, |token| token.ctx);

        let collector = Collector::default();
        let captured = Arc::new(DiagCtxt::new(
            Box::new(collector.clone()),
            Arc::new(SourceMap::new()),
        ));
        let previous_query = self.query_dcx.replace(captured);
        debug_assert!(
            previous_query.is_none(),
            "a macro query cannot start while another one runs"
        );
        // The lookup runs in the invocation's module, exactly as an attribute's
        // own resolution does. The pass may be lowering the replacement unit of
        // the very invocation that asks, so the module cannot be inferred from
        // the current lowering position.
        let site = super::ResolveSite {
            file: self.current_file,
            module,
            package: self.current_package,
            instance: self.current_instance,
        };
        let resolved = self.with_resolve_site(site, |this| this.resolve_macro_inner(&path, ctx));
        self.query_dcx = previous_query;

        let diagnostics = collector.diagnostics();
        if let Some(diagnostic) = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.level().is_error())
        {
            return Err(refusal(diagnostic, span));
        }
        resolved
    }

    fn module_items(&mut self, tokens: &[Token], span: Span) -> Result<Vec<DefId>, TypeQueryError> {
        // The item fixed point appends declarations to the module while it
        // runs. A list read then would be a prefix whose contents depend on the
        // round the query happened to run in, so the question waits for the
        // body phase instead of returning an unstable answer.
        if self.expanding_item_calls {
            return Err(TypeQueryError::new(
                TypeQueryKind::PhaseUnavailable,
                "a module's item list is final only after item expansion settles",
                span,
            ));
        }
        let module = if tokens.is_empty() {
            self.current_module
        } else {
            let path = self.parse_path_query(tokens, span)?;
            if path.args.is_some() {
                return Err(TypeQueryError::new(
                    TypeQueryKind::Unsupported,
                    "a module path takes no generic arguments",
                    path.span,
                ));
            }
            let ctx = tokens
                .first()
                .map_or(seal_symbol::SyntaxContextId::ROOT, |token| token.ctx);
            let collector = Collector::default();
            let captured = Arc::new(DiagCtxt::new(
                Box::new(collector.clone()),
                Arc::new(SourceMap::new()),
            ));
            let previous_query = self.query_dcx.replace(captured);
            let resolved = self.resolve_module_only(&path, ctx);
            self.query_dcx = previous_query;
            let diagnostics = collector.diagnostics();
            if let Some(diagnostic) = diagnostics
                .iter()
                .find(|diagnostic| diagnostic.level().is_error())
            {
                return Err(refusal(diagnostic, span));
            }
            resolved?
        };

        let Some(scope) = self.hir.module_scope(module) else {
            return Ok(Vec::new());
        };
        let mut definitions: Vec<DefId> = [
            Namespace::Value,
            Namespace::Type,
            Namespace::Trait,
            Namespace::Macro,
        ]
        .into_iter()
        .flat_map(|namespace| scope.names(namespace).map(|(_, def)| def))
        .collect();
        // A generated declaration is not in the context-free scope: it is
        // visible only to tokens carrying its expansion's context. The item
        // list still contains it, because it is an item of this module.
        definitions.extend(
            self.marked_names
                .iter()
                .filter(|((owner, _, _), _)| *owner == module)
                .flat_map(|(_, entries)| entries.iter().map(|(_, def)| *def)),
        );
        // A definition's index is its declaration order in the unit, which is
        // the order the module's source wrote and the order a tool prints.
        definitions.sort_by_key(|def| def.index());
        definitions.dedup();
        Ok(definitions)
    }

    fn const_value(&mut self, def: DefId) -> Result<ConstValue, TypeQueryError> {
        let kind = self.hir.definitions().kind(def);
        if !matches!(kind, DefKind::Const | DefKind::AssocConst) {
            return Err(TypeQueryError::new(
                TypeQueryKind::InvalidTarget,
                format!(
                    "`{}` is not a constant",
                    self.interner.resolve(self.hir.definitions().name(def))
                ),
                self.hir.definitions().get(def).span,
            ));
        }
        let Some(body) = self.hir.body_of(def) else {
            return Err(TypeQueryError::new(
                TypeQueryKind::PhaseUnavailable,
                "the constant's initializer has not been lowered yet",
                self.hir.definitions().get(def).span,
            ));
        };
        let Some(tail) = body.block(body.root).tail else {
            return Err(TypeQueryError::new(
                TypeQueryKind::PhaseUnavailable,
                "the constant's initializer is not a literal value",
                self.hir.definitions().get(def).span,
            ));
        };
        let ExprKind::Lit(literal) = &body.expr(tail).kind else {
            return Err(TypeQueryError::new(
                TypeQueryKind::PhaseUnavailable,
                "the constant's initializer needs constant evaluation, which runs after expansion",
                body.expr(tail).span,
            ));
        };
        let value = match literal {
            Literal::Int { value, .. } => ConstValue::Uint(*value),
            Literal::Float { value, .. } => ConstValue::Float(*value),
            Literal::Str(text) => ConstValue::Str(self.interner.resolve(*text).to_owned()),
            Literal::CStr(text) => {
                let mut value = self.interner.resolve(*text).to_owned();
                value.push('\0');
                ConstValue::Str(value)
            }
            Literal::Char(value) => ConstValue::Char(*value),
            Literal::Bool(value) => ConstValue::Bool(*value),
        };
        Ok(value)
    }

    fn expression_type(
        &mut self,
        tokens: &[Token],
        span: Span,
    ) -> Result<seal_ty::TyId, TypeQueryError> {
        let fragment = match try_parse_fragment(
            FragmentKind::Capture(CaptureKind::Expr),
            tokens,
            StopSet::new(),
            &self.interner,
        ) {
            Ok(fragment) => fragment,
            Err(error) => {
                return Err(TypeQueryError::new(
                    TypeQueryKind::NotAType,
                    error.message,
                    error.span,
                ));
            }
        };
        let FragmentRoot::Expr(_) = fragment.root else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotAType,
                "the tokens do not form one expression",
                span,
            ));
        };
        if let Some(extra) = tokens.get(fragment.consumed) {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotAType,
                "unexpected token after the expression",
                extra.span,
            ));
        }
        Err(TypeQueryError::new(
            TypeQueryKind::PhaseUnavailable,
            "an expression's type is inferred by type checking, which runs after expansion",
            span,
        ))
    }
}

impl Lowering<'_> {
    /// Resolves one path that names a declaration.
    ///
    /// The question is about identity, so a path with generic arguments is
    /// refused instead of discarding them: the caller wrote a particular
    /// instantiation and the answer would name the declaration behind it.
    fn resolve_macro_inner(
        &mut self,
        path: &PathFragment,
        ctx: seal_symbol::SyntaxContextId,
    ) -> Result<DefId, TypeQueryError> {
        if path.args.is_some() {
            return Err(TypeQueryError::new(
                TypeQueryKind::Unsupported,
                "a path to a macro takes no generic arguments",
                path.span,
            ));
        }
        if path.segments.is_empty() && !path.absolute {
            if let Some(definition) = self.macro_def_lookup(path.root, path.root_span, false, ctx) {
                return Ok(definition);
            }
            if self.query_glob_ambiguous(path.root, ctx) {
                return Err(TypeQueryError::new(
                    TypeQueryKind::Ambiguous,
                    format!(
                        "more than one glob import provides the macro `{}`; qualify the path",
                        self.interner.resolve(path.root)
                    ),
                    path.root_span,
                ));
            }
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                format!(
                    "`{}` does not name a macro visible here",
                    self.interner.resolve(path.root)
                ),
                path.root_span,
            ));
        }

        let Some((module, Some(last))) =
            self.resolve_module_path(path.root, path.root_span, &path.segments, ctx)
        else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                "the path does not name a module",
                path.span,
            ));
        };
        let Some(definition) = self.lookup_module_macro(module, last.name) else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                format!(
                    "the module does not declare the macro `{}`",
                    self.interner.resolve(last.name)
                ),
                last.name_span,
            ));
        };
        Ok(definition)
    }

    /// Returns the macro `name` names in `module`, own scope first, then its
    /// exports.
    fn lookup_module_macro(&self, module: ModuleId, name: seal_symbol::Symbol) -> Option<DefId> {
        if let Some(scope) = self.hir.module_scope(module)
            && let Some(def) = scope.get(Namespace::Macro, name)
        {
            return Some(def);
        }
        let export = self.hir.module_export(module, name)?;
        match export.target {
            crate::module::ExportTarget::Item {
                module,
                name,
                namespace,
            } => self.hir.module_scope(module)?.get(namespace, name),
            _ => None,
        }
    }

    fn resolve_definition_inner(
        &mut self,
        path: &PathFragment,
        ctx: seal_symbol::SyntaxContextId,
    ) -> Result<DefId, TypeQueryError> {
        if path.args.is_some() {
            return Err(TypeQueryError::new(
                TypeQueryKind::Unsupported,
                "a path to a declaration takes no generic arguments",
                path.span,
            ));
        }
        if path.segments.is_empty() && !path.absolute {
            if let Some(def) = self.type_def_lookup(path.root, path.root_span, ctx, false) {
                return Ok(def);
            }
            if let Some(def) = self.trait_def_lookup(path.root, path.root_span, ctx, false) {
                return Ok(def);
            }
            if let Some(value) = self.value_res_lookup(path.root, path.root_span, ctx, false) {
                return Ok(match value {
                    ValueRes::Item(def) | ValueRes::Variant { def, .. } => def,
                });
            }
            if self.query_glob_ambiguous(path.root, ctx) {
                return Err(TypeQueryError::new(
                    TypeQueryKind::Ambiguous,
                    format!(
                        "more than one glob import provides `{}`; qualify the path",
                        self.interner.resolve(path.root)
                    ),
                    path.root_span,
                ));
            }
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                format!(
                    "`{}` does not name a declaration visible here",
                    self.interner.resolve(path.root)
                ),
                path.root_span,
            ));
        }

        let Some((module, Some(last))) =
            self.resolve_module_path(path.root, path.root_span, &path.segments, ctx)
        else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                "the path does not name a module",
                path.span,
            ));
        };
        if last.args.is_some() {
            return Err(TypeQueryError::new(
                TypeQueryKind::Unsupported,
                "a path to a declaration takes no generic arguments",
                last.name_span,
            ));
        }
        let Some(def) = self.lookup_module_item(module, last.name) else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                format!(
                    "the module does not declare `{}`",
                    self.interner.resolve(last.name)
                ),
                last.name_span,
            ));
        };
        if !self.require_visible(def, last.name_span) {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                format!(
                    "`{}` is not visible from this module",
                    self.interner.resolve(last.name)
                ),
                last.name_span,
            ));
        }
        Ok(def)
    }

    /// Returns whether a glob import makes `name` ambiguous in any namespace.
    ///
    /// The lookup itself refuses an ambiguous glob by returning no single
    /// target. The query distinguishes that from a name that does not exist, so
    /// a macro can report the ambiguity the way `E2362` describes instead of
    /// claiming the declaration is missing.
    fn query_glob_ambiguous(
        &self,
        name: seal_symbol::Symbol,
        ctx: seal_symbol::SyntaxContextId,
    ) -> bool {
        [
            super::GlobNamespace::Value,
            super::GlobNamespace::Type,
            super::GlobNamespace::Trait,
            super::GlobNamespace::Macro,
        ]
        .into_iter()
        .any(|namespace| {
            self.glob_selection(name, namespace, Span::default(), false, ctx)
                .is_some_and(|selection| selection.targets.len() > 1)
        })
    }

    /// Returns the declaration `name` names in `module`.
    ///
    /// A module's own scope is tried first, then its exports, so a re-exported
    /// item resolves through the module a path writes. The namespace order is
    /// the one a declaration lookup uses: a type wins over a trait, and a trait
    /// over a value, because a type path is the common case.
    fn lookup_module_item(&self, module: ModuleId, name: seal_symbol::Symbol) -> Option<DefId> {
        if let Some(scope) = self.hir.module_scope(module) {
            for namespace in [Namespace::Type, Namespace::Trait, Namespace::Value] {
                if let Some(def) = scope.get(namespace, name) {
                    return Some(def);
                }
            }
        }
        let export = self.hir.module_export(module, name)?;
        match export.target {
            crate::module::ExportTarget::Item {
                module,
                name,
                namespace,
            } => self.hir.module_scope(module)?.get(namespace, name),
            _ => None,
        }
    }

    /// Resolves a path that names a module rather than an item.
    fn resolve_module_only(
        &mut self,
        path: &PathFragment,
        ctx: seal_symbol::SyntaxContextId,
    ) -> Result<ModuleId, TypeQueryError> {
        let Some(mut current) = self.resolve_root_module(path.root, path.root_span, ctx) else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                format!(
                    "`{}` does not name a module",
                    self.interner.resolve(path.root)
                ),
                path.root_span,
            ));
        };
        for segment in &path.segments {
            if segment.args.is_some() {
                return Err(TypeQueryError::new(
                    TypeQueryKind::Unsupported,
                    "a module path takes no generic arguments",
                    segment.name_span,
                ));
            }
            let Some(child) = self.hir.child_module(current, segment.name) else {
                return Err(TypeQueryError::new(
                    TypeQueryKind::NotFound,
                    format!(
                        "`{}` does not declare the module `{}`",
                        self.interner.resolve(path.root),
                        self.interner.resolve(segment.name)
                    ),
                    segment.name_span,
                ));
            };
            let export = self.hir.module_export(current, segment.name).copied();
            if !self.export_reachable(export, segment.name_span)
                || !self.module_reachable(child, segment.name_span)
            {
                return Err(TypeQueryError::new(
                    TypeQueryKind::NotFound,
                    format!(
                        "the module `{}` is not reachable here",
                        self.interner.resolve(segment.name)
                    ),
                    segment.name_span,
                ));
            }
            current = child;
        }
        Ok(current)
    }

    /// Parses one path from a query's tokens.
    fn parse_path_query(
        &self,
        tokens: &[Token],
        span: Span,
    ) -> Result<PathFragment, TypeQueryError> {
        let fragment = try_parse_fragment(
            FragmentKind::Capture(CaptureKind::Path),
            tokens,
            StopSet::new(),
            &self.interner,
        )
        .map_err(|error| TypeQueryError::new(TypeQueryKind::NotAType, error.message, error.span))?;
        let FragmentRoot::Path(path) = fragment.root else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotAType,
                "the tokens do not form one path",
                span,
            ));
        };
        if let Some(extra) = tokens.get(fragment.consumed) {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotAType,
                "unexpected token after the path",
                extra.span,
            ));
        }
        Ok(path)
    }
}

impl Lowering<'_> {
    /// Parses one trait path from a query's tokens.
    ///
    /// The path is one name resolved through imports, so a qualifier is refused
    /// rather than silently trimmed to its last segment. The fragment's arena is
    /// returned with the path because its arguments are AST nodes and a lowering
    /// that reads them must run against that arena.
    fn parse_trait_query(
        &self,
        tokens: &[Token],
        span: Span,
    ) -> Result<(TraitPath, Ast), TypeQueryError> {
        let fragment = match try_parse_fragment(
            FragmentKind::Capture(CaptureKind::Path),
            tokens,
            StopSet::new(),
            &self.interner,
        ) {
            Ok(fragment) => fragment,
            Err(error) => {
                return Err(TypeQueryError::new(
                    TypeQueryKind::NotATrait,
                    error.message,
                    error.span,
                ));
            }
        };
        let FragmentRoot::Path(path) = fragment.root else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotATrait,
                "the tokens do not form one trait path",
                span,
            ));
        };
        if let Some(extra) = tokens.get(fragment.consumed) {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotATrait,
                "unexpected token after the trait name",
                extra.span,
            ));
        }
        if path.absolute || !path.segments.is_empty() {
            return Err(TypeQueryError::new(
                TypeQueryKind::Unsupported,
                "a trait here is one name; import the trait or write its name",
                path.span,
            ));
        }
        let ctx = tokens
            .first()
            .map_or(seal_symbol::SyntaxContextId::ROOT, |token| token.ctx);
        Ok((
            TraitPath {
                name: path.root,
                name_span: path.root_span,
                ctx,
                args: path.args,
                segments: Vec::new(),
                span: path.span,
                region: None,
            },
            fragment.ast,
        ))
    }
}

/// Turns the first diagnostic of a query into a refusal value.
fn refusal(diagnostic: &Diagnostic, fallback: Span) -> TypeQueryError {
    let span = diagnostic
        .labels()
        .first()
        .map_or(fallback, |label| label.span);
    let code = diagnostic.code().map_or("", |code| code.as_str());
    TypeQueryError::new(classify(code), diagnostic.message().to_owned(), span)
}

/// Maps the pass's error code onto the query vocabulary.
///
/// The codes already distinguish every reason a type cannot be answered here, so
/// a query reuses them instead of inventing a parallel classification. The
/// mapping is the one the design documents: a missing or ambiguous name is about
/// the target, a parameter or projection outside its context is about the phase,
/// and an unsupported form says the phase sees the type but cannot use it.
fn classify(code: &str) -> TypeQueryKind {
    match code {
        "E2105" => TypeQueryKind::Ambiguous,
        "E2055" => TypeQueryKind::PhaseUnavailable,
        "E3123" | "E3129" => TypeQueryKind::PhaseUnavailable,
        "E3087" | "E3089" | "E2052" => TypeQueryKind::Unsupported,
        "E2011" | "E2027" => TypeQueryKind::NotAType,
        "E2060" => TypeQueryKind::NotATrait,
        _ => TypeQueryKind::NotFound,
    }
}
