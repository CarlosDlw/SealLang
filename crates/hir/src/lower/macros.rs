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

use super::Lowering;
use super::ast_ref::AstRef;
use crate::expr::Expr;

/// The code for a macro path that names no macro in scope.
pub(super) const UNKNOWN_MACRO: ErrorCode = seal_error_codes::E2220;

/// The code for a call in a position its macro does not produce.
pub(super) const WRONG_POSITION: ErrorCode = seal_error_codes::E2221;

impl<'a> Lowering<'a> {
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
        let resolved = self.macro_binding(call, true);
        if resolved.is_none() {
            self.report_unresolved_macro(call.bang_span, &call.path);
        }
        resolved
    }

    /// Resolves the macro a call names, optionally reporting a missing module
    /// prefix.
    ///
    /// Item expansion resolves quietly because a name that does not exist yet
    /// may be produced by a later round; the fixed point reports at the end.
    pub(super) fn macro_binding(&mut self, call: &MacroCall, report: bool) -> Option<DefId> {
        let path = &call.path;
        let ctx = path.segments.last().unwrap_or(&path.root).ctx;
        let site = self.resolve_site(ctx);
        self.with_resolve_site(site, |this| {
            if path.segments.is_empty() {
                return this.macro_def_lookup(path.root.name, path.root.name_span, report, ctx);
            }
            let segments: Vec<_> = path.iter().collect();
            // The prefix names modules; the last segment names the macro.
            let (first, rest) = segments.split_first()?;
            let (last, prefix) = rest.split_last()?;
            // The first segment names a module, a package alias, or an
            // imported module; the rest name child modules of it.
            let mut module = if report {
                this.resolve_root_module(first.name, first.name_span, ctx)
            } else {
                this.quiet_root_module(first.name, ctx)
            };
            for segment in prefix {
                module = module.and_then(|module| this.hir.child_module(module, segment.name));
            }
            module.and_then(|module| {
                this.module_item(module, last.name, Namespace::Macro)
                    .map(|(definition, _)| definition)
            })
        })
    }

    /// Expands `call` and returns the parsed fragment together with the trace
    /// its body is lowered under.
    ///
    /// Every kind mismatch is reported here, before any token is parsed, so a
    /// type call cannot reach an expression lowering and a statement call can
    /// only be lowered where statements exist.
    fn expand(&mut self, call: &MacroCall, expected: MacroKind) -> Option<ExpandedFragment> {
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
        let caller_ctx = call.path.segments.last().unwrap_or(&call.path.root).ctx;
        let fingerprint = argument_fingerprint(arguments);
        if let Some(chain) = self.expansion_cycle(definition, fingerprint) {
            self.report_expansion_cycle(&chain, call.path.span);
            return None;
        }
        let limit = seal_expand::Limits::LANGUAGE.expansion_depth;
        if self.expansion_stack.len() >= limit {
            self.error(
                seal_error_codes::E2224,
                call.path.span,
                format!("macro expansion is nested more than {limit} levels deep"),
            )
            .help("split the macro into smaller ones, or stop the recursion with another rule")
            .emit();
            return None;
        }
        self.warn_deprecated(definition, call.path.span);
        let parent = self.expansion_traces.last().copied();
        if self.expansion_stack.is_empty() {
            // A failed top-level expansion can leave its budget behind; a new
            // top-level expansion starts with a fresh one.
            self.expansion_budget = None;
        }
        if self.expansion_budget.is_none() {
            self.expansion_budget = Some(seal_expand::Budget::new(seal_expand::Limits::LANGUAGE));
        }
        let mut budget = self
            .expansion_budget
            .take()
            .expect("the budget is installed just above");
        let expansion = self.expander.expand(
            &macro_def.definition,
            arguments,
            caller_ctx,
            call.span,
            parent,
            &mut budget,
        );
        self.expansion_budget = Some(budget);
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
            arguments: fingerprint,
        });
        let fragment = parse_fragment(
            FragmentKind::of_macro(expected),
            &expansion.tokens,
            self.dcx,
            self.interner,
        );
        self.expansion_stack.push((definition, fingerprint));
        Some(ExpandedFragment {
            fragment,
            trace: expansion.trace,
            definition,
        })
    }

    /// Returns the active expansions that repeat `definition` with the same
    /// arguments, ending with `definition`, when the call is a cycle.
    fn expansion_cycle(
        &self,
        definition: DefId,
        fingerprint: seal_hash::Fingerprint,
    ) -> Option<Vec<DefId>> {
        let start = self
            .expansion_stack
            .iter()
            .position(|(def, arguments)| *def == definition && *arguments == fingerprint)?;
        let mut chain: Vec<DefId> = self.expansion_stack[start..]
            .iter()
            .map(|(def, _)| *def)
            .collect();
        chain.push(definition);
        Some(chain)
    }

    /// Reports `E2226` with the call order of the cycle.
    pub(super) fn report_expansion_cycle(&mut self, chain: &[DefId], span: Span) {
        let names: Vec<String> = chain
            .iter()
            .map(|def| {
                let name = self.hir.definitions().name(*def);
                self.interner.resolve(name).to_owned()
            })
            .collect();
        self.error(
            seal_error_codes::E2226,
            span,
            format!(
                "the macro expansion does not terminate: {}",
                names.join(" -> ")
            ),
        )
        .help("make the recursive call use different arguments, or stop it with another rule")
        .emit();
    }

    /// Lowers one expansion's fragment as the current tree.
    ///
    /// The trace becomes the parent of every call the body makes, and the cycle
    /// frame stays active until the body finishes. The budget is dropped when
    /// the outermost expansion ends.
    fn with_expansion_body<R>(
        &mut self,
        expansion: ExpandedFragment,
        lower: impl FnOnce(&mut Self, FragmentRoot) -> R,
    ) -> R {
        let ExpandedFragment {
            fragment,
            trace,
            definition,
        } = expansion;
        // The body is now inside `definition`: a call that spells its name is a
        // recursive call, and a token of its template may reach the siblings of
        // the unit that declared it. The previous values are restored on every
        // return path, including after a nested expansion.
        let saved_macro = self.self_macro;
        let saved_scope = self.fragment_scope;
        self.self_macro = Some(definition);
        let group = self
            .hir
            .macro_def(definition)
            .and_then(|macro_def| macro_def.group);
        self.fragment_scope = group.map(|group| {
            let unit = &self.files[group];
            super::FragmentScope {
                module: unit.module,
                package: unit.package,
                file: unit.file_index,
                ctx: unit.ctx,
            }
        });
        self.expansion_traces.push(trace);
        let previous = std::mem::replace(&mut self.ast, AstRef::owned(fragment.ast));
        let result = lower(self, fragment.root);
        self.ast = previous;
        self.self_macro = saved_macro;
        self.fragment_scope = saved_scope;
        self.expansion_traces.pop();
        self.expansion_stack.pop();
        if self.expansion_stack.is_empty() {
            self.expansion_budget = None;
        }
        result
    }

    /// Lowers an expression-position call.
    pub(super) fn lower_macro_expr(&mut self, call: &MacroCall) -> crate::HirExprId {
        let Some(expansion) = self.expand(call, MacroKind::Expr) else {
            return self.hir.push_expr(Expr {
                kind: crate::ExprKind::Error,
                span: call.span,
            });
        };
        self.with_expansion_body(expansion, |this, root| {
            let FragmentRoot::Expr(expr) = root else {
                unreachable!("an expression macro expands to an expression fragment")
            };
            this.lower_expr(expr)
        })
    }

    /// Lowers a type-position call.
    pub(super) fn lower_macro_type(&mut self, call: &MacroCall) -> seal_ty::TyId {
        let Some(expansion) = self.expand(call, MacroKind::Ty) else {
            return self.hir.ty_ctxt_mut().error_ty();
        };
        self.with_expansion_body(expansion, |this, root| {
            let FragmentRoot::Type(ty) = root else {
                unreachable!("a type macro expands to a type fragment")
            };
            this.lower_type(ty)
        })
    }

    /// Lowers a pattern-position call.
    pub(super) fn lower_macro_pattern(&mut self, call: &MacroCall) -> super::patterns::RawPattern {
        let Some(expansion) = self.expand(call, MacroKind::Pat) else {
            return super::patterns::RawPattern {
                kind: super::patterns::RawPatternKind::Error,
                span: call.span,
            };
        };
        self.with_expansion_body(expansion, |this, root| {
            let FragmentRoot::Pattern(pattern) = root else {
                unreachable!("a pattern macro expands to a pattern fragment")
            };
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
        let expansion = self.expand(call, MacroKind::Stmt)?;
        Some(self.with_expansion_body(expansion, |this, root| {
            let FragmentRoot::Stmts(statements) = root else {
                unreachable!("a statement macro expands to a statement fragment")
            };
            statements
                .into_iter()
                .map(|statement| this.lower_stmt(statement))
                .collect()
        }))
    }
}

/// What one successful expansion hands to the body lowering.
struct ExpandedFragment {
    /// The parsed tokens, in the declared output grammar.
    fragment: seal_parser::Fragment,
    /// The trace every call inside the body names as its parent.
    trace: seal_expand::TraceId,
    /// The macro whose template the body is.
    definition: DefId,
}

/// Fingerprints the tokens a call passes, ignoring spans and contexts.
///
/// The engine records the same fingerprint on its trace, so cycle detection and
/// the trace agree on what "the same arguments" means.
pub(super) fn argument_fingerprint(arguments: &[TokenTree]) -> seal_hash::Fingerprint {
    let tokens = seal_expand::flatten(arguments);
    seal_expand::argument_fingerprint(&seal_expand::Input::new(tokens))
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
