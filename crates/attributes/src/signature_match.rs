//! Matching a written invocation against a declared call-site signature.
//!
//! The declared list is a shallow surface: one entry per parameter, each entry a
//! kind and a cardinality marker. Matching it reads tokens only, so the compiler
//! can refuse a call before the macro body runs and the editor can describe the
//! same call without executing anything.
//!
//! The verdict is a reachability pass over (parameter, argument) pairs, so `*`
//! and `?` never need backtracking and one call costs one sweep of its tokens
//! per parameter. The assignment is the same pass read backwards: it names the
//! parameter each written argument fills, which is what an editor highlights
//! while the caller types.

use seal_ast::TokenTree;
use seal_lexer::{Token, TokenKind};

use crate::{Signature, SignatureKind, SignatureMarker, SignatureParameter};

/// Splits the invocation's trees at its top-level commas.
///
/// The delimiter of a call is transparent, so its contents are the argument
/// list: a group is one tree and never splits. A trailing comma leaves no empty
/// last argument, which is what makes it equivalent to no comma at all.
pub fn arguments(trees: &[TokenTree]) -> Vec<&[TokenTree]> {
    let mut arguments = Vec::new();
    let mut start = 0usize;
    for (index, tree) in trees.iter().enumerate() {
        if is_comma(tree) {
            arguments.push(&trees[start..index]);
            start = index + 1;
        }
    }
    if start < trees.len() {
        arguments.push(&trees[start..]);
    }
    arguments
}

/// Returns the index of the argument the byte `offset` falls in.
///
/// A caret before a comma still fills the argument that comma ends, and a caret
/// after it fills the next one, so the count is of the commas the caret has
/// passed. A caret in an empty list is in argument zero, which is the one the
/// caller is about to write.
pub fn argument_index(trees: &[TokenTree], offset: u32) -> usize {
    let mut index = 0usize;
    for tree in trees {
        let span = tree.span();
        if span.lo().to_u32() >= offset {
            break;
        }
        if is_comma(tree) && span.hi().to_u32() <= offset {
            index += 1;
        }
    }
    index
}

/// Returns whether the argument list matches the declared parameter list.
///
/// `reachable[i]` holds the argument positions the first `i` parameters can
/// consume. A parameter advances one argument, `?` may also skip it, and `*` may
/// repeat, so the pass is one sweep over the list per parameter and never
/// explores a tree of alternatives.
pub fn matches(signature: &Signature, arguments: &[&[TokenTree]]) -> bool {
    let end = arguments.len();
    let mut reachable = vec![false; end + 1];
    reachable[0] = true;
    for parameter in &signature.parameters {
        let mut next = vec![false; end + 1];
        for (position, reachable) in reachable.iter().enumerate() {
            if !reachable {
                continue;
            }
            for target in consumptions(parameter, arguments, position) {
                next[target] = true;
            }
        }
        reachable = next;
    }
    reachable[end]
}

/// Returns the parameter each written argument fills, for a call that matches.
///
/// The reading is leftmost-shortest: a parameter takes as few arguments as it
/// can while the rest of the list still matches, so `args: expr*, fields:
/// field*` gives a `name = value` argument to `fields` instead of swallowing it
/// in the repetition. A call that does not match has no assignment.
pub fn assignment(signature: &Signature, arguments: &[&[TokenTree]]) -> Option<Vec<usize>> {
    let parameters = &signature.parameters;
    let end = arguments.len();
    // `feasible[position][start]`: the parameters from `position` on can consume
    // the arguments from `start` on and end exactly at the end of the list.
    let mut feasible = vec![vec![false; end + 1]; parameters.len() + 1];
    feasible[parameters.len()][end] = true;
    for position in (0..parameters.len()).rev() {
        for start in 0..=end {
            feasible[position][start] = consumptions(&parameters[position], arguments, start)
                .into_iter()
                .any(|target| feasible[position + 1][target]);
        }
    }
    if !feasible[0][0] {
        return None;
    }
    let mut assignment = Vec::with_capacity(end);
    let mut start = 0usize;
    for position in 0..parameters.len() {
        let target = consumptions(&parameters[position], arguments, start)
            .into_iter()
            .filter(|target| feasible[position + 1][*target])
            .min()?;
        for _ in start..target {
            assignment.push(position);
        }
        start = target;
    }
    Some(assignment)
}

/// Returns the parameter a caret filling argument `index` names.
///
/// `index` counts the arguments written before the caret, so it equals the
/// argument the caret is inside, or the number of arguments when the caret
/// starts a new one. A caret inside a written argument belongs to the first
/// parameter that can take it; a caret starting one belongs to the first
/// parameter still open, which is the one that would take it. A call that
/// already wrote every parameter answers the last one, so the highlight never
/// disappears while the caller keeps typing.
pub fn parameter_at(
    signature: &Signature,
    arguments: &[&[TokenTree]],
    index: usize,
) -> Option<usize> {
    let parameters = &signature.parameters;
    if parameters.is_empty() {
        return None;
    }
    let index = index.min(arguments.len());
    // `reachable[position][start]`: the parameters before `position` consume the
    // arguments before `start` exactly.
    let mut reachable = vec![vec![false; index + 1]; parameters.len() + 1];
    reachable[0][0] = true;
    for position in 0..parameters.len() {
        for start in 0..=index {
            if !reachable[position][start] {
                continue;
            }
            for target in consumptions(&parameters[position], arguments, start) {
                if target <= index {
                    reachable[position + 1][target] = true;
                }
            }
        }
    }
    if index < arguments.len() {
        // A call that matches says which parameter the argument fills; a call
        // still being typed falls back to the first parameter that can take it.
        if let Some(assignment) = assignment(signature, arguments) {
            return assignment.get(index).copied();
        }
        for position in 0..parameters.len() {
            let takes_it = (0..=index).any(|start| {
                reachable[position][start]
                    && consumptions(&parameters[position], arguments, start)
                        .into_iter()
                        .any(|target| target > index)
            });
            if takes_it {
                return Some(position);
            }
        }
        return None;
    }
    // The caret starts a new argument: it belongs to the parameter the last
    // written argument filled while that one may repeat, and to the next
    // parameter otherwise. A call that writes nothing starts at the first one.
    match assignment(signature, arguments) {
        Some(assignment) => match assignment.last().copied() {
            Some(last) if parameters[last].marker == SignatureMarker::Repetition => Some(last),
            Some(last) => Some((last + 1).min(parameters.len() - 1)),
            None => Some(0),
        },
        None => Some(0),
    }
}

/// Returns the positions one parameter can leave the list at.
///
/// From `position`, a parameter always has the option to consume one matching
/// argument, `?` may also consume none, and `*` may repeat that choice as far as
/// the arguments keep matching.
pub fn consumptions(
    parameter: &SignatureParameter,
    arguments: &[&[TokenTree]],
    position: usize,
) -> Vec<usize> {
    let mut targets = Vec::new();
    if parameter.marker != SignatureMarker::Required {
        targets.push(position);
    }
    let mut cursor = position;
    while cursor < arguments.len() && accepts(parameter.kind, arguments[cursor]) {
        cursor += 1;
        targets.push(cursor);
        if parameter.marker != SignatureMarker::Repetition {
            break;
        }
    }
    targets
}

/// Returns whether one argument is written in the shape a kind names.
pub fn accepts(kind: SignatureKind, argument: &[TokenTree]) -> bool {
    match kind {
        // An expression, a type, and a pattern are token spans, not parses: the
        // expansion re-parses them where the macro splices them, and a second
        // parse here would either duplicate or contradict that one.
        SignatureKind::Expr | SignatureKind::Ty | SignatureKind::Pat => !argument.is_empty(),
        SignatureKind::Ident => single(argument).is_some_and(is_ident),
        SignatureKind::Path => is_path(argument),
        SignatureKind::Literal => single(argument).is_some_and(is_literal),
        SignatureKind::Str | SignatureKind::Format => {
            single(argument).is_some_and(|token| matches!(token.kind, TokenKind::Str(_)))
        }
        SignatureKind::Int => {
            single(argument).is_some_and(|token| matches!(token.kind, TokenKind::Int { .. }))
        }
        SignatureKind::Tokens => argument.len() == 1,
        SignatureKind::Field => is_pair(argument, TokenKind::Eq),
        SignatureKind::Keyword => is_pair(argument, TokenKind::Colon),
    }
}

/// Returns the only token of an argument, when it is one tree and not a group.
fn single(argument: &[TokenTree]) -> Option<&Token> {
    match argument {
        [TokenTree::Token(token)] => Some(token),
        _ => None,
    }
}

/// Returns whether a tree is a top-level comma.
fn is_comma(tree: &TokenTree) -> bool {
    matches!(tree, TokenTree::Token(token) if token.kind == TokenKind::Comma)
}

/// Returns whether a token is an identifier.
fn is_ident(token: &Token) -> bool {
    matches!(token.kind, TokenKind::Ident(_))
}

/// Returns whether a token is a literal of any kind the language has.
fn is_literal(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Str(_)
            | TokenKind::CStr(_)
            | TokenKind::Char(_)
            | TokenKind::Byte(_)
            | TokenKind::Int { .. }
            | TokenKind::Float { .. }
            | TokenKind::True
            | TokenKind::False
    )
}

/// Returns whether an argument is a path: names joined by `::`.
fn is_path(argument: &[TokenTree]) -> bool {
    let mut expects_name = true;
    for tree in argument {
        let TokenTree::Token(token) = tree else {
            return false;
        };
        if expects_name {
            if !is_ident(token) {
                return false;
            }
        } else if token.kind != TokenKind::ColonColon {
            return false;
        }
        expects_name = !expects_name;
    }
    // The walk ends on a name and alternated from a name, so the length is odd.
    !expects_name
}

/// Returns whether an argument is `name <separator> value`.
///
/// The separator is the whole difference between a `field` (`name = value`) and
/// a `keyword` (`label: value`); the value is an expression, so it only has to
/// be present.
fn is_pair(argument: &[TokenTree], separator: TokenKind) -> bool {
    let [
        TokenTree::Token(name),
        TokenTree::Token(separator_token),
        value @ ..,
    ] = argument
    else {
        return false;
    };
    is_ident(name) && separator_token.kind == separator && !value.is_empty()
}

#[cfg(test)]
mod tests {
    use seal_ast::{Delimiter, TokenTree};
    use seal_lexer::{Token, TokenKind};
    use seal_span::{FileName, SourceMap, Span};
    use seal_symbol::Interner;

    use super::{argument_index, arguments, assignment, matches, parameter_at};
    use crate::{Signature, SignatureKind, SignatureMarker, SignatureParameter};

    /// The file the test spans belong to.
    fn spans() -> (SourceMap, seal_span::FileId) {
        let map = SourceMap::new();
        let file = map
            .add_file(FileName::virtual_name("signature"), "x".repeat(64))
            .expect("the test file registers");
        (map, file)
    }

    /// Builds one token with a span at `start`, so positions are readable.
    fn token(map: &SourceMap, file: seal_span::FileId, kind: TokenKind, start: u32) -> TokenTree {
        let span = map
            .span(file, start..start + 1)
            .expect("the span is inside");
        TokenTree::Token(Token::new(kind, span, false))
    }

    /// Builds a group holding `trees`, spanning `start..end`.
    fn group(
        map: &SourceMap,
        file: seal_span::FileId,
        trees: Vec<TokenTree>,
        start: u32,
        end: u32,
    ) -> TokenTree {
        TokenTree::Group {
            delimiter: Delimiter::Paren,
            open: Token::new(
                TokenKind::LParen,
                map.span(file, start..start + 1)
                    .expect("the span is inside"),
                false,
            ),
            close: Token::new(
                TokenKind::RParen,
                map.span(file, end - 1..end).expect("the span is inside"),
                false,
            ),
            tokens: trees,
        }
    }

    fn parameter(
        interner: &Interner,
        name: &str,
        kind: SignatureKind,
        marker: SignatureMarker,
    ) -> SignatureParameter {
        SignatureParameter {
            name: interner.intern(name),
            name_span: Span::default(),
            kind,
            kind_span: Span::default(),
            marker,
            span: Span::default(),
        }
    }

    /// `target: keyword?, message: format, args: expr*, fields: field*`.
    fn log_signature(interner: &Interner) -> Signature {
        Signature {
            parameters: vec![
                parameter(
                    interner,
                    "target",
                    SignatureKind::Keyword,
                    SignatureMarker::Optional,
                ),
                parameter(
                    interner,
                    "message",
                    SignatureKind::Format,
                    SignatureMarker::Required,
                ),
                parameter(
                    interner,
                    "args",
                    SignatureKind::Expr,
                    SignatureMarker::Repetition,
                ),
                parameter(
                    interner,
                    "fields",
                    SignatureKind::Field,
                    SignatureMarker::Repetition,
                ),
            ],
        }
    }

    #[test]
    fn a_trailing_comma_leaves_no_empty_argument() {
        let (map, file) = spans();
        let interner = Interner::new();
        let trees = vec![
            token(&map, file, TokenKind::Ident(interner.intern("a")), 0),
            token(&map, file, TokenKind::Comma, 1),
        ];
        assert_eq!(arguments(&trees).len(), 1);
        assert!(arguments(&[]).is_empty());
    }

    #[test]
    fn a_group_is_one_argument() {
        let (map, file) = spans();
        let interner = Interner::new();
        let trees = vec![group(
            &map,
            file,
            vec![
                token(&map, file, TokenKind::Ident(interner.intern("a")), 1),
                token(&map, file, TokenKind::Comma, 2),
                token(&map, file, TokenKind::Ident(interner.intern("b")), 3),
            ],
            0,
            4,
        )];
        assert_eq!(arguments(&trees).len(), 1);
    }

    #[test]
    fn the_caret_index_counts_the_commas_it_passed() {
        let (map, file) = spans();
        let interner = Interner::new();
        let trees = vec![
            token(&map, file, TokenKind::Ident(interner.intern("a")), 0),
            token(&map, file, TokenKind::Comma, 1),
            token(&map, file, TokenKind::Ident(interner.intern("b")), 3),
        ];
        assert_eq!(argument_index(&trees, 0), 0, "before the first argument");
        assert_eq!(argument_index(&trees, 1), 0, "before the comma");
        assert_eq!(argument_index(&trees, 2), 1, "after the comma");
        assert_eq!(argument_index(&trees, 4), 1, "inside the second argument");
    }

    #[test]
    fn a_keyword_prefix_is_skipped_when_the_argument_is_not_a_pair() {
        let (map, file) = spans();
        let interner = Interner::new();
        let signature = log_signature(&interner);
        let message = vec![token(&map, file, TokenKind::Str(interner.intern("hi")), 0)];
        let arguments = vec![message.as_slice()];
        assert!(matches(&signature, &arguments));
        assert_eq!(assignment(&signature, &arguments), Some(vec![1]));
        assert_eq!(parameter_at(&signature, &arguments, 0), Some(1));
        assert_eq!(parameter_at(&signature, &arguments, 1), Some(2));
    }

    #[test]
    fn a_written_keyword_fills_the_keyword_parameter() {
        let (map, file) = spans();
        let interner = Interner::new();
        let signature = log_signature(&interner);
        let target = vec![
            token(&map, file, TokenKind::Ident(interner.intern("target")), 0),
            token(&map, file, TokenKind::Colon, 1),
            token(&map, file, TokenKind::Str(interner.intern("db")), 2),
        ];
        let message = vec![token(&map, file, TokenKind::Str(interner.intern("hi")), 4)];
        let arguments = vec![target.as_slice(), message.as_slice()];
        assert!(matches(&signature, &arguments));
        assert_eq!(assignment(&signature, &arguments), Some(vec![0, 1]));
        assert_eq!(parameter_at(&signature, &arguments, 0), Some(0));
        assert_eq!(parameter_at(&signature, &arguments, 1), Some(1));
    }

    #[test]
    fn a_repetition_keeps_the_caret_while_the_caller_types() {
        let (map, file) = spans();
        let interner = Interner::new();
        let signature = log_signature(&interner);
        let message = vec![token(&map, file, TokenKind::Str(interner.intern("hi")), 0)];
        let first = vec![token(&map, file, TokenKind::Ident(interner.intern("a")), 2)];
        let second = vec![token(&map, file, TokenKind::Ident(interner.intern("b")), 4)];
        let arguments = vec![message.as_slice(), first.as_slice(), second.as_slice()];
        assert_eq!(assignment(&signature, &arguments), Some(vec![1, 2, 2]));
        assert_eq!(parameter_at(&signature, &arguments, 2), Some(2));
        assert_eq!(parameter_at(&signature, &arguments, 3), Some(2));
    }

    #[test]
    fn a_caret_after_every_parameter_keeps_the_last_one() {
        let (map, file) = spans();
        let interner = Interner::new();
        let signature = Signature {
            parameters: vec![
                parameter(
                    &interner,
                    "left",
                    SignatureKind::Expr,
                    SignatureMarker::Required,
                ),
                parameter(
                    &interner,
                    "right",
                    SignatureKind::Expr,
                    SignatureMarker::Required,
                ),
            ],
        };
        let left = vec![token(&map, file, TokenKind::Ident(interner.intern("a")), 0)];
        let right = vec![token(&map, file, TokenKind::Ident(interner.intern("b")), 2)];
        let arguments = vec![left.as_slice(), right.as_slice()];
        assert_eq!(parameter_at(&signature, &arguments, 2), Some(1));
    }

    #[test]
    fn an_empty_signature_names_no_parameter() {
        let signature = Signature::default();
        assert!(matches(&signature, &[]));
        assert_eq!(parameter_at(&signature, &[], 0), None);
        assert_eq!(assignment(&signature, &[]), Some(Vec::new()));
    }

    #[test]
    fn a_call_that_does_not_match_has_no_assignment() {
        let (map, file) = spans();
        let interner = Interner::new();
        let signature = log_signature(&interner);
        let number = vec![token(&map, file, TokenKind::Ident(interner.intern("1")), 0)];
        let arguments = vec![number.as_slice()];
        assert!(!matches(&signature, &arguments));
        assert_eq!(assignment(&signature, &arguments), None);
    }
}
