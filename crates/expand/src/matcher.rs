//! Matching a call's argument tokens against a rule.
//!
//! Matching is ordered backtracking with two hard bounds. The step budget bounds
//! the total work, and failure memoization stops the engine from retrying the
//! same node list at the same input position. Rules are tried in order and the
//! first complete match wins, so the result never depends on a hash iteration.
//!
//! A typed capture does not decide its own extent by scanning tokens: the extent
//! comes from the fragment parser, which stops at a token that the matcher can
//! match next. That is what keeps `Vec<i32, A>` together in `$t:ty,`.
//!
//! Captures are stored as a tree. A capture matched at repetition depth `d` has
//! `d` levels of lists above its tokens, and a capture bound shallower than the
//! repetition it is emitted in repeats its leaf value unchanged.

use seal_ast::CaptureKind;
use seal_hash::FxHashSet;
use seal_lexer::{Token, TokenKind};
use seal_parser::{FragmentKind, StopSet, try_parse_fragment};
use seal_span::Span;
use seal_symbol::Interner;

use crate::definition::{MatcherNode, NodeList, RepeatOp, Rule};
use crate::error::{ExpandError, RuleAttempt};
use crate::limits::{Budget, LimitKind};
use crate::token_tree;

/// One capture's matched value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// The capture was not bound on this path.
    Empty,
    /// One matched token sequence.
    Leaf(Vec<Token>),
    /// One value per repetition element.
    List(Vec<Value>),
}

/// The values of every capture of one rule.
#[derive(Clone, Debug, PartialEq)]
pub struct Captures {
    values: Vec<Value>,
}

impl Captures {
    /// Creates an empty set for `count` captures.
    pub fn new(count: usize) -> Self {
        Self {
            values: vec![Value::Empty; count],
        }
    }

    /// Returns the tokens of `capture` at `path`, repeating a shallow value.
    pub fn select(&self, capture: u16, path: &[usize]) -> Option<&[Token]> {
        let mut current = self.values.get(capture as usize)?;
        for index in path {
            match current {
                Value::List(items) => current = items.get(*index)?,
                Value::Leaf(tokens) => return Some(tokens),
                Value::Empty => return None,
            }
        }
        match current {
            Value::Leaf(tokens) => Some(tokens),
            Value::List(_) | Value::Empty => None,
        }
    }

    /// Returns how many elements `capture` matched below `path`.
    ///
    /// `path` holds the enclosing repetition indices: an empty path asks for the
    /// outermost list, which is the count a first-level repetition iterates.
    /// A capture bound shallower than the path is deep has no list there and
    /// returns `None`.
    pub fn count(&self, capture: u16, path: &[usize]) -> Option<usize> {
        let mut current = self.values.get(capture as usize)?;
        for index in path {
            match current {
                Value::List(items) => current = items.get(*index)?,
                Value::Leaf(_) | Value::Empty => return None,
            }
        }
        match current {
            Value::List(items) => Some(items.len()),
            Value::Leaf(_) | Value::Empty => None,
        }
    }

    /// Stores `tokens` for `capture` at `path`.
    ///
    /// Returns the value the path held before, or `None` when the path was
    /// appended. The caller uses that to undo the binding without copying the
    /// capture's whole list, which keeps backtracking linear in elements.
    fn insert(&mut self, capture: u16, path: &[usize], tokens: &[Token]) -> Option<Value> {
        self.values
            .get_mut(capture as usize)
            .and_then(|value| insert_at(value, path, tokens))
    }

    /// Restores the value at `path`.
    fn restore(&mut self, capture: u16, path: &[usize], value: Value) {
        if let Some(slot) = self.values.get_mut(capture as usize) {
            set_at(slot, path, value);
        }
    }

    /// Truncates the list that holds `path` to `path.last()` elements.
    fn truncate(&mut self, capture: u16, path: &[usize]) {
        let Some((&index, parent)) = path.split_last() else {
            return;
        };
        let Some(slot) = self.values.get_mut(capture as usize) else {
            return;
        };
        let mut current = slot;
        for step in parent {
            match current {
                Value::List(items) => match items.get_mut(*step) {
                    Some(next) => current = next,
                    None => return,
                },
                Value::Leaf(_) | Value::Empty => return,
            }
        }
        if let Value::List(items) = current {
            items.truncate(index);
        }
    }

    /// Returns the raw value of one capture, for trace records and tests.
    pub fn value(&self, capture: u16) -> Option<&Value> {
        self.values.get(capture as usize)
    }
}

/// Inserts one leaf, creating the lists a path needs.
///
/// Returns the previous value at the path, or `None` when a list was extended to
/// make room for it.
fn insert_at(value: &mut Value, path: &[usize], tokens: &[Token]) -> Option<Value> {
    match path.split_first() {
        None => Some(std::mem::replace(value, Value::Leaf(tokens.to_vec()))),
        Some((&index, rest)) => {
            if !matches!(value, Value::List(_)) {
                *value = Value::List(Vec::new());
            }
            let Value::List(items) = value else {
                return None;
            };
            if index >= items.len() {
                while items.len() < index {
                    items.push(Value::Empty);
                }
                items.push(Value::Empty);
                insert_at(&mut items[index], rest, tokens);
                return None;
            }
            insert_at(&mut items[index], rest, tokens)
        }
    }
}

/// Sets one node, creating the lists a path needs.
fn set_at(value: &mut Value, path: &[usize], new: Value) {
    match path.split_first() {
        None => *value = new,
        Some((&index, rest)) => {
            if !matches!(value, Value::List(_)) {
                *value = Value::List(Vec::new());
            }
            if let Value::List(items) = value {
                while items.len() <= index {
                    items.push(Value::Empty);
                }
                set_at(&mut items[index], rest, new);
            }
        }
    }
}

/// The flattened argument tokens of one call, with delimiter matching.
pub struct Input {
    tokens: Vec<Token>,
    matching: Vec<Option<usize>>,
}

impl Input {
    /// Builds an input from a call's argument tokens.
    pub fn new(tokens: Vec<Token>) -> Self {
        let matching = token_tree::matching_delimiters(&tokens);
        Self { tokens, matching }
    }

    /// Returns the tokens.
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// Returns the number of tokens.
    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    /// Returns `true` when the call has no arguments.
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }
}

/// The outcome of trying a definition's rules.
pub enum MatchOutcome {
    /// A rule matched every argument token.
    Matched {
        /// The matched rule's index.
        rule: usize,
        /// The captured values.
        captures: Captures,
    },
    /// No rule matched; the attempts are ordered by progress, best first.
    NoMatch {
        /// How far each rule got, at most [`REPORTED_ATTEMPTS`].
        attempts: Vec<RuleAttempt>,
    },
}

/// Tries every rule in order and returns the first complete match.
pub fn try_match(
    rules: &[Rule],
    input: &Input,
    budget: &mut Budget,
    interner: &Interner,
) -> Result<MatchOutcome, ExpandError> {
    let mut attempts = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        let mut matcher = Matcher {
            input,
            budget,
            captures: Captures::new(rule.captures.len()),
            journal: Vec::new(),
            failed: FxHashSet::default(),
            interner,
            furthest: 0,
            furthest_expected: String::new(),
        };
        let mut path = Vec::new();
        let end = matcher.match_nodes(&rule.matcher, 0, 0, input.len(), &mut path)?;
        if let Some(end) = end
            && end == input.len()
        {
            return Ok(MatchOutcome::Matched {
                rule: index,
                captures: matcher.captures,
            });
        }
        // A rule that matched only part of the arguments stopped where it ran
        // out, so that position is its progress and the token it could not
        // consume is what the report names.
        let (progress, expected) = match end {
            Some(end) => (
                end.max(matcher.furthest),
                "the end of the arguments".to_owned(),
            ),
            None if matcher.furthest_expected.is_empty() => {
                (matcher.furthest, "a different token".to_owned())
            }
            None => (matcher.furthest, matcher.furthest_expected.clone()),
        };
        let found = input.tokens().get(progress).map_or_else(
            || "the end of the arguments".to_owned(),
            |token| describe_token(token.kind, interner),
        );
        attempts.push(RuleAttempt {
            rule: index,
            progress,
            expected,
            found,
            reason: if end.is_some() {
                "tokens were left over after the rule matched".to_owned()
            } else {
                "the matcher stopped before the end of the arguments".to_owned()
            },
            span: rule.span,
        });
    }
    // The reader wants the rule that came closest, not the rule that was tried
    // first, and a report long enough to read. The sort is stable, so rules that
    // stop at the same position stay in definition order.
    attempts.sort_by_key(|attempt| std::cmp::Reverse(attempt.progress));
    attempts.truncate(REPORTED_ATTEMPTS);
    Ok(MatchOutcome::NoMatch { attempts })
}

/// How many rule attempts a no-rule report shows.
const REPORTED_ATTEMPTS: usize = 3;

/// One undo step for a capture binding.
struct Undo {
    capture: usize,
    path: Vec<usize>,
    previous: Option<Value>,
}

/// The backtracking matcher.
struct Matcher<'a> {
    input: &'a Input,
    budget: &'a mut Budget,
    captures: Captures,
    journal: Vec<Undo>,
    failed: FxHashSet<(u32, u32, u32, u32)>,
    interner: &'a Interner,
    furthest: usize,
    furthest_expected: String,
}

impl Matcher<'_> {
    /// Matches `list` from `ni` at `pos`, never consuming past `limit`.
    fn match_nodes(
        &mut self,
        list: &NodeList,
        ni: usize,
        pos: usize,
        limit: usize,
        path: &mut Vec<usize>,
    ) -> Result<Option<usize>, ExpandError> {
        self.budget
            .step()
            .map_err(|kind| self.budget_error(kind, pos))?;
        if ni == list.nodes.len() {
            return Ok((pos <= limit).then_some(pos));
        }
        let key = (list.id, ni as u32, pos as u32, limit as u32);
        if self.failed.contains(&key) {
            return Ok(None);
        }
        let node = &list.nodes[ni];
        let result = match node {
            MatcherNode::Token(expected) => {
                if pos < limit && token_matches(expected, self.input.tokens[pos]) {
                    self.match_nodes(list, ni + 1, pos + 1, limit, path)?
                } else {
                    self.note_progress(pos, expected);
                    None
                }
            }
            MatcherNode::Group {
                delimiter, body, ..
            } => {
                let open = token_tree::open_kind(*delimiter);
                if pos < limit && self.input.tokens[pos].kind == open {
                    match self.input.matching[pos] {
                        Some(close) if close < limit => {
                            let inner = self.match_nodes(body, 0, pos + 1, close, path)?;
                            if inner == Some(close) {
                                self.match_nodes(list, ni + 1, close + 1, limit, path)?
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                } else {
                    self.note_kind(pos, open);
                    None
                }
            }
            MatcherNode::Capture {
                capture,
                kind,
                span,
                ..
            } => {
                let stop = boundary_stop(list, ni);
                match self.capture_extent(*kind, pos, limit, &stop) {
                    Some(end) if end > pos => {
                        self.bind(*capture, path, pos, end);
                        self.match_nodes(list, ni + 1, end, limit, path)?
                    }
                    _ => {
                        self.note_capture(pos, *kind);
                        let _ = span;
                        None
                    }
                }
            }
            MatcherNode::Repeat {
                body,
                separator,
                separator_leading,
                op,
                ..
            } => self.match_repeat(
                list,
                ni,
                body,
                separator.as_ref(),
                *separator_leading,
                *op,
                pos,
                limit,
                path,
            )?,
        };
        if result.is_none() {
            self.failed.insert(key);
        }
        Ok(result)
    }

    /// Matches one repetition, preferring the longest list that lets the rest of
    /// the rule match.
    ///
    /// The greedy scan is iterative, so an input with a million elements does not
    /// recurse a million deep. Backtracking then tries the prefixes from longest
    /// to shortest; each candidate restores the captures bound after it by
    /// undoing the journal entries of the dropped elements.
    #[allow(clippy::too_many_arguments)]
    fn match_repeat(
        &mut self,
        list: &NodeList,
        ni: usize,
        body: &NodeList,
        separator: Option<&Token>,
        leading: bool,
        op: RepeatOp,
        start: usize,
        limit: usize,
        path: &mut Vec<usize>,
    ) -> Result<Option<usize>, ExpandError> {
        let base_mark = self.journal.len();
        // One entry per matched element: where it ended and the journal length
        // before it was bound.
        let mut elements: Vec<(usize, usize)> = Vec::new();
        let mut pos = start;
        while op.maximum().is_none_or(|maximum| elements.len() < maximum) {
            let mark = self.journal.len();
            // A leading separator is part of every element, so it is required
            // before the first element too. A separator after the group only
            // appears between elements.
            let separator_here = separator.filter(|_| leading || !elements.is_empty());
            let element_pos = match separator_here {
                Some(separator)
                    if pos < limit && token_matches(separator, self.input.tokens[pos]) =>
                {
                    pos + 1
                }
                Some(_) => break,
                None => pos,
            };
            path.push(elements.len());
            let element = self.match_nodes(body, 0, element_pos, limit, path)?;
            path.pop();
            match element {
                Some(end) if end > element_pos => {
                    elements.push((end, mark));
                    pos = end;
                }
                _ => {
                    self.rollback(mark);
                    break;
                }
            }
        }
        for count in (op.minimum()..=elements.len()).rev() {
            let end = if count == 0 {
                start
            } else {
                elements[count - 1].0
            };
            // Undo only the elements beyond `count`: the journal length before
            // the first dropped element is the one the next kept element began
            // with.
            let keep = elements
                .get(count)
                .map_or(self.journal.len(), |(_, mark)| *mark);
            self.rollback(keep);
            let _ = base_mark;
            if let Some(result) = self.match_nodes(list, ni + 1, end, limit, path)? {
                return Ok(Some(result));
            }
        }
        Ok(None)
    }

    /// Computes the extent of one typed capture.
    fn capture_extent(
        &self,
        kind: CaptureKind,
        pos: usize,
        limit: usize,
        stop: &StopSet,
    ) -> Option<usize> {
        let tokens = &self.input.tokens;
        match kind {
            CaptureKind::Tt => {
                if pos >= limit {
                    return None;
                }
                match token_tree::delimiter_of_open(tokens[pos].kind) {
                    Some(_) => self.input.matching[pos]
                        .filter(|close| *close < limit)
                        .map(|close| close + 1),
                    None => Some(pos + 1),
                }
            }
            CaptureKind::Ident => {
                if pos < limit && is_identifier(tokens[pos].kind, self.interner) {
                    Some(pos + 1)
                } else {
                    None
                }
            }
            CaptureKind::Literal => {
                if pos < limit && is_literal(tokens[pos].kind) {
                    Some(pos + 1)
                } else {
                    None
                }
            }
            CaptureKind::Vis => {
                if pos < limit && is_visibility(tokens[pos].kind, self.interner) {
                    Some(pos + 1)
                } else {
                    None
                }
            }
            CaptureKind::Block => {
                if pos < limit && tokens[pos].kind == TokenKind::LBrace {
                    self.input.matching[pos]
                        .filter(|close| *close < limit)
                        .map(|close| close + 1)
                } else {
                    None
                }
            }
            CaptureKind::Attr => {
                if pos >= limit || tokens[pos].kind != TokenKind::At {
                    return None;
                }
                if pos + 1 >= limit || !is_identifier(tokens[pos + 1].kind, self.interner) {
                    return None;
                }
                if pos + 2 < limit && tokens[pos + 2].kind == TokenKind::LParen {
                    return self.input.matching[pos + 2]
                        .filter(|close| *close < limit)
                        .map(|close| close + 1);
                }
                Some(pos + 2)
            }
            CaptureKind::Item | CaptureKind::Stmt => {
                let fragment_kind = if kind == CaptureKind::Item {
                    FragmentKind::Capture(CaptureKind::Item)
                } else {
                    FragmentKind::Capture(CaptureKind::Stmt)
                };
                self.parse_extent(fragment_kind, pos, limit, StopSet::new())
            }
            CaptureKind::Expr | CaptureKind::Ty | CaptureKind::Pat | CaptureKind::Path => {
                self.parse_extent(FragmentKind::Capture(kind), pos, limit, stop.clone())
            }
        }
    }

    /// Parses a fragment and returns how many tokens it used.
    fn parse_extent(
        &self,
        kind: FragmentKind,
        pos: usize,
        limit: usize,
        stop: StopSet,
    ) -> Option<usize> {
        if pos > limit || limit > self.input.tokens.len() {
            return None;
        }
        let fragment =
            try_parse_fragment(kind, &self.input.tokens[pos..limit], stop, self.interner).ok()?;
        (fragment.consumed > 0).then_some(pos + fragment.consumed)
    }

    /// Records a failed token comparison for the no-rule report.
    fn note_progress(&mut self, pos: usize, expected: &Token) {
        if pos >= self.furthest {
            self.furthest = pos;
            self.furthest_expected = describe_token(expected.kind, self.interner);
        }
    }

    /// Records a failed expected token kind.
    fn note_kind(&mut self, pos: usize, expected: TokenKind) {
        if pos >= self.furthest {
            self.furthest = pos;
            self.furthest_expected = describe_token(expected, self.interner);
        }
    }

    /// Records that a capture matched nothing at `pos`.
    fn note_capture(&mut self, pos: usize, kind: CaptureKind) {
        if pos >= self.furthest {
            self.furthest = pos;
            self.furthest_expected = format!("a `{}` fragment", kind.as_str());
        }
    }

    /// Stores a capture and journals how to undo it.
    fn bind(&mut self, capture: u16, path: &[usize], start: usize, end: usize) {
        let tokens = &self.input.tokens[start..end];
        let previous = self.captures.insert(capture, path, tokens);
        self.journal.push(Undo {
            capture: capture as usize,
            path: path.to_vec(),
            previous,
        });
    }

    /// Restores every binding recorded after `mark`.
    fn rollback(&mut self, mark: usize) {
        while self.journal.len() > mark {
            let Some(undo) = self.journal.pop() else {
                break;
            };
            let capture = u16::try_from(undo.capture).unwrap_or(0);
            match undo.previous {
                Some(value) => self.captures.restore(capture, &undo.path, value),
                None => self.captures.truncate(capture, &undo.path),
            }
        }
    }

    /// Builds the error for an exhausted budget.
    fn budget_error(&self, kind: LimitKind, pos: usize) -> ExpandError {
        let span = self
            .input
            .tokens
            .get(pos)
            .map_or(Span::default(), |token| token.span);
        ExpandError::Budget {
            span,
            kind,
            limit: self.budget.limit(kind),
            chain: Vec::new(),
        }
    }
}

/// Returns the stop set a capture's matcher position implies.
fn boundary_stop(list: &NodeList, ni: usize) -> StopSet {
    let mut stop = StopSet::new();
    if let Some(node) = list.nodes.get(ni + 1) {
        collect_leading(node, &mut stop);
    }
    stop
}

/// Adds the first token a node can start with.
fn collect_leading(node: &MatcherNode, stop: &mut StopSet) {
    match node {
        MatcherNode::Token(token) => stop.push(token.kind),
        MatcherNode::Group { delimiter, .. } => stop.push(token_tree::open_kind(*delimiter)),
        MatcherNode::Repeat {
            body,
            separator,
            separator_leading,
            ..
        } => {
            // A leading separator is the first token of the repetition, so it
            // bounds a capture that comes before the repetition.
            if *separator_leading {
                if let Some(separator) = separator {
                    stop.push(separator.kind);
                }
            } else if let Some(first) = body.nodes.first() {
                collect_leading(first, stop);
            }
        }
        MatcherNode::Capture { .. } => {}
    }
}

/// Compares a matcher literal with an input token.
fn token_matches(expected: &Token, found: Token) -> bool {
    match (&expected.kind, &found.kind) {
        (TokenKind::Float { value: left, .. }, TokenKind::Float { value: right, .. }) => {
            left == right
        }
        (left, right) => left == right,
    }
}

/// Returns `true` for a non-keyword identifier that is not `_`.
fn is_identifier(kind: TokenKind, interner: &Interner) -> bool {
    match kind {
        TokenKind::Ident(symbol) => interner.resolve(symbol) != "_",
        _ => false,
    }
}

/// Returns `true` for a literal token.
fn is_literal(kind: TokenKind) -> bool {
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

/// Returns `true` for one of the three visibility words.
fn is_visibility(kind: TokenKind, interner: &Interner) -> bool {
    match kind {
        TokenKind::Ident(symbol) => {
            matches!(interner.resolve(symbol), "public" | "internal" | "private")
        }
        _ => false,
    }
}

/// Renders one token for the no-rule report, as an expectation or as the token
/// the arguments held.
fn describe_token(kind: TokenKind, interner: &Interner) -> String {
    match kind {
        TokenKind::Ident(symbol) => format!("`{}`", interner.resolve(symbol)),
        TokenKind::Int { .. } => "a number".to_owned(),
        TokenKind::Float { .. } => "a floating-point number".to_owned(),
        TokenKind::Str(_) => "a string literal".to_owned(),
        TokenKind::CStr(_) => "a C string literal".to_owned(),
        TokenKind::Char(_) => "a character literal".to_owned(),
        TokenKind::Byte(_) => "a byte literal".to_owned(),
        TokenKind::Eof => "the end of the arguments".to_owned(),
        TokenKind::Error => "a malformed token".to_owned(),
        other => match other.spelling() {
            Some(name) => format!("`{name}`"),
            None => "a token".to_owned(),
        },
    }
}
