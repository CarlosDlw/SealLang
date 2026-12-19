//! Lowering `quote!` templates inside a macro body.
//!
//! A template is not an expansion: it is a value the body builds, one stream at
//! a time. A maximal run of literal tokens becomes one `quote_text` call, and a
//! hole becomes `quote_join` over the value's `to_stream` conversion, so the
//! lowering's depth is proportional to the number of runs and holes rather than
//! to the template's length.
//!
//! The constructors are resolved by name in the macro prelude, the module a body
//! sees and an ordinary body does not. A name that is missing is `E2314`: the
//! surface and the compiler would disagree, and a silently unresolved call is a
//! worse outcome than the error.
//!
//! The template's literal tokens are lexed by the kernel when the macro runs, so
//! they carry the invocation's context and the run's span. Nothing here resolves
//! a template name in the caller's scope; a hole does resolve, because a hole is
//! an expression of the body, written where the body can read it.

use crate::body::BodyKind;
use crate::{Expr, ExprKind, HirExprId, Namespace, Res};
use seal_ast::{MacroCall, TokenTree};
use seal_lexer::TokenKind;
use seal_span::Span;

impl super::Lowering<'_> {
    /// Returns whether `call` is the `quote!` builtin at this site.
    ///
    /// A macro with that name in scope wins: resolution runs first, so the
    /// builtin only applies when the call names no macro at all.
    pub(super) fn is_quote_builtin(&mut self, call: &MacroCall) -> bool {
        if !call.path.segments.is_empty() {
            return false;
        }
        if self.interner.resolve(call.path.root.name) != "quote" {
            return false;
        }
        self.macro_binding(call, false).is_none()
    }

    /// Returns whether the template stands where it can run when the macro runs.
    ///
    /// A template lowers into constructor calls, so it needs a function body: a
    /// constant or static initializer is evaluated before the expansion and
    /// cannot call them. Without a body at all, as in a type-level expression,
    /// there is nothing for the constructors to run in either.
    pub(super) fn quote_can_run(&self) -> bool {
        self.body_frames
            .last()
            .is_some_and(|body| !matches!(body.kind, BodyKind::Const | BodyKind::Static { .. }))
    }

    /// Reports `quote!` in an initializer, where the constructors cannot run.
    pub(super) fn report_quote_in_initializer(&mut self, call: &MacroCall) {
        self.error(
            seal_error_codes::E2314,
            call.path.span,
            "`quote!` cannot be evaluated in a constant or static initializer",
        )
        .help("build the template in the macro body; an initializer runs before the expansion does")
        .emit();
    }

    /// Reports `quote!` written where no macro body is being lowered.
    pub(super) fn report_quote_outside_body(&mut self, call: &MacroCall) {
        self.error(
            seal_error_codes::E2314,
            call.path.span,
            "`quote!` is only usable inside a `@supermacro` body",
        )
        .help(
            "move the template into the macro definition, or build the stream with `TokenStream` operations",
        )
        .emit();
    }

    /// Lowers `quote!` in a macro body into token-construction calls.
    ///
    /// Every failure is reported where it happened and lowers to an error
    /// expression, so the pass continues and a second mistake still surfaces.
    pub(super) fn lower_quote(&mut self, call: &MacroCall) -> HirExprId {
        let trees: &[TokenTree] = match &call.args {
            TokenTree::Group { tokens, .. } => tokens,
            single => std::slice::from_ref(single),
        };
        let mut stream: Option<HirExprId> = None;
        let mut run: Vec<TokenTree> = Vec::new();
        if self.walk_quote(trees, &mut run, &mut stream, 0).is_none() {
            return self.quote_error(call);
        }
        self.flush_quote_run(&mut run, &mut stream);
        match stream {
            Some(stream) => stream,
            // `quote!{}` is a valid, empty template.
            None => match self.quote_call("quote_empty", Vec::new(), call.args.span()) {
                Some(empty) => empty,
                None => self.quote_error(call),
            },
        }
    }

    /// Walks the template, flattening groups into the run they belong to.
    ///
    /// Delimiters are tokens too: a group contributes its open token, its
    /// content, and its close token, so a hole nested inside `{ ... }` still
    /// splices in place. The emitted stream is a token list, so the delimiters
    /// regroup themselves when the expansion is parsed.
    fn walk_quote(
        &mut self,
        trees: &[TokenTree],
        run: &mut Vec<TokenTree>,
        stream: &mut Option<HirExprId>,
        depth: usize,
    ) -> Option<()> {
        let mut index = 0;
        while index < trees.len() {
            match &trees[index] {
                TokenTree::Group {
                    open,
                    close,
                    tokens,
                    ..
                } => {
                    run.push(TokenTree::Token(*open));
                    self.walk_quote(tokens, run, stream, depth + 1)?;
                    run.push(TokenTree::Token(*close));
                    index += 1;
                }
                TokenTree::Token(hash) if hash.kind == TokenKind::Hash => {
                    self.flush_quote_run(run, stream);
                    index += 1;
                    match trees.get(index) {
                        // `#( #values )<separator>*` repeats over a list of
                        // streams: one element per iteration, the separator
                        // between them.
                        Some(TokenTree::Group { tokens, .. }) => {
                            index =
                                self.walk_quote_repetition(trees, index, tokens, stream, depth)?;
                        }
                        Some(TokenTree::Token(hole)) => {
                            let TokenKind::Ident(name) = hole.kind else {
                                self.report_quote_hole_error(
                                    hole.span,
                                    "a `quote!` hole must name a value in scope",
                                );
                                return None;
                            };
                            let value = self.quote_hole(name, hole)?;
                            let spliced = self.push_expr(Expr {
                                kind: ExprKind::MethodCall {
                                    receiver: value,
                                    name: self.interner.intern("to_stream"),
                                    name_span: hole.span,
                                    generic_args: None,
                                    args: Vec::new(),
                                    trait_ref: None,
                                },
                                span: hole.span,
                            });
                            let left = stream.take();
                            // A splice inside a group must stay inside it: a
                            // flat stream with an extra closer would close the
                            // template's group early and rebalance outside.
                            *stream = Some(self.quote_join(
                                left,
                                spliced,
                                hole.span,
                                hole.span,
                                depth > 0,
                            ));
                            index += 1;
                        }
                        None => {
                            self.report_quote_hole_error(
                                hash.span,
                                "a `#` in a template must be followed by the value to splice",
                            );
                            return None;
                        }
                    }
                }
                // `$name` is the declarative template's capture syntax. Reusing
                // it here would silently splice something else, so the template
                // reports the sigil instead of guessing.
                TokenTree::Token(dollar) if dollar.kind == TokenKind::Dollar => {
                    self.report_quote_hole_error(
                        dollar.span,
                        "a `quote!` hole is written `#`, not `$`",
                    );
                    return None;
                }
                tree => {
                    run.push(tree.clone());
                    index += 1;
                }
            }
        }
        Some(())
    }

    /// Lowers `#( #values )<separator><terminal>` into a repetition call.
    ///
    /// The body is one hole naming a `StreamList`: the list is the driver, and
    /// the separator (the tokens between the closing parenthesis and the
    /// terminal, empty when there are none) goes between iterations. The
    /// terminal states how many elements are allowed: `*` takes any number,
    /// `+` needs at least one, and `?` takes at most one and no separator. A body
    /// with anything else in it is refused instead of being flattened into one
    /// splice, which is what keeps the iteration's shape readable.
    ///
    /// Returns the index just past the terminal.
    fn walk_quote_repetition(
        &mut self,
        trees: &[TokenTree],
        group: usize,
        inner: &[TokenTree],
        stream: &mut Option<HirExprId>,
        depth: usize,
    ) -> Option<usize> {
        let [TokenTree::Token(hash), TokenTree::Token(hole)] = inner else {
            let span = inner.first().map_or_else(Span::default, TokenTree::span);
            self.report_quote_hole_error(
                span,
                "a repetition body must be one hole naming a `StreamList`",
            );
            return None;
        };
        if hash.kind != TokenKind::Hash {
            self.report_quote_hole_error(
                hash.span,
                "a repetition body must be one hole naming a `StreamList`",
            );
            return None;
        }
        let TokenKind::Ident(name) = hole.kind else {
            self.report_quote_hole_error(hole.span, "a repetition hole must name a value in scope");
            return None;
        };
        let value = self.quote_hole(name, hole)?;
        let mut cursor = group + 1;
        let terminal = loop {
            match trees.get(cursor) {
                Some(TokenTree::Token(token)) if is_repetition_terminal(token.kind) => {
                    // `*` and `+` can also be a separator: in `#( #values )+*`
                    // the repetition ends with `*` and `+` separates. The
                    // terminal is then the last of the run, which keeps the
                    // reading the template's author wrote instead of stopping
                    // early. `?` is never a separator: the postfix operators of
                    // the code around the template come right after it, so a
                    // skipped `?` would swallow them.
                    let followed = token.kind != TokenKind::Question
                        && matches!(
                            trees.get(cursor + 1),
                            Some(TokenTree::Token(next)) if is_repetition_terminal(next.kind)
                        );
                    if followed {
                        cursor += 1;
                        continue;
                    }
                    break token;
                }
                None => {
                    self.report_quote_hole_error(
                        hole.span,
                        "a repetition ends with `*`, `+`, or `?`, after its separator",
                    );
                    return None;
                }
                Some(_) => cursor += 1,
            }
        };
        // The separator is what stands between the body and the terminal: `,` in
        // `#( #values ),*`, nothing in `#( #values )*`. The printer adds a
        // trailing newline, so the token count, not the text, says whether the
        // template wrote one. The separator is a template run of its own, so it
        // is lexed here and carries the span of the tokens it names.
        let has_separator = cursor > group + 1;
        let separator_span = match trees.get(group + 1) {
            Some(first) if has_separator => first.span().cover(trees[cursor - 1].span()),
            _ => hole.span,
        };
        let separator = seal_expand::print_tree(&trees[group + 1..cursor], &self.interner);
        let separator = self.push_expr(Expr {
            kind: ExprKind::Lit(seal_ast::Literal::Str(self.interner.intern(&separator))),
            span: separator_span,
        });
        let separator = self.quote_call("quote_text", vec![separator], separator_span)?;
        let (function, mut arguments) = match terminal.kind {
            TokenKind::Plus => ("quote_repeat_one_or_more", vec![value]),
            TokenKind::Question => ("quote_repeat_optional", vec![value]),
            _ => ("quote_repeat", vec![value]),
        };
        if terminal.kind == TokenKind::Question && has_separator {
            self.report_quote_hole_error(terminal.span, "a `?` repetition takes no separator");
            return None;
        }
        if terminal.kind != TokenKind::Question {
            arguments.push(separator);
        }
        let repeated = self.quote_call(function, arguments, hole.span)?;
        let left = stream.take();
        *stream = Some(self.quote_join(left, repeated, hole.span, hole.span, depth > 0));
        Some(cursor + 1)
    }

    /// Lowers a maximal run of literal tokens into one `quote_text` call.
    fn flush_quote_run(&mut self, run: &mut Vec<TokenTree>, stream: &mut Option<HirExprId>) {
        let Some(first) = run.first() else {
            return;
        };
        let span = first.span().cover(run[run.len() - 1].span());
        // The text lexes back to the same tokens: the printer separates tokens
        // with the spaces the lexer needs, and reproduces delimiters.
        let text = seal_expand::print_tree(run, &self.interner);
        run.clear();
        let literal = self.push_expr(Expr {
            kind: ExprKind::Lit(seal_ast::Literal::Str(self.interner.intern(&text))),
            span,
        });
        let Some(run_stream) = self.quote_call("quote_text", vec![literal], span) else {
            return;
        };
        let left = stream.take();
        *stream = Some(self.quote_join(left, run_stream, span, span, false));
    }

    /// Resolves the value a hole names, reporting a name that is not in scope.
    ///
    /// The hole is written in the template, so it resolves in the template's own
    /// context: a name the body could not see where the template stands is not a
    /// splice, and treating it as one would capture the caller's binding.
    fn quote_hole(
        &mut self,
        name: seal_symbol::Symbol,
        hole: &seal_lexer::Token,
    ) -> Option<HirExprId> {
        // `resolve_in` reports a name that resolves to nothing, with the ordinary
        // unresolved-name diagnostic: a hole that names nothing is the same
        // mistake as an expression that names nothing, so it is not reported
        // twice.
        let res = self.resolve_in(name, hole.ctx, hole.span)?;
        Some(self.push_expr(Expr {
            kind: ExprKind::Path {
                res,
                args: None,
                function_args: None,
            },
            span: hole.span,
        }))
    }

    /// Builds `quote_join(left, right)`, or `right` when there is no left side.
    ///
    /// `inside_group` picks the checked join: a splice that lands inside a
    /// template group must be balanced, or its tokens would close the group and
    /// rebalance outside. Template runs are joined unchecked because they are
    /// the group's own delimiters and are balanced as a whole.
    fn quote_join(
        &mut self,
        left: Option<HirExprId>,
        right: HirExprId,
        span: seal_span::Span,
        whole: seal_span::Span,
        inside_group: bool,
    ) -> HirExprId {
        let left = match left {
            Some(left) => left,
            None if !inside_group => return right,
            None => match self.quote_call("quote_empty", Vec::new(), span) {
                Some(empty) => empty,
                None => {
                    return self.push_expr(Expr {
                        kind: ExprKind::Error,
                        span: whole,
                    });
                }
            },
        };
        let function = if inside_group {
            "quote_join_in_group"
        } else {
            "quote_join"
        };
        match self.quote_call(function, vec![left, right], span) {
            Some(joined) => joined,
            None => self.push_expr(Expr {
                kind: ExprKind::Error,
                span: whole,
            }),
        }
    }

    /// Resolves one constructor in the macro prelude and calls it.
    fn quote_call(
        &mut self,
        name: &str,
        args: Vec<HirExprId>,
        span: seal_span::Span,
    ) -> Option<HirExprId> {
        let Some(module) = self.macro_prelude else {
            self.error(
                seal_error_codes::E2314,
                span,
                "`quote!` is only usable inside a `@supermacro` body",
            )
            .emit();
            return None;
        };
        let name = self.interner.intern(name);
        let Some((definition, _)) = self.module_item(module, name, Namespace::Value) else {
            self.error(
                seal_error_codes::E2314,
                span,
                "`quote!` needs the token constructors, and this compilation has no prelude for them",
            )
            .help("compile with the standard library, which provides `quote_text` and `quote_join`")
            .emit();
            return None;
        };
        let callee = self.push_expr(Expr {
            kind: ExprKind::Path {
                res: Res::Function(definition),
                args: None,
                function_args: None,
            },
            span,
        });
        Some(self.push_expr(Expr {
            kind: ExprKind::Call { callee, args },
            span,
        }))
    }

    /// Reports a template hole the lowering cannot build.
    fn report_quote_hole_error(&mut self, span: seal_span::Span, message: &str) {
        self.error(seal_error_codes::E2314, span, message)
            .help("splice `#name`, where `name` is a `TokenStream`, `Token`, `Ident`, `Literal`, or `Path`")
            .emit();
    }

    /// Lowers a failed template to an error expression over the whole call.
    fn quote_error(&mut self, call: &MacroCall) -> HirExprId {
        self.push_expr(Expr {
            kind: ExprKind::Error,
            span: call.span,
        })
    }
}

/// Returns whether a token kind states how many times a repetition runs.
fn is_repetition_terminal(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Star | TokenKind::Plus | TokenKind::Question
    )
}
