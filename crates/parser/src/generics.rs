//! Generic parameter lists, type arguments, bounds, and where clauses.

use seal_ast::{
    BoundKind, GenericArg, GenericArgs, GenericParamId, GenericParamKind, GenericParams,
    PathSegment, Region, RegionOutlives, RegionParamDecl, TraitPath, TypeKind, TypePath,
    WhereClause, WherePredicate,
};
use seal_error_codes as codes;
use seal_lexer::{Token, TokenKind};
use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};

/// A name together with the module segments written before it.
struct QualifiedName {
    /// The segments before the name, in source order; empty for a bare name.
    segments: Vec<PathSegment>,
    name: Symbol,
    name_span: Span,
    ctx: SyntaxContextId,
}

use crate::parser::Parser;
use crate::types::can_start_type;

impl Parser<'_> {
    /// Parses a generic parameter list when one follows, anchored at the current
    /// token when absent.
    pub(crate) fn parse_generic_params(&mut self) -> GenericParams {
        let start = self.current_span();
        if !self.eat(TokenKind::Lt) {
            return GenericParams::empty(start);
        }

        if self.at_generic_close() {
            let _ = self.eat_gt();
            let span = start.cover(self.previous_span());
            self.error(
                codes::E1002,
                span,
                "a generic parameter list cannot be empty",
            )
            .help("write at least one parameter, such as `<T>`")
            .emit();
            return GenericParams {
                regions: Vec::new(),
                params: Vec::new(),
                span,
            };
        }

        let mut regions = Vec::new();
        let mut params = Vec::new();
        loop {
            if self.at_generic_close() || self.is_eof() {
                break;
            }
            let before = self.consumed;
            if matches!(self.current_kind(), TokenKind::Lifetime(_)) {
                if !params.is_empty() {
                    self.error(
                        codes::E1002,
                        self.current_span(),
                        "region parameters must come before type parameters",
                    )
                    .help("move `<'a, ...>` before the type parameters of this list")
                    .emit();
                }
                regions.push(self.parse_region_param());
            } else {
                params.push(self.parse_generic_param());
            }

            if self.eat(TokenKind::Comma) {
                if self.at_generic_close() || self.is_eof() {
                    break;
                }
                continue;
            }
            if self.at_generic_close() || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` or `>` in the generic parameter list, found {found}"),
            )
            .help("separate generic parameters with `,`")
            .emit();
            if !matches!(self.current_kind(), TokenKind::Ident(_)) {
                break;
            }
            self.ensure_progress(before);
        }

        let close = if self.eat_gt() {
            self.previous_span()
        } else {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `>` to close the generic parameter list, found {found}"),
            )
            .help("add the missing `>`")
            .emit();
            self.current_span()
        };
        let span = start.cover(close);
        GenericParams {
            regions,
            params,
            span,
        }
    }

    /// Parses one region name, such as `'a`, `'_`, or `'static`.
    ///
    /// A malformed region is reported and replaced with a name the lowering can
    /// still resolve, so the rest of the signature stays checkable.
    pub(crate) fn parse_region(&mut self) -> Region {
        let token = self.current();
        match token.kind {
            TokenKind::Lifetime(name) => {
                self.bump();
                Region {
                    name,
                    span: token.span,
                    ctx: token.ctx,
                }
            }
            _ => {
                let found = self.describe(token.kind);
                self.error(
                    codes::E1002,
                    token.span,
                    format!("expected a region name, found {found}"),
                )
                .help("write a region such as `'a`, `'_`, or `'static`")
                .emit();
                Region::new(Symbol::EMPTY, token.span)
            }
        }
    }

    /// Parses one declared region parameter, its inline outlives bounds, and its
    /// span.
    pub(crate) fn parse_region_param(&mut self) -> RegionParamDecl {
        let token = self.current();
        let (name, name_span, ctx) = match token.kind {
            TokenKind::Lifetime(name) => {
                self.bump();
                (name, token.span, token.ctx)
            }
            _ => {
                let found = self.describe(token.kind);
                self.error(
                    codes::E1002,
                    token.span,
                    format!("expected a region parameter, found {found}"),
                )
                .help("write a region parameter such as `'a`")
                .emit();
                (Symbol::EMPTY, token.span, token.ctx)
            }
        };
        let mut bounds = Vec::new();
        if self.eat(TokenKind::Colon) {
            loop {
                bounds.push(self.parse_region());
                if !self.eat(TokenKind::Plus) {
                    break;
                }
            }
        }
        let span = name_span.cover(self.previous_span());
        RegionParamDecl {
            name,
            name_span,
            ctx,
            bounds,
            span,
        }
    }

    /// Parses one generic parameter: a type parameter or a `const` parameter.
    pub(crate) fn parse_generic_param(&mut self) -> GenericParamId {
        if self.at(TokenKind::Const) {
            let const_span = self.current_span();
            self.bump();
            let (name, name_span, name_ctx) = self.expect_name("a const parameter name");
            let _ = self.expect(
                TokenKind::Colon,
                "`:` and a scalar type after the const parameter name",
            );
            let ty = self.parse_type();
            // The parameter span covers `const`, the name, and the scalar
            // type, never the default, so syntax extents and diagnostics show
            // the whole declaration prefix.
            let span = const_span.cover(self.previous_span());
            let default = if self.eat(TokenKind::Eq) {
                self.generic_close_stop += 1;
                let default = self
                    .parse_const_expr("const parameter default", codes::E1002)
                    .0;
                self.generic_close_stop -= 1;
                Some(default)
            } else {
                None
            };
            return self.builder.push_generic_param(
                name,
                name_span,
                name_ctx,
                GenericParamKind::Const { ty, default },
                span,
            );
        }
        let (name, name_span, name_ctx) = self.expect_name("a generic parameter name");
        let bounds = if self.eat(TokenKind::Colon) {
            self.parse_bounds()
        } else {
            Vec::new()
        };
        // The parameter span covers the name and its bounds, never the default,
        // so a bound diagnostic on a type alias keeps its span.
        let span = name_span.cover(self.previous_span());
        let default = if self.eat(TokenKind::Eq) {
            Some(self.parse_type())
        } else {
            None
        };
        self.builder.push_generic_param(
            name,
            name_span,
            name_ctx,
            GenericParamKind::Type { bounds, default },
            span,
        )
    }

    /// Parses an angle-bracketed type argument list when one follows.
    pub(crate) fn parse_optional_generic_args(&mut self) -> Option<GenericArgs> {
        if self.at(TokenKind::Lt) {
            self.parse_generic_args()
        } else {
            None
        }
    }

    /// Parses `<Type, ...>` and returns the argument list.
    ///
    /// An empty list is diagnosed but still represented, so callers can keep
    /// lowering through the rest of the item.
    pub(crate) fn parse_generic_args(&mut self) -> Option<GenericArgs> {
        self.suspend += 1;
        self.generic_close_stop += 1;
        let arguments = self.parse_generic_args_inner();
        self.generic_close_stop -= 1;
        self.suspend -= 1;
        arguments
    }

    fn parse_generic_args_inner(&mut self) -> Option<GenericArgs> {
        if !self.eat(TokenKind::Lt) {
            return None;
        }
        let start = self.previous_span();

        if self.at_generic_close() {
            let _ = self.eat_gt();
            let span = start.cover(self.previous_span());
            self.error(
                codes::E1002,
                span,
                "a generic argument list cannot be empty",
            )
            .help("remove the `<>`, or supply at least one type argument")
            .emit();
            return Some(GenericArgs::new(Vec::new(), span));
        }

        let mut regions = Vec::new();
        let mut args = Vec::new();
        let mut bindings = Vec::new();
        let mut reported_separator = false;
        let mut seen_binding = false;
        loop {
            if self.at_generic_close() || self.is_eof() {
                break;
            }
            let before = self.consumed;
            if matches!(self.current_kind(), TokenKind::Lifetime(_)) {
                if !args.is_empty() || seen_binding {
                    self.error(
                        codes::E1002,
                        self.current_span(),
                        "region arguments must come before type arguments",
                    )
                    .help("move `<'a, ...>` before the type arguments of this list")
                    .emit();
                }
                regions.push(self.parse_region());
            } else if self.at_assoc_binding() {
                seen_binding = true;
                bindings.push(self.parse_assoc_binding());
            } else if self.at_assoc_bound_misuse() {
                seen_binding = true;
                self.parse_assoc_bound_misuse();
            } else {
                if seen_binding {
                    // Bindings follow the positional arguments, so a type after
                    // one is a grammar error the parser reports instead of
                    // silently reordering the list.
                    self.error(
                        codes::E1002,
                        self.current_span(),
                        "an associated-type binding must follow every type argument",
                    )
                    .help("move the type argument before the first `Name = Type` binding")
                    .emit();
                }
                if matches!(
                    self.current_kind(),
                    TokenKind::Int { .. }
                        | TokenKind::Char(_)
                        | TokenKind::True
                        | TokenKind::False
                        | TokenKind::Minus
                        | TokenKind::LBrace
                ) {
                    let (expr, _) = self.parse_const_arg_expr();
                    args.push(GenericArg::Const(expr));
                } else {
                    args.push(GenericArg::Type(self.parse_type()));
                }
            }

            if self.eat(TokenKind::Comma) {
                if self.at_generic_close() || self.is_eof() {
                    break;
                }
                continue;
            }
            if self.at_generic_close() || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` or `>` in the type argument list, found {found}"),
            )
            .help("separate type arguments with `,`")
            .emit();
            reported_separator = true;
            if !can_start_type(self.current_kind()) {
                break;
            }
            self.ensure_progress(before);
        }

        let close = if self.eat_gt() {
            self.previous_span()
        } else {
            // A closing delimiter already produced the targeted "expected `,`
            // or `>`" message; repeating it as a missing `>` only adds noise.
            let already_explained = reported_separator
                && matches!(self.current_kind(), TokenKind::RParen | TokenKind::RBracket);
            if !already_explained {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `>` to close the type argument list, found {found}"),
                )
                .help("add the missing `>`")
                .emit();
            }
            self.current_span()
        };
        let span = start.cover(close);
        Some(GenericArgs {
            regions,
            args,
            bindings,
            span,
        })
    }

    /// Returns `true` when the current token starts a `Name = Type` binding.
    fn at_assoc_binding(&self) -> bool {
        matches!(self.current_kind(), TokenKind::Ident(_))
            && matches!(self.peek_kind(), Some(TokenKind::Eq))
    }

    /// Returns `true` when the current token starts a `Name: Bounds` misuse.
    fn at_assoc_bound_misuse(&self) -> bool {
        matches!(self.current_kind(), TokenKind::Ident(_))
            && matches!(self.peek_kind(), Some(TokenKind::Colon))
    }

    /// Parses one `Name = Type` binding.
    fn parse_assoc_binding(&mut self) -> seal_ast::AssocBinding {
        let (name, name_span) = self.expect_ident("an associated type name");
        let _ = self.eat(TokenKind::Eq);
        let ty = self.parse_type();
        let span = name_span.cover(self.builder.ast().ty(ty).span);
        seal_ast::AssocBinding {
            name,
            name_span,
            ty,
            span,
        }
    }

    /// Reports a `Name: Bounds` entry in an argument list and consumes it.
    ///
    /// A bound belongs on the associated type declaration or in a `where`
    /// clause, so this is a placement error, not a parse cascade. The bounds are
    /// still parsed so the rest of the list keeps its shape.
    fn parse_assoc_bound_misuse(&mut self) {
        let (name, name_span) = self.expect_ident("an associated type name");
        self.error(
            codes::E3127,
            name_span,
            format!(
                "the associated type `{}` cannot be bounded in an argument list",
                self.interner.resolve(name)
            ),
        )
        .help("write `Name = Type`, or put the bound on the associated type declaration")
        .emit();
        if self.eat(TokenKind::Colon) {
            let _ = self.parse_bounds();
        }
    }

    pub(crate) fn parse_bounds(&mut self) -> Vec<seal_ast::BoundId> {
        let mut bounds = Vec::new();
        let mut relaxed_span: Option<Span> = None;
        loop {
            if self.at_bounds_end() || self.is_eof() {
                if bounds.is_empty() {
                    self.error(
                        codes::E1002,
                        self.current_span(),
                        "expected a bound after `:`",
                    )
                    .help("name a trait, or write `Sized`, `?Sized`, or `Copy`")
                    .emit();
                }
                break;
            }

            let relaxed = self.eat(TokenKind::Question);
            let question_span = relaxed.then_some(self.previous_span());
            if relaxed && (self.at_bounds_end() || self.is_eof()) {
                self.error(
                    codes::E2099,
                    question_span.unwrap_or_else(|| self.current_span()),
                    "`?` in a bound must be followed by `Sized`",
                )
                .help("write `?Sized`, or remove the `?`")
                .emit();
                break;
            }
            if !matches!(self.current_kind(), TokenKind::Ident(_)) {
                let code = if relaxed { codes::E2099 } else { codes::E1002 };
                let message = if relaxed {
                    "`?` in a bound must be followed by `Sized`"
                } else {
                    "expected a bound name"
                };
                self.error(code, self.current_span(), message)
                    .help("name a trait, or write `Sized`, `?Sized`, or `Copy`")
                    .emit();
                if self.eat(TokenKind::Plus) {
                    continue;
                }
                break;
            }

            let parsed = self.parse_qualified_name("a bound name");
            let name = parsed.name;
            let name_span = parsed.name_span;
            let name_ctx = parsed.ctx;
            let args = if parsed.segments.is_empty()
                && self.is_fn_trait_name(name)
                && self.at(TokenKind::LParen)
            {
                Some(self.parse_fn_trait_sugar(name_span))
            } else {
                self.parse_optional_generic_args()
            };
            let end = args.as_ref().map_or(name_span, |args| args.span);
            let start = parsed
                .segments
                .first()
                .map_or(name_span, |first| first.name_span);
            let span = start.cover(end);
            let text = self.interner.resolve(name);
            let kind = if text == "Sized" {
                if let Some(args) = &args {
                    self.error(
                        codes::E2099,
                        args.span,
                        "the built-in `Sized` bound does not take type arguments",
                    )
                    .help("write `Sized`, or remove the argument list")
                    .emit();
                    BoundKind::Sized { relaxed: false }
                } else {
                    BoundKind::Sized { relaxed }
                }
            } else if self.is_copy_bound(name, args.is_some()) {
                if let Some(span) = question_span {
                    self.error(
                        codes::E2099,
                        span,
                        "`?` may only introduce the `Sized` bound",
                    )
                    .help("write `?Sized`, or remove the `?`")
                    .emit();
                }
                BoundKind::Copy
            } else {
                if let Some(span) = question_span {
                    self.error(
                        codes::E2099,
                        span,
                        "`?` may only introduce the `Sized` bound",
                    )
                    .help("write `?Sized`, or remove the `?`")
                    .emit();
                }
                BoundKind::Trait(TraitPath {
                    name,
                    name_span,
                    ctx: name_ctx,
                    args,
                    segments: parsed.segments,
                    span,
                    region: None,
                })
            };

            if matches!(kind, BoundKind::Sized { relaxed: true }) {
                if let Some(first) = relaxed_span {
                    self.error(
                        codes::E2098,
                        span,
                        "the `?Sized` relaxation is written more than once",
                    )
                    .secondary(first, "first written here")
                    .help("keep one `?Sized` bound")
                    .emit();
                } else {
                    relaxed_span = Some(span);
                    bounds.push(self.builder.push_bound(kind, span));
                }
            } else {
                bounds.push(self.builder.push_bound(kind, span));
            }

            if self.eat(TokenKind::Plus) {
                if self.at_bounds_end() {
                    self.error(
                        codes::E1002,
                        self.current_span(),
                        "expected a bound after `+`",
                    )
                    .help("remove the trailing `+`, or name another bound")
                    .emit();
                    break;
                }
                continue;
            }
            break;
        }
        bounds
    }

    /// Returns `true` when `name` spells one of the built-in function traits.
    pub(crate) fn is_fn_trait_name(&self, name: Symbol) -> bool {
        matches!(self.interner.resolve(name), "Fn" | "FnMut" | "FnOnce")
    }

    /// Parses the `(A, B) -> R` sugar of a function-trait bound.
    ///
    /// The sugar is represented as the explicit form `Fn<(A, B), R>`: a
    /// synthetic tuple type plus the result type, with `()` when the source
    /// omits the arrow. One representation means name resolution, bounds
    /// validation, and later phases never branch on which spelling was used.
    ///
    /// The caller has already read the trait name and is at `(`.
    pub(crate) fn parse_fn_trait_sugar(&mut self, name_span: Span) -> GenericArgs {
        let open = self.current_span();
        self.bump();

        let mut params = Vec::new();
        let close = if self.eat(TokenKind::RParen) {
            self.previous_span()
        } else {
            loop {
                let before = self.consumed;
                params.push(self.parse_type());
                if self.eat(TokenKind::Comma) {
                    if self.at(TokenKind::RParen) || self.is_eof() {
                        break;
                    }
                    continue;
                }
                if self.at(TokenKind::RParen) || self.is_eof() {
                    break;
                }
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `,` or `)` in the function parameter list, found {found}"),
                )
                .help("separate parameter types with `,`")
                .emit();
                if !can_start_type(self.current_kind()) {
                    break;
                }
                self.ensure_progress(before);
            }
            if self.eat(TokenKind::RParen) {
                self.previous_span()
            } else {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `)` to close the function parameter list, found {found}"),
                )
                .help("add the missing `)`")
                .emit();
                self.current_span()
            }
        };

        let tuple = self
            .builder
            .push_type(TypeKind::Tuple(params), open.cover(close));
        let output = if self.eat(TokenKind::Arrow) {
            self.parse_type()
        } else {
            self.builder.push_type(TypeKind::Tuple(Vec::new()), close)
        };
        let span = name_span.cover(self.builder.ast().ty(output).span);
        GenericArgs::new(vec![tuple, output], span)
    }

    /// Parses a trailing `where` clause, or returns an empty clause anchored at
    /// the current token.
    pub(crate) fn parse_where_clause(&mut self) -> WhereClause {
        let start = self.current_span();
        if !self.eat(TokenKind::Where) {
            return WhereClause::empty(start);
        }

        if self.at_where_end() || self.is_eof() {
            self.error(
                codes::E1002,
                start.cover(self.previous_span()),
                "a where clause needs at least one predicate",
            )
            .help("write `where Type: Bound`, or remove `where`")
            .emit();
            return WhereClause::empty(start.cover(self.previous_span()));
        }

        let mut predicates = Vec::new();
        let mut outlives = Vec::new();
        while !self.at_where_end() && !self.is_eof() {
            let before = self.consumed;
            if matches!(self.current_kind(), TokenKind::Lifetime(_)) {
                let longer = self.parse_region();
                if !self.eat(TokenKind::Colon) {
                    let found = self.describe(self.current_kind());
                    self.error(
                        codes::E1002,
                        self.current_span(),
                        format!("expected `:` after the region, found {found}"),
                    )
                    .help("write `where 'longer: 'shorter`")
                    .emit();
                }
                let shorter = self.parse_region();
                let span = longer.span.cover(shorter.span);
                outlives.push(RegionOutlives {
                    longer,
                    shorter,
                    span,
                });
                if self.eat(TokenKind::Comma) {
                    if self.at_where_end() || self.is_eof() {
                        break;
                    }
                    continue;
                }
                if self.at_where_end() || self.is_eof() {
                    break;
                }
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `,` between where predicates, found {found}"),
                )
                .help("separate predicates with `,`")
                .emit();
                if !can_start_type(self.current_kind())
                    && !matches!(self.current_kind(), TokenKind::Lifetime(_))
                {
                    break;
                }
                self.ensure_progress(before);
                continue;
            }
            let ty = self.parse_type();
            if !self.eat(TokenKind::Colon) {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `:` after the where-clause type, found {found}"),
                )
                .help("write `where Type: Bound`")
                .emit();
            }
            let bounds = self.parse_bounds();
            let end = bounds
                .last()
                .map_or(self.builder.ast().ty(ty).span, |bound| {
                    self.builder.ast().bound(*bound).span
                });
            let span = self.builder.ast().ty(ty).span.cover(end);
            predicates.push(WherePredicate { ty, bounds, span });

            if self.eat(TokenKind::Comma) {
                if self.at_where_end() || self.is_eof() {
                    break;
                }
                continue;
            }
            if self.at_where_end() || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` between where predicates, found {found}"),
            )
            .help("separate predicates with `,`")
            .emit();
            if !can_start_type(self.current_kind()) {
                break;
            }
            self.ensure_progress(before);
        }

        let span = start.cover(self.previous_span());
        WhereClause {
            predicates,
            outlives,
            span,
        }
    }

    /// Returns `true` when the current identifier starts a trait path followed
    /// by `for`, so the impl parser can avoid building an orphan type node.
    pub(crate) fn starts_trait_path_before_for(&self) -> bool {
        if !matches!(self.current_kind(), TokenKind::Ident(_)) {
            return false;
        }
        let mut angle = 0i32;
        let mut paren = 0i32;
        let mut bracket = 0i32;
        let mut brace = 0i32;
        let mut index = self.index + 1;
        while let Some(token) = self.tokens.get(index) {
            let nested = paren > 0 || bracket > 0 || brace > 0;
            match token.kind {
                TokenKind::Lt if !nested => angle += 1,
                TokenKind::Gt if !nested && angle > 0 => angle -= 1,
                TokenKind::Shr if !nested && angle > 0 => angle = (angle - 2).max(0),
                TokenKind::LParen => paren += 1,
                TokenKind::RParen if paren > 0 => paren -= 1,
                TokenKind::LBracket => bracket += 1,
                TokenKind::RBracket if bracket > 0 => bracket -= 1,
                TokenKind::LBrace if angle > 0 || paren > 0 || bracket > 0 || brace > 0 => {
                    brace += 1;
                }
                TokenKind::RBrace if brace > 0 => brace -= 1,
                TokenKind::For if angle == 0 && !nested => return true,
                TokenKind::Comma | TokenKind::Semicolon if angle == 0 && !nested => {
                    return false;
                }
                TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eof if angle == 0 && !nested => {
                    return false;
                }
                _ => {}
            }
            index += 1;
        }
        false
    }

    /// Parses a trait path without creating a throwaway type node.
    pub(crate) fn parse_trait_path(&mut self) -> TraitPath {
        if self.at(TokenKind::Question) {
            let span = self.current_span();
            self.error(
                codes::E2099,
                span,
                "`?Sized` is only allowed on a generic type parameter",
            )
            .help("move the relaxation to the parameter declaration, such as `<T: ?Sized>`")
            .emit();
            self.bump();
        }
        let parsed = self.parse_qualified_name("a trait name");
        let args = self.parse_optional_generic_args();
        let end = args.as_ref().map_or(parsed.name_span, |args| args.span);
        let start = parsed
            .segments
            .first()
            .map_or(parsed.name_span, |first| first.name_span);
        TraitPath {
            name: parsed.name,
            name_span: parsed.name_span,
            ctx: parsed.ctx,
            args,
            segments: parsed.segments,
            span: start.cover(end),
            region: None,
        }
    }

    /// Parses a name, plus the module segments a `::` prefix puts before it.
    ///
    /// The caller reads the arguments, because they belong to the last name.
    fn parse_qualified_name(&mut self, expected: &str) -> QualifiedName {
        let mut segments: Vec<PathSegment> = Vec::new();
        let (mut name, mut name_span, mut name_ctx) = self.expect_name(expected);
        while self.at(TokenKind::ColonColon) {
            self.bump();
            segments.push(PathSegment {
                name,
                name_span,
                ctx: name_ctx,
                args: None,
            });
            let (next, next_span, next_ctx) = self.expect_name(expected);
            name = next;
            name_span = next_span;
            name_ctx = next_ctx;
        }
        QualifiedName {
            segments,
            name,
            name_span,
            ctx: name_ctx,
        }
    }

    /// Converts the first path of an impl header into a trait path.
    ///
    /// The parser does not know whether the first name names a trait, so it
    /// parses a type and preserves its arguments; HIR reports a name that is not
    /// a trait.
    pub(crate) fn trait_path_from_type(&mut self, ty: seal_ast::TypeId) -> TraitPath {
        let span = self.builder.ast().ty(ty).span;
        match self.builder.ast().ty(ty).kind.clone() {
            TypeKind::Path(TypePath {
                name,
                name_span,
                ctx,
                args,
                ..
            }) => TraitPath {
                name,
                name_span,
                ctx,
                args,
                segments: Vec::new(),
                span,
                region: None,
            },
            TypeKind::PathMulti {
                root,
                root_span,
                segments,
                ..
            } => match segments.split_last() {
                Some((last, rest)) => {
                    let mut modules = Vec::with_capacity(segments.len());
                    modules.push(PathSegment {
                        name: root,
                        name_span: root_span,
                        ctx: last.ctx,
                        args: None,
                    });
                    modules.extend_from_slice(rest);
                    TraitPath {
                        name: last.name,
                        name_span: last.name_span,
                        ctx: last.ctx,
                        args: last.args.clone(),
                        segments: modules,
                        span,
                        region: None,
                    }
                }
                None => TraitPath::new(Symbol::EMPTY, span),
            },
            TypeKind::Primitive(_) => {
                self.error(codes::E1002, span, "expected a trait name before `for`")
                    .help("write `impl TraitName for TypeName`")
                    .emit();
                TraitPath::new(Symbol::EMPTY, span)
            }
            _ => {
                self.error(codes::E1002, span, "expected a trait name before `for`")
                    .help("write `impl TraitName for TypeName`")
                    .emit();
                TraitPath::new(Symbol::EMPTY, span)
            }
        }
    }

    fn is_copy_bound(&self, name: Symbol, has_args: bool) -> bool {
        !has_args && self.interner.resolve(name) == "Copy"
    }

    fn at_bounds_end(&self) -> bool {
        self.at(TokenKind::Comma)
            || self.at(TokenKind::Semicolon)
            || self.at(TokenKind::LBrace)
            || self.at(TokenKind::RBrace)
            || self.at(TokenKind::RParen)
            || self.at_generic_close()
    }

    fn at_where_end(&self) -> bool {
        self.at(TokenKind::LBrace)
            || self.at(TokenKind::Semicolon)
            || self.at(TokenKind::RBrace)
            || self.at(TokenKind::Eq)
    }

    fn at_generic_close(&self) -> bool {
        self.at(TokenKind::Gt) || self.at(TokenKind::Shr)
    }

    /// Consumes one `>`; splits `>>` into two virtual tokens.
    pub(crate) fn eat_gt(&mut self) -> bool {
        if self.at(TokenKind::Gt) {
            self.bump();
            return true;
        }
        if self.at(TokenKind::Shr) {
            let token = self.current();
            let (first, second) = token.span.split(1);
            self.index += 1;
            self.consumed += 1;
            self.previous = first;
            self.pending = Some(Token {
                kind: TokenKind::Gt,
                span: second,
                preceded_by_newline: false,
                ctx: token.ctx,
            });
            return true;
        }
        false
    }
}
