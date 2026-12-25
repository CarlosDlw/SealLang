//! Blocks and statements.

use seal_ast::{
    BlockId, CaptureKind, ConstDecl, ExprId, ExprKind, ForSource, PatternId, PatternKind,
    StaticDecl, StmtId,
};
use seal_error_codes as codes;
use seal_lexer::TokenKind;
use seal_span::Span;

use crate::parser::Parser;

/// The result of parsing one statement form.
///
/// A final expression without `;` is a block tail; a fragment turns the tail
/// into an expression statement.
enum ParseStatement {
    /// A complete statement.
    Stmt(StmtId),
    /// The last expression of a block.
    Tail(ExprId),
}

impl Parser<'_> {
    /// Parses a braced block. A missing opening brace becomes an empty block and
    /// leaves recovery to the caller.
    pub(crate) fn parse_block(&mut self) -> BlockId {
        let open = self.current_span();
        if !self.expect(TokenKind::LBrace, "`{`") {
            let span = self.current_span();
            return self.builder.push_block(span, Vec::new(), None);
        }

        // A block owns its braces, so its statements and tail may use struct
        // literals and nested block expressions even when the block sits inside
        // an `if` condition that suppresses them.
        let allowed = self.struct_literal_allowed;
        self.struct_literal_allowed = true;
        let generic_close_stop = std::mem::take(&mut self.generic_close_stop);
        self.suspend += 1;

        let (statements, tail) = self.parse_statement_list();
        self.suspend -= 1;
        self.generic_close_stop = generic_close_stop;

        let close = if self.at(TokenKind::RBrace) {
            self.bump();
            self.previous_span()
        } else {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `}}` to close this block, found {found}"),
            )
            .help("add the missing `}`")
            .emit();
            self.current_span()
        };
        self.struct_literal_allowed = allowed;
        let span = open.cover(close);
        self.builder.push_block(span, statements, tail)
    }

    /// Parses statements until `}`, end of input, or a fragment boundary.
    ///
    /// The returned tail is the final expression of a block. A fragment parses
    /// the same statement forms without braces, which is what a `stmt` capture
    /// and a `stmt` macro template need; the caller decides what to do with a
    /// tail there.
    pub(crate) fn parse_statement_list(&mut self) -> (Vec<StmtId>, Option<ExprId>) {
        let mut statements: Vec<StmtId> = Vec::new();
        let mut tail = None;
        while !self.at(TokenKind::RBrace) && !self.is_eof() && !self.stopped() {
            let before = self.consumed;
            match self.parse_statement() {
                ParseStatement::Stmt(statement) => statements.push(statement),
                ParseStatement::Tail(expr) => {
                    tail = Some(expr);
                    break;
                }
            }
            self.ensure_progress(before);
        }
        (statements, tail)
    }

    /// Returns `true` when the current token is a `stmt` template hole.
    fn at_statement_hole(&self) -> bool {
        matches!(
            self.current_kind(),
            TokenKind::Ident(symbol) if self.hole_kind(symbol) == Some(CaptureKind::Stmt)
        )
    }

    /// Consumes one `stmt` template hole as a placeholder statement.
    fn parse_statement_hole(&mut self) -> StmtId {
        let token = self.current();
        if let TokenKind::Ident(symbol) = token.kind {
            let _ = self.check_hole(symbol, token.span, &[CaptureKind::Stmt]);
        }
        self.bump();
        self.builder.push_error_stmt(token.span)
    }

    /// Parses exactly one statement, without consuming the next one.
    pub(crate) fn parse_one_statement(&mut self) -> StmtId {
        match self.parse_statement() {
            ParseStatement::Stmt(statement) => statement,
            ParseStatement::Tail(expr) => {
                let span = self.builder.ast().expr(expr).span;
                self.builder.push_expr_stmt(span, expr)
            }
        }
    }

    /// Dispatches the statement forms shared by blocks and statement fragments.
    fn parse_statement(&mut self) -> ParseStatement {
        if self.at(TokenKind::Let) {
            ParseStatement::Stmt(self.parse_let())
        } else if self.at(TokenKind::Const) {
            ParseStatement::Stmt(self.parse_const_stmt())
        } else if self.at(TokenKind::Static) {
            ParseStatement::Stmt(self.parse_static_stmt())
        } else if self.at(TokenKind::Return) {
            ParseStatement::Stmt(self.parse_return())
        } else if self.at(TokenKind::While) {
            ParseStatement::Stmt(self.parse_while())
        } else if self.at(TokenKind::For) {
            ParseStatement::Stmt(self.parse_for())
        } else if self.at(TokenKind::Break) {
            ParseStatement::Stmt(self.parse_break())
        } else if self.at(TokenKind::Continue) {
            ParseStatement::Stmt(self.parse_continue())
        } else if self.at_extern_item() {
            let start = self.current_span();
            self.error(
                codes::E3092,
                start,
                "an `extern` declaration cannot be a statement",
            )
            .help("declare external items at file scope")
            .emit();
            self.skip_declaration();
            let span = start.cover(self.previous_span());
            ParseStatement::Stmt(self.builder.push_error_stmt(span))
        } else if self.at_statement_hole() {
            ParseStatement::Stmt(self.parse_statement_hole())
        } else if self.macro_definition_ahead() {
            let start = self.current_span();
            self.error(
                codes::E1001,
                start,
                "expected a statement, found a macro definition",
            )
            .help("define the macro at file scope")
            .emit();
            self.skip_declaration();
            let span = start.cover(self.previous_span());
            ParseStatement::Stmt(self.builder.push_error_stmt(span))
        } else {
            self.parse_expression_statement()
        }
    }

    /// Parses an expression statement, or a block tail when nothing follows it.
    fn parse_expression_statement(&mut self) -> ParseStatement {
        let before = self.consumed;
        // A block-like expression in statement position stands alone: a token on
        // the next line starts a new statement, so `if c { }` followed by `*r` is
        // not a multiplication.
        let expr = if self.at(TokenKind::If)
            || self.at(TokenKind::Match)
            || self.at(TokenKind::Unsafe)
            || self.at(TokenKind::LBrace)
        {
            self.parse_prefix()
        } else {
            self.parse_expr(0)
        };
        let expr_span = self.builder.ast().expr(expr).span;
        if self.eat(TokenKind::Semicolon) {
            let span = expr_span.cover(self.previous_span());
            return ParseStatement::Stmt(self.builder.push_expr_stmt(span, expr));
        }
        if self.at(TokenKind::RBrace) || self.is_eof() || self.stopped() {
            return ParseStatement::Tail(expr);
        }
        if matches!(
            self.builder.ast().expr(expr).kind,
            ExprKind::If { .. }
                | ExprKind::IfLet { .. }
                | ExprKind::Match { .. }
                | ExprKind::Block(_)
                | ExprKind::Unsafe(_)
        ) {
            // Block-like expressions are statements without a `;`.
            return ParseStatement::Stmt(self.builder.push_expr_stmt(expr_span, expr));
        }
        let found = self.describe(self.current_kind());
        self.error(
            codes::E1002,
            self.current_span(),
            format!("expected `;` after this expression, found {found}"),
        )
        .help("end the statement with `;`, or make it the last expression in the block")
        .emit();
        if self.consumed == before {
            self.recover_statement();
        }
        ParseStatement::Stmt(self.builder.push_expr_stmt(expr_span, expr))
    }

    fn parse_let(&mut self) -> StmtId {
        let keyword = self.bump();
        let pattern = self.parse_let_pattern();
        let pattern_span = self.builder.ast().pattern(pattern).span;
        let ty = if self.eat(TokenKind::Colon) {
            Some(self.parse_type())
        } else {
            None
        };
        let init = if self.eat(TokenKind::Eq) {
            Some(self.parse_expr(0))
        } else {
            None
        };
        let mut else_block = None;
        let mut saw_else = false;
        if self.at(TokenKind::Else) {
            saw_else = true;
            let else_token = self.bump();
            if init.is_none() {
                self.error(
                    codes::E1022,
                    else_token.span,
                    "`let ... else` requires an initializer",
                )
                .help("write `let pattern = value else { ... };`")
                .emit();
            }
            if self.at(TokenKind::LBrace) {
                else_block = Some(self.parse_block());
            } else if init.is_some() {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `{{` after `let ... else`, found {found}"),
                )
                .help("write the failure handler as a braced block: `else { ... }`")
                .emit();
                let span = self.current_span();
                else_block = Some(self.builder.push_block(span, Vec::new(), None));
            }
        }

        if ty.is_none() && init.is_none() && !saw_else {
            self.error(
                codes::E1007,
                pattern_span.cover(self.previous_span()),
                "`let` binding needs a type or an initializer",
            )
            .help("write `let x: i32;` or `let x = value;`")
            .emit();
        }

        if !self.eat(TokenKind::Semicolon) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `;` after the `let` binding, found {found}"),
            )
            .help("bindings are statements, so they end with `;`")
            .emit();
        }

        let span = keyword.span.cover(self.previous_span());
        self.builder.push_let(span, pattern, ty, init, else_block)
    }

    /// Parses the pattern of a `let` binding, preserving the binding-name
    /// diagnostic for a reserved keyword or a dangling `mut`.
    fn parse_let_pattern(&mut self) -> PatternId {
        let token = self.current();
        if matches!(
            token.kind,
            TokenKind::Dollar | TokenKind::Hash | TokenKind::Backtick(_)
        ) {
            let span = token.span;
            self.reject_sigil();
            return self.builder.push_pattern(PatternKind::Error, span);
        }
        if matches!(token.kind, TokenKind::Mut) {
            match self.peek_kind() {
                Some(TokenKind::Ident(_)) => return self.parse_pattern(),
                _ => {
                    self.bump();
                    let next = self.current();
                    let found = self.describe(next.kind);
                    self.error(
                        codes::E1005,
                        next.span,
                        format!("expected a binding name, found {found}"),
                    )
                    .help("identifiers start with a letter or `_`")
                    .emit();
                    return self.builder.push_pattern(PatternKind::Error, token.span);
                }
            }
        }
        if matches!(
            token.kind,
            TokenKind::Func
                | TokenKind::Struct
                | TokenKind::Enum
                | TokenKind::Impl
                | TokenKind::Trait
                | TokenKind::Dyn
                | TokenKind::For
                | TokenKind::In
                | TokenKind::If
                | TokenKind::Else
                | TokenKind::Let
                | TokenKind::Move
                | TokenKind::While
                | TokenKind::Match
                | TokenKind::Break
                | TokenKind::Continue
                | TokenKind::Return
                | TokenKind::Where
                | TokenKind::As
                | TokenKind::Const
                | TokenKind::Static
                | TokenKind::Unsafe
        ) {
            let found = self.describe(token.kind);
            let help = match token.kind.spelling() {
                Some(keyword) => {
                    format!("`{keyword}` is a reserved keyword; rename the identifier")
                }
                None => "identifiers start with a letter or `_`".to_owned(),
            };
            self.error(
                codes::E1005,
                token.span,
                format!("expected a binding name, found {found}"),
            )
            .help(help)
            .emit();
            self.bump();
            return self.builder.push_pattern(PatternKind::Error, token.span);
        }
        self.parse_pattern()
    }

    /// Parses a block-scope `const` declaration.
    ///
    /// A `const func` is a file-scope item, so it is reported as `E1014` and
    /// skipped instead of being attached to the block.
    fn parse_const_stmt(&mut self) -> StmtId {
        let keyword = self.bump();
        if self.at(TokenKind::Func) {
            let span = self.recover_local_item(keyword.span, "const func");
            return self.builder.push_error_stmt(span);
        }
        self.reject_const_mut();
        let declaration = self.parse_value_decl("const");
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_const_stmt(
            span,
            ConstDecl {
                name: declaration.name,
                name_span: declaration.name_span,
                name_ctx: declaration.name_ctx,
                ty: declaration.ty,
                init: declaration.init,
            },
        )
    }

    /// Parses a block-scope `static` declaration.
    fn parse_static_stmt(&mut self) -> StmtId {
        let keyword = self.bump();
        if self.at(TokenKind::Func) {
            let span = self.recover_local_item(keyword.span, "static func");
            return self.builder.push_error_stmt(span);
        }
        let mutable = self.eat(TokenKind::Mut);
        self.reject_extra_mut();
        let declaration = self.parse_value_decl("static");
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_static_stmt(
            span,
            StaticDecl {
                name: declaration.name,
                name_span: declaration.name_span,
                name_ctx: declaration.name_ctx,
                mutable,
                ty: declaration.ty,
                init: declaration.init,
            },
        )
    }

    fn parse_while(&mut self) -> StmtId {
        let keyword = self.bump();
        if self.eat(TokenKind::Let) {
            let pattern = self.parse_match_pattern();
            if !self.eat(TokenKind::Eq) {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `=` after the `while let` pattern, found {found}"),
                )
                .help("write `while let pattern = value { ... }`")
                .emit();
            }
            let scrutinee = self.parse_condition();
            let body = self.parse_block();
            let span = keyword.span.cover(self.previous_span());
            return self.builder.push_while_let(span, pattern, scrutinee, body);
        }

        let condition = self.parse_condition();
        let body = self.parse_block();
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_while(span, condition, body)
    }

    fn parse_for(&mut self) -> StmtId {
        let keyword = self.bump();
        let pattern = self.parse_match_pattern();
        if !self.eat(TokenKind::In) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `in` after the loop pattern, found {found}"),
            )
            .help("write `for value in iterable { ... }`")
            .emit();
        }
        let source = self.parse_for_source();
        let body = self.parse_block();
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_for(span, pattern, source, body)
    }

    /// Parses the iterable of a `for` loop.
    ///
    /// A `{` after the iterable starts the loop body, not a struct literal, so
    /// struct literals in the header need parentheses exactly as in a condition.
    fn parse_for_source(&mut self) -> ForSource {
        let allowed = self.struct_literal_allowed;
        self.struct_literal_allowed = false;
        let start = self.parse_expr(0);
        let source = if self.at(TokenKind::DotDot) || self.at(TokenKind::DotDotEq) {
            let inclusive = self.eat(TokenKind::DotDotEq);
            if !inclusive {
                self.bump();
            }
            let end = if self.at(TokenKind::LBrace) || self.is_eof() {
                self.error(
                    codes::E1011,
                    self.current_span(),
                    "expected an end expression after the range operator",
                )
                .help("write `for value in start..end { ... }`")
                .emit();
                self.builder.push_expr(ExprKind::Error, self.current_span())
            } else {
                self.parse_expr(0)
            };
            ForSource::Range {
                start,
                end,
                inclusive,
            }
        } else {
            ForSource::Expr(start)
        };
        self.struct_literal_allowed = allowed;
        source
    }

    fn parse_break(&mut self) -> StmtId {
        let span = self.finish_loop_control("break");
        self.builder.push_break(span)
    }

    fn parse_continue(&mut self) -> StmtId {
        let span = self.finish_loop_control("continue");
        self.builder.push_continue(span)
    }

    /// Consumes a `break`/`continue` keyword and its required semicolon.
    fn finish_loop_control(&mut self, keyword: &str) -> Span {
        let token = self.bump();
        if !self.eat(TokenKind::Semicolon) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `;` after `{keyword}`, found {found}"),
            )
            .help(format!("end the `{keyword}` with `;`"))
            .emit();
        }
        token.span.cover(self.previous_span())
    }

    fn parse_return(&mut self) -> StmtId {
        let keyword = self.bump();
        let value = if self.at(TokenKind::Semicolon) || self.at(TokenKind::RBrace) || self.is_eof()
        {
            None
        } else {
            Some(self.parse_expr(0))
        };
        if !self.eat(TokenKind::Semicolon) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `;` after `return`, found {found}"),
            )
            .help("end the `return` with `;`")
            .emit();
        }
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_return(span, value)
    }

    /// Skips to the next statement boundary after an unrecoverable prefix.
    ///
    /// A keyword or `;` ends the statement only at the outermost delimiter
    /// depth: one inside `(...)`, `[...]`, or `{...}` belongs to the nested
    /// expression and must be consumed with it. An unmatched closer at depth
    /// zero is consumed so recovery always advances, while a `}` at depth zero
    /// closes the enclosing block and is left for the block parser.
    fn recover_statement(&mut self) {
        let mut parens = 0usize;
        let mut brackets = 0usize;
        let mut braces = 0usize;
        while !self.is_eof() {
            let outermost = parens == 0 && brackets == 0 && braces == 0;
            match self.current_kind() {
                TokenKind::LParen => {
                    parens += 1;
                    self.bump();
                }
                TokenKind::LBracket => {
                    brackets += 1;
                    self.bump();
                }
                TokenKind::LBrace => {
                    braces += 1;
                    self.bump();
                }
                TokenKind::RParen => {
                    parens = parens.saturating_sub(1);
                    self.bump();
                }
                TokenKind::RBracket => {
                    brackets = brackets.saturating_sub(1);
                    self.bump();
                }
                TokenKind::RBrace if braces == 0 => break,
                TokenKind::RBrace => {
                    braces -= 1;
                    self.bump();
                }
                TokenKind::Semicolon if outermost => break,
                TokenKind::Let
                | TokenKind::Return
                | TokenKind::While
                | TokenKind::For
                | TokenKind::Break
                | TokenKind::Continue
                | TokenKind::If
                    if outermost =>
                {
                    break;
                }
                _ => {
                    self.bump();
                }
            }
        }
        if parens == 0 && brackets == 0 && braces == 0 {
            self.eat(TokenKind::Semicolon);
        }
    }
}
