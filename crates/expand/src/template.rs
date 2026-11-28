//! Templates: typed outputs with holes and repetitions.
//!
//! A template is parsed once, at definition time, into parts that know what they
//! splice. Compilation checks that every hole names a capture the rule binds, at
//! a depth that can be repeated, and that every repetition has a capture to drive
//! it. Emission then walks the parts with the matched values, allocating fresh
//! syntax contexts for body tokens and keeping captured tokens untouched.
//!
//! `expr` and `pat` splices are parenthesized so operator precedence cannot
//! change across the splice. `tt` is the only unchecked splice: its tokens are
//! emitted raw, and the caller reparses the output to catch a bad position.

use seal_ast::{CaptureKind, Delimiter, MacroKind, TokenTree};
use seal_error_codes as codes;
use seal_hash::StableHasher;
use seal_lexer::{Token, TokenKind};
use seal_parser::{TemplateHole, validate_template};
use seal_span::Span;
use seal_symbol::{Interner, Symbol, SyntaxContextId};

use crate::definition::{CaptureInfo, RepeatOp, valid_separator};
use crate::error::ExpandError;
use crate::ident::{IdentPart, IdentTemplate, parse_template};
use crate::limits::{Budget, Limits};
use crate::matcher::Captures;

/// One compiled template part.
#[derive(Clone, Debug, PartialEq)]
pub enum TemplatePart {
    /// A literal body token, emitted with the expansion's context.
    Token(Token),
    /// A `$name` capture splice.
    Hole {
        /// Index into the rule's capture table.
        capture: u16,
        /// The capture's kind, which decides parenthesization.
        kind: CaptureKind,
        /// The splice's span.
        span: Span,
    },
    /// A `#name` caller escape.
    CallerName {
        /// The caller's name.
        name: Symbol,
        /// The `#` position.
        span: Span,
    },
    /// A backtick identifier template.
    IdentTemplate {
        /// The parsed template.
        template: IdentTemplate,
        /// The template token's span.
        span: Span,
    },
    /// A delimited group.
    Group {
        /// The delimiter pair.
        delimiter: Delimiter,
        /// The opening token.
        open: Token,
        /// The closing token.
        close: Token,
        /// The group's parts.
        parts: Vec<TemplatePart>,
    },
    /// A `$( ... ) sep? op` repetition.
    Repeat {
        /// The repeated parts.
        parts: Vec<TemplatePart>,
        /// The separator token, if any.
        separator: Option<Token>,
        /// Whether the separator is written before the body (`$(, $x)*`).
        ///
        /// A leading separator is emitted before every element, including the
        /// first; a separator after the group is emitted only between them.
        separator_leading: bool,
        /// The operator.
        op: RepeatOp,
        /// The captures that drive this level, in source order.
        drivers: Vec<u16>,
        /// The repetition's span.
        span: Span,
    },
}

/// A compiled template.
#[derive(Clone, Debug, PartialEq)]
pub struct Template {
    /// The parts in source order.
    pub parts: Vec<TemplatePart>,
    /// The capture names the template uses.
    used: Vec<Symbol>,
    /// Spans of `tt` holes, which are checked by reparsing the output.
    splices: Vec<Span>,
}

impl Template {
    /// Returns `true` when the template uses `name`.
    pub fn uses_capture(&self, name: Symbol) -> bool {
        self.used.contains(&name)
    }

    /// Returns the spans of the `tt` holes in the template.
    pub fn splices(&self) -> &[Span] {
        &self.splices
    }

    /// Returns `true` when the output must be reparsed to validate a `tt` hole.
    pub fn has_splice(&self) -> bool {
        !self.splices.is_empty()
    }

    /// Returns the number of `tt` holes.
    pub fn splice_count(&self) -> usize {
        self.splices.len()
    }
}

/// Compiles one rule's template.
///
/// Compilation is ordered: holes, captures, and repetitions are resolved first,
/// and then the whole template is parsed in the output grammar with each hole
/// standing as a marker the parser checks. A hole in a position its capture kind
/// cannot fill is therefore reported at the definition, never at a call.
pub(crate) fn compile_template(
    kind: MacroKind,
    trees: &[TokenTree],
    captures: &[CaptureInfo],
    limits: &Limits,
    interner: &Interner,
) -> Result<Template, Vec<ExpandError>> {
    let mut compiler = TemplateCompiler {
        captures,
        limits,
        interner,
        errors: Vec::new(),
        used: Vec::new(),
        splices: Vec::new(),
    };
    let parts = compiler.compile_parts(trees, 0);
    if !compiler.errors.is_empty() {
        return Err(compiler.errors);
    }
    let template = Template {
        parts,
        used: compiler.used,
        splices: compiler.splices,
    };
    // A `tt` splice is emitted raw and reparsed after emission, so a template
    // that contains one is validated there, at the splice, instead of here.
    if !template.splices.is_empty() {
        return Ok(template);
    }
    let tokens = Validation::new(captures, interner).tokens(trees);
    validate_template(kind, &tokens.stream, &tokens.holes, interner).map_err(|error| {
        let span = error.span;
        let message = error.message;
        if error.code.code() == codes::E2207.code() {
            // The failing position belongs to the hole the parser stopped at, so
            // the diagnostic names that hole and the grammar's expectation.
            let hole = tokens
                .holes
                .iter()
                .find(|hole| hole.span == span)
                .or_else(|| tokens.holes.first())
                .map_or(CaptureKind::Tt, |hole| hole.kind);
            vec![ExpandError::HolePosition {
                span,
                kind: hole,
                message: seal_parser::hole_position_message(kind, hole, &message),
            }]
        } else {
            vec![ExpandError::TemplateParse { span, message }]
        }
    })?;
    Ok(template)
}

/// The token stream and hole table a template is validated with.
struct ValidationTokens {
    stream: Vec<Token>,
    holes: Vec<TemplateHole>,
}

/// Builds the token stream a template is validated as.
///
/// A repetition is unrolled once and its delimiters, separator, and operator are
/// dropped: a body is validated once, in the position the repetition occupies. A
/// hole becomes a marker identifier the parser recognizes, so the parser can
/// check the position against the capture kind.
struct Validation<'a> {
    captures: &'a [CaptureInfo],
    interner: &'a Interner,
    markers: Vec<(Symbol, Symbol)>,
    holes: Vec<TemplateHole>,
}

impl<'a> Validation<'a> {
    fn new(captures: &'a [CaptureInfo], interner: &'a Interner) -> Self {
        Self {
            captures,
            interner,
            markers: Vec::new(),
            holes: Vec::new(),
        }
    }

    fn tokens(mut self, trees: &[TokenTree]) -> ValidationTokens {
        let stream = self.stream(trees);
        ValidationTokens {
            stream,
            holes: self.holes,
        }
    }

    /// Returns the marker for one capture, adding its hole entry once.
    fn marker(&mut self, capture: &CaptureInfo) -> Symbol {
        if let Some((_, marker)) = self.markers.iter().find(|(name, _)| *name == capture.name) {
            return *marker;
        }
        let marker = self
            .interner
            .intern(&format!("\u{e000}hole{}", self.markers.len()));
        self.markers.push((capture.name, marker));
        self.holes.push(TemplateHole {
            marker,
            kind: capture.kind,
            span: capture.span,
        });
        marker
    }

    fn stream(&mut self, trees: &[TokenTree]) -> Vec<Token> {
        let mut out = Vec::new();
        let mut index = 0;
        while index < trees.len() {
            match &trees[index] {
                TokenTree::Token(token) if token.kind == TokenKind::Dollar => {
                    match trees.get(index + 1) {
                        Some(TokenTree::Token(name)) => {
                            if let TokenKind::Ident(symbol) = name.kind
                                && let Some(capture) = self
                                    .captures
                                    .iter()
                                    .find(|capture| capture.name == symbol)
                                    .copied()
                            {
                                let marker = self.marker(&capture);
                                out.push(Token::new(TokenKind::Ident(marker), token.span, false));
                                index += 2;
                            } else {
                                index += 1;
                            }
                        }
                        Some(TokenTree::Group { tokens: body, .. }) => {
                            let leading = leading_separator(body);
                            let element = without_leading_separator(body);
                            let after = index + 2;
                            let trailing = trailing_separator(trees, after);
                            index = skip_repetition_tail(trees, after);
                            // A body that is only a separator contributes no
                            // syntax of its own (`$(,)?`).
                            if element.len() == 1 && is_separator(&element[0]) {
                                continue;
                            }
                            let element_stream = self.stream(element);
                            out.extend(element_stream.iter().copied());
                            // A repetition stands for a list, so its body is
                            // validated as a two-element list: the body, the
                            // separator, and the body again.
                            if let Some(separator) = leading.or(trailing) {
                                out.push(separator);
                                out.extend(element_stream.iter().copied());
                            }
                        }
                        _ => {
                            out.push(*token);
                            index += 1;
                        }
                    }
                }
                TokenTree::Token(token) if token.kind == TokenKind::Hash => {
                    if let Some(TokenTree::Token(next)) = trees.get(index + 1)
                        && let TokenKind::Ident(name) = next.kind
                    {
                        out.push(Token::new(TokenKind::Ident(name), token.span, false));
                        index += 2;
                    } else {
                        index += 1;
                    }
                }
                TokenTree::Token(Token {
                    kind: TokenKind::Backtick(_),
                    span,
                    ..
                }) => {
                    let name = self.interner.intern("__identifier_template");
                    out.push(Token::new(TokenKind::Ident(name), *span, false));
                    index += 1;
                }
                TokenTree::Token(token) => {
                    out.push(*token);
                    index += 1;
                }
                TokenTree::Group {
                    open,
                    close,
                    tokens: body,
                    ..
                } => {
                    out.push(*open);
                    out.extend(self.stream(body));
                    out.push(*close);
                    index += 1;
                }
            }
        }
        out
    }
}

/// Returns the leading separator token of a repetition body.
fn leading_separator(body: &[TokenTree]) -> Option<Token> {
    if body.len() > 1
        && let Some(TokenTree::Token(first)) = body.first()
        && valid_separator(first.kind)
    {
        return Some(*first);
    }
    None
}

/// Drops a leading separator from a repetition body.
fn without_leading_separator(body: &[TokenTree]) -> &[TokenTree] {
    match leading_separator(body) {
        Some(_) => &body[1..],
        None => body,
    }
}

/// Returns the separator token written after a repetition group.
fn trailing_separator(trees: &[TokenTree], cursor: usize) -> Option<Token> {
    match trees.get(cursor) {
        Some(TokenTree::Token(separator)) if valid_separator(separator.kind) => {
            match trees.get(cursor + 1) {
                Some(TokenTree::Token(op)) if RepeatOp::from_token(op.kind).is_some() => {
                    Some(*separator)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Returns `true` when the tree is a separator token.
fn is_separator(tree: &TokenTree) -> bool {
    matches!(tree, TokenTree::Token(token) if valid_separator(token.kind))
}

/// Returns the index after a repetition's separator and operator.
fn skip_repetition_tail(trees: &[TokenTree], cursor: usize) -> usize {
    match trees.get(cursor) {
        Some(TokenTree::Token(token)) if RepeatOp::from_token(token.kind).is_some() => cursor + 1,
        Some(TokenTree::Token(separator)) if valid_separator(separator.kind) => {
            match trees.get(cursor + 1) {
                Some(TokenTree::Token(op)) if RepeatOp::from_token(op.kind).is_some() => cursor + 2,
                _ => cursor,
            }
        }
        _ => cursor,
    }
}

/// The state of one template compilation.
struct TemplateCompiler<'a> {
    captures: &'a [CaptureInfo],
    limits: &'a Limits,
    interner: &'a Interner,
    errors: Vec<ExpandError>,
    used: Vec<Symbol>,
    splices: Vec<Span>,
}

impl TemplateCompiler<'_> {
    /// Compiles a template part list at repetition depth `depth`.
    fn compile_parts(&mut self, trees: &[TokenTree], depth: u16) -> Vec<TemplatePart> {
        let mut parts = Vec::new();
        let mut index = 0;
        while index < trees.len() {
            match &trees[index] {
                TokenTree::Token(token) if token.kind == TokenKind::Dollar => {
                    match trees.get(index + 1) {
                        Some(TokenTree::Group {
                            delimiter: Delimiter::Paren,
                            tokens: body,
                            ..
                        }) => {
                            index = self
                                .compile_repetition(token, body, trees, index, depth, &mut parts);
                        }
                        Some(TokenTree::Token(name)) => {
                            index =
                                self.compile_hole(token, *name, trees, index, depth, &mut parts);
                        }
                        _ => {
                            self.errors.push(ExpandError::MalformedDefinition {
                                span: token.span,
                                message: "`$` in a template is followed by a capture name or a repetition"
                                    .to_owned(),
                            });
                            index += 1;
                        }
                    }
                }
                TokenTree::Token(token) if token.kind == TokenKind::Hash => {
                    index = self.compile_caller_name(token, trees, index, &mut parts);
                }
                TokenTree::Token(token) if matches!(token.kind, TokenKind::Backtick(_)) => {
                    self.compile_ident_template(*token, &mut parts);
                    index += 1;
                }
                TokenTree::Token(token) => {
                    parts.push(TemplatePart::Token(*token));
                    index += 1;
                }
                TokenTree::Group {
                    delimiter,
                    open,
                    close,
                    tokens: body,
                } => {
                    let inner = self.compile_parts(body, depth);
                    parts.push(TemplatePart::Group {
                        delimiter: *delimiter,
                        open: *open,
                        close: *close,
                        parts: inner,
                    });
                    index += 1;
                }
            }
        }
        parts
    }

    /// Compiles a `$name` hole.
    fn compile_hole(
        &mut self,
        dollar: &Token,
        name: Token,
        trees: &[TokenTree],
        index: usize,
        depth: u16,
        parts: &mut Vec<TemplatePart>,
    ) -> usize {
        let TokenKind::Ident(symbol) = name.kind else {
            self.errors.push(ExpandError::MalformedDefinition {
                span: name.span,
                message: "a template hole names a capture".to_owned(),
            });
            return index + 1;
        };
        if matches!(
            trees.get(index + 2),
            Some(TokenTree::Token(token)) if token.kind == TokenKind::Colon
        ) {
            self.errors.push(ExpandError::MalformedDefinition {
                span: dollar.span.cover(name.span),
                message: "a template hole does not repeat the capture kind".to_owned(),
            });
            return index + 2;
        }
        let Some(capture) = self.capture(symbol).copied() else {
            self.errors.push(self.unknown_capture(symbol, name.span));
            return index + 2;
        };
        self.check_use_depth(&capture, depth, name.span);
        if capture.kind == CaptureKind::Tt {
            self.splices.push(dollar.span);
        }
        self.used.push(symbol);
        parts.push(TemplatePart::Hole {
            capture: capture.index,
            kind: capture.kind,
            span: dollar.span,
        });
        index + 2
    }

    /// Compiles a `#name` caller escape.
    fn compile_caller_name(
        &mut self,
        hash: &Token,
        trees: &[TokenTree],
        index: usize,
        parts: &mut Vec<TemplatePart>,
    ) -> usize {
        match trees.get(index + 1) {
            Some(TokenTree::Token(token)) => {
                let TokenKind::Ident(name) = token.kind else {
                    self.errors.push(ExpandError::HashMisuse {
                        span: hash.span.cover(token.span),
                        message: "`#` must be followed by an identifier or `self`".to_owned(),
                    });
                    return index + 1;
                };
                parts.push(TemplatePart::CallerName {
                    name,
                    span: hash.span,
                });
                index + 2
            }
            _ => {
                self.errors.push(ExpandError::HashMisuse {
                    span: hash.span,
                    message: "`#` must be followed by an identifier or `self`".to_owned(),
                });
                index + 1
            }
        }
    }

    /// Compiles a backtick identifier template.
    fn compile_ident_template(&mut self, token: Token, parts: &mut Vec<TemplatePart>) {
        let TokenKind::Backtick(symbol) = token.kind else {
            return;
        };
        let text = self.interner.resolve(symbol);
        let template = match parse_template(text, token.span, self.interner) {
            Ok(template) => template,
            Err(error) => {
                self.errors.push(error);
                return;
            }
        };
        for (name, span) in template.holes() {
            match self.capture(name) {
                Some(capture) if capture.kind == CaptureKind::Ident => {}
                Some(_) => {
                    self.errors.push(ExpandError::IdentTemplate {
                        span,
                        message: format!(
                            "`{}` is not an `ident` capture, so it cannot form a name",
                            self.interner.resolve(name)
                        ),
                    });
                }
                None => {
                    let error = self.unknown_capture(name, span);
                    self.errors.push(error);
                }
            }
        }
        self.used.extend(template.holes().map(|(name, _)| name));
        parts.push(TemplatePart::IdentTemplate {
            template,
            span: token.span,
        });
    }

    /// Compiles a template repetition.
    fn compile_repetition(
        &mut self,
        dollar: &Token,
        body: &[TokenTree],
        trees: &[TokenTree],
        index: usize,
        depth: u16,
        parts: &mut Vec<TemplatePart>,
    ) -> usize {
        let span = dollar.span;
        let inner_depth = depth.saturating_add(1);
        if inner_depth > self.limits.repetition_depth {
            self.errors.push(ExpandError::Depth {
                span,
                capture: None,
                message: format!(
                    "repetitions are nested {} deep, and the limit is {}",
                    inner_depth, self.limits.repetition_depth
                ),
            });
        }
        let mut cursor = index + 2;
        let mut separator = None;
        let mut op = None;
        if let Some(TokenTree::Token(token)) = trees.get(cursor) {
            if let Some(found) = RepeatOp::from_token(token.kind) {
                op = Some(found);
                cursor += 1;
            } else if let Some(TokenTree::Token(next)) = trees.get(cursor + 1) {
                if let Some(found) = RepeatOp::from_token(next.kind) {
                    separator = Some(*token);
                    op = Some(found);
                    cursor += 2;
                }
            }
        }
        let Some(op) = op else {
            self.errors.push(ExpandError::BadRepetition {
                span,
                message: "a template repetition ends with `*`, `+`, or `?`".to_owned(),
            });
            return cursor.max(index + 2);
        };
        if let Some(separator) = separator
            && op == RepeatOp::Optional
        {
            self.errors.push(ExpandError::BadRepetition {
                span: separator.span,
                message: "`?` repeats zero or one element and takes no separator".to_owned(),
            });
        }
        // A separator written at the start of the body (`$(, $rest)*`) is part
        // of every element, including the first; a separator after the group is
        // emitted only between elements.
        let mut element = body;
        let mut separator_leading = false;
        if separator.is_none()
            && body.len() > 1
            && let Some(TokenTree::Token(first)) = body.first()
            && valid_separator(first.kind)
        {
            separator = Some(*first);
            separator_leading = true;
            element = &body[1..];
        }
        let inner = self.compile_parts(element, inner_depth);
        let drivers = collect_drivers(&inner, self.captures, inner_depth);
        if drivers.is_empty() {
            self.errors.push(ExpandError::Depth {
                span,
                capture: None,
                message: "a template repetition needs a repeated capture to drive it".to_owned(),
            });
        }
        parts.push(TemplatePart::Repeat {
            parts: inner,
            separator,
            separator_leading,
            op,
            drivers,
            span,
        });
        cursor
    }

    /// Returns the `E2208` error for a name this rule does not bind.
    ///
    /// The note lists the captures the rule does bind, so a misspelling is
    /// visible without scrolling to the matcher.
    fn unknown_capture(&self, name: Symbol, span: Span) -> ExpandError {
        ExpandError::UnknownCapture {
            span,
            name: self.interner.resolve(name).to_owned(),
            bound: self
                .captures
                .iter()
                .map(|capture| self.interner.resolve(capture.name).to_owned())
                .collect(),
        }
    }

    /// Returns the capture `name` refers to.
    fn capture(&self, name: Symbol) -> Option<&CaptureInfo> {
        self.captures.iter().find(|capture| capture.name == name)
    }

    /// Checks that the capture is not used above its binding depth.
    fn check_use_depth(&mut self, capture: &CaptureInfo, use_depth: u16, span: Span) {
        if capture.depth > use_depth {
            self.errors.push(ExpandError::Depth {
                span,
                capture: Some(self.interner.resolve(capture.name).to_owned()),
                message: format!(
                    "`{}` is captured at repetition depth {} and used at depth {use_depth}",
                    self.interner.resolve(capture.name),
                    capture.depth
                ),
            });
        }
    }
}

/// Collects the captures that drive one repetition level.
///
/// Only holes at this repetition's own level count: a nested repetition has its
/// own drivers, and using its captures for the outer count would need a nested
/// length that does not exist yet.
fn collect_drivers(parts: &[TemplatePart], captures: &[CaptureInfo], level: u16) -> Vec<u16> {
    let mut drivers = Vec::new();
    for part in parts {
        match part {
            TemplatePart::Hole { capture, .. } => {
                push_driver(&mut drivers, *capture, captures, level);
            }
            TemplatePart::Group { parts, .. } => {
                for driver in collect_drivers(parts, captures, level) {
                    if !drivers.contains(&driver) {
                        drivers.push(driver);
                    }
                }
            }
            TemplatePart::IdentTemplate { template, .. } => {
                for (name, _) in template.holes() {
                    if let Some(capture) = captures.iter().find(|capture| capture.name == name) {
                        push_driver(&mut drivers, capture.index, captures, level);
                    }
                }
            }
            TemplatePart::Repeat { parts, .. } => {
                // A nested repetition's captures are bound deeper than this
                // level, so they also count the elements of this level. This is
                // what lets `$( $( $x )* )*` repeat an outer list whose only
                // driver is bound inside the inner repetition.
                for driver in collect_drivers(parts, captures, level + 1) {
                    push_driver(&mut drivers, driver, captures, level);
                }
            }
            TemplatePart::Token(_) | TemplatePart::CallerName { .. } => {}
        }
    }
    drivers
}

/// Adds a capture as a driver when it is bound at this repetition level or
/// deeper.
fn push_driver(drivers: &mut Vec<u16>, capture: u16, captures: &[CaptureInfo], level: u16) {
    let Some(info) = captures.get(capture as usize) else {
        return;
    };
    if info.depth >= level && !drivers.contains(&capture) {
        drivers.push(capture);
    }
}

/// Feeds a template's identity to a stable hasher, ignoring spans.
pub(crate) fn fingerprint_into(template: &Template, hasher: &mut StableHasher) {
    fingerprint_parts_into(&template.parts, hasher);
}

fn fingerprint_parts_into(parts: &[TemplatePart], hasher: &mut StableHasher) {
    for part in parts {
        match part {
            TemplatePart::Token(token) => {
                hasher.write_u8(1);
                crate::print::hash_token(token, hasher);
            }
            TemplatePart::Hole { capture, kind, .. } => {
                hasher.write_u8(2);
                hasher.write_u16(*capture);
                hasher.write(kind.as_str().as_bytes());
            }
            TemplatePart::CallerName { name, .. } => {
                hasher.write_u8(3);
                hasher.write_u32(name.index() as u32);
            }
            TemplatePart::IdentTemplate { template, .. } => {
                hasher.write_u8(4);
                for part in template.parts() {
                    match part {
                        IdentPart::Text(text) => {
                            hasher.write_u8(0);
                            hasher.write(text.as_bytes());
                        }
                        IdentPart::Hole { name, .. } => {
                            hasher.write_u8(1);
                            hasher.write_u32(name.index() as u32);
                        }
                    }
                }
            }
            TemplatePart::Group {
                delimiter, parts, ..
            } => {
                hasher.write_u8(5);
                hasher.write_u8(match delimiter {
                    Delimiter::Paren => 0,
                    Delimiter::Bracket => 1,
                    Delimiter::Brace => 2,
                });
                fingerprint_parts_into(parts, hasher);
            }
            TemplatePart::Repeat {
                parts,
                separator,
                separator_leading,
                op,
                ..
            } => {
                hasher.write_u8(6);
                hasher.write(op.as_str().as_bytes());
                hasher.write_u8(u8::from(*separator_leading));
                match separator {
                    Some(token) => {
                        hasher.write_u8(1);
                        crate::print::hash_token(token, hasher);
                    }
                    None => hasher.write_u8(0),
                }
                fingerprint_parts_into(parts, hasher);
            }
        }
    }
}

/// Everything emission needs that is not part of the template.
pub struct EmitContext<'a> {
    /// The rule's capture table.
    pub captures: &'a [CaptureInfo],
    /// The matched values.
    pub values: &'a Captures,
    /// The expansion's context, assigned to body tokens.
    pub ctx: SyntaxContextId,
    /// The definition's context, the context every body token starts with.
    ///
    /// A template token whose context differs came from an outer expansion: a
    /// caller-visible `#name` or identifier template, or a token an outer
    /// capture supplied. It keeps its own context, so a macro declared by an
    /// expansion still writes the names its writer meant.
    pub definition_ctx: SyntaxContextId,
    /// The caller's context, assigned to `#name` and identifier templates.
    pub caller_ctx: SyntaxContextId,
    /// The intern table, for identifier templates.
    pub interner: &'a Interner,
    /// The shared budget.
    pub budget: &'a mut Budget,
}

/// Emits a template with the matched values.
pub fn emit(template: &Template, context: &mut EmitContext<'_>) -> Result<Vec<Token>, ExpandError> {
    let mut tokens = Vec::new();
    let mut path = Vec::new();
    emit_parts(&template.parts, context, &mut path, &mut tokens)?;
    Ok(tokens)
}

fn emit_parts(
    parts: &[TemplatePart],
    context: &mut EmitContext<'_>,
    path: &mut Vec<usize>,
    out: &mut Vec<Token>,
) -> Result<(), ExpandError> {
    for part in parts {
        match part {
            TemplatePart::Token(token) => {
                let ctx = if token.ctx == context.definition_ctx {
                    context.ctx
                } else {
                    token.ctx
                };
                push_token(out, context, token.with_ctx(ctx))?;
            }
            TemplatePart::Hole {
                capture,
                kind,
                span,
            } => {
                let values =
                    context
                        .values
                        .select(*capture, path)
                        .ok_or_else(|| ExpandError::Depth {
                            span: *span,
                            capture: None,
                            message: format!(
                                "the capture has no value at repetition level {} of depth {}",
                                path.len(),
                                path.len() + 1
                            ),
                        })?;
                if matches!(kind, CaptureKind::Expr | CaptureKind::Pat) {
                    let open = Token::new(TokenKind::LParen, *span, false).with_ctx(context.ctx);
                    push_token(out, context, open)?;
                    for token in values {
                        push_token(out, context, *token)?;
                    }
                    let close = Token::new(TokenKind::RParen, *span, false).with_ctx(context.ctx);
                    push_token(out, context, close)?;
                } else {
                    for token in values {
                        push_token(out, context, *token)?;
                    }
                }
            }
            TemplatePart::CallerName { name, span } => {
                let token =
                    Token::new(TokenKind::Ident(*name), *span, false).with_ctx(context.caller_ctx);
                push_token(out, context, token)?;
            }
            TemplatePart::IdentTemplate { template, span } => {
                let rendered = template.render(|name, _hole_span| {
                    let capture = context
                        .captures
                        .iter()
                        .find(|capture| capture.name == name)?;
                    let values = context.values.select(capture.index, path)?;
                    match values.first()?.kind {
                        TokenKind::Ident(symbol) => {
                            Some(context.interner.resolve(symbol).to_owned())
                        }
                        _ => None,
                    }
                });
                let Some(rendered) = rendered else {
                    return Err(ExpandError::IdentTemplate {
                        span: *span,
                        message: "a capture used in an identifier template is not a name"
                            .to_owned(),
                    });
                };
                let symbol = context.interner.intern(&rendered);
                let token =
                    Token::new(TokenKind::Ident(symbol), *span, false).with_ctx(context.caller_ctx);
                push_token(out, context, token)?;
            }
            TemplatePart::Group {
                open, close, parts, ..
            } => {
                push_token(out, context, open.with_ctx(context.ctx))?;
                emit_parts(parts, context, path, out)?;
                push_token(out, context, close.with_ctx(context.ctx))?;
            }
            TemplatePart::Repeat {
                parts,
                separator,
                separator_leading,
                op,
                drivers,
                span,
            } => {
                let count = repetition_count(context, drivers, parts, path, *span)?;
                if count < op.minimum() {
                    return Err(ExpandError::Depth {
                        span: *span,
                        capture: None,
                        message: format!(
                            "the repetition matched {count} element(s), and `{}` requires at \
                             least {}",
                            op.as_str(),
                            op.minimum()
                        ),
                    });
                }
                for index in 0..count {
                    if (*separator_leading || index > 0)
                        && let Some(separator) = separator
                    {
                        push_token(out, context, separator.with_ctx(context.ctx))?;
                    }
                    path.push(index);
                    let result = emit_parts(parts, context, path, out);
                    path.pop();
                    result?;
                }
            }
        }
    }
    Ok(())
}

/// Resolves a capture name for a diagnostic.
fn name_of(context: &EmitContext<'_>, symbol: seal_symbol::Symbol) -> String {
    context.interner.resolve(symbol).to_owned()
}

/// Returns the count of one template repetition level.
fn repetition_count(
    context: &EmitContext<'_>,
    drivers: &[u16],
    parts: &[TemplatePart],
    path: &[usize],
    span: Span,
) -> Result<usize, ExpandError> {
    let mut count: Option<(u16, usize)> = None;
    for driver in drivers {
        let driver_count = context.values.count(*driver, path).unwrap_or(0);
        match count {
            Some((first, first_count)) if first_count != driver_count => {
                let left = context.captures.get(first as usize).map_or_else(
                    || first.to_string(),
                    |capture| name_of(context, capture.name),
                );
                let right = context.captures.get(*driver as usize).map_or_else(
                    || driver.to_string(),
                    |capture| name_of(context, capture.name),
                );
                return Err(ExpandError::RepetitionLength {
                    span,
                    left,
                    left_count: first_count,
                    left_span: hole_span(parts, first).unwrap_or(span),
                    right,
                    right_count: driver_count,
                    right_span: hole_span(parts, *driver).unwrap_or(span),
                });
            }
            Some(_) => {}
            None => count = Some((*driver, driver_count)),
        }
    }
    Ok(count.map_or(0, |(_, count)| count))
}

/// Returns the span of the first hole that splices `capture`, searching the
/// repetition body and the groups nested in it.
///
/// A repetition's drivers are the captures its body uses, so the search finds
/// the hole that made the count differ and the label points at it instead of at
/// the whole repetition.
fn hole_span(parts: &[TemplatePart], capture: u16) -> Option<Span> {
    for part in parts {
        match part {
            TemplatePart::Hole {
                capture: hole,
                span,
                ..
            } if *hole == capture => return Some(*span),
            TemplatePart::Group { parts, .. } | TemplatePart::Repeat { parts, .. } => {
                if let Some(span) = hole_span(parts, capture) {
                    return Some(span);
                }
            }
            _ => {}
        }
    }
    None
}

/// Pushes one token, charging the budget first.
fn push_token(
    out: &mut Vec<Token>,
    context: &mut EmitContext<'_>,
    token: Token,
) -> Result<(), ExpandError> {
    context
        .budget
        .charge_tokens(1)
        .map_err(|kind| ExpandError::Budget {
            span: token.span,
            kind,
            limit: context.budget.limit(kind),
            chain: Vec::new(),
        })?;
    out.push(token);
    Ok(())
}
