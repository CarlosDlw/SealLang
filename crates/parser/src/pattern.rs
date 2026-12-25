//! `match` expressions and patterns.
//!
//! Patterns are parsed by a small recursive-descent grammar. `|` binds loosest,
//! so `Some(0) | Some(1)` is one alternative list, and `@` binds tighter than
//! `|`, so `n @ 1..=5 | other` has two alternatives whose first binds `n`.
//! Enum field patterns recurse through the same entry point.

use seal_ast::{
    BindingRef, CaptureKind, ExprId, ExprKind, MatchArm, NamedPatternField, PathSegment, PatternId,
    PatternKind, PatternLiteral, VariantPatternFields,
};
use seal_error_codes as codes;
use seal_lexer::{NumericSuffix, TokenKind};
use seal_span::Span;

use crate::parser::{MAX_DEPTH, Parser};

impl Parser<'_> {
    /// Parses `match scrutinee { pattern [if guard] => body, ... }`.
    pub(crate) fn parse_match_expr(&mut self, start: Span) -> ExprId {
        if self.depth >= MAX_DEPTH {
            return self.depth_error_expr(start);
        }
        self.depth += 1;

        let _ = self.bump();
        // The arm list starts with `{`, so `Name { ... }` and a block in the
        // scrutinee need parentheses, exactly like an `if` condition.
        let allowed = self.struct_literal_allowed;
        self.struct_literal_allowed = false;
        let scrutinee = self.parse_expr(0);
        self.struct_literal_allowed = allowed;

        let _ = self.expect(TokenKind::LBrace, "`{` to start the match arms");
        // Arm bodies own their braces: a `{` after `=>` is a block expression,
        // even when the match itself sits in a position that suppresses one.
        let saved = self.struct_literal_allowed;
        self.struct_literal_allowed = true;
        let mut arms = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.is_eof() {
            let before = self.consumed;
            let pattern = self.parse_match_pattern();
            let pattern_span = self.builder.ast().pattern(pattern).span;
            let guard = if self.eat(TokenKind::If) {
                Some(self.parse_expr(0))
            } else {
                None
            };
            let _ = self.expect(TokenKind::FatArrow, "`=>` after the match pattern");
            let body = self.parse_expr(0);
            let body_is_block = matches!(self.builder.ast().expr(body).kind, ExprKind::Block(_));
            let body_span = self.builder.ast().expr(body).span;
            let span = pattern_span.cover(body_span);
            arms.push(MatchArm {
                pattern,
                guard,
                body,
                span,
            });

            if self.eat(TokenKind::Comma) {
                continue;
            }
            if self.at(TokenKind::RBrace) || self.is_eof() {
                break;
            }
            // A braced body closes the arm on its own, so the next arm may
            // follow the closing brace without a comma.
            if body_is_block && can_start_pattern(self.current_kind()) {
                continue;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` between match arms, found {found}"),
            )
            .help("separate match arms with `,`")
            .emit();
            if !can_start_pattern(self.current_kind()) {
                break;
            }
            self.ensure_progress(before);
        }
        self.struct_literal_allowed = saved;
        let _ = self.expect(TokenKind::RBrace, "`}` to close the match");
        // An empty arm list is valid syntax: type checking accepts it exactly
        // when the scrutinee type is uninhabited and reports `E3032` otherwise.

        self.depth -= 1;
        let span = start.cover(self.previous_span());
        self.builder
            .push_expr(ExprKind::Match { scrutinee, arms }, span)
    }

    /// Parses one pattern, including top-level `|` alternatives.
    pub(crate) fn parse_pattern(&mut self) -> PatternId {
        self.parse_pattern_with_or(true)
    }

    /// Parses one pattern without top-level `|` alternatives.
    ///
    /// Used where `|` is a delimiter, as in a closure parameter list.
    /// Parenthesized patterns suspend this restriction because they parse their
    /// own contents through [`Parser::parse_pattern`].
    pub(crate) fn parse_single_pattern(&mut self) -> PatternId {
        self.parse_pattern_with_or(false)
    }

    /// Parses one match arm pattern, including top-level alternatives.
    pub(crate) fn parse_match_pattern(&mut self) -> PatternId {
        self.parse_pattern_with_or(true)
    }

    fn parse_pattern_with_or(&mut self, allow_or: bool) -> PatternId {
        let start = self.current_span();
        if self.stopped() {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1011,
                start,
                format!("expected a pattern, found {found}"),
            )
            .help("write a pattern such as `_`, a binding name, or a variant pattern")
            .emit();
            return self.builder.push_pattern(PatternKind::Error, start);
        }
        if self.depth >= MAX_DEPTH {
            self.report_depth(start);
            if !self.is_eof() {
                self.bump();
            }
            let span = start.cover(self.previous_span());
            return self.builder.push_pattern(PatternKind::Error, span);
        }
        self.depth += 1;

        let mut alternatives = vec![self.parse_primary_pattern()];
        while allow_or && !self.stopped() && self.eat(TokenKind::Pipe) {
            alternatives.push(self.parse_primary_pattern());
        }
        if self.at(TokenKind::Question) {
            let token = self.bump();
            self.error(
                codes::E1011,
                token.span,
                "`?` is an expression operator, not a pattern suffix",
            )
            .help("write `_` or a binding; propagation belongs in the expression")
            .emit();
        }
        self.depth -= 1;

        let first = alternatives[0];
        if alternatives.len() == 1 {
            return first;
        }
        let first_span = self.builder.ast().pattern(first).span;
        let last_span = self
            .builder
            .ast()
            .pattern(*alternatives.last().expect("at least two alternatives"))
            .span;
        self.builder
            .push_pattern(PatternKind::Or(alternatives), first_span.cover(last_span))
    }

    fn parse_primary_pattern(&mut self) -> PatternId {
        let token = self.current();
        if self.macro_call_ahead() {
            return match self.parse_macro_call() {
                Some(call) => self.builder.push_macro_call_pattern(call.span, call),
                None => self.builder.push_pattern(PatternKind::Error, token.span),
            };
        }
        match token.kind {
            TokenKind::Ident(symbol) if self.interner.resolve(symbol) == "_" => {
                self.bump();
                self.builder.push_pattern(PatternKind::Wildcard, token.span)
            }
            TokenKind::Ident(symbol)
                if self.interner.resolve(symbol) == "ref" && self.ref_modifier_ahead() =>
            {
                self.parse_modified_binding_pattern()
            }
            TokenKind::Mut => self.parse_modified_binding_pattern(),
            TokenKind::Amp => {
                self.bump();
                let mutable = self.eat(TokenKind::Mut);
                let pattern = self.parse_primary_pattern();
                let span = token.span.cover(self.builder.ast().pattern(pattern).span);
                self.builder
                    .push_pattern(PatternKind::Reference { mutable, pattern }, span)
            }
            TokenKind::AndAnd => {
                self.bump();
                let inner_mutable = self.eat(TokenKind::Mut);
                let inner = self.parse_primary_pattern();
                let inner_span = token.span.cover(self.builder.ast().pattern(inner).span);
                let inner = self.builder.push_pattern(
                    PatternKind::Reference {
                        mutable: inner_mutable,
                        pattern: inner,
                    },
                    inner_span,
                );
                self.builder.push_pattern(
                    PatternKind::Reference {
                        mutable: false,
                        pattern: inner,
                    },
                    inner_span,
                )
            }
            TokenKind::Ident(symbol) => {
                let _ = self.check_hole(
                    symbol,
                    token.span,
                    &[
                        CaptureKind::Pat,
                        CaptureKind::Ident,
                        CaptureKind::Path,
                        CaptureKind::Literal,
                    ],
                );
                self.bump();
                if self.eat(TokenKind::ColonColon) {
                    // A variant path may name a module prefix before the enum:
                    // `core::option::Option::Some` keeps every leading segment
                    // so resolution can follow the module chain.
                    let mut rest = Vec::new();
                    loop {
                        let (segment_name, segment_span) =
                            self.expect_ident("a variant name after `::`");
                        let segment_ctx = self.previous_ctx;
                        rest.push(PathSegment {
                            name: segment_name,
                            name_span: segment_span,
                            ctx: segment_ctx,
                            args: None,
                        });
                        if !self.eat(TokenKind::ColonColon) {
                            break;
                        }
                    }
                    let fields = self.parse_variant_pattern_fields();
                    let span = token.span.cover(self.previous_span());
                    let (type_segment, name_segment) = if rest.len() == 1 {
                        let name = rest.pop().expect("one segment after the root");
                        (
                            PathSegment {
                                name: symbol,
                                name_span: token.span,
                                ctx: token.ctx,
                                args: None,
                            },
                            name,
                        )
                    } else {
                        let name = rest.pop().expect("the variant segment");
                        let type_segment = rest.pop().expect("the type segment");
                        rest.insert(
                            0,
                            PathSegment {
                                name: symbol,
                                name_span: token.span,
                                ctx: token.ctx,
                                args: None,
                            },
                        );
                        (type_segment, name)
                    };
                    self.builder.push_pattern(
                        PatternKind::Variant {
                            path: rest,
                            type_name: type_segment.name,
                            type_span: type_segment.name_span,
                            type_ctx: type_segment.ctx,
                            name: name_segment.name,
                            name_ctx: name_segment.ctx,
                            name_span: name_segment.name_span,
                            fields,
                        },
                        span,
                    )
                } else if self.eat(TokenKind::At) {
                    let subpattern = self.parse_primary_pattern();
                    let span = token
                        .span
                        .cover(self.builder.ast().pattern(subpattern).span);
                    self.builder.push_pattern(
                        PatternKind::Binding {
                            name: symbol,
                            name_span: token.span,
                            ctx: token.ctx,
                            mutable: false,
                            by_ref: None,
                            pattern: Some(subpattern),
                        },
                        span,
                    )
                } else if self.at(TokenKind::LBrace) {
                    self.parse_struct_pattern(symbol, token.span, token.ctx)
                } else if self.at(TokenKind::LParen) {
                    let fields = self.parse_variant_pattern_fields();
                    let span = token.span.cover(self.previous_span());
                    self.builder.push_pattern(
                        PatternKind::Path {
                            name: symbol,
                            name_span: token.span,
                            ctx: token.ctx,
                            fields,
                        },
                        span,
                    )
                } else {
                    self.builder.push_pattern(
                        PatternKind::Path {
                            name: symbol,
                            name_span: token.span,
                            ctx: token.ctx,
                            fields: VariantPatternFields::Unit,
                        },
                        token.span,
                    )
                }
            }
            TokenKind::Int { value, suffix, .. } => {
                self.bump();
                let suffix = self.suffix(suffix);
                let literal = PatternLiteral::Int {
                    value,
                    negative: false,
                    suffix,
                };
                self.finish_scalar_pattern(literal, token.span)
            }
            TokenKind::Float { value, suffix } => {
                self.bump();
                let suffix = self.suffix(suffix);
                let literal = PatternLiteral::Float { value, suffix };
                self.finish_scalar_pattern(literal, token.span)
            }
            TokenKind::Char(value) => {
                self.bump();
                self.finish_scalar_pattern(PatternLiteral::Char(value), token.span)
            }
            TokenKind::Byte(value) => {
                self.bump();
                self.finish_scalar_pattern(
                    PatternLiteral::Int {
                        value: u128::from(value),
                        negative: false,
                        suffix: self.suffix(Some(NumericSuffix::U8)),
                    },
                    token.span,
                )
            }
            TokenKind::True | TokenKind::False => {
                self.bump();
                let literal = PatternLiteral::Bool(token.kind == TokenKind::True);
                self.builder
                    .push_pattern(PatternKind::Literal(literal), token.span)
            }
            TokenKind::Minus => {
                self.bump();
                let next = self.current();
                match next.kind {
                    TokenKind::Int { value, suffix, .. } => {
                        self.bump();
                        let suffix = self.suffix(suffix);
                        let span = token.span.cover(next.span);
                        self.finish_scalar_pattern(
                            PatternLiteral::Int {
                                value,
                                negative: true,
                                suffix,
                            },
                            span,
                        )
                    }
                    TokenKind::Float { value, suffix } => {
                        self.bump();
                        let suffix = self.suffix(suffix);
                        let span = token.span.cover(next.span);
                        self.finish_scalar_pattern(
                            PatternLiteral::Float {
                                value: -value,
                                suffix,
                            },
                            span,
                        )
                    }
                    _ => {
                        let found = self.describe(next.kind);
                        self.error(
                            codes::E1011,
                            token.span.cover(next.span),
                            format!("expected a number after `-`, found {found}"),
                        )
                        .help("write a numeric literal pattern, such as `-1`")
                        .emit();
                        if !self.is_eof() {
                            self.bump();
                        }
                        self.builder.push_pattern(
                            PatternKind::Error,
                            token.span.cover(self.previous_span()),
                        )
                    }
                }
            }
            TokenKind::LParen => {
                self.bump();
                if self.eat(TokenKind::RParen) {
                    let span = token.span.cover(self.previous_span());
                    self.builder
                        .push_pattern(PatternKind::Tuple(Vec::new()), span)
                } else {
                    let first = self.parse_match_pattern();
                    if self.eat(TokenKind::Comma) {
                        let mut elements = vec![first];
                        while !self.at(TokenKind::RParen) && !self.is_eof() {
                            let before = self.consumed;
                            elements.push(self.parse_match_pattern());
                            if self.eat(TokenKind::Comma) {
                                continue;
                            }
                            if self.at(TokenKind::RParen) || self.is_eof() {
                                break;
                            }
                            let found = self.describe(self.current_kind());
                            self.error(
                                codes::E1001,
                                self.current_span(),
                                format!("expected `,` or `)` in the tuple pattern, found {found}"),
                            )
                            .help("separate tuple element patterns with `,`")
                            .emit();
                            if !can_start_pattern(self.current_kind()) {
                                break;
                            }
                            self.ensure_progress(before);
                        }
                        let _ = self.expect(TokenKind::RParen, "`)` to close the tuple pattern");
                        let span = token.span.cover(self.previous_span());
                        self.builder
                            .push_pattern(PatternKind::Tuple(elements), span)
                    } else {
                        // `(pattern)` groups; it is not a one-element tuple.
                        let _ = self.expect(TokenKind::RParen, "`)` after the pattern");
                        first
                    }
                }
            }
            TokenKind::LBracket => self.parse_array_pattern(token.span),
            TokenKind::Str(_) => {
                self.error(
                    codes::E1011,
                    token.span,
                    "a string cannot be used as a pattern literal",
                )
                .help("bind the value with a name or use `_`")
                .emit();
                self.bump();
                self.builder.push_pattern(PatternKind::Error, token.span)
            }
            TokenKind::Question => {
                self.bump();
                self.error(
                    codes::E1011,
                    token.span,
                    "`?` is an expression operator, not a pattern",
                )
                .help("write `_` or a binding; propagation belongs in the expression")
                .emit();
                self.builder.push_pattern(PatternKind::Error, token.span)
            }
            _ => {
                let found = self.describe(token.kind);
                self.error(
                    codes::E1011,
                    token.span,
                    format!("expected a pattern, found {found}"),
                )
                .help(
                    "write `_`, a binding, a literal, a range, a struct pattern, or `Enum::Variant(...)`",
                )
                .emit();
                if !is_pattern_stop(token.kind) {
                    self.bump();
                }
                self.builder.push_pattern(PatternKind::Error, token.span)
            }
        }
    }

    /// Parses an optional `..=`/`..` range after a scalar literal.
    fn finish_scalar_pattern(&mut self, start: PatternLiteral, start_span: Span) -> PatternId {
        let inclusive = if self.at(TokenKind::DotDotEq) {
            self.bump();
            true
        } else if self.at(TokenKind::DotDot) {
            self.bump();
            false
        } else {
            return self
                .builder
                .push_pattern(PatternKind::Literal(start), start_span);
        };

        let end = self.parse_range_end();
        let span = start_span.cover(self.previous_span());
        match end {
            Some(end) => self.builder.push_pattern(
                PatternKind::Range {
                    start,
                    end,
                    inclusive,
                },
                span,
            ),
            None => self.builder.push_pattern(PatternKind::Error, span),
        }
    }

    /// Parses the literal after a range operator.
    fn parse_range_end(&mut self) -> Option<PatternLiteral> {
        let token = self.current();
        match token.kind {
            TokenKind::Int { value, suffix, .. } => {
                self.bump();
                let suffix = self.suffix(suffix);
                Some(PatternLiteral::Int {
                    value,
                    negative: false,
                    suffix,
                })
            }
            TokenKind::Float { value, suffix } => {
                self.bump();
                let suffix = self.suffix(suffix);
                Some(PatternLiteral::Float { value, suffix })
            }
            TokenKind::Char(value) => {
                self.bump();
                Some(PatternLiteral::Char(value))
            }
            TokenKind::Byte(value) => {
                self.bump();
                Some(PatternLiteral::Int {
                    value: u128::from(value),
                    negative: false,
                    suffix: self.suffix(Some(NumericSuffix::U8)),
                })
            }
            TokenKind::Minus => {
                self.bump();
                let next = self.current();
                match next.kind {
                    TokenKind::Int { value, suffix, .. } => {
                        self.bump();
                        let suffix = self.suffix(suffix);
                        Some(PatternLiteral::Int {
                            value,
                            negative: true,
                            suffix,
                        })
                    }
                    TokenKind::Float { value, suffix } => {
                        self.bump();
                        let suffix = self.suffix(suffix);
                        Some(PatternLiteral::Float {
                            value: -value,
                            suffix,
                        })
                    }
                    _ => {
                        let found = self.describe(next.kind);
                        self.error(
                            codes::E1011,
                            next.span,
                            format!("expected a number after `-` in the range, found {found}"),
                        )
                        .help("a range end must be a literal, such as `..=9`")
                        .emit();
                        if !self.is_eof() {
                            self.bump();
                        }
                        None
                    }
                }
            }
            _ => {
                let found = self.describe(token.kind);
                self.error(
                    codes::E1011,
                    token.span,
                    format!("expected a literal range end, found {found}"),
                )
                .help("write a literal endpoint, such as `0..=9`")
                .emit();
                None
            }
        }
    }

    /// Parses a struct pattern after its name, starting at `{`.
    fn parse_struct_pattern(
        &mut self,
        name: seal_symbol::Symbol,
        start: Span,
        ctx: seal_symbol::SyntaxContextId,
    ) -> PatternId {
        self.suspend += 1;
        let pattern = self.parse_struct_pattern_inner(name, start, ctx);
        self.suspend -= 1;
        pattern
    }

    fn parse_struct_pattern_inner(
        &mut self,
        name: seal_symbol::Symbol,
        start: Span,
        ctx: seal_symbol::SyntaxContextId,
    ) -> PatternId {
        let (fields, has_rest) = self.parse_named_pattern_fields();
        let span = start.cover(self.previous_span());
        self.builder.push_pattern(
            PatternKind::Struct {
                name,
                name_span: start,
                ctx,
                fields,
                has_rest,
            },
            span,
        )
    }

    /// Parses a braced named field list, including an optional trailing `..`.
    ///
    /// The list is shared by struct patterns and named variant patterns, so the
    /// rest rule is written once: `..` must be the last entry, and any field
    /// after it is reported before the parser skips to the closing brace.
    fn parse_named_pattern_fields(&mut self) -> (Vec<NamedPatternField>, bool) {
        self.suspend += 1;
        let fields = self.parse_named_pattern_fields_inner();
        self.suspend -= 1;
        fields
    }

    fn parse_named_pattern_fields_inner(&mut self) -> (Vec<NamedPatternField>, bool) {
        self.bump();
        let mut fields = Vec::new();
        let mut has_rest = false;
        while !self.at(TokenKind::RBrace) && !self.is_eof() {
            if self.at(TokenKind::DotDot) {
                let rest_span = self.current_span();
                self.bump();
                has_rest = true;
                let _ = self.eat(TokenKind::Comma);
                if !self.at(TokenKind::RBrace) && !self.is_eof() {
                    self.error(
                        codes::E1011,
                        rest_span,
                        "`..` must be the last entry in a pattern field list",
                    )
                    .help("move `..` to the end of the field list")
                    .emit();
                    let mut depth = 0usize;
                    while !self.is_eof() {
                        match self.current_kind() {
                            TokenKind::LBrace => {
                                depth += 1;
                                self.bump();
                            }
                            TokenKind::RBrace if depth == 0 => break,
                            TokenKind::RBrace => {
                                depth -= 1;
                                self.bump();
                            }
                            _ => {
                                self.bump();
                            }
                        }
                    }
                }
                break;
            }
            let before = self.consumed;
            let modifiers = self.parse_binding_modifiers();
            let (field_name, field_name_span) = self.expect_ident("a field name");
            let pattern = if self.eat(TokenKind::Colon) {
                if let Some((_, _, span)) = modifiers {
                    self.error(
                        codes::E2125,
                        span,
                        "binding modifiers apply to a shorthand field, not to `field: pattern`",
                    )
                    .help("move the modifier into the field pattern, as in `field: ref value`")
                    .emit();
                }
                self.parse_match_pattern()
            } else {
                let field_ctx = self.previous_ctx;
                let (mutable, by_ref) = modifiers
                    .map(|(mutable, by_ref, _)| (mutable, by_ref))
                    .unwrap_or((false, None));
                if self.at(TokenKind::At) {
                    let span = self.current_span();
                    self.error(
                        codes::E2125,
                        span,
                        "a shorthand field binding cannot have an `@` subpattern",
                    )
                    .help("write `field: name @ pattern` instead")
                    .emit();
                    self.bump();
                    let _ = self.parse_primary_pattern();
                }
                self.builder.push_pattern(
                    PatternKind::Binding {
                        name: field_name,
                        name_span: field_name_span,
                        ctx: field_ctx,
                        mutable,
                        by_ref,
                        pattern: None,
                    },
                    field_name_span,
                )
            };
            let pattern_span = self.builder.ast().pattern(pattern).span;
            fields.push(NamedPatternField {
                name: field_name,
                name_span: field_name_span,
                pattern,
                span: field_name_span.cover(pattern_span),
            });
            if self.eat(TokenKind::Comma) {
                continue;
            }
            if self.at(TokenKind::RBrace) || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` or `}}` in the pattern fields, found {found}"),
            )
            .help("separate field patterns with `,`")
            .emit();
            if !can_start_pattern(self.current_kind()) {
                break;
            }
            self.ensure_progress(before);
        }
        let _ = self.expect(TokenKind::RBrace, "`}` to close the pattern fields");
        (fields, has_rest)
    }

    /// Parses a fixed-size array pattern after its `[`.
    fn parse_array_pattern(&mut self, start: Span) -> PatternId {
        self.suspend += 1;
        let pattern = self.parse_array_pattern_inner(start);
        self.suspend -= 1;
        pattern
    }

    fn parse_array_pattern_inner(&mut self, start: Span) -> PatternId {
        self.bump();
        let mut prefix = Vec::new();
        let mut suffix = Vec::new();
        let mut has_rest = false;
        while !self.at(TokenKind::RBracket) && !self.is_eof() {
            let before = self.consumed;
            if self.at(TokenKind::DotDot) {
                self.bump();
                if has_rest {
                    self.error(
                        codes::E1011,
                        self.previous_span(),
                        "an array pattern can have only one `..`",
                    )
                    .help("remove the extra `..`")
                    .emit();
                } else {
                    has_rest = true;
                }
                if self.eat(TokenKind::Comma) {
                    continue;
                }
                if self.at(TokenKind::RBracket) {
                    break;
                }
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `,` or `]` after `..`, found {found}"),
                )
                .help("write `[first, .., last]`")
                .emit();
                if !can_start_pattern(self.current_kind()) {
                    break;
                }
                self.ensure_progress(before);
                continue;
            }
            if self.at(TokenKind::DotDotEq) {
                self.error(
                    codes::E1011,
                    self.current_span(),
                    "a rest pattern in an array is written `..`",
                )
                .help("`..=` ends a range pattern; use `..` to skip elements")
                .emit();
                self.bump();
                continue;
            }
            let pattern = self.parse_match_pattern();
            if has_rest {
                suffix.push(pattern);
            } else {
                prefix.push(pattern);
            }
            if self.eat(TokenKind::Comma) {
                continue;
            }
            if self.at(TokenKind::RBracket) || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` or `]` in the array pattern, found {found}"),
            )
            .help("separate element patterns with `,`")
            .emit();
            if !can_start_pattern(self.current_kind()) {
                break;
            }
            self.ensure_progress(before);
        }
        let _ = self.expect(TokenKind::RBracket, "`]` to close the array pattern");
        let span = start.cover(self.previous_span());
        self.builder.push_pattern(
            PatternKind::Array {
                prefix,
                has_rest,
                suffix,
            },
            span,
        )
    }

    /// Parses the optional field list after a variant name.
    fn parse_variant_pattern_fields(&mut self) -> VariantPatternFields {
        self.suspend += 1;
        let fields = self.parse_variant_pattern_fields_inner();
        self.suspend -= 1;
        fields
    }

    fn parse_variant_pattern_fields_inner(&mut self) -> VariantPatternFields {
        if self.at(TokenKind::LParen) {
            self.bump();
            let mut patterns = Vec::new();
            while !self.at(TokenKind::RParen) && !self.is_eof() {
                let before = self.consumed;
                patterns.push(self.parse_match_pattern());
                if self.eat(TokenKind::Comma) {
                    continue;
                }
                if self.at(TokenKind::RParen) || self.is_eof() {
                    break;
                }
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `,` or `)` in the pattern fields, found {found}"),
                )
                .help("separate field patterns with `,`")
                .emit();
                if !can_start_pattern(self.current_kind()) {
                    break;
                }
                self.ensure_progress(before);
            }
            let _ = self.expect(TokenKind::RParen, "`)` to close the pattern fields");
            return VariantPatternFields::Positional(patterns);
        }

        if self.at(TokenKind::LBrace) {
            let (fields, has_rest) = self.parse_named_pattern_fields();
            return VariantPatternFields::Named { fields, has_rest };
        }

        VariantPatternFields::Unit
    }
}

impl Parser<'_> {
    /// Returns `true` when the current `ref` identifier starts a binding
    /// modifier rather than a binding named `ref`.
    fn ref_modifier_ahead(&self) -> bool {
        matches!(
            self.peek_kind(),
            Some(TokenKind::Ident(_)) | Some(TokenKind::Mut)
        )
    }

    /// Parses the modifier sequence of a binding.
    ///
    /// The valid forms are `mut`, `ref`, and `ref mut`. Every other
    /// combination is reported once with a focused diagnostic, and recovery
    /// still produces a usable binding mode.
    fn parse_binding_modifiers(&mut self) -> Option<(bool, Option<BindingRef>, Span)> {
        let start = self.current_span();
        #[derive(Clone, Copy)]
        enum Modifier {
            Mut,
            Ref,
        }
        let mut sequence = Vec::new();
        loop {
            if self.at(TokenKind::Mut) {
                sequence.push(Modifier::Mut);
                self.bump();
            } else if self.at_ref_keyword() && self.ref_modifier_ahead() {
                sequence.push(Modifier::Ref);
                self.bump();
            } else {
                break;
            }
        }
        if sequence.is_empty() {
            return None;
        }
        let span = start.cover(self.previous_span());
        let mut mutable = false;
        let mut by_ref = None;
        let valid = match sequence.as_slice() {
            [Modifier::Mut] => {
                mutable = true;
                true
            }
            [Modifier::Ref] => {
                by_ref = Some(BindingRef::Shared);
                true
            }
            [Modifier::Ref, Modifier::Mut] => {
                by_ref = Some(BindingRef::Exclusive);
                true
            }
            _ => false,
        };
        if !valid {
            let written = sequence
                .iter()
                .map(|modifier| match modifier {
                    Modifier::Mut => "mut",
                    Modifier::Ref => "ref",
                })
                .collect::<Vec<_>>()
                .join(" ");
            let has_ref = sequence.iter().any(|m| matches!(m, Modifier::Ref));
            let has_mut = sequence.iter().any(|m| matches!(m, Modifier::Mut));
            if has_ref && has_mut {
                by_ref = Some(BindingRef::Exclusive);
            } else if has_ref {
                by_ref = Some(BindingRef::Shared);
            } else if has_mut {
                mutable = true;
            }
            let help = if has_ref && has_mut {
                "write `ref mut name` for an exclusive reference binding, or `mut name` for a mutable local"
            } else {
                "use `mut name`, `ref name`, or `ref mut name`"
            };
            self.error(
                codes::E2125,
                span,
                format!("invalid binding modifier combination `{written}`"),
            )
            .help(help)
            .emit();
        }
        Some((mutable, by_ref, span))
    }

    /// Reports whether the current token is the contextual `ref` keyword.
    fn at_ref_keyword(&self) -> bool {
        matches!(self.current_kind(), TokenKind::Ident(symbol) if self.interner.resolve(symbol) == "ref")
    }

    /// Parses `mut name`, `ref name`, `ref mut name`, and their `@` forms.
    fn parse_modified_binding_pattern(&mut self) -> PatternId {
        let start = self.current_span();
        let (mutable, by_ref, _) = self
            .parse_binding_modifiers()
            .expect("a modified binding starts with a modifier");
        let token = self.current();
        if let TokenKind::Ident(name) = token.kind
            && self.interner.resolve(name) != "_"
        {
            self.bump();
            let pattern = if self.eat(TokenKind::At) {
                Some(self.parse_primary_pattern())
            } else {
                None
            };
            let span = start.cover(self.previous_span());
            return self.builder.push_pattern(
                PatternKind::Binding {
                    name,
                    name_span: token.span,
                    ctx: token.ctx,
                    mutable,
                    by_ref,
                    pattern,
                },
                span,
            );
        }
        if matches!(token.kind, TokenKind::Ident(_)) {
            self.bump();
        }
        let found = self.describe(token.kind);
        self.error(
            codes::E2125,
            token.span,
            format!("a binding modifier must be followed by a binding name, found {found}"),
        )
        .help("write a name after the modifier, as in `mut value` or `ref value`")
        .emit();
        let span = start.cover(self.previous_span());
        self.builder.push_pattern(PatternKind::Error, span)
    }
}

fn is_pattern_stop(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Eof
            | TokenKind::FatArrow
            | TokenKind::Eq
            | TokenKind::Colon
            | TokenKind::Else
            | TokenKind::Semicolon
            | TokenKind::Comma
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace
    )
}

pub(crate) fn can_start_pattern(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Ident(_)
            | TokenKind::Int { .. }
            | TokenKind::Float { .. }
            | TokenKind::Char(_)
            | TokenKind::Byte(_)
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Minus
            | TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::Amp
            | TokenKind::AndAnd
            | TokenKind::Mut
            | TokenKind::Str(_)
            | TokenKind::Error
    )
}
