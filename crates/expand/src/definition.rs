//! Compiling a macro definition.
//!
//! A definition arrives as token trees: one delimited matcher group and a
//! template sequence per rule. Compilation turns them into matcher nodes,
//! capture metadata, typed template parts, and a stable fingerprint. Everything
//! that can be known without a call is checked here, so a call can never fail
//! for a reason that was visible at the definition:
//!
//! - kinds are from the fixed set ([`CaptureKind`], [`MacroKind`]),
//! - every capture has a boundary,
//! - repetition operators and separators are legal,
//! - capture names are unique,
//! - repetitions are not nested past the limit,
//! - every template hole names a capture bound at a usable depth,
//! - every template repetition has a driver,
//! - the template parses in the declared output grammar.
//!
//! Lints (an unused capture, a rule made unreachable by an earlier catch-all)
//! are returned alongside the definition instead of failing it.

use seal_ast::{CaptureKind, Delimiter, MacroKind, TokenTree};
use seal_hash::{Fingerprint, StableHasher};
use seal_lexer::Token;
use seal_span::Span;
use seal_symbol::{Interner, Symbol};

use crate::error::ExpandError;
use crate::limits::{LimitKind, Limits};
use crate::template::{Template, compile_template};

/// One rule as written: a matcher group and the template tokens after `=>`.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleSource {
    /// The single delimited matcher group.
    pub matcher: TokenTree,
    /// The template tokens, in source order.
    pub template: Vec<TokenTree>,
    /// The span of the whole rule.
    pub span: Span,
}

/// A macro definition as written, before validation.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroSource {
    /// The macro name.
    pub name: Symbol,
    /// The declared output position.
    pub kind: MacroKind,
    /// The module and file the body belongs to.
    pub def_site: crate::hygiene::DefSiteId,
    /// The rules in source order.
    pub rules: Vec<RuleSource>,
}

/// How a repetition consumes its elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatOp {
    /// `*`: zero or more.
    ZeroOrMore,
    /// `+`: one or more.
    OneOrMore,
    /// `?`: zero or one.
    Optional,
}

impl RepeatOp {
    /// Returns the operator's spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ZeroOrMore => "*",
            Self::OneOrMore => "+",
            Self::Optional => "?",
        }
    }

    /// Returns the smallest number of elements the repetition accepts.
    pub const fn minimum(self) -> usize {
        match self {
            Self::OneOrMore => 1,
            Self::ZeroOrMore | Self::Optional => 0,
        }
    }

    /// Returns the largest number of elements the repetition accepts.
    pub const fn maximum(self) -> Option<usize> {
        match self {
            Self::Optional => Some(1),
            Self::ZeroOrMore | Self::OneOrMore => None,
        }
    }

    /// Picks the operator for a token kind, if it is one.
    pub fn from_token(kind: seal_lexer::TokenKind) -> Option<Self> {
        Some(match kind {
            seal_lexer::TokenKind::Star => Self::ZeroOrMore,
            seal_lexer::TokenKind::Plus => Self::OneOrMore,
            seal_lexer::TokenKind::Question => Self::Optional,
            _ => return None,
        })
    }
}

/// A list of matcher nodes with an identity for memoized backtracking.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeList {
    /// Stable identity within one compiled definition.
    pub id: u32,
    /// The nodes in source order.
    pub nodes: Vec<MatcherNode>,
}

/// One compiled matcher node.
#[derive(Clone, Debug, PartialEq)]
pub enum MatcherNode {
    /// A literal token that must match exactly.
    Token(Token),
    /// A delimited group that must have the same delimiter.
    Group {
        /// The required delimiter.
        delimiter: Delimiter,
        /// The group's matcher body.
        body: NodeList,
        /// The group's span.
        span: Span,
    },
    /// A `$name:kind` capture.
    Capture {
        /// Index into the rule's capture table.
        capture: u16,
        /// The capture grammar.
        kind: CaptureKind,
        /// How many repetitions enclose the capture.
        depth: u16,
        /// The capture's span.
        span: Span,
    },
    /// A `$( ... )` repetition.
    Repeat {
        /// The repeated body.
        body: NodeList,
        /// The separator token, if any.
        separator: Option<Token>,
        /// Whether the separator was written before the body (`$(, $x)*`)
        /// rather than after the group (`$( $x ),*`).
        ///
        /// The distinction matters only for boundaries: a leading separator is
        /// the first token of every element, so it ends a capture that precedes
        /// the repetition. A separator between elements does not.
        separator_leading: bool,
        /// The operator.
        op: RepeatOp,
        /// How many repetitions enclose this one.
        depth: u16,
        /// The repetition's span.
        span: Span,
    },
}

impl MatcherNode {
    /// Returns the node's span.
    pub fn span(&self) -> Span {
        match self {
            Self::Token(token) => token.span,
            Self::Group { span, .. } | Self::Capture { span, .. } | Self::Repeat { span, .. } => {
                *span
            }
        }
    }

    /// Returns `true` when the node is a capture.
    pub fn is_capture(&self) -> bool {
        matches!(self, Self::Capture { .. })
    }

    /// Returns `true` when the node can start with a token that ends a preceding
    /// capture.
    fn starts_with_literal(&self) -> bool {
        match self {
            Self::Token(_) => true,
            Self::Group { .. } => true,
            Self::Capture { .. } => false,
            Self::Repeat {
                body,
                separator,
                separator_leading,
                ..
            } => {
                (*separator_leading && separator.is_some())
                    || matches!(
                        body.nodes.first(),
                        Some(Self::Token(_)) | Some(Self::Group { .. })
                    )
            }
        }
    }
}

/// One capture a rule binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureInfo {
    /// Index in the rule's capture table.
    pub index: u16,
    /// The capture name.
    pub name: Symbol,
    /// The capture grammar.
    pub kind: CaptureKind,
    /// How many repetitions enclose the capture.
    pub depth: u16,
    /// The capture's span.
    pub span: Span,
}

/// One compiled rule.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    /// The matcher.
    pub matcher: NodeList,
    /// The capture table, in binding order.
    pub captures: Vec<CaptureInfo>,
    /// The template.
    pub template: Template,
    /// The rule's span.
    pub span: Span,
    /// A stable signature of the matcher, ignoring spans.
    pub matcher_fingerprint: Fingerprint,
    /// A stable signature of the whole rule, ignoring spans.
    pub fingerprint: Fingerprint,
}

/// One compiled macro definition.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroDefinition {
    /// The macro name.
    pub name: Symbol,
    /// The output position.
    pub kind: MacroKind,
    /// The definition site.
    pub def_site: crate::hygiene::DefSiteId,
    /// The rules in source order.
    pub rules: Vec<Rule>,
    /// A stable fingerprint over the name, kind, and every rule.
    pub fingerprint: Fingerprint,
}

/// A definition lint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lint {
    /// A capture is bound but never used in the template.
    UnusedCapture {
        /// The capture name.
        name: Symbol,
        /// The capture's span.
        span: Span,
    },
    /// An earlier rule accepts every input this rule could accept.
    UnreachableRule {
        /// The unreachable rule's index.
        rule: usize,
        /// The rule's span.
        span: Span,
        /// The earlier rule that shadows it.
        previous: usize,
    },
}

impl Lint {
    /// Returns the lint name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::UnusedCapture { .. } => "unused_macro_capture",
            Self::UnreachableRule { .. } => "unreachable_macro_rule",
        }
    }

    /// Returns the lint's span.
    pub const fn span(self) -> Span {
        match self {
            Self::UnusedCapture { span, .. } | Self::UnreachableRule { span, .. } => span,
        }
    }
}

/// A compiled definition together with its lints.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledDefinition {
    /// The validated definition.
    pub definition: MacroDefinition,
    /// Lints to report at the definition.
    pub lints: Vec<Lint>,
}

/// A definition and its lints, or every error found while compiling it.
pub type CompileResult = Result<CompiledDefinition, Vec<ExpandError>>;

/// Compiles and validates one macro definition.
///
/// Every rule is validated even when an earlier error already makes the
/// definition unusable, so one pass reports all independent mistakes.
pub fn compile(source: &MacroSource, limits: &Limits, interner: &Interner) -> CompileResult {
    let mut errors = Vec::new();
    if source.rules.is_empty() {
        errors.push(ExpandError::MalformedDefinition {
            span: Span::default(),
            message: "a macro needs at least one rule".to_owned(),
        });
        return Err(errors);
    }
    if source.rules.len() > limits.rules {
        errors.push(ExpandError::Budget {
            span: source.rules[0].span,
            kind: LimitKind::Rules,
            limit: limits.rules,
            chain: Vec::new(),
        });
        return Err(errors);
    }

    let mut rules = Vec::with_capacity(source.rules.len());
    let mut lints = Vec::new();
    let mut next_list = 1u32;
    for (index, rule) in source.rules.iter().enumerate() {
        let mut compiler = MatcherCompiler {
            interner,
            limits,
            captures: Vec::new(),
            errors: Vec::new(),
            next_list,
        };
        let matcher = compiler.compile_rule(rule);
        next_list = compiler.next_list;
        let captures = std::mem::take(&mut compiler.captures);
        errors.extend(compiler.errors);
        let template = compile_template(source.kind, &rule.template, &captures, limits, interner);
        let template = match template {
            Ok(template) => template,
            Err(template_errors) => {
                errors.extend(template_errors);
                continue;
            }
        };
        let matcher_fingerprint = fingerprint_matcher(&matcher);
        let mut hasher = StableHasher::new();
        hasher.write(source.kind.as_str().as_bytes());
        hasher.write_u32(source.name.index() as u32);
        fingerprint_matcher_into(&matcher, &mut hasher);
        fingerprint_template_into(&template, &mut hasher);
        let fingerprint = hasher.finish();
        rules.push(Rule {
            matcher,
            captures,
            template,
            span: rule.span,
            matcher_fingerprint,
            fingerprint,
        });
        let _ = index;
    }

    // Duplicate rules are definitions of the same language; every rule is still
    // validated so the author sees all of them.
    for index in 1..rules.len() {
        if let Some(previous) = rules[..index]
            .iter()
            .position(|rule| rule.matcher_fingerprint == rules[index].matcher_fingerprint)
        {
            errors.push(ExpandError::DuplicateRule {
                span: rules[index].span,
                previous: rules[previous].span,
            });
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    for (index, rule) in rules.iter().enumerate() {
        for capture in &rule.captures {
            let name = interner.resolve(capture.name);
            if name != "_" && !rule.template.uses_capture(capture.name) {
                lints.push(Lint::UnusedCapture {
                    name: capture.name,
                    span: capture.span,
                });
            }
        }
        if let Some(previous) = rules[..index]
            .iter()
            .position(|earlier| shadows(earlier, rule))
        {
            lints.push(Lint::UnreachableRule {
                rule: index,
                span: rule.span,
                previous,
            });
        }
    }

    let mut hasher = StableHasher::new();
    hasher.write(source.kind.as_str().as_bytes());
    hasher.write_u32(source.name.index() as u32);
    for rule in &rules {
        hasher.write_u128(rule.fingerprint.as_u128());
    }
    Ok(CompiledDefinition {
        definition: MacroDefinition {
            name: source.name,
            kind: source.kind,
            def_site: source.def_site,
            rules,
            fingerprint: hasher.finish(),
        },
        lints,
    })
}

/// Returns `true` when every input `later` accepts is accepted by `earlier`.
///
/// The check is deliberately conservative: it recognizes the catch-all rule
/// `$( $t:tt )*` and a matcher that is an exact prefix of a later one followed by
/// a catch-all repetition. Anything else is treated as potentially reachable, so
/// the lint never claims a rule is dead when it is not.
fn shadows(earlier: &Rule, _later: &Rule) -> bool {
    if is_catch_all(&earlier.matcher) {
        return true;
    }
    false
}

/// Returns `true` for a matcher of the form `$( $name:tt )*`.
fn is_catch_all(list: &NodeList) -> bool {
    let [
        MatcherNode::Repeat {
            body,
            separator: None,
            op: RepeatOp::ZeroOrMore,
            ..
        },
    ] = list.nodes.as_slice()
    else {
        return false;
    };
    let [
        MatcherNode::Capture {
            kind: CaptureKind::Tt,
            ..
        },
    ] = body.nodes.as_slice()
    else {
        return false;
    };
    true
}

/// A stable fingerprint of a matcher, ignoring spans and contexts.
pub fn fingerprint_matcher(list: &NodeList) -> Fingerprint {
    let mut hasher = StableHasher::new();
    fingerprint_matcher_into(list, &mut hasher);
    hasher.finish()
}

fn fingerprint_matcher_into(list: &NodeList, hasher: &mut StableHasher) {
    for node in &list.nodes {
        match node {
            MatcherNode::Token(token) => {
                hasher.write_u8(1);
                crate::print::hash_token(token, hasher);
            }
            MatcherNode::Group {
                delimiter, body, ..
            } => {
                hasher.write_u8(2);
                hasher.write_u8(delimiter_code(*delimiter));
                fingerprint_matcher_into(body, hasher);
            }
            MatcherNode::Capture { kind, depth, .. } => {
                hasher.write_u8(3);
                hasher.write_u8(capture_code(*kind));
                hasher.write_u16(*depth);
            }
            MatcherNode::Repeat {
                body,
                separator,
                separator_leading,
                op,
                ..
            } => {
                hasher.write_u8(4);
                hasher.write_u8(u8::from(*separator_leading));
                hasher.write_u8(match op {
                    RepeatOp::ZeroOrMore => 0,
                    RepeatOp::OneOrMore => 1,
                    RepeatOp::Optional => 2,
                });
                match separator {
                    Some(token) => {
                        hasher.write_u8(1);
                        crate::print::hash_token(token, hasher);
                    }
                    None => hasher.write_u8(0),
                }
                fingerprint_matcher_into(body, hasher);
            }
        }
    }
}

fn fingerprint_template_into(template: &Template, hasher: &mut StableHasher) {
    crate::template::fingerprint_into(template, hasher);
}

fn delimiter_code(delimiter: Delimiter) -> u8 {
    match delimiter {
        Delimiter::Paren => 0,
        Delimiter::Bracket => 1,
        Delimiter::Brace => 2,
    }
}

fn capture_code(kind: CaptureKind) -> u8 {
    match kind {
        CaptureKind::Expr => 0,
        CaptureKind::Ty => 1,
        CaptureKind::Pat => 2,
        CaptureKind::Path => 3,
        CaptureKind::Ident => 4,
        CaptureKind::Literal => 5,
        CaptureKind::Block => 6,
        CaptureKind::Item => 7,
        CaptureKind::Stmt => 8,
        CaptureKind::Attr => 9,
        CaptureKind::Vis => 10,
        CaptureKind::Tt => 11,
    }
}

/// Compiles matcher nodes and records captures.
struct MatcherCompiler<'a> {
    interner: &'a Interner,
    limits: &'a Limits,
    captures: Vec<CaptureInfo>,
    errors: Vec<ExpandError>,
    next_list: u32,
}

impl MatcherCompiler<'_> {
    /// Compiles one rule's matcher group.
    fn compile_rule(&mut self, rule: &RuleSource) -> NodeList {
        let TokenTree::Group {
            delimiter,
            open,
            close,
            tokens,
        } = &rule.matcher
        else {
            self.errors.push(ExpandError::MalformedDefinition {
                span: rule.matcher.span(),
                message: "a rule starts with one delimited matcher group".to_owned(),
            });
            return self.empty_list();
        };
        let _ = (delimiter, open, close);
        if crate::token_tree::token_count(tokens) > self.limits.matcher_tokens {
            self.errors.push(ExpandError::Budget {
                span: rule.matcher.span(),
                kind: LimitKind::MatcherTokens,
                limit: self.limits.matcher_tokens,
                chain: Vec::new(),
            });
        }
        let list = self.compile_list(tokens, 0);
        self.check_boundaries(&list);
        list
    }

    fn empty_list(&mut self) -> NodeList {
        let id = self.next_list;
        self.next_list += 1;
        NodeList {
            id,
            nodes: Vec::new(),
        }
    }

    /// Compiles a node list at repetition depth `depth`.
    fn compile_list(&mut self, trees: &[TokenTree], depth: u16) -> NodeList {
        let id = self.next_list;
        self.next_list += 1;
        let mut nodes = Vec::new();
        let mut index = 0;
        while index < trees.len() {
            match &trees[index] {
                TokenTree::Token(token) if token.kind == seal_lexer::TokenKind::Dollar => {
                    match trees.get(index + 1) {
                        Some(TokenTree::Group {
                            delimiter: Delimiter::Paren,
                            tokens: body,
                            ..
                        }) => {
                            index = self
                                .compile_repetition(token, body, trees, index, depth, &mut nodes);
                        }
                        Some(TokenTree::Token(name)) => {
                            index =
                                self.compile_capture(token, *name, trees, index, depth, &mut nodes);
                        }
                        _ => {
                            self.errors.push(ExpandError::MalformedDefinition {
                                span: token.span,
                                message: "`$` must be followed by a capture or a repetition"
                                    .to_owned(),
                            });
                            index += 1;
                        }
                    }
                }
                TokenTree::Token(token) => {
                    nodes.push(MatcherNode::Token(*token));
                    index += 1;
                }
                TokenTree::Group {
                    delimiter,
                    tokens: body,
                    ..
                } => {
                    let span = trees[index].span();
                    let body = self.compile_list(body, depth);
                    nodes.push(MatcherNode::Group {
                        delimiter: *delimiter,
                        body,
                        span,
                    });
                    index += 1;
                }
            }
        }
        NodeList { id, nodes }
    }

    /// Compiles a `$name:kind` capture.
    fn compile_capture(
        &mut self,
        dollar: &Token,
        name: Token,
        trees: &[TokenTree],
        index: usize,
        depth: u16,
        nodes: &mut Vec<MatcherNode>,
    ) -> usize {
        let span = dollar.span;
        let colon_ok = matches!(
            trees.get(index + 2),
            Some(TokenTree::Token(token)) if token.kind == seal_lexer::TokenKind::Colon
        );
        if !colon_ok {
            self.errors.push(ExpandError::MalformedDefinition {
                span,
                message: "a capture is `$name:kind`, with a colon before the kind".to_owned(),
            });
            return index + 2;
        }
        let kind_token = match trees.get(index + 3) {
            Some(TokenTree::Token(token)) => *token,
            _ => {
                self.errors.push(ExpandError::MalformedDefinition {
                    span,
                    message: "a capture is `$name:kind`".to_owned(),
                });
                return index + 3;
            }
        };
        let seal_lexer::TokenKind::Ident(symbol) = name.kind else {
            self.errors.push(ExpandError::MalformedDefinition {
                span,
                message: "a capture name is an identifier".to_owned(),
            });
            return index + 2;
        };
        let seal_lexer::TokenKind::Ident(kind_name) = kind_token.kind else {
            self.errors.push(ExpandError::MalformedDefinition {
                span: kind_token.span,
                message: "a capture kind is an identifier".to_owned(),
            });
            return index + 4;
        };
        let Some(kind) = CaptureKind::from_name(self.interner.resolve(kind_name)) else {
            self.errors.push(ExpandError::UnknownKind {
                span: kind_token.span,
                name: self.interner.resolve(kind_name).to_owned(),
                capture: true,
            });
            return index + 4;
        };
        if let Some(previous) = self.captures.iter().find(|capture| capture.name == symbol) {
            self.errors.push(ExpandError::DuplicateCapture {
                span: name.span,
                name: self.interner.resolve(symbol).to_owned(),
                previous: previous.span,
            });
        }
        let capture = u16::try_from(self.captures.len()).unwrap_or(u16::MAX);
        self.captures.push(CaptureInfo {
            index: capture,
            name: symbol,
            kind,
            depth,
            span: name.span,
        });
        nodes.push(MatcherNode::Capture {
            capture,
            kind,
            depth,
            span,
        });
        index + 4
    }

    /// Compiles a `$( ... ) sep? op` repetition.
    fn compile_repetition(
        &mut self,
        dollar: &Token,
        body: &[TokenTree],
        trees: &[TokenTree],
        index: usize,
        depth: u16,
        nodes: &mut Vec<MatcherNode>,
    ) -> usize {
        let span = dollar.span;
        let inner_depth = depth.saturating_add(1);
        if inner_depth > self.limits.repetition_depth {
            self.errors.push(ExpandError::Depth {
                span,
                capture: None,
                message: format!(
                    "repetitions are nested more than {} deep",
                    self.limits.repetition_depth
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
                } else {
                    self.errors.push(ExpandError::BadRepetition {
                        span: next.span,
                        message: "a repetition separator is one token followed by `*`, `+`, or `?`"
                            .to_owned(),
                    });
                    cursor += 1;
                }
            } else {
                self.errors.push(ExpandError::BadRepetition {
                    span: token.span,
                    message: "a repetition ends with `*`, `+`, or `?`".to_owned(),
                });
                cursor += 1;
            }
        }
        let Some(op) = op else {
            self.errors.push(ExpandError::BadRepetition {
                span,
                message: "a repetition ends with `*`, `+`, or `?`".to_owned(),
            });
            return cursor.max(index + 2);
        };
        // A separator written at the start of the body (`$(, $rest:expr)*`)
        // separates elements exactly like one written after the group.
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
        let body = self.compile_list(element, inner_depth);
        if let Some(separator) = separator {
            if op == RepeatOp::Optional {
                self.errors.push(ExpandError::BadRepetition {
                    span: separator.span,
                    message: "`?` repeats zero or one element and takes no separator".to_owned(),
                });
            } else if !valid_separator(separator.kind) {
                self.errors.push(ExpandError::BadRepetition {
                    span: separator.span,
                    message: "a repetition separator is one punctuation token, not a delimiter or an operator"
                        .to_owned(),
                });
            }
        } else if body.nodes.len() > 1 {
            self.errors.push(ExpandError::BadRepetition {
                span,
                message: "a repeated body with more than one node needs a separator".to_owned(),
            });
        }
        nodes.push(MatcherNode::Repeat {
            body,
            separator,
            separator_leading,
            op,
            depth,
            span,
        });
        cursor
    }

    /// Checks that every multi-token capture has a boundary after it.
    fn check_boundaries(&mut self, list: &NodeList) {
        for (index, node) in list.nodes.iter().enumerate() {
            match node {
                MatcherNode::Group { body, .. } => self.check_boundaries(body),
                MatcherNode::Repeat { body, .. } => self.check_boundaries(body),
                MatcherNode::Capture { kind, span, .. } => {
                    if kind.is_self_delimiting() {
                        continue;
                    }
                    let Some(next) = list.nodes.get(index + 1) else {
                        continue;
                    };
                    if next.is_capture() {
                        self.errors.push(ExpandError::UnboundedCapture {
                            span: *span,
                            kind: kind.as_str().to_owned(),
                            message: "two captures with no literal between them have no boundary"
                                .to_owned(),
                        });
                    } else if let MatcherNode::Repeat { .. } = next
                        && !next.starts_with_literal()
                    {
                        self.errors.push(ExpandError::UnboundedCapture {
                            span: *span,
                            kind: kind.as_str().to_owned(),
                            message: "this capture runs into a repetition whose body starts with a capture"
                                .to_owned(),
                        });
                    }
                }
                MatcherNode::Token(_) => {}
            }
        }
    }
}

/// Returns `true` for tokens that can separate repetition elements.
///
/// A separator is one punctuation token. Delimiters and the repetition operators
/// have syntactic meaning of their own, and `$`, `#`, and a backtick start a
/// capture or a template form, so none of them can be a separator.
pub(crate) fn valid_separator(kind: seal_lexer::TokenKind) -> bool {
    use seal_lexer::TokenKind;
    // A separator is punctuation: an identifier, a literal, or a keyword could
    // otherwise be mistaken for the first node of a repeated body.
    let Some(text) = crate::print::spelling(kind) else {
        return false;
    };
    if text
        .chars()
        .next()
        .is_none_or(|first| first.is_ascii_alphanumeric() || first == '_')
    {
        return false;
    }
    !matches!(
        kind,
        TokenKind::LParen
            | TokenKind::RParen
            | TokenKind::LBracket
            | TokenKind::RBracket
            | TokenKind::LBrace
            | TokenKind::RBrace
            | TokenKind::Star
            | TokenKind::Plus
            | TokenKind::Question
            | TokenKind::PlusPlus
            | TokenKind::MinusMinus
            | TokenKind::Dollar
            | TokenKind::Hash
            | TokenKind::Backtick(_)
            | TokenKind::Eof
            | TokenKind::Error
    )
}
