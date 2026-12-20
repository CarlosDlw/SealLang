//! Attribute-prefix parsing.
//!
//! The parser records attribute syntax without deciding which attributes exist.
//! A declaration prefix may interleave attributes and the existing modifiers, so
//! `@test public func` and `public @test func` describe the same declaration.
//! The legacy `test` modifier is normalized here into the same syntax node, so
//! downstream phases have one representation for both spellings.

use seal_ast::{
    Attribute, AttributeArg, AttributeArgs, AttributeCall, AttributeName, AttributePath,
    AttributePathSegment, AttributeSignature, AttributeSignatureEntry, AttributeValue,
    AttributeValueKind, Literal, Modifiers, SignatureMarker,
};
use seal_error_codes as codes;
use seal_lexer::TokenKind;
use seal_span::Span;
use seal_symbol::Symbol;

use crate::parser::Parser;

/// The attribute whose argument list owns the `signature(...)` grammar.
const SUPERMACRO_ATTRIBUTE: &str = "supermacro";
/// The argument name that takes a call-site signature list.
const SIGNATURE_ARGUMENT: &str = "signature";

/// The modifiers and attributes collected from one declaration prefix.
pub(crate) struct Prefix {
    pub(crate) modifiers: Modifiers,
    pub(crate) attributes: Vec<Attribute>,
}

impl Parser<'_> {
    /// Parses the declaration prefix at the current position.
    pub(crate) fn parse_declaration_prefix(&mut self) -> Prefix {
        let mut prefix = Prefix {
            modifiers: Modifiers::none(),
            attributes: Vec::new(),
        };
        loop {
            if self.at(TokenKind::At) {
                prefix.attributes.push(self.parse_attribute());
                continue;
            }
            if self.at_name("test") {
                prefix.attributes.push(self.parse_legacy_test());
                continue;
            }
            if let Some(attribute) = self.parse_hole_attribute() {
                prefix.attributes.push(attribute);
                continue;
            }
            if self.at_visibility_hole() {
                prefix.modifiers.visibility = seal_ast::Visibility::Private;
                prefix.modifiers.has_visibility = true;
                continue;
            }
            let before = self.consumed;
            let start = self.current_span();
            let next = self.parse_modifiers();
            if self.consumed == before {
                break;
            }
            self.merge_modifiers(&mut prefix.modifiers, next, start);
        }
        prefix
    }

    /// Merges a modifier group parsed after an attribute into the prefix.
    ///
    /// `parse_modifiers` reports duplicates inside one group. A second group can
    /// still duplicate a modifier written before an attribute, so this merge
    /// repeats those shape checks at the group start.
    fn merge_modifiers(&mut self, into: &mut Modifiers, next: Modifiers, span: Span) {
        if next.has_visibility {
            if into.has_visibility {
                self.error(
                    codes::E1001,
                    span,
                    "an item has only one visibility modifier",
                )
                .help("keep one of `public`, `internal`, or `private`")
                .emit();
            } else {
                into.visibility = next.visibility;
                into.has_visibility = true;
            }
        }
        if let Some(cfg) = next.cfg {
            if into.cfg.is_some() {
                self.error(codes::E1001, span, "an item has only one `cfg` condition")
                    .help("combine the conditions with `&&` or `||` inside one `cfg(...)`")
                    .emit();
            } else {
                into.cfg = Some(cfg);
            }
        }
        if let Some(abi) = next.export {
            if into.export_span.is_some() {
                self.error(codes::E1001, span, "an item has only one `export` ABI")
                    .help("remove the duplicate `export` modifier")
                    .emit();
            } else {
                into.export = Some(abi);
                into.export_span = next.export_span;
            }
        }
        if let Some(deprecated) = next.deprecated {
            if into.deprecated.is_some() {
                self.error(
                    codes::E1001,
                    span,
                    "an item has only one `deprecated` modifier",
                )
                .help("remove the duplicate `deprecated` modifier")
                .emit();
            } else {
                into.deprecated = Some(deprecated);
            }
        }
        if next.is_bench {
            if into.is_bench {
                self.error(codes::E1001, span, "`bench` is written only once")
                    .help("remove the duplicate modifier")
                    .emit();
            } else {
                into.is_bench = true;
                into.bench_span = next.bench_span;
            }
        }
    }

    /// Normalizes the legacy `test` modifier into a bare attribute.
    ///
    /// The word is consumed only in a declaration prefix. It remains an ordinary
    /// identifier elsewhere, and a following `(` is not consumed: `test(...)`
    /// is not a second spelling of an attribute with arguments.
    fn parse_legacy_test(&mut self) -> Attribute {
        let span = self.bump().span;
        Attribute {
            name: self.interner.intern("test"),
            name_span: span,
            args: None,
            span,
        }
    }

    /// Consumes an `attr` template hole as a placeholder attribute.
    fn parse_hole_attribute(&mut self) -> Option<Attribute> {
        let TokenKind::Ident(symbol) = self.current_kind() else {
            return None;
        };
        if self.hole_kind(symbol) != Some(seal_ast::CaptureKind::Attr) {
            return None;
        }
        let span = self.current_span();
        let _ = self.check_hole(symbol, span, &[seal_ast::CaptureKind::Attr]);
        self.bump();
        Some(Attribute {
            name: symbol,
            name_span: span,
            args: None,
            span,
        })
    }

    /// Consumes a `vis` template hole, reporting it if it is misplaced.
    fn at_visibility_hole(&mut self) -> bool {
        let TokenKind::Ident(symbol) = self.current_kind() else {
            return false;
        };
        if self.hole_kind(symbol) != Some(seal_ast::CaptureKind::Vis) {
            return false;
        }
        let span = self.current_span();
        let _ = self.check_hole(symbol, span, &[seal_ast::CaptureKind::Vis]);
        self.bump();
        true
    }

    /// Parses one attribute, starting at `@`.
    pub(crate) fn parse_attribute(&mut self) -> Attribute {
        let start = self.bump().span;
        let (name, name_span) = match self.current_kind() {
            TokenKind::Ident(name) => {
                let span = self.bump().span;
                (name, span)
            }
            _ => {
                let span = self.current_span();
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1017,
                    span,
                    format!("expected an attribute name after `@`, found {found}"),
                )
                .help("write a name such as `@test` or `@derive(...)`")
                .emit();
                (Symbol::EMPTY, span)
            }
        };
        let written = self.interner.resolve(name);
        let args = if self.at(TokenKind::LParen) {
            if written == "cfg" {
                Some(self.parse_cfg_attribute_args(name_span))
            } else {
                Some(self.parse_attribute_args(written == SUPERMACRO_ATTRIBUTE))
            }
        } else {
            None
        };
        let span = start.cover(self.previous_span());
        Attribute {
            name,
            name_span,
            args,
            span,
        }
    }

    /// Parses `@cfg(...)` with the same typed grammar as the `cfg` modifier.
    ///
    /// The condition is recorded as one positional argument. Keeping it in the
    /// normal argument list means registry validation, duplicate policy, and
    /// lowering do not need a second attribute path.
    fn parse_cfg_attribute_args(&mut self, name_span: Span) -> AttributeArgs {
        let start = self.current_span();
        let condition = self.parse_cfg_expr(name_span);
        let span = start.cover(self.previous_span());
        AttributeArgs {
            args: vec![AttributeArg::Positional(AttributeValue {
                kind: AttributeValueKind::Cfg(condition),
                span,
            })],
            span,
        }
    }

    /// Parses a parenthesized attribute argument list.
    ///
    /// `signatures` marks the `@supermacro` list, the one place where a
    /// `signature(...)` value carries entries with cardinality markers instead
    /// of ordinary values.
    fn parse_attribute_args(&mut self, signatures: bool) -> AttributeArgs {
        let saved = self.signature_list;
        self.signature_list = signatures;
        self.suspend += 1;
        let args = self.parse_attribute_args_inner(false);
        self.suspend -= 1;
        self.signature_list = saved;
        args
    }

    /// Parses a parenthesized argument list in value position.
    ///
    /// A nested call shares the attribute grammar, so `capabilities(query)`
    /// keeps its arguments typed and its spans exact. Nesting never changes
    /// which tokens are values; it only changes how a malformed list is
    /// recovered, because inside a call a `@name` is a value and not the start
    /// of the next attribute.
    fn parse_attribute_call_args(&mut self) -> AttributeArgs {
        self.suspend += 1;
        let args = self.parse_attribute_args_inner(true);
        self.suspend -= 1;
        args
    }

    fn parse_attribute_args_inner(&mut self, nested: bool) -> AttributeArgs {
        let start = self.bump().span;
        let mut args = Vec::new();
        while !self.at(TokenKind::RParen) && !self.is_eof() {
            if !nested && (self.at(TokenKind::At) || self.at_attribute_boundary()) {
                break;
            }
            if self.at(TokenKind::Comma) {
                self.error(
                    codes::E1017,
                    self.current_span(),
                    "expected an attribute argument before `,`",
                )
                .help("remove the repeated `,`")
                .emit();
                self.bump();
                continue;
            }
            let before = self.consumed;
            // `name: value` is the declaration form; `name = value` is the
            // spelling the macro attributes use (`api = 1`, `form = derive`).
            // Both produce the same node, so the registry sees one shape.
            let named = matches!(self.current_kind(), TokenKind::Ident(_))
                && matches!(self.peek_kind(), Some(TokenKind::Colon | TokenKind::Eq));
            if named {
                let (name, name_span) = self.expect_ident("an attribute argument name");
                self.bump();
                let value = self.parse_attribute_value();
                args.push(AttributeArg::Named {
                    name,
                    name_span,
                    value,
                });
            } else {
                args.push(AttributeArg::Positional(self.parse_attribute_value()));
            }

            if self.eat(TokenKind::Comma) {
                continue;
            }
            if self.at(TokenKind::RParen) || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1017,
                self.current_span(),
                format!("expected `,` between attribute arguments, found {found}"),
            )
            .help("separate attribute arguments with `,`")
            .emit();
            self.recover_attribute_args();
            if self.consumed == before {
                self.bump();
            }
        }
        if !self.eat(TokenKind::RParen) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1017,
                self.current_span(),
                format!("expected `)` to close the attribute arguments, found {found}"),
            )
            .help("close the argument list with `)`")
            .emit();
        }
        let span = start.cover(self.previous_span());
        AttributeArgs { args, span }
    }

    /// Parses one attribute argument value.
    ///
    /// At the top level the argument loop stops at `@`, so an `@name` value is
    /// only reached inside a call, where it names an item the enclosing
    /// attribute refers to.
    fn parse_attribute_value(&mut self) -> AttributeValue {
        let token = self.current();
        match token.kind {
            TokenKind::Str(value) => {
                self.bump();
                AttributeValue {
                    kind: AttributeValueKind::Literal(Literal::Str(value)),
                    span: token.span,
                }
            }
            TokenKind::Int {
                value,
                base,
                suffix,
            } => {
                self.bump();
                AttributeValue {
                    kind: AttributeValueKind::Literal(Literal::Int {
                        value,
                        base: base.radix(),
                        suffix: self.suffix(suffix),
                    }),
                    span: token.span,
                }
            }
            TokenKind::Byte(value) => {
                self.bump();
                AttributeValue {
                    kind: AttributeValueKind::Literal(Literal::Int {
                        value: u128::from(value),
                        base: 10,
                        suffix: self.suffix(Some(seal_lexer::NumericSuffix::U8)),
                    }),
                    span: token.span,
                }
            }
            TokenKind::True => {
                self.bump();
                AttributeValue {
                    kind: AttributeValueKind::Literal(Literal::Bool(true)),
                    span: token.span,
                }
            }
            TokenKind::False => {
                self.bump();
                AttributeValue {
                    kind: AttributeValueKind::Literal(Literal::Bool(false)),
                    span: token.span,
                }
            }
            TokenKind::Ident(_) => {
                let (path, span) = self.parse_attribute_path();
                if self.signature_list
                    && path.segments.len() == 1
                    && self.interner.resolve(path.segments[0].name) == SIGNATURE_ARGUMENT
                    && self.at(TokenKind::LParen)
                {
                    let signature = self.parse_signature_list(path.segments[0].name_span);
                    return AttributeValue {
                        span: signature.span,
                        kind: AttributeValueKind::Signature(signature),
                    };
                }
                if path.segments.len() > 1 && self.at(TokenKind::LParen) {
                    self.error(
                        codes::E1017,
                        self.current_span(),
                        "only a plain name can take attribute arguments",
                    )
                    .help("write one name, as in `capabilities(query)`")
                    .emit();
                    let call_span = self.skip_balanced_attribute_value();
                    return AttributeValue {
                        kind: AttributeValueKind::Path(AttributePath {
                            segments: Vec::new(),
                            span: span.cover(call_span),
                        }),
                        span: span.cover(call_span),
                    };
                }
                if path.segments.len() == 1 && self.at(TokenKind::LParen) {
                    let name = path.segments[0].name;
                    let name_span = path.segments[0].name_span;
                    let args = self.parse_attribute_call_args();
                    return AttributeValue {
                        kind: AttributeValueKind::Call(AttributeCall {
                            name,
                            name_span,
                            args: args.args,
                            span: name_span.cover(args.span),
                        }),
                        span: name_span.cover(args.span),
                    };
                }
                AttributeValue {
                    kind: AttributeValueKind::Path(path),
                    span,
                }
            }
            TokenKind::At => {
                self.bump();
                if let TokenKind::Ident(name) = self.current_kind() {
                    let name_span = self.bump().span;
                    let span = token.span.cover(name_span);
                    return AttributeValue {
                        kind: AttributeValueKind::Attribute(AttributeName {
                            name,
                            name_span,
                            span,
                        }),
                        span,
                    };
                }
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1017,
                    self.current_span(),
                    format!("expected an attribute name after `@`, found {found}"),
                )
                .help("write a name such as `@rename_all`")
                .emit();
                AttributeValue {
                    kind: AttributeValueKind::Attribute(AttributeName {
                        name: Symbol::EMPTY,
                        name_span: token.span,
                        span: token.span,
                    }),
                    span: token.span,
                }
            }
            TokenKind::LParen => {
                self.error(
                    codes::E1017,
                    token.span,
                    "an attribute argument cannot start with `(`",
                )
                .help("write a literal, a path, a call such as `capabilities(query)`, or a `name: value` argument")
                .emit();
                let span = self.skip_balanced_attribute_value();
                AttributeValue {
                    kind: AttributeValueKind::Path(AttributePath {
                        segments: Vec::new(),
                        span,
                    }),
                    span,
                }
            }
            TokenKind::Minus
            | TokenKind::Float { .. }
            | TokenKind::Char(_)
            | TokenKind::CStr(_) => {
                self.error(
                    codes::E1017,
                    token.span,
                    "attribute arguments accept only strings, integers, booleans, and paths",
                )
                .help("write a supported literal or a path such as `Copy`")
                .emit();
                self.bump();
                if token.kind == TokenKind::Minus
                    && matches!(
                        self.current_kind(),
                        TokenKind::Int { .. } | TokenKind::Float { .. }
                    )
                {
                    self.bump();
                }
                AttributeValue {
                    kind: AttributeValueKind::Path(AttributePath {
                        segments: Vec::new(),
                        span: token.span,
                    }),
                    span: token.span,
                }
            }
            _ => {
                let found = self.describe(token.kind);
                self.error(
                    codes::E1017,
                    token.span,
                    format!("expected an attribute argument value, found {found}"),
                )
                .help("write a string, integer, boolean, or path")
                .emit();
                self.bump();
                AttributeValue {
                    kind: AttributeValueKind::Path(AttributePath {
                        segments: Vec::new(),
                        span: token.span,
                    }),
                    span: token.span,
                }
            }
        }
    }

    /// Parses the entry list of `signature(...)`, starting at its `(`.
    ///
    /// Entries are `name: kind` with an optional `*` or `?` marker. A trailing
    /// comma is accepted, and a malformed entry costs one diagnostic: its
    /// tokens are skipped up to the next `,` or `)`, so the entries after it
    /// still parse.
    fn parse_signature_list(&mut self, name_span: Span) -> AttributeSignature {
        self.bump();
        let mut entries = Vec::new();
        loop {
            if self.at(TokenKind::RParen) || self.is_eof() {
                break;
            }
            if self.at(TokenKind::Comma) {
                self.error(
                    codes::E1017,
                    self.current_span(),
                    "expected a signature parameter before `,`",
                )
                .help("remove the repeated `,`")
                .emit();
                self.bump();
                continue;
            }
            let before = self.consumed;
            if let Some(entry) = self.parse_signature_entry() {
                entries.push(entry);
            }
            if self.eat(TokenKind::Comma) {
                continue;
            }
            if self.at(TokenKind::RParen) || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1017,
                self.current_span(),
                format!("expected `,` between signature parameters, found {found}"),
            )
            .help("separate signature parameters with `,`")
            .emit();
            if self.consumed == before {
                self.bump();
            }
        }
        if !self.eat(TokenKind::RParen) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1017,
                self.current_span(),
                format!("expected `)` to close the signature parameters, found {found}"),
            )
            .help("close the list with `)`")
            .emit();
        }
        AttributeSignature {
            entries,
            span: name_span.cover(self.previous_span()),
        }
    }

    /// Parses one `name: kind` signature entry and its cardinality marker.
    fn parse_signature_entry(&mut self) -> Option<AttributeSignatureEntry> {
        let (name, name_span) = match self.current_kind() {
            TokenKind::Ident(name) => {
                let span = self.bump().span;
                (name, span)
            }
            _ => {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1017,
                    self.current_span(),
                    format!("expected a signature parameter name, found {found}"),
                )
                .help("write a parameter as `message: str`")
                .emit();
                self.recover_signature_entry();
                return None;
            }
        };
        if !self.eat(TokenKind::Colon) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1017,
                self.current_span(),
                format!(
                    "expected `:` after the signature parameter `{}`, found {found}",
                    self.interner.resolve(name)
                ),
            )
            .help("write the parameter as `message: str`")
            .emit();
            self.recover_signature_entry();
            return None;
        }
        let (kind, kind_span) = match self.current_kind() {
            TokenKind::Ident(kind) => {
                let span = self.bump().span;
                (kind, span)
            }
            _ => {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1017,
                    self.current_span(),
                    format!("expected a signature kind after `:`, found {found}"),
                )
                .help("a kind is one name, such as `expr`, `str`, or `field`")
                .emit();
                self.recover_signature_entry();
                return None;
            }
        };
        if self.at(TokenKind::ColonColon) {
            self.error(
                codes::E1017,
                self.current_span(),
                "a signature kind is one name",
            )
            .help("write the kind without `::`")
            .emit();
            while self.eat(TokenKind::ColonColon) {
                if matches!(self.current_kind(), TokenKind::Ident(_)) {
                    self.bump();
                }
            }
        }
        let marker = match self.current_kind() {
            TokenKind::Star => {
                self.bump();
                SignatureMarker::Repetition
            }
            TokenKind::Question => {
                self.bump();
                SignatureMarker::Optional
            }
            _ => SignatureMarker::Required,
        };
        while matches!(self.current_kind(), TokenKind::Star | TokenKind::Question) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1017,
                self.current_span(),
                format!(
                    "a signature parameter has one cardinality marker, found `{found}` after it"
                ),
            )
            .help("write either `*` (zero or more) or `?` (zero or one)")
            .emit();
            self.bump();
        }
        let span = name_span.cover(self.previous_span());
        Some(AttributeSignatureEntry {
            name,
            name_span,
            kind,
            kind_span,
            marker,
            span,
        })
    }

    /// Skips a malformed signature entry, stopping at the next separator.
    fn recover_signature_entry(&mut self) {
        let mut depth = 0usize;
        while !self.is_eof() {
            match self.current_kind() {
                TokenKind::RParen | TokenKind::Comma if depth == 0 => break,
                TokenKind::LParen => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RParen => {
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// Parses a simple `::`-separated path used as an argument value.
    fn parse_attribute_path(&mut self) -> (AttributePath, Span) {
        let (name, name_span) = self.expect_ident("an attribute path");
        let mut segments = vec![AttributePathSegment { name, name_span }];
        let mut span = name_span;
        while self.eat(TokenKind::ColonColon) {
            if let TokenKind::Ident(name) = self.current_kind() {
                let name_span = self.bump().span;
                segments.push(AttributePathSegment { name, name_span });
                span = span.cover(name_span);
            } else {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1017,
                    self.current_span(),
                    format!("expected a path segment after `::`, found {found}"),
                )
                .help("write a path such as `core::cmp::Eq`")
                .emit();
                break;
            }
        }
        (AttributePath { segments, span }, span)
    }

    /// Skips a balanced parenthesized value after a nested-list diagnostic.
    fn skip_balanced_attribute_value(&mut self) -> Span {
        let start = self.bump().span;
        let mut depth = 1usize;
        while !self.is_eof() && depth > 0 {
            match self.current_kind() {
                TokenKind::LParen => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RParen => {
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
        start.cover(self.previous_span())
    }

    /// Recovers from a malformed argument list without consuming the declaration.
    fn recover_attribute_args(&mut self) {
        let mut depth = 0usize;
        while !self.is_eof() {
            match self.current_kind() {
                TokenKind::RParen if depth == 0 => break,
                TokenKind::At | TokenKind::Semicolon | TokenKind::RBrace if depth == 0 => break,
                TokenKind::LParen => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RParen => {
                    depth -= 1;
                    self.bump();
                }
                TokenKind::Comma if depth == 0 => {
                    self.bump();
                    break;
                }
                _ if depth == 0 && self.at_attribute_boundary() => break,
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// Returns whether the current token starts a declaration or prefix.
    fn at_attribute_boundary(&self) -> bool {
        matches!(
            self.current_kind(),
            TokenKind::Func
                | TokenKind::Unsafe
                | TokenKind::Const
                | TokenKind::Static
                | TokenKind::Struct
                | TokenKind::Enum
                | TokenKind::Impl
                | TokenKind::Trait
        ) || self.at_name("extern")
            || self.at_name("type")
            || self.at_name("union")
            || self.at_name("use")
            || self.at_name("module")
            || self.at_name("public")
            || self.at_name("internal")
            || self.at_name("private")
            || self.at_name("cfg")
            || self.at_name("test")
            || self.at_name("bench")
            || self.at_name("deprecated")
            || self.at_name("export")
    }
}
