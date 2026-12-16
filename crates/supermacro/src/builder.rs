//! Canonical declaration assembly for `builder.*`.
//!
//! A builder owns a declaration kind, an anchor token, and role-tagged token
//! pieces. [`BuilderState::build`] validates the pieces the builder can decide,
//! assembles the tokens in canonical order, and parses the result with the
//! compiler's own grammar. A failure carries the rule and the span of the piece
//! that broke it; a semantic problem (a trait cycle, an incomplete impl) is left
//! to lowering, because a builder cannot resolve names.

use seal_lexer::{Token, TokenKind, keyword_token};
use seal_span::Span;
use seal_symbol::{Interner, Symbol};

/// Role tags, append-only.
pub(crate) const SELF_TYPE: u64 = 1;
pub(crate) const TRAIT_PATH: u64 = 2;
pub(crate) const FIELD: u64 = 3;
pub(crate) const VARIANT: u64 = 4;
pub(crate) const PARAM: u64 = 5;
pub(crate) const RETURN_TYPE: u64 = 6;
pub(crate) const BODY: u64 = 7;
pub(crate) const TARGET_TYPE: u64 = 8;
pub(crate) const TYPE: u64 = 9;
pub(crate) const VALUE: u64 = 10;
pub(crate) const PATH: u64 = 11;
pub(crate) const ALIAS: u64 = 12;
pub(crate) const GLOB: u64 = 13;
pub(crate) const SUPERTRAIT: u64 = 14;
pub(crate) const ITEM: u64 = 15;
pub(crate) const GENERIC_PARAM: u64 = 16;
pub(crate) const WHERE_CLAUSE: u64 = 17;

/// A rule the builder rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BuildError {
    /// The stable rule name.
    pub(crate) rule: &'static str,
    /// Where the offending piece starts.
    pub(crate) span: Span,
}

/// One declaration builder.
#[derive(Clone, Debug)]
pub(crate) struct BuilderState {
    kind: u64,
    anchor: Token,
    visibility: Option<u8>,
    attributes: Vec<Vec<Token>>,
    pieces: Vec<(u64, Vec<Token>)>,
    error: Option<BuildError>,
    built: Option<BuildResult>,
}

/// The tokens a successful build produced.
#[derive(Clone, Debug)]
pub(crate) struct BuildResult {
    pub(crate) tokens: Vec<Token>,
}

impl BuilderState {
    /// Creates a builder for one declaration kind.
    pub(crate) fn new(kind: u64, anchor: Token) -> Self {
        Self {
            kind,
            anchor,
            visibility: None,
            attributes: Vec::new(),
            pieces: Vec::new(),
            error: None,
            built: None,
        }
    }

    /// Returns the declaration kind tag.
    pub(crate) fn kind(&self) -> u64 {
        self.kind
    }

    /// Adds one role-tagged piece. A role the kind does not use is refused.
    pub(crate) fn push(&mut self, role: u64, tokens: Vec<Token>) -> bool {
        if !self.accepts(role) {
            return false;
        }
        self.pieces.push((role, tokens));
        self.built = None;
        true
    }

    /// Sets the written visibility: `0` private, `1` internal, `2` public.
    pub(crate) fn visibility(&mut self, visibility: u64) -> bool {
        let Some(visibility) = u8::try_from(visibility).ok().filter(|value| *value <= 2) else {
            return false;
        };
        self.visibility = Some(visibility);
        self.built = None;
        true
    }

    /// Adds one attribute piece, which must start with `@`.
    pub(crate) fn attribute(&mut self, tokens: Vec<Token>) -> bool {
        if tokens.is_empty() || tokens[0].kind != TokenKind::At {
            return false;
        }
        self.attributes.push(tokens);
        self.built = None;
        true
    }

    /// Returns whether the kind uses `role`.
    fn accepts(&self, role: u64) -> bool {
        match self.kind {
            1 | 3 => matches!(role, FIELD | GENERIC_PARAM | WHERE_CLAUSE),
            2 => matches!(role, VARIANT | GENERIC_PARAM | WHERE_CLAUSE),
            4 => matches!(
                role,
                PARAM | RETURN_TYPE | BODY | GENERIC_PARAM | WHERE_CLAUSE
            ),
            5 => matches!(role, SUPERTRAIT | ITEM | GENERIC_PARAM | WHERE_CLAUSE),
            6 => matches!(
                role,
                SELF_TYPE | TRAIT_PATH | ITEM | GENERIC_PARAM | WHERE_CLAUSE
            ),
            7 | 8 => matches!(role, TYPE | VALUE),
            9 => matches!(role, TARGET_TYPE | GENERIC_PARAM | WHERE_CLAUSE),
            10 => matches!(role, PATH | ALIAS | GLOB),
            _ => false,
        }
    }

    /// Returns the cached error, if the last build failed.
    pub(crate) fn error(&self) -> Option<&BuildError> {
        self.error.as_ref()
    }

    /// Returns the anchor span, used when a rule names a missing piece.
    pub(crate) fn anchor_span(&self) -> Span {
        self.anchor.span
    }

    /// Records a failure found while parsing the assembled tokens.
    pub(crate) fn fail(&mut self, rule: &'static str, span: Span) {
        self.error = Some(BuildError { rule, span });
        self.built = None;
    }

    /// Validates the pieces and assembles the declaration tokens.
    pub(crate) fn build(&mut self, interner: &Interner) -> Result<Vec<Token>, BuildError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if let Some(result) = &self.built {
            return Ok(result.tokens.clone());
        }
        match self.assemble(interner) {
            Ok(tokens) => {
                self.built = Some(BuildResult {
                    tokens: tokens.clone(),
                });
                Ok(tokens)
            }
            Err(error) => {
                self.error = Some(error.clone());
                Err(error)
            }
        }
    }

    fn assemble(&self, interner: &Interner) -> Result<Vec<Token>, BuildError> {
        self.validate_generics()?;
        self.validate_where_clause()?;
        let mut tokens = Vec::new();
        for attribute in &self.attributes {
            tokens.extend_from_slice(attribute);
        }
        if let Some(visibility) = self.visibility {
            let text = match visibility {
                0 => "private",
                1 => "internal",
                _ => "public",
            };
            tokens.push(self.name_token(interner.intern(text)));
        }
        match self.kind {
            1 | 3 => self.assemble_record(interner, &mut tokens, self.kind == 1)?,
            2 => self.assemble_enum(&mut tokens)?,
            4 => self.assemble_func(interner, &mut tokens)?,
            5 => self.assemble_trait(&mut tokens)?,
            6 => self.assemble_impl(&mut tokens)?,
            7 | 8 => self.assemble_const(&mut tokens)?,
            9 => self.assemble_alias(interner, &mut tokens)?,
            10 => self.assemble_use(&mut tokens)?,
            _ => {
                return Err(self.error_at("kind", self.anchor.span));
            }
        }
        Ok(tokens)
    }

    fn assemble_record(
        &self,
        interner: &Interner,
        tokens: &mut Vec<Token>,
        is_struct: bool,
    ) -> Result<(), BuildError> {
        let fields = self.pieces_of(FIELD);
        if fields.is_empty() {
            return Err(self.error_at("fields", self.anchor.span));
        }
        let mut names = Vec::new();
        for field in &fields {
            if field.is_empty() || !matches!(field[0].kind, TokenKind::Ident(_)) {
                return Err(self.error_at("field", self.span_of(field)));
            }
            if !field.iter().any(|token| token.kind == TokenKind::Colon) {
                return Err(self.error_at("field", self.span_of(field)));
            }
            let name = self
                .declared_name(field, 0)
                .ok_or_else(|| self.error_at("field", self.span_of(field)))?;
            if names.contains(&name) {
                return Err(self.error_at("duplicate-field", self.span_of(field)));
            }
            names.push(name);
        }
        if is_struct {
            tokens.push(self.keyword("struct"));
        } else {
            tokens.push(self.name_token(interner.intern("union")));
        }
        tokens.push(self.name_token(self.anchor_symbol()));
        self.push_generics(tokens);
        self.push_where_clause(tokens);
        tokens.push(self.punct(TokenKind::LBrace, self.anchor.span));
        for (index, field) in fields.iter().enumerate() {
            if index > 0 {
                tokens.push(self.punct(TokenKind::Comma, self.anchor.span));
            }
            tokens.extend_from_slice(field);
        }
        tokens.push(self.punct(TokenKind::RBrace, self.anchor.span));
        Ok(())
    }

    fn assemble_enum(&self, tokens: &mut Vec<Token>) -> Result<(), BuildError> {
        let variants = self.pieces_of(VARIANT);
        if variants.is_empty() {
            return Err(self.error_at("variants", self.anchor.span));
        }
        let mut names = Vec::new();
        for variant in &variants {
            let name = self
                .declared_name(variant, 0)
                .ok_or_else(|| self.error_at("variant", self.span_of(variant)))?;
            if names.contains(&name) {
                return Err(self.error_at("duplicate-variant", self.span_of(variant)));
            }
            names.push(name);
            let open_paren = variant.iter().any(|token| token.kind == TokenKind::LParen);
            let open_brace = variant.iter().any(|token| token.kind == TokenKind::LBrace);
            if open_paren && open_brace {
                return Err(self.error_at("variant-shape", self.span_of(variant)));
            }
        }
        tokens.push(self.keyword("enum"));
        tokens.push(self.name_token(self.anchor_symbol()));
        self.push_generics(tokens);
        self.push_where_clause(tokens);
        tokens.push(self.punct(TokenKind::LBrace, self.anchor.span));
        for (index, variant) in variants.iter().enumerate() {
            if index > 0 {
                tokens.push(self.punct(TokenKind::Comma, self.anchor.span));
            }
            tokens.extend_from_slice(variant);
        }
        tokens.push(self.punct(TokenKind::RBrace, self.anchor.span));
        Ok(())
    }

    fn assemble_func(
        &self,
        interner: &Interner,
        tokens: &mut Vec<Token>,
    ) -> Result<(), BuildError> {
        let params = self.pieces_of(PARAM);
        if self.pieces_of(BODY).is_empty() {
            return Err(self.error_at("body", self.anchor.span));
        }
        let mut names = Vec::new();
        for (index, param) in params.iter().enumerate() {
            if param.is_empty() {
                return Err(self.error_at("parameter", self.anchor.span));
            }
            let (name, is_self) = self.param_name(interner, param, index)?;
            if is_self && index != 0 {
                return Err(self.error_at("self-first", self.span_of(param)));
            }
            if names.contains(&name) {
                return Err(self.error_at("duplicate-parameter", self.span_of(param)));
            }
            names.push(name);
        }
        tokens.push(self.keyword("func"));
        tokens.push(self.name_token(self.anchor_symbol()));
        self.push_generics(tokens);
        tokens.push(self.punct(TokenKind::LParen, self.anchor.span));
        for (index, param) in params.iter().enumerate() {
            if index > 0 {
                tokens.push(self.punct(TokenKind::Comma, self.anchor.span));
            }
            tokens.extend_from_slice(param);
        }
        tokens.push(self.punct(TokenKind::RParen, self.anchor.span));
        if let Some(ret) = self.pieces_of(RETURN_TYPE).first() {
            tokens.push(self.punct(TokenKind::Arrow, self.anchor.span));
            tokens.extend_from_slice(ret);
        }
        self.push_where_clause(tokens);
        tokens.extend_from_slice(self.pieces_of(BODY)[0]);
        Ok(())
    }

    fn assemble_trait(&self, tokens: &mut Vec<Token>) -> Result<(), BuildError> {
        let mut items = Vec::new();
        for item in self.pieces_of(ITEM) {
            let name = self.declared_name(item, 0);
            if let Some(name) = name {
                if items.contains(&name) {
                    return Err(self.error_at("duplicate-item", self.span_of(item)));
                }
                items.push(name);
            }
        }
        tokens.push(self.keyword("trait"));
        tokens.push(self.name_token(self.anchor_symbol()));
        self.push_generics(tokens);
        let supertraits = self.pieces_of(SUPERTRAIT);
        if !supertraits.is_empty() {
            tokens.push(self.punct(TokenKind::Colon, self.anchor.span));
            for (index, supertrait) in supertraits.iter().enumerate() {
                if index > 0 {
                    tokens.push(self.punct(TokenKind::Plus, self.anchor.span));
                }
                tokens.extend_from_slice(supertrait);
            }
        }
        self.push_where_clause(tokens);
        tokens.push(self.punct(TokenKind::LBrace, self.anchor.span));
        for item in self.pieces_of(ITEM) {
            tokens.extend_from_slice(item);
        }
        tokens.push(self.punct(TokenKind::RBrace, self.anchor.span));
        Ok(())
    }

    fn assemble_impl(&self, tokens: &mut Vec<Token>) -> Result<(), BuildError> {
        let self_type = self.pieces_of(SELF_TYPE);
        if self_type.is_empty() {
            return Err(self.error_at("self-type", self.anchor.span));
        }
        tokens.push(self.keyword("impl"));
        self.push_generics(tokens);
        if let Some(trait_path) = self.pieces_of(TRAIT_PATH).first() {
            tokens.extend_from_slice(trait_path);
            tokens.push(self.keyword("for"));
        }
        tokens.extend_from_slice(self_type[0]);
        self.push_where_clause(tokens);
        tokens.push(self.punct(TokenKind::LBrace, self.anchor.span));
        for item in self.pieces_of(ITEM) {
            tokens.extend_from_slice(item);
        }
        tokens.push(self.punct(TokenKind::RBrace, self.anchor.span));
        Ok(())
    }

    fn assemble_const(&self, tokens: &mut Vec<Token>) -> Result<(), BuildError> {
        let ty = self.pieces_of(TYPE);
        let value = self.pieces_of(VALUE);
        if ty.is_empty() {
            return Err(self.error_at("type", self.anchor.span));
        }
        if value.is_empty() {
            return Err(self.error_at("value", self.anchor.span));
        }
        tokens.push(self.keyword(if self.kind == 7 { "const" } else { "static" }));
        tokens.push(self.name_token(self.anchor_symbol()));
        tokens.push(self.punct(TokenKind::Colon, self.anchor.span));
        tokens.extend_from_slice(ty[0]);
        tokens.push(self.punct(TokenKind::Eq, self.anchor.span));
        tokens.extend_from_slice(value[0]);
        tokens.push(self.punct(TokenKind::Semicolon, self.anchor.span));
        Ok(())
    }

    fn assemble_alias(
        &self,
        interner: &Interner,
        tokens: &mut Vec<Token>,
    ) -> Result<(), BuildError> {
        let target = self.pieces_of(TARGET_TYPE);
        if target.is_empty() {
            return Err(self.error_at("target", self.anchor.span));
        }
        tokens.push(self.name_token(interner.intern("type")));
        tokens.push(self.name_token(self.anchor_symbol()));
        self.push_generics(tokens);
        self.push_where_clause(tokens);
        tokens.push(self.punct(TokenKind::Eq, self.anchor.span));
        tokens.extend_from_slice(target[0]);
        tokens.push(self.punct(TokenKind::Semicolon, self.anchor.span));
        Ok(())
    }

    fn assemble_use(&self, tokens: &mut Vec<Token>) -> Result<(), BuildError> {
        let path = self.pieces_of(PATH);
        if path.is_empty() {
            return Err(self.error_at("path", self.anchor.span));
        }
        let alias = self.pieces_of(ALIAS);
        let glob = self.pieces_of(GLOB);
        if alias.len() + glob.len() > 1 {
            return Err(self.error_at("use-shape", self.span_of(alias[0])));
        }
        tokens.push(self.keyword("use"));
        tokens.extend_from_slice(path[0]);
        if let Some(alias) = alias.first() {
            tokens.push(self.keyword("as"));
            tokens.extend_from_slice(alias);
        }
        if !glob.is_empty() {
            tokens.push(self.punct(TokenKind::ColonColon, self.anchor.span));
            tokens.push(self.punct(TokenKind::Star, self.anchor.span));
        }
        tokens.push(self.punct(TokenKind::Semicolon, self.anchor.span));
        Ok(())
    }

    fn validate_generics(&self) -> Result<(), BuildError> {
        let mut names = Vec::new();
        for generic in self.pieces_of(GENERIC_PARAM) {
            // A generic parameter piece is either `Name` with optional bounds
            // and a default, or `const Name: Type` with an optional default.
            // The builder checks the declaration shape; the parser and type
            // checker own bound, scalar-type, and default semantics.
            let valid = match generic.first().map(|token| token.kind) {
                Some(TokenKind::Ident(_)) => true,
                Some(TokenKind::Const) => {
                    matches!(
                        generic.get(1).map(|token| token.kind),
                        Some(TokenKind::Ident(_))
                    ) && generic.iter().any(|token| token.kind == TokenKind::Colon)
                }
                _ => false,
            };
            if !valid {
                return Err(self.error_at("generic", self.span_of(generic)));
            }
            let name = self
                .declared_name(generic, 0)
                .ok_or_else(|| self.error_at("generic", self.span_of(generic)))?;
            if names.contains(&name) {
                return Err(self.error_at("duplicate-generic", self.span_of(generic)));
            }
            names.push(name);
        }
        Ok(())
    }

    fn validate_where_clause(&self) -> Result<(), BuildError> {
        let clauses = self.pieces_of(WHERE_CLAUSE);
        if clauses.len() > 1 {
            return Err(self.error_at("where", self.span_of(clauses[1])));
        }
        if let Some(clause) = clauses.first() {
            if clause.is_empty() || clause[0].kind != TokenKind::Where {
                return Err(self.error_at("where", self.span_of(clause)));
            }
        }
        Ok(())
    }

    fn push_generics(&self, tokens: &mut Vec<Token>) {
        let generics = self.pieces_of(GENERIC_PARAM);
        if generics.is_empty() {
            return;
        }
        tokens.push(self.punct(TokenKind::Lt, self.anchor.span));
        for (index, generic) in generics.iter().enumerate() {
            if index > 0 {
                tokens.push(self.punct(TokenKind::Comma, self.anchor.span));
            }
            tokens.extend_from_slice(generic);
        }
        tokens.push(self.punct(TokenKind::Gt, self.anchor.span));
    }

    fn push_where_clause(&self, tokens: &mut Vec<Token>) {
        if let Some(clause) = self.pieces_of(WHERE_CLAUSE).first() {
            tokens.extend_from_slice(clause);
        }
    }

    fn pieces_of(&self, role: u64) -> Vec<&Vec<Token>> {
        self.pieces
            .iter()
            .filter(|(candidate, _)| *candidate == role)
            .map(|(_, tokens)| tokens)
            .collect()
    }

    fn param_name(
        &self,
        interner: &Interner,
        tokens: &[Token],
        index: usize,
    ) -> Result<(Symbol, bool), BuildError> {
        let TokenKind::Ident(name) = tokens[0].kind else {
            return Err(self.error_at("parameter", self.span_of(tokens)));
        };
        let is_self = interner.resolve(name) == "self";
        if is_self && index != 0 {
            return Err(self.error_at("self-first", self.span_of(tokens)));
        }
        Ok((name, is_self))
    }

    fn declared_name(&self, tokens: &[Token], index: usize) -> Option<Symbol> {
        let mut seen = 0;
        for token in tokens {
            if let TokenKind::Ident(name) = token.kind {
                if seen == index {
                    return Some(name);
                }
                seen += 1;
            }
        }
        None
    }

    fn anchor_symbol(&self) -> Symbol {
        match self.anchor.kind {
            TokenKind::Ident(symbol) => symbol,
            _ => Symbol::EMPTY,
        }
    }

    fn name_token(&self, symbol: Symbol) -> Token {
        Token::new(TokenKind::Ident(symbol), self.anchor.span, false).with_ctx(self.anchor.ctx)
    }

    fn keyword(&self, text: &str) -> Token {
        let kind = keyword_token(text).unwrap_or(TokenKind::Ident(self.anchor_symbol()));
        Token::new(kind, self.anchor.span, false).with_ctx(self.anchor.ctx)
    }

    fn punct(&self, kind: TokenKind, span: Span) -> Token {
        Token::new(kind, span, false).with_ctx(self.anchor.ctx)
    }

    fn span_of(&self, tokens: &[Token]) -> Span {
        tokens.first().map_or(self.anchor.span, |token| token.span)
    }

    fn error_at(&self, rule: &'static str, span: Span) -> BuildError {
        BuildError { rule, span }
    }
}
