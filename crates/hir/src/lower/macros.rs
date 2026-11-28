//! Macro resolution and expansion.
//!
//! A macro is an item in its own namespace: `macro name -> kind { rules }`
//! declares it, and `name!(...)` calls it. A call expands before lowering sees
//! it: the engine produces tokens, the parser turns them into a fragment, and
//! lowering lowers that fragment in place, with the fragment's own tree as the
//! current one.
//!
//! The expanded tokens carry the definition site's context, so a name written in
//! the template refers to what the definition could see, while a capture carries
//! the caller's context and refers to what the call site could see.

use seal_ast::{MacroCall, MacroKind, MacroPath, TokenTree};
use seal_def::DefId;

use crate::module::Namespace;
use seal_error_codes::ErrorCode;
use seal_parser::{FragmentKind, FragmentRoot, parse_fragment};
use seal_span::Span;
use seal_symbol::SyntaxContextId;

use super::Lowering;
use super::ast_ref::AstRef;
use crate::expr::Expr;

/// The code for a macro path that names no macro in scope.
pub(super) const UNKNOWN_MACRO: ErrorCode = seal_error_codes::E2220;

/// The code for a call in a position its macro does not produce.
pub(super) const WRONG_POSITION: ErrorCode = seal_error_codes::E2221;

impl<'a> Lowering<'a> {
    /// Runs `lower` with `ast` as the tree of the current pass.
    ///
    /// An expansion replaces the file's tree with a fragment's tree only while
    /// the fragment is lowered, so every span and id read inside `lower` names
    /// the nodes the expansion produced.
    pub(super) fn with_ast<R>(&mut self, ast: AstRef<'a>, lower: impl FnOnce(&mut Self) -> R) -> R {
        let previous = std::mem::replace(&mut self.ast, ast);
        let result = lower(self);
        self.ast = previous;
        result
    }

    /// Reports that a macro call names no macro.
    ///
    /// The message spells the path as written, so the call site is identifiable
    /// without the source. The helper exists so every position (expression,
    /// type, pattern, statement) reports one wording.
    pub(super) fn report_unresolved_macro(&mut self, span: Span, path: &MacroPath) {
        let spelling = self.render_macro_path(path);
        self.error(UNKNOWN_MACRO, span, format!("unknown macro `{spelling}`"))
            .help("declare it with `macro name -> expr { ... }` or import it with `use`")
            .emit();
    }

    /// Renders a macro path as written.
    pub(super) fn render_macro_path(&self, path: &MacroPath) -> String {
        let mut text = String::new();
        for (index, segment) in path.iter().enumerate() {
            if index > 0 {
                text.push_str("::");
            }
            text.push_str(self.interner.resolve(segment.name));
        }
        text
    }

    /// Resolves the macro a call names, reporting an unknown name.
    ///
    /// An unqualified call follows the ordinary name rules for the macro
    /// namespace: the current module, then the file's imports, its globs, and the
    /// package prelude. A qualified call resolves its module prefix the same way
    /// a module path is resolved, then looks the last segment up in that module,
    /// including the module's public re-exports.
    fn resolve_macro(&mut self, call: &MacroCall) -> Option<DefId> {
        let path = &call.path;
        let resolved = if path.segments.is_empty() {
            self.macro_def_lookup(path.root.name, path.root.name_span, true)
        } else {
            let segments: Vec<_> = path.iter().collect();
            // The prefix names modules; the last segment names the macro.
            let (first, rest) = segments.split_first()?;
            let (last, prefix) = rest.split_last()?;
            // The first segment names a module, a package alias, or an imported
            // module; the rest name child modules of it.
            let mut module = self.resolve_root_module(first.name, first.name_span);
            for segment in prefix {
                module = module.and_then(|module| self.hir.child_module(module, segment.name));
            }
            module.and_then(|module| {
                self.module_item(module, last.name, Namespace::Macro)
                    .map(|(definition, _)| definition)
            })
        };
        if resolved.is_none() {
            self.report_unresolved_macro(call.bang_span, path);
        }
        resolved
    }

    /// Expands `call` and returns the parsed fragment.
    ///
    /// Every kind mismatch is reported here, before any token is parsed, so a
    /// type call cannot reach an expression lowering and a statement call can
    /// only be lowered where statements exist.
    fn expand(&mut self, call: &MacroCall, expected: MacroKind) -> Option<seal_parser::Fragment> {
        let definition = self.resolve_macro(call)?;
        let macro_def = self.hir.macro_def(definition)?.clone();
        if macro_def.kind != expected {
            let position = position_name(expected);
            self.error(
                WRONG_POSITION,
                call.bang_span,
                format!(
                    "a `{}` macro cannot be used as {position}",
                    macro_def.kind.as_str()
                ),
            )
            .help(format!(
                "this position needs a `{}` macro; declare it with `-> {}`",
                expected.as_str(),
                expected.as_str()
            ))
            .emit();
            return None;
        }
        let arguments: &[TokenTree] = match &call.args {
            TokenTree::Group { tokens, .. } => tokens,
            single => std::slice::from_ref(single),
        };
        let mut budget = seal_expand::Budget::new(seal_expand::Limits::LANGUAGE);
        let expansion = self.expander.expand(
            &macro_def.definition,
            arguments,
            SyntaxContextId::ROOT,
            call.span,
            None,
            &mut budget,
        );
        let expansion = match expansion {
            Ok(expansion) => expansion,
            Err(error) => {
                self.error(error.code(), error.span(), error.message())
                    .emit();
                return None;
            }
        };
        self.hir.push_expansion(crate::ExpansionRecord {
            definition,
            call_span: call.span,
            ctx: expansion.ctx,
            mark: expansion.mark,
            trace: expansion.trace,
            kind: expected,
        });
        Some(parse_fragment(
            FragmentKind::of_macro(expected),
            &expansion.tokens,
            self.dcx,
            self.interner,
        ))
    }

    /// Lowers an expression-position call.
    pub(super) fn lower_macro_expr(&mut self, call: &MacroCall) -> crate::HirExprId {
        let Some(fragment) = self.expand(call, MacroKind::Expr) else {
            return self.hir.push_expr(Expr {
                kind: crate::ExprKind::Error,
                span: call.span,
            });
        };
        let FragmentRoot::Expr(expr) = fragment.root else {
            unreachable!("an expression macro expands to an expression fragment")
        };
        self.with_ast(AstRef::owned(fragment.ast), |this| this.lower_expr(expr))
    }

    /// Lowers a type-position call.
    pub(super) fn lower_macro_type(&mut self, call: &MacroCall) -> seal_ty::TyId {
        let Some(fragment) = self.expand(call, MacroKind::Ty) else {
            return self.hir.ty_ctxt_mut().error_ty();
        };
        let FragmentRoot::Type(ty) = fragment.root else {
            unreachable!("a type macro expands to a type fragment")
        };
        self.with_ast(AstRef::owned(fragment.ast), |this| this.lower_type(ty))
    }

    /// Lowers a pattern-position call.
    pub(super) fn lower_macro_pattern(&mut self, call: &MacroCall) -> super::patterns::RawPattern {
        let Some(fragment) = self.expand(call, MacroKind::Pat) else {
            return super::patterns::RawPattern {
                kind: super::patterns::RawPatternKind::Error,
                span: call.span,
            };
        };
        let FragmentRoot::Pattern(pattern) = fragment.root else {
            unreachable!("a pattern macro expands to a pattern fragment")
        };
        self.with_ast(AstRef::owned(fragment.ast), |this| {
            this.build_raw_pattern(pattern)
        })
    }

    /// Lowers a statement-position call into the statements it produces.
    ///
    /// A statement macro expands to a statement list, not to one statement, so
    /// the caller splices the list into the enclosing block. Every produced
    /// statement is lowered in the block's scope, which is what makes a binding
    /// written by the macro visible to the rest of the block.
    pub(super) fn lower_macro_statements(
        &mut self,
        call: &MacroCall,
    ) -> Option<Vec<crate::HirStmtId>> {
        let fragment = self.expand(call, MacroKind::Stmt)?;
        let FragmentRoot::Stmts(statements) = fragment.root else {
            unreachable!("a statement macro expands to a statement fragment")
        };
        Some(self.with_ast(AstRef::owned(fragment.ast), |this| {
            statements
                .into_iter()
                .map(|statement| this.lower_stmt(statement))
                .collect()
        }))
    }
}

/// Names the position a kind is used in, for the wrong-position diagnostic.
fn position_name(kind: MacroKind) -> &'static str {
    match kind {
        MacroKind::Expr => "an expression",
        MacroKind::Ty => "a type",
        MacroKind::Pat => "a pattern",
        MacroKind::Stmt => "a statement",
        MacroKind::Item => "an item",
    }
}
