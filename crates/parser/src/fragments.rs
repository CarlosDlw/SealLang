//! Fragment parsing and template validation.
//!
//! A macro capture and a macro template are not files. They are short token
//! sequences that must parse as exactly one construct in a chosen grammar, and
//! the expansion engine needs to know how many tokens that construct used. This
//! module provides the three entry points the engine depends on:
//!
//! - [`parse_fragment`] parses a fragment and reports diagnostics normally.
//! - [`try_parse_fragment`] probes a fragment and returns a typed error without
//!   emitting user diagnostics, so a failed macro rule is silent until no rule
//!   matches.
//! - [`validate_template`] parses a template that contains typed holes, checking
//!   that every hole stands in a position its capture kind can fill.
//!
//! # Stop sets
//!
//! A capture's extent ends at the next literal token or group in its matcher.
//! That boundary cannot be found by scanning tokens: a comma inside `Vec<i32, A>`
//! or a `+` inside parentheses belongs to the capture. [`StopSet`] is therefore
//! consulted by the parser's expression, type, and pattern loops, and every
//! delimited construct suspends the check while it parses its contents.
//!
//! # Spans across files
//!
//! A fragment's nodes may carry spans from the macro definition (template
//! tokens) and from the call site (captured tokens). File-span cohesion is a
//! source-file invariant, not a fragment invariant; diagnostics map template
//! spans through the expansion trace.

use std::io;
use std::sync::{Arc, Mutex};

use seal_ast::{
    Ast, Attribute, BlockId, CaptureKind, ExprId, FieldDeclId, GenericParamId, ItemId, MacroKind,
    ParamId, PathFragment, PatternId, StmtId, TokenTree, TupleFieldDeclId, TypeId, VariantDeclId,
    Visibility, WhereClause,
};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_error_codes as codes;
use seal_error_codes::ErrorCode;
use seal_lexer::{Lexed, Token, TokenKind};
use seal_span::{SourceMap, Span};
use seal_symbol::{Interner, Symbol, SyntaxContextId};

use crate::parser::{FieldContext, Parser};

/// What a fragment must parse as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FragmentKind {
    /// One construct of the given capture grammar.
    Capture(CaptureKind),
    /// Exactly one item, with no trailing token.
    Item,
    /// A list of items, possibly empty.
    Items,
    /// A list of statements.
    Stmts,
    /// Exactly one named or positional field.
    Field,
    /// Exactly one enum variant.
    Variant,
    /// Exactly one function parameter, `self` included.
    Param,
    /// Exactly one generic parameter, with its bounds and default.
    GenericParam,
    /// Exactly one `where` clause, with at least one predicate.
    WhereClause,
    /// Exactly one attribute.
    Attribute,
}

impl FragmentKind {
    /// Returns the fragment kind a macro output kind produces.
    pub const fn of_macro(kind: MacroKind) -> Self {
        match kind {
            MacroKind::Expr => Self::Capture(CaptureKind::Expr),
            MacroKind::Ty => Self::Capture(CaptureKind::Ty),
            MacroKind::Pat => Self::Capture(CaptureKind::Pat),
            MacroKind::Stmt => Self::Stmts,
            // A declaration's mode, not its position, chooses between `Item` and
            // `Items` when the item host path lands; a declarative item macro
            // keeps producing a list.
            MacroKind::Item => Self::Items,
        }
    }
}

/// The parsed root of a fragment.
#[derive(Clone, Debug, PartialEq)]
pub enum FragmentRoot {
    /// An expression.
    Expr(ExprId),
    /// A type.
    Type(TypeId),
    /// A pattern.
    Pattern(PatternId),
    /// A path on its own.
    Path(PathFragment),
    /// A single identifier or contextual keyword.
    Ident(NameFragment),
    /// A single literal token.
    Literal(Token),
    /// A braced block.
    Block(BlockId),
    /// One item.
    Item(ItemId),
    /// One statement.
    Stmt(StmtId),
    /// One named field.
    Field(FieldDeclId),
    /// One positional field.
    TupleField(TupleFieldDeclId),
    /// One enum variant.
    Variant(VariantDeclId),
    /// One function parameter.
    Param(ParamId),
    /// One generic parameter.
    GenericParam(GenericParamId),
    /// One `where` clause.
    WhereClause(WhereClause),
    /// One attribute.
    Attr(Attribute),
    /// One visibility modifier.
    Vis(Visibility),
    /// One token tree.
    Tt(TokenTree),
    /// An item list.
    Items(Vec<ItemId>),
    /// A statement list.
    Stmts(Vec<StmtId>),
}

/// One parsed name, with its syntax context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameFragment {
    /// The interned name.
    pub symbol: Symbol,
    /// The span of the name token.
    pub span: Span,
    /// The context the name carries.
    pub ctx: SyntaxContextId,
}

/// A parsed fragment.
#[derive(Clone, Debug, PartialEq)]
pub struct Fragment {
    /// The arena holding the fragment's nodes.
    pub ast: Ast,
    /// The construct the fragment produced.
    pub root: FragmentRoot,
    /// How many tokens of the input the fragment consumed.
    pub consumed: usize,
}

/// The first failure of a probe parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FragmentError {
    /// Where the failure was reported.
    pub span: Span,
    /// The first message the parser produced.
    pub message: String,
}

/// Tokens that end a fragment at its outermost level.
///
/// A stop is an exact token kind: an identifier stop compares symbols, a
/// literal stop compares value and suffix, and a punctuation stop compares the
/// spelling. Duplicates are harmless.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StopSet {
    stops: Vec<TokenKind>,
}

impl StopSet {
    /// Creates an empty stop set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a stop set from token kinds.
    pub fn from_tokens(stops: impl IntoIterator<Item = TokenKind>) -> Self {
        Self {
            stops: stops.into_iter().collect(),
        }
    }

    /// Adds a stop token.
    pub fn push(&mut self, kind: TokenKind) {
        self.stops.push(kind);
    }

    /// Returns `true` if no stop token is registered.
    pub fn is_empty(&self) -> bool {
        self.stops.is_empty()
    }

    /// Returns `true` if `kind` ends the fragment.
    pub fn contains(&self, kind: TokenKind) -> bool {
        self.stops
            .iter()
            .any(|stop| token_kind_matches(stop, &kind))
    }
}

/// Compares a matcher literal with an input token kind.
///
/// Identifiers compare by symbol and literals compare by value, base, and
/// suffix, so `0` does not match `0u8` and `name` does not match another
/// identifier with the same spelling only by accident.
fn token_kind_matches(expected: &TokenKind, found: &TokenKind) -> bool {
    match (expected, found) {
        (TokenKind::Float { value: left, .. }, TokenKind::Float { value: right, .. }) => {
            left == right
        }
        (left, right) => left == right,
    }
}

/// A typed hole in a template.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TemplateHole {
    /// The marker symbol that stands for the hole in the token stream.
    pub marker: Symbol,
    /// The capture kind the hole splices.
    pub kind: CaptureKind,
    /// The hole's span, for diagnostics.
    pub span: Span,
}

/// A template validation failure.
#[derive(Clone, Debug)]
pub struct TemplateError {
    /// The diagnostic code to report.
    pub code: ErrorCode,
    /// The span to point at.
    pub span: Span,
    /// The message text.
    pub message: String,
}

impl TemplateError {
    /// Returns the stable code text, for comparisons and diagnostics.
    pub fn code_str(&self) -> &'static str {
        self.code.code()
    }
}

/// Parses a fragment, reporting diagnostics through `dcx`.
///
/// The returned fragment is total: syntax errors become `Error` nodes. The
/// caller checks `dcx` to decide whether the fragment is usable.
pub fn parse_fragment(
    kind: FragmentKind,
    tokens: &[Token],
    dcx: &DiagCtxt,
    interner: &Interner,
) -> Fragment {
    let lexed = fragment_stream(tokens);
    Parser::new(&lexed, dcx, interner).parse_fragment_root(kind)
}

/// Parses a fragment without emitting user diagnostics.
///
/// On success the fragment consumed either the whole input or a stop token; the
/// engine uses the stop to cut a capture exactly where its matcher says it ends.
pub fn try_parse_fragment(
    kind: FragmentKind,
    tokens: &[Token],
    stop: StopSet,
    interner: &Interner,
) -> Result<Fragment, FragmentError> {
    let probe = Probe::default();
    let dcx = DiagCtxt::new(Box::new(probe.clone()), Arc::new(SourceMap::new()));
    let lexed = fragment_stream(tokens);
    let fragment = Parser::new(&lexed, &dcx, interner)
        .with_stop(stop)
        .with_trailing(true)
        .parse_fragment_root(kind);
    if let Some(diagnostic) = probe.first() {
        let span = diagnostic
            .labels()
            .first()
            .map_or(Span::default(), |label| label.span);
        return Err(FragmentError {
            span,
            message: diagnostic.message().to_owned(),
        });
    }
    Ok(fragment)
}

/// Parses exactly one declaration, reporting a trailing token as a failure.
///
/// The non-strict parse tolerates a trailing token because a capture and a
/// template are probes; an item the compiler will commit must be one declaration
/// and nothing else.
pub fn try_parse_item_fragment(
    tokens: &[Token],
    interner: &Interner,
) -> Result<Fragment, FragmentError> {
    let probe = Probe::default();
    let dcx = DiagCtxt::new(Box::new(probe.clone()), Arc::new(SourceMap::new()));
    let lexed = fragment_stream(tokens);
    let fragment = Parser::new(&lexed, &dcx, interner)
        .with_stop(StopSet::new())
        .with_trailing(false)
        .parse_fragment_root(FragmentKind::Item);
    if let Some(diagnostic) = probe.first() {
        let span = diagnostic
            .labels()
            .first()
            .map_or(Span::default(), |label| label.span);
        return Err(FragmentError {
            span,
            message: diagnostic.message().to_owned(),
        });
    }
    Ok(fragment)
}

/// Returns the message of an `E2207` diagnostic.
///
/// One text serves both paths: the definition parser reports the failure while
/// it validates a rule, and the engine reports the same failure when it compiles
/// the rule again, so the position, the hole kind, and the grammar's expectation
/// are named the same way in both.
pub fn hole_position_message(template: MacroKind, hole: CaptureKind, reason: &str) -> String {
    let head = format!(
        "a `{}` hole cannot stand in a `{}` template",
        hole.as_str(),
        template.as_str()
    );
    // When the grammar stops at the hole itself, its message repeats the head, so
    // only a message about something else adds information.
    if reason.contains("hole") {
        head
    } else {
        format!("{head}: {reason}")
    }
}

/// Returns the help an `E2207` diagnostic shows.
pub fn hole_position_help() -> &'static str {
    "capture the fragment with the kind this position expects, or move the hole to a \
     position that accepts its own kind"
}

/// Returns the help an `E2206` diagnostic shows.
pub fn template_parse_help() -> &'static str {
    "fix the template shape, or declare the kind that matches what the template produces"
}

/// Validates that a template parses in `kind`'s output grammar.
///
/// Holes are replaced by marker identifiers; the parser accepts a marker only
/// in a position that can hold the hole's capture kind. `tt` is accepted
/// everywhere because its splice is reparsed after emission.
pub fn validate_template(
    kind: MacroKind,
    tokens: &[Token],
    holes: &[TemplateHole],
    interner: &Interner,
) -> Result<(), TemplateError> {
    let probe = Probe::default();
    let dcx = DiagCtxt::new(Box::new(probe.clone()), Arc::new(SourceMap::new()));
    let table = holes
        .iter()
        .map(|hole| (hole.marker, hole.kind))
        .collect::<Vec<_>>();
    let lexed = fragment_stream(tokens);
    let _fragment = Parser::new(&lexed, &dcx, interner)
        .with_holes(table)
        .parse_fragment_root(FragmentKind::of_macro(kind));
    let Some(diagnostic) = probe.first() else {
        return Ok(());
    };
    let span = diagnostic
        .labels()
        .first()
        .map_or(Span::default(), |label| label.span);
    let message = diagnostic.message().to_owned();
    // A failure in a template that contains holes is attributed to the first
    // hole: the grammar is otherwise unchanged, so a hole is the only thing that
    // could have put an illegal construct in the template path.
    match holes.first() {
        Some(hole) => Err(TemplateError {
            code: codes::E2207,
            span: hole.span,
            message: hole_position_message(kind, hole.kind, &message),
        }),
        None => Err(TemplateError {
            code: codes::E2206,
            span,
            message,
        }),
    }
}

/// Builds the token stream a fragment parser consumes, with a trailing `Eof`.
///
/// The `Eof` span reuses the last token's end, so a diagnostic at the end of a
/// fragment points at the last input byte instead of at position zero.
fn fragment_stream(tokens: &[Token]) -> Lexed {
    let eof_span = tokens.last().map_or(Span::default(), |token| token.span);
    let mut stream = Vec::with_capacity(tokens.len() + 1);
    stream.extend_from_slice(tokens);
    stream.push(Token::new(TokenKind::Eof, eof_span, false));
    Lexed {
        tokens: stream,
        trivia: Vec::new(),
    }
}

/// A silent emitter that keeps the first diagnostic of a probe parse.
#[derive(Clone, Default)]
struct Probe(Arc<Mutex<Option<Diagnostic>>>);

impl Probe {
    fn first(&self) -> Option<Diagnostic> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

impl Emitter for Probe {
    fn emit(&mut self, diagnostic: &Diagnostic, _source_map: &SourceMap) -> io::Result<()> {
        let mut slot = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if slot.is_none() {
            *slot = Some(diagnostic.clone());
        }
        Ok(())
    }
}

impl Parser<'_> {
    /// Parses the whole remaining input as one fragment.
    fn parse_fragment_root(mut self, kind: FragmentKind) -> Fragment {
        let root = match kind {
            FragmentKind::Capture(capture) => self.parse_capture(capture),
            FragmentKind::Item => {
                let item = self.parse_one_item();
                self.check_fragment_end();
                FragmentRoot::Item(item)
            }
            FragmentKind::Items => FragmentRoot::Items(self.parse_item_fragment()),
            FragmentKind::Stmts => FragmentRoot::Stmts(self.parse_statement_fragment()),
            FragmentKind::Field => self.parse_field_fragment(),
            FragmentKind::Variant => {
                let variant = self.parse_enum_variant();
                self.check_fragment_end();
                FragmentRoot::Variant(variant)
            }
            FragmentKind::Param => {
                let param = self.parse_param();
                self.check_fragment_end();
                FragmentRoot::Param(param)
            }
            FragmentKind::GenericParam => {
                let param = self.parse_generic_param();
                self.check_fragment_end();
                FragmentRoot::GenericParam(param)
            }
            FragmentKind::WhereClause => {
                let clause = self.parse_where_clause_fragment();
                FragmentRoot::WhereClause(clause)
            }
            FragmentKind::Attribute => {
                let attribute = self.parse_attribute();
                self.check_fragment_end();
                FragmentRoot::Attr(attribute)
            }
        };
        // An item list owns the program; every other fragment leaves it empty.
        let program = match &root {
            FragmentRoot::Items(items) => items.clone(),
            _ => Vec::new(),
        };
        let consumed = self.index;
        Fragment {
            ast: self.builder.finish(program),
            root,
            consumed,
        }
    }

    /// Parses one field: a named field with its prefix, or one positional type.
    ///
    /// A field is named when an identifier is followed by `:`; everything else
    /// is a positional type. A positional field has no place for attributes or
    /// visibility, so a written prefix is refused instead of being dropped.
    fn parse_field_fragment(&mut self) -> FragmentRoot {
        let docs = self.take_docs();
        let prefix = self.parse_declaration_prefix();
        if matches!(self.current_kind(), TokenKind::Ident(_))
            && self.peek_kind() == Some(TokenKind::Colon)
        {
            let field =
                self.parse_named_field_with_prefix(docs, prefix, FieldContext::Named, "struct");
            self.check_fragment_end();
            return FragmentRoot::Field(field);
        }
        let modifiers = prefix.modifiers;
        let has_prefix = !prefix.attributes.is_empty()
            || modifiers.has_visibility
            || modifiers.cfg.is_some()
            || modifiers.deprecated.is_some()
            || modifiers.is_bench
            || modifiers.export_span.is_some();
        if has_prefix {
            let span = self.current_span();
            self.error(
                codes::E2206,
                span,
                "a positional field cannot have an attribute or modifier",
            )
            .help("name the field, or remove the prefix from the positional field")
            .emit();
        }
        let ty = self.parse_type();
        let span = self.builder.ast().ty(ty).span;
        let field = self.builder.push_tuple_field(ty, span);
        self.check_fragment_end();
        FragmentRoot::TupleField(field)
    }

    /// Parses one `where` clause, or reports its absence.
    fn parse_where_clause_fragment(&mut self) -> WhereClause {
        if !self.at(TokenKind::Where) {
            let span = self.current_span();
            self.error(codes::E2206, span, "expected a `where` clause")
                .help("write `where Type: Bound`, or remove the fragment")
                .emit();
            return WhereClause::empty(span);
        }
        let clause = self.parse_where_clause();
        self.check_fragment_end();
        clause
    }

    /// Parses one construct of a capture grammar.
    fn parse_capture(&mut self, kind: CaptureKind) -> FragmentRoot {
        match kind {
            CaptureKind::Expr => {
                let expr = self.parse_expr(0);
                self.check_fragment_end();
                FragmentRoot::Expr(expr)
            }
            CaptureKind::Ty => {
                let ty = self.parse_type();
                self.check_fragment_end();
                FragmentRoot::Type(ty)
            }
            CaptureKind::Pat => {
                let pattern = self.parse_match_pattern();
                self.check_fragment_end();
                FragmentRoot::Pattern(pattern)
            }
            CaptureKind::Path => {
                let path = self.parse_path_fragment();
                self.check_fragment_end();
                FragmentRoot::Path(path)
            }
            CaptureKind::Ident => self.parse_ident_fragment(),
            CaptureKind::Literal => self.parse_literal_fragment(),
            CaptureKind::Block => self.parse_block_fragment(),
            CaptureKind::Item => FragmentRoot::Item(self.parse_one_item()),
            CaptureKind::Stmt => FragmentRoot::Stmt(self.parse_one_statement()),
            CaptureKind::Attr => {
                if self.at_hole(CaptureKind::Attr) {
                    let attribute = self.parse_hole_attribute_fragment();
                    self.check_fragment_end();
                    FragmentRoot::Attr(attribute)
                } else {
                    let attribute = self.parse_attribute();
                    self.check_fragment_end();
                    FragmentRoot::Attr(attribute)
                }
            }
            CaptureKind::Vis => {
                let visibility = self.parse_visibility_fragment();
                self.check_fragment_end();
                FragmentRoot::Vis(visibility)
            }
            CaptureKind::Tt => {
                let tree = self.parse_token_tree_fragment();
                self.check_fragment_end();
                FragmentRoot::Tt(tree)
            }
        }
    }

    /// Returns `true` when the current token is a hole of `kind`.
    fn at_hole(&self, kind: CaptureKind) -> bool {
        matches!(
            self.current_kind(),
            TokenKind::Ident(symbol) if self.hole_kind(symbol) == Some(kind)
        )
    }

    /// Consumes a hole of `kind` after checking that the position accepts it.
    fn take_hole(&mut self, kind: CaptureKind) -> Option<Token> {
        if !self.at_hole(kind) {
            return None;
        }
        let token = self.current();
        if let TokenKind::Ident(symbol) = token.kind {
            let _ = self.check_hole(symbol, token.span, &[kind]);
        }
        self.bump();
        Some(token)
    }

    fn parse_hole_attribute_fragment(&mut self) -> Attribute {
        let token = self
            .take_hole(CaptureKind::Attr)
            .unwrap_or_else(|| self.current());
        let name = match token.kind {
            TokenKind::Ident(symbol) => symbol,
            _ => Symbol::EMPTY,
        };
        Attribute {
            name,
            name_span: token.span,
            args: None,
            span: token.span,
        }
    }

    fn parse_ident_fragment(&mut self) -> FragmentRoot {
        let token = self.current();
        match token.kind {
            TokenKind::Ident(symbol) if self.interner.resolve(symbol) != "_" => {
                let _ = self.check_hole(
                    symbol,
                    token.span,
                    &[CaptureKind::Ident, CaptureKind::Ty, CaptureKind::Path],
                );
                self.bump();
                self.check_fragment_end();
                FragmentRoot::Ident(NameFragment {
                    symbol,
                    span: token.span,
                    ctx: token.ctx,
                })
            }
            _ => {
                let found = self.describe(token.kind);
                self.error(
                    codes::E2206,
                    token.span,
                    format!("expected an identifier, found {found}"),
                )
                .help("an `ident` capture matches one non-keyword identifier, and never `_`")
                .emit();
                self.bump();
                FragmentRoot::Ident(NameFragment {
                    symbol: Symbol::EMPTY,
                    span: token.span,
                    ctx: token.ctx,
                })
            }
        }
    }

    fn parse_literal_fragment(&mut self) -> FragmentRoot {
        if let Some(token) = self.take_hole(CaptureKind::Literal) {
            return FragmentRoot::Literal(token);
        }
        let token = self.current();
        if is_literal_token(token.kind) {
            self.bump();
            self.check_fragment_end();
            FragmentRoot::Literal(token)
        } else {
            let found = self.describe(token.kind);
            self.error(
                codes::E2206,
                token.span,
                format!("expected a literal, found {found}"),
            )
            .help("a `literal` capture matches one number, string, character, or boolean")
            .emit();
            if !self.is_eof() {
                self.bump();
            }
            FragmentRoot::Literal(token)
        }
    }

    fn parse_block_fragment(&mut self) -> FragmentRoot {
        if let Some(token) = self.take_hole(CaptureKind::Block) {
            self.check_fragment_end();
            let block = self.builder.push_block(token.span, Vec::new(), None);
            return FragmentRoot::Block(block);
        }
        let block = self.parse_block();
        self.check_fragment_end();
        FragmentRoot::Block(block)
    }

    fn parse_visibility_fragment(&mut self) -> Visibility {
        if self.take_hole(CaptureKind::Vis).is_some() {
            return Visibility::Private;
        }
        let token = self.current();
        if let TokenKind::Ident(symbol) = token.kind {
            let visibility = match self.interner.resolve(symbol) {
                "public" => Some(Visibility::Public),
                "internal" => Some(Visibility::Internal),
                "private" => Some(Visibility::Private),
                _ => None,
            };
            if let Some(visibility) = visibility {
                self.bump();
                return visibility;
            }
        }
        let found = self.describe(token.kind);
        self.error(
            codes::E2206,
            token.span,
            format!("expected a visibility, found {found}"),
        )
        .help("a `vis` capture matches `public`, `internal`, or `private`")
        .emit();
        if !self.is_eof() {
            self.bump();
        }
        Visibility::Private
    }

    fn parse_token_tree_fragment(&mut self) -> TokenTree {
        let token = self.current();
        if token.kind == TokenKind::Eof {
            self.error(codes::E2206, token.span, "expected one token tree")
                .help("a `tt` capture matches exactly one token or one delimited group")
                .emit();
            return TokenTree::Token(token);
        }
        let tree = self.take_token_tree();
        self.check_fragment_end();
        tree
    }

    /// Consumes one token tree from the current position.
    pub(crate) fn take_token_tree(&mut self) -> TokenTree {
        let token = self.current();
        let delimiter = match token.kind {
            TokenKind::LParen => Some(seal_ast::Delimiter::Paren),
            TokenKind::LBracket => Some(seal_ast::Delimiter::Bracket),
            TokenKind::LBrace => Some(seal_ast::Delimiter::Brace),
            _ => None,
        };
        let _ = &token;
        let Some(delimiter) = delimiter else {
            self.bump();
            return TokenTree::Token(token);
        };
        let open = self.bump();
        let closing = match delimiter {
            seal_ast::Delimiter::Paren => TokenKind::RParen,
            seal_ast::Delimiter::Bracket => TokenKind::RBracket,
            seal_ast::Delimiter::Brace => TokenKind::RBrace,
        };
        let mut tokens = Vec::new();
        while !self.is_eof() && !self.at(closing) {
            tokens.push(self.take_token_tree());
            // The recursion consumes nested groups, so one iteration consumes at
            // least one token; the bound is a defensive guard, not a limit.
            if tokens.len() > 1_000_000 {
                break;
            }
        }
        let close = if self.at(closing) {
            self.bump()
        } else {
            let span = self.current_span();
            self.error(
                codes::E2206,
                span,
                format!("expected `{}` to close the token tree", delimiter.close()),
            )
            .help("balance the delimiters in the captured fragment")
            .emit();
            Token::new(TokenKind::Eof, span, false)
        };
        TokenTree::Group {
            delimiter,
            open,
            close,
            tokens,
        }
    }

    /// Parses a path fragment: an optional `::`, then segments with arguments.
    fn parse_path_fragment(&mut self) -> PathFragment {
        let start = self.current_span();
        let mut absolute = false;
        let mut absolute_span = Span::default();
        if self.eat(TokenKind::ColonColon) {
            absolute = true;
            absolute_span = self.previous_span();
        }
        let (root, root_span) = self.expect_ident("a path segment");
        let args = self.parse_type_segment_args();
        let mut end = args.as_ref().map_or(root_span, |args| args.span);
        let mut segments = Vec::new();
        while self.eat(TokenKind::ColonColon) {
            let (name, name_span) = self.expect_ident("a path segment");
            if name == Symbol::EMPTY {
                break;
            }
            let token_ctx = self.previous_ctx;
            let args = self.parse_type_segment_args();
            end = name_span;
            if let Some(args) = &args {
                end = args.span;
            }
            segments.push(seal_ast::PathSegment {
                name,
                name_span,
                ctx: token_ctx,
                args,
            });
        }
        PathFragment {
            absolute,
            absolute_span,
            root,
            root_span,
            args,
            segments,
            span: start.cover(end),
        }
    }

    /// Parses one item, including its declaration prefix and the import and
    /// module forms.
    ///
    /// The prefix is parsed here exactly as the program loop parses it, so an
    /// `attr` or `vis` hole in an item template lands where it would land in a
    /// file.
    fn parse_one_item(&mut self) -> ItemId {
        if let Some(token) = self.take_hole(CaptureKind::Item) {
            return self
                .builder
                .push_item(seal_ast::ItemKind::Error, token.span);
        }
        self.pending_docs = self.take_docs();
        let prefix = self.parse_declaration_prefix();
        self.item_modifiers = prefix.modifiers;
        self.item_attributes = prefix.attributes;
        // A hole that survives the declaration prefix stands for the item itself:
        // an `item` hole splices one item, and a `tt` splice is reparsed after
        // emission. `check_hole` reports a kind that cannot stand here.
        if let TokenKind::Ident(symbol) = self.current_kind()
            && self.hole_kind(symbol).is_some()
        {
            let token = self.current();
            let _ = self.check_hole(symbol, token.span, &[CaptureKind::Item]);
            self.bump();
            return self
                .builder
                .push_item(seal_ast::ItemKind::Error, token.span);
        }
        if self.at_name("use") {
            // The declaration prefix is already parsed, so a `public use` in a
            // fragment stays a re-export instead of becoming a plain import.
            self.parse_use(self.item_modifiers)
        } else if self.at_name("module") {
            self.parse_module_decl()
        } else {
            self.parse_item()
        }
    }

    /// Parses items until the end of the fragment.
    fn parse_item_fragment(&mut self) -> Vec<ItemId> {
        let mut items = Vec::new();
        while !self.is_eof() && !self.stopped() {
            let before = self.consumed;
            items.push(self.parse_one_item());
            self.ensure_progress(before);
        }
        items
    }

    /// Parses statements until the end of the fragment.
    ///
    /// A trailing expression without `;` becomes an expression statement: a
    /// statement fragment contributes statements, and the enclosing block keeps
    /// its own value (`M19`).
    fn parse_statement_fragment(&mut self) -> Vec<StmtId> {
        let (mut statements, tail) = self.parse_statement_list();
        if let Some(tail) = tail {
            let span = self.builder.ast().expr(tail).span;
            statements.push(self.builder.push_expr_stmt(span, tail));
        }
        statements
    }

    /// Reports tokens that neither end the fragment nor belong to it.
    fn check_fragment_end(&mut self) {
        if self.is_eof() || self.stopped() || self.fragment_trailing {
            return;
        }
        let span = self.current_span();
        let found = self.describe(self.current_kind());
        self.error(
            codes::E2206,
            span,
            format!("unexpected {found} after the fragment"),
        )
        .help("a capture and a template each hold exactly one construct")
        .emit();
        while !self.is_eof() {
            self.bump();
        }
    }
}

/// Returns `true` for the tokens a `literal` capture accepts.
fn is_literal_token(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Int { .. }
            | TokenKind::Float { .. }
            | TokenKind::Str(_)
            | TokenKind::CStr(_)
            | TokenKind::Char(_)
            | TokenKind::Byte(_)
            | TokenKind::True
            | TokenKind::False
    )
}
