//! Type syntax.

use seal_ast::{
    CaptureKind, PathSegment, PrimitiveType, Region, TraitPath, TypeId, TypeKind, TypePath,
};
use seal_error_codes as codes;
use seal_lexer::TokenKind;
use seal_symbol::Symbol;

use crate::parser::{MAX_DEPTH, Parser};

/// The pointer prefix after `*`: raw or reference kind, mutability, and region.
pub(crate) struct PointerPrefix {
    pub(crate) raw: bool,
    pub(crate) mutable: bool,
    pub(crate) region: Option<Region>,
}

impl Parser<'_> {
    /// Parses the prefix after a consumed `*`: `raw`, region, and `mut` in any
    /// accepted order, reporting misplaced regions and raw regions.
    pub(crate) fn parse_pointer_prefix(&mut self, start: seal_span::Span) -> PointerPrefix {
        let raw = self.at_contextual("raw");
        if raw {
            self.bump();
        }
        // The canonical spelling puts the region after the reference kind:
        // `*'a T` and `*mut 'a T`. A region before `mut` is accepted with a
        // diagnostic so one misplaced token does not cascade, and a raw
        // pointer never takes one.
        let leading_region = if matches!(self.current_kind(), TokenKind::Lifetime(_)) {
            Some(self.parse_region())
        } else {
            None
        };
        let mutable = self.eat(TokenKind::Mut);
        let region = if leading_region.is_some() {
            if mutable {
                let span = start.cover(self.previous_span());
                self.error(codes::E1002, span, "write the region after `mut`")
                    .help("use `*mut 'a T` instead of `*'a mut T`")
                    .emit();
            }
            leading_region
        } else if matches!(self.current_kind(), TokenKind::Lifetime(_)) {
            Some(self.parse_region())
        } else {
            None
        };
        if raw && let Some(region) = &region {
            self.error(
                codes::E3148,
                region.span,
                "a raw pointer cannot carry a region",
            )
            .help("remove the region; the unsafe layer does not track its loans")
            .emit();
        }
        PointerPrefix {
            raw,
            mutable,
            region,
        }
    }

    /// Parses a type: a primitive, reference, tuple, array, slice, named path,
    /// or trait object such as `dyn Shape`.
    pub(crate) fn parse_type(&mut self) -> TypeId {
        let start = self.current_span();
        if self.macro_call_ahead() {
            return match self.parse_macro_call() {
                Some(call) => self.builder.push_macro_call_type(call.span, call),
                None => self.builder.push_type(TypeKind::Error, start),
            };
        }
        if self.stopped() {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1004,
                start,
                format!("expected a type, found {found}"),
            )
            .help("write a built-in type name, or a reference such as `*i32` or `*mut i32`")
            .emit();
            return self.builder.push_type(TypeKind::Error, start);
        }
        if self.depth >= MAX_DEPTH {
            return self.depth_error_type(start);
        }
        self.depth += 1;

        let result = if self.eat(TokenKind::Star) {
            let PointerPrefix {
                raw,
                mutable,
                region,
            } = self.parse_pointer_prefix(start);
            if raw && self.at_contextual("extern") {
                // A C function pointer is always read-only: the pointer value
                // names code, not mutable storage. Reject `mut` and recover as
                // the read-only form so one typo does not cascade.
                if mutable {
                    self.error(
                        codes::E3089,
                        start.cover(self.current_span()),
                        "a C function pointer cannot be `mut`",
                    )
                    .help("remove `mut`; function pointers are read-only")
                    .emit();
                }
                let pointee = self.parse_fn_sig_type();
                let span = start.cover(self.builder.ast().ty(pointee).span);
                self.builder.push_type(
                    TypeKind::RawPointer {
                        pointee,
                        mutable: false,
                    },
                    span,
                )
            } else {
                let pointee = self.parse_type();
                let span = start.cover(self.builder.ast().ty(pointee).span);
                let kind = if raw {
                    TypeKind::RawPointer { pointee, mutable }
                } else {
                    TypeKind::Pointer {
                        region,
                        pointee,
                        mutable,
                    }
                };
                self.builder.push_type(kind, span)
            }
        } else if self.eat(TokenKind::LParen) {
            if self.eat(TokenKind::RParen) {
                let span = start.cover(self.previous_span());
                self.builder.push_type(TypeKind::Tuple(Vec::new()), span)
            } else {
                let first = self.parse_type();
                if self.eat(TokenKind::Comma) {
                    let mut elements = vec![first];
                    while !self.at(TokenKind::RParen) && !self.is_eof() {
                        let before = self.consumed;
                        elements.push(self.parse_type());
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
                            format!("expected `,` or `)` in the tuple type, found {found}"),
                        )
                        .help("separate tuple element types with `,`")
                        .emit();
                        if !can_start_type(self.current_kind()) {
                            break;
                        }
                        self.ensure_progress(before);
                    }
                    let _ = self.expect(TokenKind::RParen, "`)` to close the tuple type");
                    let span = start.cover(self.previous_span());
                    self.builder.push_type(TypeKind::Tuple(elements), span)
                } else {
                    // `(T)` is a parenthesized type, not a one-element tuple.
                    let _ = self.expect(TokenKind::RParen, "`)` to close the type");
                    first
                }
            }
        } else if self.eat(TokenKind::LBracket) {
            let element = self.parse_type();
            if self.eat(TokenKind::Semicolon) {
                let (length, length_span) = self.parse_type_array_length();
                let _ = self.expect(TokenKind::RBracket, "`]` to close the array type");
                let span = start.cover(self.previous_span());
                self.builder.push_type(
                    TypeKind::Array {
                        element,
                        length,
                        length_span,
                    },
                    span,
                )
            } else {
                let _ = self.expect(TokenKind::RBracket, "`]` to close the slice type");
                let span = start.cover(self.previous_span());
                self.builder.push_type(TypeKind::Slice { element }, span)
            }
        } else if self.eat(TokenKind::Dyn) {
            let trait_path = self.parse_dyn_trait_path();
            let span = start.cover(self.previous_span());
            self.builder.push_type(TypeKind::Dyn(trait_path), span)
        } else if self.at(TokenKind::For) {
            self.parse_for_fn_ptr_type()
        } else if self.at(TokenKind::Unsafe) && matches!(self.peek_kind(), Some(TokenKind::Func)) {
            self.parse_seal_fn_ptr_type(true, Vec::new())
        } else if self.at(TokenKind::Func) {
            self.parse_seal_fn_ptr_type(false, Vec::new())
        } else if self.at_contextual("extern")
            && matches!(self.peek_kind(), Some(TokenKind::Str(_)))
        {
            // A C signature is never a value type. Recovering as the C
            // signature keeps the rest of the declaration checkable, and the
            // diagnostic points at the raw-pointer spelling that is valid.
            self.error(
                codes::E3099,
                start,
                "a C function signature is not a Seal value type",
            )
            .help(
                "write `*raw extern \"c\" func(...)` for a C function pointer, or `func(...)` for a Seal one",
            )
            .emit();
            self.parse_fn_sig_type()
        } else if let TokenKind::Ident(symbol) = self.current_kind() {
            let _ = self.check_hole(
                symbol,
                start,
                &[CaptureKind::Ty, CaptureKind::Path, CaptureKind::Ident],
            );
            let text = self.interner.resolve(symbol);
            match PrimitiveType::from_name(text) {
                Some(primitive) => {
                    let token = self.bump();
                    self.builder
                        .push_type(TypeKind::Primitive(primitive), token.span)
                }
                None => {
                    // Named types are resolved during lowering, where the type
                    // namespace is known; the parser records the name and any
                    // explicit arguments. Two or more `::` segments keep every
                    // name for module resolution in the next phase.
                    let token = self.bump();
                    let args = self.parse_type_segment_args();
                    let mut segments = Vec::new();
                    let mut end = args.as_ref().map_or(token.span, |args| args.span);
                    while self.eat(TokenKind::ColonColon) {
                        let (name, name_span) = self.expect_ident("a type path segment");
                        if name == Symbol::EMPTY {
                            break;
                        }
                        let segment_ctx = self.previous_ctx;
                        let args = self.parse_type_segment_args();
                        end = name_span;
                        if let Some(args) = &args {
                            end = args.span;
                        }
                        segments.push(PathSegment {
                            name,
                            name_span,
                            ctx: segment_ctx,
                            args,
                        });
                    }
                    if segments.is_empty() {
                        let path = TypePath {
                            name: symbol,
                            name_span: token.span,
                            args,
                            ctx: token.ctx,
                        };
                        self.builder
                            .push_type(TypeKind::Path(path), token.span.cover(end))
                    } else {
                        self.builder.push_type(
                            TypeKind::PathMulti {
                                root: symbol,
                                root_span: token.span,
                                args,
                                segments,
                            },
                            token.span.cover(end),
                        )
                    }
                }
            }
        } else if self.at(TokenKind::Lt) {
            self.parse_qualified_type(start)
        } else if self.at(TokenKind::Question) {
            let question = self.bump();
            let mut span = question.span;
            if let TokenKind::Ident(symbol) = self.current_kind() {
                if self.interner.resolve(symbol) == "Sized" {
                    span = span.cover(self.bump().span);
                }
            }
            self.error(codes::E1004, span, "`?` is not a type")
                .help("write `?Sized` only in a generic bound, or remove `?`")
                .emit();
            self.builder.push_type(TypeKind::Error, span)
        } else {
            let span = self.current_span();
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1004,
                span,
                format!("expected a type, found {found}"),
            )
            .help("write a built-in type name, or a reference such as `*i32` or `*mut i32`")
            .emit();
            if !is_type_stop(self.current_kind()) {
                self.bump();
            }
            self.builder.push_type(TypeKind::Error, span)
        };

        self.depth -= 1;
        result
    }

    /// Parses a qualified associated-type path: `<T as Trait>::Name`.
    ///
    /// The caller leaves `<` at the cursor. Every missing piece is diagnosed and
    /// recovered without consuming the tokens the surrounding grammar needs, so
    /// one malformed projection does not cascade into the enclosing declaration.
    fn parse_qualified_type(&mut self, start: seal_span::Span) -> TypeId {
        let _ = self.eat(TokenKind::Lt);
        let self_ty = self.parse_type();
        let has_as = self.eat(TokenKind::As);
        if !has_as {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `as` in a qualified type path, found {found}"),
            )
            .help("write `<Type as Trait>::Name`")
            .emit();
        }

        let trait_path = if matches!(self.current_kind(), TokenKind::Ident(_)) {
            Some(self.parse_trait_path())
        } else {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected a trait name in the qualified type path, found {found}"),
            )
            .help("write `<Type as Trait>::Name`")
            .emit();
            None
        };

        if !self.eat_gt() {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `>` to close the qualified type path, found {found}"),
            )
            .help("add the missing `>` before `::`")
            .emit();
            self.skip_qualified_type_tail();
            // The self type is already in the arena and every parsed type must
            // stay reachable from an item. Returning it keeps the tree whole; the
            // syntax error above is what makes the compilation fail.
            return self_ty;
        }

        let Some(trait_path) = trait_path else {
            self.skip_qualified_type_tail();
            return self_ty;
        };

        if !self.eat(TokenKind::ColonColon) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `::` before the associated type name, found {found}"),
            )
            .help("write `<Type as Trait>::Name`")
            .emit();
            return self_ty;
        }
        let (assoc, assoc_span) = self.expect_ident("an associated type name after `::`");
        if assoc == Symbol::EMPTY {
            return self_ty;
        }
        let args = self.parse_type_segment_args();
        let end = args.as_ref().map_or(assoc_span, |args| args.span);
        self.builder.push_type(
            TypeKind::QualifiedPath {
                self_ty,
                trait_path,
                assoc,
                assoc_span,
                args,
            },
            start.cover(end),
        )
    }

    /// Consumes a malformed qualified-path tail up to a delimiter that the
    /// surrounding grammar still needs.
    ///
    /// The value form reuses it: `<Type as Trait>::name` ends at the same
    /// delimiters a qualified type does.
    pub(crate) fn skip_qualified_type_tail(&mut self) {
        let mut depth = 0i32;
        while !self.is_eof() {
            match self.current_kind() {
                TokenKind::Lt => depth += 1,
                TokenKind::Gt if depth > 0 => depth -= 1,
                TokenKind::Shr if depth > 0 => depth -= 2,
                TokenKind::Comma
                | TokenKind::Semicolon
                | TokenKind::Eq
                | TokenKind::Arrow
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::LBrace
                | TokenKind::RBrace
                | TokenKind::Colon
                | TokenKind::Plus
                    if depth <= 0 =>
                {
                    break;
                }
                _ => {}
            }
            self.bump();
        }
    }

    /// Parses `func(T, ...) -> R` and `unsafe func(T, ...) -> R`.
    ///
    /// The caller leaves `unsafe` (when present) and `func` at the cursor. The
    /// signature is structural: the same parameter and result types produce the
    /// same function pointer type, and the list is never variadic.
    fn parse_seal_fn_ptr_type(
        &mut self,
        is_unsafe: bool,
        for_regions: Vec<seal_ast::RegionParamDecl>,
    ) -> TypeId {
        self.suspend += 1;
        let ty = self.parse_seal_fn_ptr_type_inner(is_unsafe, for_regions);
        self.suspend -= 1;
        ty
    }

    /// Parses `for<'a, 'b>` before a Seal function-pointer type.
    ///
    /// The binder names the regions the pointer is universal over. A pointer
    /// that writes none binds them implicitly, so the list is empty and the
    /// lowering still validates what the pointer names.
    fn parse_for_fn_ptr_type(&mut self) -> TypeId {
        self.bump();
        let mut for_regions = Vec::new();
        if self.eat(TokenKind::Lt) {
            while !self.at(TokenKind::Gt) && !self.is_eof() {
                if !matches!(self.current_kind(), TokenKind::Lifetime(_)) {
                    break;
                }
                for_regions.push(self.parse_region_param());
                if self.eat(TokenKind::Comma) {
                    continue;
                }
                break;
            }
            if !self.eat(TokenKind::Gt) {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1002,
                    self.current_span(),
                    format!("expected `>` after the region list, found {found}"),
                )
                .help("close the binder, as in `for<'a> func(*'a i32)`")
                .emit();
            }
        }
        let is_unsafe = self.at(TokenKind::Unsafe);
        let next = if is_unsafe {
            self.peek_kind()
        } else {
            Some(self.current_kind())
        };
        if !matches!(next, Some(TokenKind::Func)) {
            let span = self.current_span();
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                span,
                format!("a `for` binder needs a function-pointer type, found {found}"),
            )
            .help("write `for<'a> func(*'a T) -> *'a T`")
            .emit();
            return self.builder.push_type(TypeKind::Error, span);
        }
        self.parse_seal_fn_ptr_type(is_unsafe, for_regions)
    }

    fn parse_seal_fn_ptr_type_inner(
        &mut self,
        is_unsafe: bool,
        for_regions: Vec<seal_ast::RegionParamDecl>,
    ) -> TypeId {
        let start = self.current_span();
        if is_unsafe {
            self.bump();
        }
        self.bump();

        let mut params = Vec::new();
        if self.eat(TokenKind::LParen) {
            while !self.at(TokenKind::RParen) && !self.is_eof() {
                let before = self.consumed;
                if self.at(TokenKind::DotDotDot) {
                    let span = self.current_span();
                    self.error(
                        codes::E3099,
                        span,
                        "a Seal function type cannot be variadic",
                    )
                    .help("remove `...`; Seal function pointers take a fixed parameter list")
                    .emit();
                    while !self.at(TokenKind::RParen) && !self.is_eof() {
                        self.bump();
                    }
                    break;
                }
                params.push(self.parse_type());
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
                    format!("expected `,` between function parameter types, found {found}"),
                )
                .help("separate parameter types with `,`")
                .emit();
                if !can_start_type(self.current_kind()) {
                    break;
                }
                self.ensure_progress(before);
            }
            let _ = self.expect(
                TokenKind::RParen,
                "`)` to close the function parameter list",
            );
        } else {
            self.error(
                codes::E1002,
                self.current_span(),
                "expected `(` after `func`",
            )
            .help("write the parameter types, as in `func(i32) -> i32`")
            .emit();
        }

        let ret = self.eat(TokenKind::Arrow).then(|| self.parse_type());
        let span = start.cover(self.previous_span());
        self.builder.push_type(
            TypeKind::FnPtr {
                params,
                ret,
                is_unsafe,
                for_regions,
            },
            span,
        )
    }

    /// Parses `extern "c" func(T, ...) -> R` after `*raw`.
    ///
    /// The caller has already consumed `*raw`. The signature is a type-level
    /// description of a C function, so its parameter list contains types only;
    /// names would be a declaration detail, not part of the pointer type.
    fn parse_fn_sig_type(&mut self) -> TypeId {
        self.suspend += 1;
        let ty = self.parse_fn_sig_type_inner();
        self.suspend -= 1;
        ty
    }

    fn parse_fn_sig_type_inner(&mut self) -> TypeId {
        let start = self.current_span();
        self.bump();
        let (abi, abi_span) = self.parse_abi();
        if !self.eat(TokenKind::Func) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E3081,
                self.current_span(),
                format!("expected `func` after the C function ABI, found {found}"),
            )
            .help("write the parameter list after `func`, as in `*raw extern \"c\" func()`")
            .emit();
        }

        let mut params = Vec::new();
        let mut variadic = false;
        let mut variadic_span = None;
        if self.eat(TokenKind::LParen) {
            while !self.at(TokenKind::RParen) && !self.is_eof() {
                let before = self.consumed;
                if self.at(TokenKind::DotDotDot) {
                    variadic_span = Some(self.current_span());
                    self.bump();
                    variadic = true;
                    break;
                }
                params.push(self.parse_type());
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
                    format!("expected `,` between C function parameters, found {found}"),
                )
                .help("separate parameter types with `,`")
                .emit();
                if !can_start_type(self.current_kind()) {
                    break;
                }
                self.ensure_progress(before);
            }
            if variadic && !self.at(TokenKind::RParen) {
                self.error(
                    codes::E3088,
                    self.current_span(),
                    "`...` must be the last element of the parameter list",
                )
                .help("move `...` to the end, after every fixed parameter")
                .emit();
                while !self.at(TokenKind::RParen) && !self.is_eof() {
                    self.bump();
                }
            }
            if let Some(span) = variadic_span
                && params.is_empty()
            {
                self.error(
                    codes::E3088,
                    span,
                    "a variadic C function needs at least one fixed parameter",
                )
                .help("declare the fixed parameters C always receives, then `...`")
                .emit();
            }
            let _ = self.expect(TokenKind::RParen, "`)` after the parameter list");
        } else if !self.is_eof() {
            self.error(
                codes::E1002,
                self.current_span(),
                "expected `(` after `func`",
            )
            .help("write the parameter types, as in `func(i32) -> i32`")
            .emit();
        }

        let ret = self.eat(TokenKind::Arrow).then(|| self.parse_type());
        let span = start.cover(self.previous_span());
        self.builder.push_type(
            TypeKind::FnSig {
                abi,
                abi_span,
                params,
                ret,
                variadic,
                variadic_span,
            },
            span,
        )
    }

    /// Parses type arguments on one type path segment, with or without the
    /// expression-style `::` before `<`.
    pub(crate) fn parse_type_segment_args(&mut self) -> Option<seal_ast::GenericArgs> {
        if self.at(TokenKind::ColonColon) && matches!(self.peek_kind(), Some(TokenKind::Lt)) {
            self.bump();
            self.parse_generic_args()
        } else {
            self.parse_optional_generic_args()
        }
    }

    /// Returns `true` when the current token spells the contextual keyword.
    ///
    /// Contextual keywords are reserved in exactly one grammar position and
    /// remain ordinary identifiers elsewhere, so `raw` stays a valid name.
    pub(crate) fn at_contextual(&self, keyword: &str) -> bool {
        match self.current_kind() {
            TokenKind::Ident(symbol) => self.interner.resolve(symbol) == keyword,
            _ => false,
        }
    }

    /// Parses the trait path after `dyn` and recovers without cascading into
    /// the surrounding type or expression parser.
    fn parse_dyn_trait_path(&mut self) -> TraitPath {
        if !matches!(self.current_kind(), TokenKind::Ident(_)) {
            let span = self.current_span();
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                span,
                format!("expected a trait name after `dyn`, found {found}"),
            )
            .help("write the trait the object dispatches to, as in `dyn Shape`")
            .emit();
            self.skip_invalid_dyn_tail();
            return TraitPath::new(Symbol::EMPTY, span);
        }

        let mut path = self.parse_trait_path();
        if path.args.is_none() && self.is_fn_trait_name(path.name) && self.at(TokenKind::LParen) {
            // Accept the bound sugar so `dyn Fn(...)` reaches HIR, which
            // rejects function-trait objects with a targeted diagnostic.
            let sugar = self.parse_fn_trait_sugar(path.name_span);
            path.span = path.span.cover(sugar.span);
            path.args = Some(sugar);
        }
        if self.at(TokenKind::Plus) {
            let span = self.current_span();
            self.bump();
            if matches!(self.current_kind(), TokenKind::Lifetime(_)) {
                let region = self.parse_region();
                path = path.with_region(region);
                if self.at(TokenKind::Plus) {
                    self.error(
                        codes::E1002,
                        self.current_span(),
                        "a `dyn` type takes at most one region",
                    )
                    .help("remove the extra region")
                    .emit();
                    self.skip_invalid_dyn_tail();
                }
            } else {
                self.error(
                    codes::E1002,
                    span,
                    "a `dyn` type takes exactly one trait and, at most, one region",
                )
                .help("write `dyn Trait + 'a`, or remove the extra bound")
                .emit();
                self.skip_invalid_dyn_tail();
            }
        }
        path
    }

    /// Consumes an invalid `dyn` tail up to a delimiter that the surrounding
    /// grammar still needs. Angle brackets are tracked so a malformed
    /// `Other<T>` does not stop at its own `>`.
    fn skip_invalid_dyn_tail(&mut self) {
        let mut depth = 0i32;
        while !self.is_eof() {
            match self.current_kind() {
                TokenKind::Lt => depth += 1,
                TokenKind::Gt if depth > 0 => depth -= 1,
                TokenKind::Shr if depth > 0 => depth -= 2,
                TokenKind::Gt | TokenKind::Shr if depth <= 0 => break,
                TokenKind::Comma
                | TokenKind::Semicolon
                | TokenKind::Colon
                | TokenKind::Eq
                | TokenKind::Arrow
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::LBrace
                | TokenKind::RBrace
                    if depth <= 0 =>
                {
                    break;
                }
                _ => {}
            }
            self.bump();
        }
    }
}

/// Delimiters after which a missing type should not force token consumption:
/// the initializer or the surrounding syntax still needs them.
pub(crate) fn can_start_type(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Star
            | TokenKind::LBracket
            | TokenKind::LParen
            | TokenKind::Lt
            | TokenKind::Dyn
            | TokenKind::Func
            | TokenKind::Unsafe
            | TokenKind::Ident(_)
    )
}

fn is_type_stop(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Eof
            | TokenKind::LBrace
            | TokenKind::RBrace
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::Comma
            | TokenKind::Semicolon
            | TokenKind::Eq
            | TokenKind::Arrow
            | TokenKind::Colon
            | TokenKind::Plus
            | TokenKind::Gt
            | TokenKind::Shr
            | TokenKind::Pipe
    )
}
