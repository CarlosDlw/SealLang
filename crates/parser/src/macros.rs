//! Declarative macro definitions and macro calls.
//!
//! A macro definition is an ordinary item: `macro name -> kind { rules }`. The
//! parser keeps each rule's matcher and template as raw token trees because
//! their meaning depends on capture kinds and repetition operators, not on the
//! program grammar. A macro call is a path, a `!`, and one delimited group; the
//! group is the argument tree and the call's own delimiters are transparent.
//!
//! The parser checks the shape of a definition here: a name, an output kind, at
//! least one rule whose matcher is one group, and a template that parses in the
//! output grammar once its holes are replaced by markers. Everything about
//! capture validity, repetitions, hygiene, and expansion belongs to
//! `seal-expand` and HIR.

use seal_ast::{
    Delimiter, MacroDecl, MacroKind, MacroPath, MacroPathSegment, MacroRule, TokenTree,
};
use seal_lexer::{Token, TokenKind};
use seal_span::Span;
use seal_symbol::Symbol;

use seal_error_codes as codes;

use crate::fragments::{TemplateHole, hole_position_help, template_parse_help, validate_template};
use crate::parser::Parser;

/// The marker prefix that stands for a hole during template validation.
///
/// It is a private-use character, so it cannot collide with an identifier a
/// program can write.
const HOLE_MARKER_PREFIX: char = '\u{e000}';

impl Parser<'_> {
    /// Returns `true` when the current position starts a macro definition.
    ///
    /// The lookahead accepts the prefixes that must be rejected with E2079
    /// (`unsafe`, `const`, and `export "abi"`) so the definition still parses
    /// and the rejection is one diagnostic instead of a cascade.
    pub(crate) fn macro_definition_ahead(&self) -> bool {
        let mut offset = 0;
        if self.nth_kind(offset) == Some(TokenKind::Unsafe)
            || self.nth_kind(offset) == Some(TokenKind::Const)
        {
            offset += 1;
        } else if self.nth_name(offset, "export") {
            offset += 1;
            if matches!(self.nth_kind(offset), Some(TokenKind::Str(_))) {
                offset += 1;
            }
        }
        // The second token is the macro's name. Requiring a name (rather than
        // the full `-> kind {` shape) keeps `macro` usable as the name it is in
        // every other position and lets a malformed header report its own error
        // instead of falling back to a generic item diagnostic.
        self.nth_name(offset, "macro")
            && matches!(self.nth_kind(offset + 1), Some(TokenKind::Ident(_)))
    }

    /// Parses a macro definition item, attaching its docs and attributes.
    ///
    /// `bench` has no meaning on a definition: a macro is not callable at run
    /// time, so the modifier is E2120. Visibility, `@cfg`, and `@deprecated` are
    /// ordinary definition modifiers and are kept for lowering.
    pub(crate) fn parse_macro_item(&mut self) -> seal_ast::ItemId {
        let start = self.current_span();
        let docs = self.pending_docs.take();
        let attributes = std::mem::take(&mut self.item_attributes);
        if self.item_modifiers.export_span.is_some() {
            self.error(codes::E2079, start, "a macro definition cannot be exported")
                .help("export a function the macro expands to instead")
                .emit();
        }
        if self.item_modifiers.is_bench {
            self.error(
                codes::E2120,
                start,
                "a macro definition cannot be a benchmark",
            )
            .help("remove `bench`; a macro expands at compile time and is never benchmarked")
            .emit();
        }
        let item = self.parse_macro_decl(start);
        self.item_modifiers = seal_ast::Modifiers::none();
        self.builder.set_item_docs(item, docs);
        self.builder.set_item_attributes(item, attributes);
        item
    }

    /// Parses a macro definition, reporting the modifiers it cannot carry.
    ///
    /// Visibility and `@cfg`/`@deprecated` are collected by the caller like any
    /// other item prefix. `unsafe`, `const`, and `export` have no meaning on a
    /// definition, so they are rejected here and consumed to reach `macro`.
    pub(crate) fn parse_macro_decl(&mut self, start: Span) -> seal_ast::ItemId {
        if self.at(TokenKind::Unsafe) || self.at(TokenKind::Const) {
            let span = self.current_span();
            let spelling = if self.at(TokenKind::Unsafe) {
                "unsafe"
            } else {
                "const"
            };
            self.error(
                codes::E2079,
                span,
                format!("a macro definition cannot be `{spelling}`"),
            )
            .help("remove the keyword; a macro expands to ordinary code")
            .emit();
            self.bump();
        } else if self.at_name("export") {
            let span = self.current_span();
            self.error(codes::E2079, span, "a macro definition cannot be exported")
                .help("export a function the macro expands to instead")
                .emit();
            self.bump();
            if matches!(self.current_kind(), TokenKind::Str(_)) {
                self.bump();
            }
        }

        self.bump(); // `macro`
        let (name, name_span, name_ctx) = self.expect_name("a macro name");
        let kind = self.parse_macro_kind();
        if self.at(TokenKind::Lt) {
            let span = self.current_span();
            self.error(
                codes::E2200,
                span,
                "a macro definition cannot have generic parameters",
            )
            .help("remove the parameters; captures carry the arguments")
            .emit();
            self.skip_until(|parser| {
                parser.at(TokenKind::LBrace) || parser.at(TokenKind::Semicolon) || parser.is_eof()
            });
        }
        let rules = self.parse_macro_rules(kind);
        let span = start.cover(self.previous_span());
        let declaration = MacroDecl {
            name,
            name_span,
            name_ctx,
            kind,
            rules,
        };
        let item =
            self.builder
                .push_macro_item_with_modifiers(span, declaration, self.item_modifiers);
        self.accept(TokenKind::Semicolon);
        item
    }

    /// Parses the output kind after `->`, reporting E2201 when it is unknown.
    fn parse_macro_kind(&mut self) -> MacroKind {
        if !self.eat(TokenKind::Arrow) {
            let span = self.current_span();
            self.error(
                codes::E2200,
                span,
                "a macro definition needs `->` and an output kind",
            )
            .help("write `macro name -> expr { ... }`; the kinds are `expr`, `ty`, `pat`, `stmt`, and `item`")
            .emit();
            return MacroKind::Expr;
        }
        let token = self.current();
        if let TokenKind::Ident(symbol) = token.kind {
            let text = self.interner.resolve(symbol).to_owned();
            if let Some(kind) = MacroKind::from_name(&text) {
                self.bump();
                return kind;
            }
        }
        let found = self.describe(token.kind);
        self.error(
            codes::E2201,
            token.span,
            format!("{found} is not a macro output kind"),
        )
        .help("the output kinds are `expr`, `ty`, `pat`, `stmt`, and `item`")
        .emit();
        if !self.is_eof() {
            self.bump();
        }
        MacroKind::Expr
    }

    /// Parses the rule block of a macro definition.
    fn parse_macro_rules(&mut self, kind: MacroKind) -> Vec<MacroRule> {
        let mut rules = Vec::new();
        let block_span = self.current_span();
        if !self.eat(TokenKind::LBrace) {
            let span = self.current_span();
            self.error(codes::E2200, span, "a macro definition needs a rule block")
                .help("write `{ (matcher) => template; }` after the output kind")
                .emit();
            return rules;
        }
        while !self.is_eof() && !self.at(TokenKind::RBrace) {
            let before = self.consumed;
            let rule_start = self.current_span();
            if self.at(TokenKind::Semicolon) {
                self.bump();
                continue;
            }
            let Some(matcher) = self.parse_rule_matcher() else {
                self.skip_rule();
                self.ensure_rule_progress(before);
                continue;
            };
            if !self.eat(TokenKind::FatArrow) {
                let span = self.current_span();
                self.error(
                    codes::E2200,
                    span,
                    "a macro rule needs `=>` between its matcher and template",
                )
                .help("write `(matcher) => template;`")
                .emit();
                self.skip_rule();
                self.ensure_rule_progress(before);
                continue;
            }
            let mut template = self.parse_rule_template(kind);
            // A `=>` inside the collected template means the previous rule lost
            // its `;`: the template swallowed the next rule's header. Report the
            // missing separator, keep the tokens before it, and resume after the
            // next rule's terminator.
            if let Some(arrow) = template.iter().position(
                |tree| matches!(tree, TokenTree::Token(token) if token.kind == TokenKind::FatArrow),
            ) {
                let span = template[arrow].span();
                self.error(codes::E2200, span, "a macro rule must end with `;`")
                    .help("put a `;` between rules; the last one is optional")
                    .emit();
                template.truncate(arrow);
                self.skip_to_next_rule();
            }
            if !template.is_empty() {
                self.validate_rule_template(kind, &matcher, &template);
            }
            let span = rule_start.cover(self.previous_span());
            rules.push(MacroRule {
                matcher,
                template,
                span,
            });
            if !self.eat(TokenKind::Semicolon) && !self.at(TokenKind::RBrace) && !self.is_eof() {
                let span = self.current_span();
                self.error(codes::E2200, span, "a macro rule must end with `;`")
                    .help("put a `;` between rules; the last one is optional")
                    .emit();
                self.skip_rule();
            }
            self.ensure_rule_progress(before);
        }
        self.accept(TokenKind::RBrace);
        if rules.is_empty() {
            self.error(
                codes::E2200,
                block_span,
                "a macro definition needs at least one rule",
            )
            .help("write `(matcher) => template;` inside the rule block")
            .emit();
        }
        rules
    }

    /// Consumes the matcher group of one rule.
    fn parse_rule_matcher(&mut self) -> Option<TokenTree> {
        let token = self.current();
        if matches!(
            token.kind,
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace
        ) {
            Some(self.take_token_tree())
        } else {
            let found = self.describe(token.kind);
            self.error(
                codes::E2200,
                token.span,
                format!("a macro rule starts with a matcher group, found {found}"),
            )
            .help("write the matcher as one delimited group, for example `($value:expr)`")
            .emit();
            None
        }
    }

    /// Consumes the template of one rule.
    ///
    /// `stmt` and `item` macros produce a list, so their template is exactly one
    /// braced group. The other kinds take the token sequence up to the rule's
    /// `;` or the end of the rule block. Holes are replaced by markers and the
    /// resulting stream is validated in the output grammar.
    fn parse_rule_template(&mut self, kind: MacroKind) -> Vec<TokenTree> {
        let mut trees = Vec::new();
        if kind.is_list() {
            if self.at(TokenKind::LBrace) {
                trees.push(self.take_token_tree());
            } else {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E2200,
                    self.current_span(),
                    format!(
                        "the template of a {} macro is a braced list, found {found}",
                        kind.as_str()
                    ),
                )
                .help("write `{ ... }` after `=>`")
                .emit();
                self.skip_rule();
                return trees;
            }
        } else {
            while !self.is_eof() && !self.at(TokenKind::Semicolon) && !self.at(TokenKind::RBrace) {
                trees.push(self.take_token_tree());
            }
        }
        trees
    }

    /// Skips to the terminator of the rule after the current position.
    ///
    /// Used when a rule lost its `;`: the current position is already inside the
    /// following rule, so recovery consumes through that rule's `;` and leaves
    /// the definition in a state the loop can continue from.
    fn skip_to_next_rule(&mut self) {
        while !self.is_eof() && !self.at(TokenKind::Semicolon) && !self.at(TokenKind::RBrace) {
            self.bump();
        }
        self.accept(TokenKind::Semicolon);
    }

    /// Skips to the end of the current rule.
    fn skip_rule(&mut self) {
        while !self.is_eof() && !self.at(TokenKind::Semicolon) && !self.at(TokenKind::RBrace) {
            self.bump();
        }
        self.accept(TokenKind::Semicolon);
    }

    /// Guarantees progress inside the rule loop.
    fn ensure_rule_progress(&mut self, before: usize) {
        if self.consumed == before && !self.is_eof() {
            self.bump();
        }
    }

    /// Returns `true` when the current position is a macro call path.
    ///
    /// The scan is a lookahead only: a path followed by `!` is a call, while the
    /// same path without `!` keeps its ordinary meaning.
    pub(crate) fn macro_call_ahead(&self) -> bool {
        self.macro_call_ahead_from(0)
    }

    /// Returns `true` when an item-position macro call starts here.
    ///
    /// `unsafe` and `const` are consumed by the item caller rather than by a
    /// grammar production of their own, so the scan skips them: the call still
    /// parses and the rejection is one E2079 at the call instead of a generic
    /// "expected an item" cascade.
    pub(crate) fn item_macro_call_ahead(&self) -> bool {
        let mut offset = 0;
        while matches!(
            self.nth_kind(offset),
            Some(TokenKind::Unsafe) | Some(TokenKind::Const)
        ) {
            offset += 1;
        }
        self.macro_call_ahead_from(offset)
    }

    /// Parses an item-position macro call, attaching its docs and `@cfg`.
    ///
    /// A call carries no prefix of its own: visibility, `unsafe`, `const`,
    /// `export`, a `deprecated` modifier, and every attribute except `@cfg` are
    /// E2079, because the items the call produces carry their own prefixes. The
    /// rejected attributes are dropped so lowering does not report them a
    /// second time, and the optional trailing `;` is consumed here.
    pub(crate) fn parse_macro_call_item(&mut self) -> seal_ast::ItemId {
        let start = self.current_span();
        let docs = self.pending_docs.take();
        let attributes = std::mem::take(&mut self.item_attributes);
        let modifiers = std::mem::take(&mut self.item_modifiers);

        if modifiers.has_visibility {
            self.error(
                codes::E2079,
                start,
                "a macro call cannot have a visibility modifier",
            )
            .help("give the generated items their own visibility")
            .emit();
        }
        if let Some(span) = modifiers.export_span {
            self.error(codes::E2079, span, "a macro call cannot be exported")
                .help("export a function the macro expands to instead")
                .emit();
        }
        if let Some(span) = modifiers.bench_span {
            self.error(codes::E2079, span, "a macro call cannot be a benchmark")
                .help("benchmark a function the macro expands to instead")
                .emit();
        }
        if let Some(deprecation) = modifiers.deprecated {
            self.error(
                codes::E2079,
                deprecation.span,
                "a macro call cannot be deprecated",
            )
            .help("deprecate the macro definition, or the items it generates")
            .emit();
        }

        let mut kept = Vec::with_capacity(attributes.len());
        for attribute in attributes {
            let name = self.interner.resolve(attribute.name).to_owned();
            if name == "cfg" {
                kept.push(attribute);
            } else {
                self.error(
                    codes::E2079,
                    attribute.span,
                    format!("a macro call cannot carry `@{name}`"),
                )
                .help("write the attribute on the items the macro expands to")
                .emit();
            }
        }

        if self.at(TokenKind::Unsafe) || self.at(TokenKind::Const) {
            let span = self.current_span();
            let spelling = if self.at(TokenKind::Unsafe) {
                "unsafe"
            } else {
                "const"
            };
            self.error(
                codes::E2079,
                span,
                format!("a macro call cannot be `{spelling}`"),
            )
            .help("remove the keyword; the call expands to ordinary items")
            .emit();
            self.bump();
        }

        let Some(call) = self.parse_macro_call() else {
            let span = start.cover(self.previous_span());
            return self.builder.push_item(seal_ast::ItemKind::Error, span);
        };
        self.accept(TokenKind::Semicolon);
        let span = start.cover(self.previous_span());
        let mut kept_modifiers = seal_ast::Modifiers::none();
        kept_modifiers.cfg = modifiers.cfg;
        let item = self
            .builder
            .push_macro_call_item(span, call, kept_modifiers);
        self.builder.set_item_docs(item, docs);
        self.builder.set_item_attributes(item, kept);
        item
    }

    /// Returns `true` when the macro call path at `offset` ends in `!`.
    fn macro_call_ahead_from(&self, mut offset: usize) -> bool {
        if !matches!(self.nth_kind(offset), Some(TokenKind::Ident(_))) {
            return false;
        }
        offset += 1;
        while self.nth_kind(offset) == Some(TokenKind::ColonColon)
            && matches!(self.nth_kind(offset + 1), Some(TokenKind::Ident(_)))
        {
            offset += 2;
        }
        self.nth_kind(offset) == Some(TokenKind::Bang)
    }

    /// Parses a macro call at the current position.
    ///
    /// The caller guarantees [`Parser::macro_call_ahead`]. The returned call
    /// owns its path and argument tree; the call's own delimiter is not part of
    /// the tree.
    pub(crate) fn parse_macro_call(&mut self) -> Option<seal_ast::MacroCall> {
        let start = self.current_span();
        let (name, name_span, ctx) = self.expect_name("a macro name");
        let mut segments = Vec::new();
        let mut end = name_span;
        while self.at(TokenKind::ColonColon)
            && matches!(self.nth_kind(1), Some(TokenKind::Ident(_)))
        {
            self.bump();
            let (segment_name, segment_span, segment_ctx) =
                self.expect_name("a macro path segment");
            segments.push(MacroPathSegment {
                name: segment_name,
                name_span: segment_span,
                ctx: segment_ctx,
            });
            end = segment_span;
        }
        let root = MacroPathSegment {
            name,
            name_span,
            ctx,
        };
        let path = MacroPath {
            root,
            segments,
            span: start.cover(end),
        };
        if !self.eat(TokenKind::Bang) {
            return None;
        }
        let bang_span = self.previous_span();
        let args = self.parse_call_args()?;
        let span = start.cover(self.previous_span());
        Some(seal_ast::MacroCall {
            path,
            args,
            span,
            bang_span,
        })
    }

    /// Consumes one delimited group as a call's argument tree.
    ///
    /// A `.` after the group is rejected: a macro call is not a value, so there
    /// is nothing to index or call. The group's own delimiter is not part of the
    /// tree, which is what makes the outer delimiter transparent.
    fn parse_call_args(&mut self) -> Option<TokenTree> {
        let token = self.current();
        let delimiter = match token.kind {
            TokenKind::LParen => Delimiter::Paren,
            TokenKind::LBracket => Delimiter::Bracket,
            TokenKind::LBrace => Delimiter::Brace,
            _ => {
                let found = self.describe(token.kind);
                self.error(
                    codes::E1006,
                    token.span,
                    format!("a macro call needs a delimiter after `!`, found {found}"),
                )
                .help("write `name!(...)`, `name![...]`, or `name!{...}`")
                .emit();
                return None;
            }
        };
        let tree = self.take_token_tree();
        debug_assert!(matches!(
            delimiter,
            Delimiter::Paren | Delimiter::Bracket | Delimiter::Brace
        ));
        Some(tree)
    }

    /// Replaces a rule's holes with markers and validates it in `kind`'s grammar.
    ///
    /// Called by the definition parser once both halves of a rule are known. The
    /// check is structural: a template that is not one expression, or a hole in a
    /// position its kind cannot fill, is diagnosed at the definition. Capture
    /// validity, repetition shapes, and hygiene stay with the engine.
    pub(crate) fn validate_rule_template(
        &mut self,
        kind: MacroKind,
        matcher: &TokenTree,
        template: &[TokenTree],
    ) {
        let holes = rule_holes(matcher, self.interner());
        if holes
            .iter()
            .any(|hole| hole.kind == seal_ast::CaptureKind::Tt)
        {
            // A `tt` splice is checked only when the emitted tokens are reparsed
            // (E2223), because the template cannot be parsed before the splice is
            // known.
            return;
        }
        // A list template is one braced group; the grammar it is validated in is
        // the list itself, so the braces are not part of the fragment.
        let body = if kind.is_list() {
            match template {
                [TokenTree::Group { tokens, .. }] => tokens.as_slice(),
                other => other,
            }
        } else {
            template
        };
        let mut marked = Vec::new();
        let mut tokens = Vec::new();
        mark_template(body, &holes, self.interner(), &mut marked);
        flatten(&marked, &mut tokens);
        if let Err(error) = validate_template(kind, &tokens, &holes, self.interner()) {
            let help = if error.code.code() == codes::E2207.code() {
                hole_position_help()
            } else {
                template_parse_help()
            };
            self.error(error.code, error.span, error.message)
                .help(help)
                .emit();
        }
    }
}

/// Returns the capture holes a matcher declares.
///
/// Repetition groups are walked because the captures inside them are bound by
/// the same rule; `#` and backtick spellings are not holes and are skipped.
fn rule_holes(matcher: &TokenTree, interner: &seal_symbol::Interner) -> Vec<TemplateHole> {
    let mut holes = Vec::new();
    collect_holes(matcher, interner, &mut holes);
    holes
}

fn collect_holes(
    tree: &TokenTree,
    interner: &seal_symbol::Interner,
    holes: &mut Vec<TemplateHole>,
) {
    let TokenTree::Group { tokens, .. } = tree else {
        return;
    };
    let mut index = 0;
    while index < tokens.len() {
        match &tokens[index] {
            TokenTree::Token(token) if token.kind == TokenKind::Dollar => {
                let Some(TokenTree::Token(name_token)) = tokens.get(index + 1) else {
                    index += 1;
                    continue;
                };
                let TokenKind::Ident(name) = name_token.kind else {
                    index += 1;
                    continue;
                };
                let mut kind = None;
                let mut span = name_token.span;
                if let (Some(TokenTree::Token(colon)), Some(TokenTree::Token(kind_token))) =
                    (tokens.get(index + 2), tokens.get(index + 3))
                {
                    if colon.kind == TokenKind::Colon {
                        if let TokenKind::Ident(kind_name) = kind_token.kind {
                            let text = interner.resolve(kind_name);
                            if let Some(parsed) = seal_ast::CaptureKind::from_name(text) {
                                kind = Some(parsed);
                                span = span.cover(kind_token.span);
                            }
                        }
                    }
                }
                if let Some(kind) = kind {
                    let marker = hole_marker(name, interner);
                    holes.push(TemplateHole { marker, kind, span });
                    index += 4;
                    continue;
                }
                index += 1;
            }
            TokenTree::Group { .. } => {
                collect_holes(&tokens[index], interner, holes);
                index += 1;
            }
            TokenTree::Token(_) => index += 1,
        }
    }
}

/// Returns the marker symbol that stands for a capture named `name`.
fn hole_marker(name: Symbol, interner: &seal_symbol::Interner) -> Symbol {
    let text = interner.resolve(name);
    interner.intern(&format!("{HOLE_MARKER_PREFIX}{text}"))
}

/// Replaces `$name` pairs with single marker tokens.
fn mark_template(
    template: &[TokenTree],
    holes: &[TemplateHole],
    interner: &seal_symbol::Interner,
    out: &mut Vec<TokenTree>,
) {
    let mut index = 0;
    while index < template.len() {
        match &template[index] {
            TokenTree::Token(token) if token.kind == TokenKind::Dollar => {
                // A repetition in the template repeats its body, so the output
                // grammar sees one copy of the body where the repetition is
                // written. Validating the repetition syntax itself would report
                // every repetition as a parse error, and validating only the
                // body's first hole would reject a body that spells a whole
                // construct, such as a field declaration.
                if let Some(TokenTree::Group { tokens, .. }) = template.get(index + 1) {
                    // A separator written as the first token of the body
                    // belongs to the repetition, not to the body's syntax.
                    let element = match tokens.first() {
                        Some(TokenTree::Token(separator))
                            if tokens.len() > 1 && separator.kind.is_separator() =>
                        {
                            &tokens[1..]
                        }
                        _ => tokens.as_slice(),
                    };
                    let mut inner = Vec::new();
                    mark_template(element, holes, interner, &mut inner);
                    out.extend(inner);
                    index += 2;
                    // The repetition may carry a separator before its operator,
                    // as in `$($item),*`; both belong to the repetition syntax
                    // and produce no syntax of their own.
                    if matches!(
                        template.get(index),
                        Some(TokenTree::Token(separator))
                            if matches!(separator.kind, TokenKind::Comma | TokenKind::Semicolon)
                                && matches!(
                                    template.get(index + 1),
                                    Some(TokenTree::Token(operator))
                                        if matches!(
                                            operator.kind,
                                            TokenKind::Star
                                                | TokenKind::Plus
                                                | TokenKind::Question
                                        )
                                )
                    ) {
                        index += 2;
                    } else if matches!(
                        template.get(index),
                        Some(TokenTree::Token(operator))
                            if matches!(
                                operator.kind,
                                TokenKind::Star | TokenKind::Plus | TokenKind::Question
                            )
                    ) {
                        index += 1;
                    }
                    continue;
                }
                let Some(TokenTree::Token(name_token)) = template.get(index + 1) else {
                    index += 1;
                    continue;
                };
                let TokenKind::Ident(name) = name_token.kind else {
                    index += 1;
                    continue;
                };
                let marker = hole_marker(name, interner);
                let known = holes.iter().any(|hole| hole.marker == marker);
                let span = token.span.cover(name_token.span);
                if known {
                    out.push(TokenTree::Token(
                        Token::new(TokenKind::Ident(marker), span, token.preceded_by_newline)
                            .with_ctx(token.ctx),
                    ));
                }
                index += 2;
            }
            // A caller name is a name the call site supplies, so the output
            // grammar sees the plain identifier and the check stays about the
            // position, exactly as for a capture hole.
            TokenTree::Token(token) if token.kind == TokenKind::Hash => {
                match template.get(index + 1) {
                    Some(TokenTree::Token(next)) if matches!(next.kind, TokenKind::Ident(_)) => {
                        out.push(template[index + 1].clone());
                        index += 2;
                    }
                    _ => {
                        out.push(template[index].clone());
                        index += 1;
                    }
                }
            }
            // An identifier template renders one identifier, so the parser sees
            // a placeholder name and the rendered spelling is checked by the
            // engine when the template expands.
            TokenTree::Token(Token {
                kind: TokenKind::Backtick(_),
                span,
                preceded_by_newline,
                ctx,
            }) => {
                let name = interner.intern("__identifier_template");
                out.push(TokenTree::Token(
                    Token::new(TokenKind::Ident(name), *span, *preceded_by_newline).with_ctx(*ctx),
                ));
                index += 1;
            }
            TokenTree::Group {
                delimiter,
                open,
                close,
                tokens,
            } => {
                let mut inner = Vec::new();
                mark_template(tokens, holes, interner, &mut inner);
                out.push(TokenTree::Group {
                    delimiter: *delimiter,
                    open: *open,
                    close: *close,
                    tokens: inner,
                });
                index += 1;
            }
            TokenTree::Token(_) => {
                out.push(template[index].clone());
                index += 1;
            }
        }
    }
}

/// Appends every token of a tree to `out`, delimiters included.
fn flatten(trees: &[TokenTree], out: &mut Vec<Token>) {
    for tree in trees {
        match tree {
            TokenTree::Token(token) => out.push(*token),
            TokenTree::Group {
                open,
                close,
                tokens,
                ..
            } => {
                out.push(*open);
                flatten(tokens, out);
                out.push(*close);
            }
        }
    }
}
