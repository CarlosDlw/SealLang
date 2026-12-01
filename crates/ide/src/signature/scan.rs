//! The call site under the caret, found by a token scan.
//!
//! A signature-help request arrives mid-edit, where the parse is recovered at
//! best. The scan therefore walks the lexed tokens instead of the tree: it
//! tracks bracket depth up to the caret and reports the nearest unclosed
//! parenthesis that starts a call. An unclosed call, a broken statement, or a
//! half-typed argument list still answers.

use seal_lexer::{Lexed, TokenKind};
use seal_vfs::TextRange;

/// One open call parenthesis and the callee token before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CallSite {
    /// The index of the open parenthesis in the token stream.
    pub(crate) open_index: usize,
    /// The byte offset of the open parenthesis.
    pub(crate) open: u32,
    /// The range of the callee's last segment, which is its name.
    pub(crate) name: TextRange,
    /// The range of the whole written callee path.
    pub(crate) callee: TextRange,
    /// The range of the receiver expression before `.`, for a method call.
    pub(crate) receiver: Option<TextRange>,
}

/// One open bracket in the scan, with whether it belongs to an attribute.
#[derive(Clone, Copy)]
struct Open {
    index: usize,
    kind: TokenKind,
    /// Whether the group is inside an attribute (`#[...]`), where a parenthesis
    /// is never a call.
    attribute_depth: usize,
}

/// Returns the innermost open call whose argument list contains `offset`.
///
/// Returns `None` when the caret is not inside a call's parentheses: at top
/// level, inside an attribute, inside a grouping parenthesis such as `if (`, or
/// after a closed call.
pub(crate) fn scan(lexed: &Lexed, offset: u32) -> Option<CallSite> {
    let mut stack: Vec<Open> = Vec::new();
    let mut attribute_depth = 0usize;
    let mut attribute_pending = false;
    for (index, token) in lexed.tokens.iter().enumerate() {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        let opens_attribute = attribute_pending && token.kind == TokenKind::LBracket;
        attribute_pending = token.kind == TokenKind::Hash && !opens_attribute;
        match token.kind {
            TokenKind::LParen | TokenKind::LBrace => stack.push(Open {
                index,
                kind: token.kind,
                attribute_depth,
            }),
            TokenKind::LBracket => {
                if opens_attribute {
                    attribute_depth += 1;
                }
                stack.push(Open {
                    index,
                    kind: TokenKind::LBracket,
                    attribute_depth,
                });
            }
            TokenKind::RParen => pop(&mut stack, TokenKind::LParen, &mut attribute_depth),
            TokenKind::RBracket => pop(&mut stack, TokenKind::LBracket, &mut attribute_depth),
            TokenKind::RBrace => pop(&mut stack, TokenKind::LBrace, &mut attribute_depth),
            _ => {}
        }
    }
    for open in stack.iter().rev() {
        if open.kind != TokenKind::LParen || open.attribute_depth > 0 {
            continue;
        }
        if let Some(site) = call_at(lexed, open.index) {
            return Some(site);
        }
    }
    None
}

/// Closes the group `kind`, ignoring a mismatched closer on broken input.
fn pop(stack: &mut Vec<Open>, kind: TokenKind, attribute_depth: &mut usize) {
    let Some(top) = stack.last() else {
        return;
    };
    if top.kind != kind {
        return;
    }
    let open = stack.pop();
    if let Some(open) = open {
        if kind == TokenKind::LBracket && open.attribute_depth < *attribute_depth {
            *attribute_depth = open.attribute_depth;
        }
    }
}

/// Builds a call site for the parenthesis at `index`, when it starts a call.
fn call_at(lexed: &Lexed, index: usize) -> Option<CallSite> {
    let tokens = &lexed.tokens;
    let previous = index.checked_sub(1)?;
    let open = range_of(lexed, index);
    match tokens[previous].kind {
        TokenKind::Ident(_) => {
            let name = range_of(lexed, previous);
            let callee = path_start(lexed, previous);
            Some(CallSite {
                open_index: index,
                open: open.start,
                name,
                callee,
                receiver: receiver_before(lexed, previous),
            })
        }
        TokenKind::RParen | TokenKind::RBracket => Some(CallSite {
            open_index: index,
            open: open.start,
            name: range_of(lexed, previous),
            callee: range_of(lexed, previous),
            receiver: None,
        }),
        TokenKind::Gt | TokenKind::Shr => turbofish_call(lexed, index, open),
        _ => None,
    }
}

/// Returns the call site of `callee::<...>(`, where the token before `(` closes
/// the turbofish.
fn turbofish_call(lexed: &Lexed, index: usize, open: TextRange) -> Option<CallSite> {
    let tokens = &lexed.tokens;
    let mut depth = 0usize;
    let mut cursor = index;
    while cursor > 0 {
        cursor -= 1;
        match tokens[cursor].kind {
            TokenKind::Gt => depth += 1,
            TokenKind::Shr => depth += 2,
            TokenKind::Lt => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    // The name precedes `::` or the `<` itself.
    let mut name_index = cursor.checked_sub(1)?;
    if tokens[name_index].kind == TokenKind::ColonColon {
        name_index = name_index.checked_sub(1)?;
    }
    if !matches!(tokens[name_index].kind, TokenKind::Ident(_)) {
        return None;
    }
    Some(CallSite {
        open_index: index,
        open: open.start,
        name: range_of(lexed, name_index),
        callee: path_start(lexed, name_index),
        receiver: receiver_before(lexed, name_index),
    })
}

/// Returns the range of the whole path ending at `last`, such as `app::add`.
fn path_start(lexed: &Lexed, last: usize) -> TextRange {
    let tokens = &lexed.tokens;
    let mut start = last;
    while start >= 2
        && tokens[start - 1].kind == TokenKind::ColonColon
        && matches!(tokens[start - 2].kind, TokenKind::Ident(_))
    {
        start -= 2;
    }
    TextRange::new(
        tokens[start].span.lo().to_u32(),
        tokens[last].span.hi().to_u32(),
    )
}

/// Returns the single-token receiver of `receiver.name(`, if any.
fn receiver_before(lexed: &Lexed, name: usize) -> Option<TextRange> {
    if name < 2 {
        return None;
    }
    let tokens = &lexed.tokens;
    if tokens[name - 1].kind != TokenKind::Dot {
        return None;
    }
    if !matches!(tokens[name - 2].kind, TokenKind::Ident(_)) {
        return None;
    }
    Some(range_of(lexed, name - 2))
}

/// Returns the byte range of the token at `index`.
fn range_of(lexed: &Lexed, index: usize) -> TextRange {
    let span = lexed.tokens[index].span;
    TextRange::new(span.lo().to_u32(), span.hi().to_u32())
}

/// Returns the index of the argument the caret sits on.
///
/// Commas at depth zero between the call's open parenthesis and the caret
/// advance the index. A comma inside a nested call, an array, a block, or a
/// turbofish is at depth one or more and does not count.
pub(crate) fn argument_index(lexed: &Lexed, site: &CallSite, offset: u32) -> usize {
    let mut depth = 0usize;
    let mut index = 0usize;
    for token in lexed.tokens.iter().skip(site.open_index + 1) {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
            }
            TokenKind::Comma if depth == 0 => index += 1,
            _ => {}
        }
    }
    index
}

/// Returns the active parameter index, clamped to the declared parameters.
///
/// A callable with no call-site parameters has no active parameter.
pub(crate) fn active_parameter(
    lexed: &Lexed,
    site: &CallSite,
    offset: u32,
    declared: usize,
) -> Option<usize> {
    if declared == 0 {
        return None;
    }
    Some(argument_index(lexed, site, offset).min(declared - 1))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_diagnostics::{DiagCtxt, SilentEmitter};
    use seal_lexer::Lexed;
    use seal_span::{FileId, FileName, SourceFile, SourceMap};
    use seal_symbol::Interner;

    use super::{active_parameter, argument_index, scan};

    fn lex(source: &str) -> (Lexed, u32) {
        let offset = source.find("<|>").expect("the fixture has a caret marker");
        let text = format!("{}{}", &source[..offset], &source[offset + 3..]);
        let file = SourceFile::with_id(
            FileName::virtual_name("input.sl"),
            text,
            FileId::from_usize_checked(0).expect("the id is valid"),
        )
        .expect("the source fits the span space");
        let dcx = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::new(SourceMap::new()));
        (
            seal_lexer::lex(&file, &dcx, &Interner::new()),
            offset as u32,
        )
    }

    fn scan_of(source: &str) -> Option<super::CallSite> {
        let (lexed, offset) = lex(source);
        scan(&lexed, offset)
    }

    #[test]
    fn an_open_paren_after_an_identifier_is_a_call() {
        let site = scan_of("func main() {\n  add(<|>)\n}\n").expect("the call is found");
        assert_eq!(site.name.start, 16);
        assert_eq!(site.name.end, 19);
        assert_eq!(site.open, 19);
    }

    #[test]
    fn an_open_paren_after_a_keyword_is_not_a_call() {
        assert!(scan_of("func main() {\n  if (<|>true) {}\n}\n").is_none());
        assert!(scan_of("func main() {\n  while (<|>true) {}\n}\n").is_none());
        assert!(scan_of("func main() {\n  return (<|>true)\n}\n").is_none());
    }

    #[test]
    fn the_innermost_open_call_wins_over_a_group() {
        let site = scan_of("func main() {\n  add([1, <|>2])\n}\n").expect("the call is found");
        assert_eq!(site.name.start, 16);
        assert_eq!(site.open, 19);
        let site =
            scan_of("func main() {\n  add({ let x = 1; <|>x })\n}\n").expect("the call is found");
        assert_eq!(site.name.start, 16);
        assert_eq!(site.open, 19);
    }

    #[test]
    fn a_closed_call_is_not_a_call_site() {
        assert!(scan_of("func main() {\n  add(1)<|>\n}\n").is_none());
        assert!(scan_of("func main() {\n  add(1)(<|>)\n}\n").is_some());
    }

    #[test]
    fn a_turbofish_between_the_name_and_the_paren_keeps_the_name() {
        let site = scan_of("func main() {\n  add::<i32>(<|>)\n}\n").expect("the call is found");
        assert_eq!(site.name.start, 16);
        assert_eq!(site.name.end, 19);
        let site =
            scan_of("func main() {\n  add::<Vec<i32>>(<|>)\n}\n").expect("the call is found");
        assert_eq!(site.name.start, 16);
        assert_eq!(site.name.end, 19);
    }

    #[test]
    fn a_comparison_is_not_a_turbofish_call() {
        assert!(scan_of("func main() {\n  if a > (<|>b) {}\n}\n").is_none());
    }

    #[test]
    fn an_unclosed_call_still_yields_a_site() {
        let site = scan_of("func main() {\n  add(<|>1, 2\n").expect("the call is found");
        assert_eq!(site.name.start, 16);
    }

    #[test]
    fn a_module_path_callee_keeps_both_ranges() {
        let site = scan_of("func main() {\n  app::add(<|>)\n}\n").expect("the call is found");
        assert_eq!(site.callee.start, 16);
        assert_eq!(site.callee.end, 24);
        assert_eq!(site.name.start, 21);
        assert_eq!(site.name.end, 24);
    }

    #[test]
    fn a_method_receiver_is_the_identifier_before_the_dot() {
        let site = scan_of("func main() {\n  value.scale(<|>)\n}\n").expect("the call is found");
        let receiver = site.receiver.expect("the receiver is recorded");
        assert_eq!(receiver.start, 16);
        assert_eq!(receiver.end, 21);
    }

    #[test]
    fn an_attribute_argument_list_is_not_a_call() {
        assert!(scan_of("#[inline(<|>always)]\nfunc main() {}\n").is_none());
    }

    #[test]
    fn a_macro_argument_list_is_not_a_call() {
        assert!(scan_of("func main() {\n  log!(<|>\"value\")\n}\n").is_none());
    }

    #[test]
    fn commas_at_the_outer_depth_count() {
        let (lexed, offset) = lex("func main() {\n  add(1, <|>2)\n}\n");
        let site = scan(&lexed, offset).expect("the call is found");
        assert_eq!(argument_index(&lexed, &site, offset), 1);
    }

    #[test]
    fn nested_calls_and_groups_do_not_count() {
        let (lexed, offset) = lex("func main() {\n  add(one(1, 2), [3, 4], <|>5)\n}\n");
        let site = scan(&lexed, offset).expect("the call is found");
        assert_eq!(argument_index(&lexed, &site, offset), 2);
    }

    #[test]
    fn a_trailing_comma_advances_the_parameter() {
        let (lexed, offset) = lex("func main() {\n  add(1, <|>)\n}\n");
        let site = scan(&lexed, offset).expect("the call is found");
        assert_eq!(active_parameter(&lexed, &site, offset, 2), Some(1));
    }

    #[test]
    fn the_active_parameter_clamps_to_the_last_declared_one() {
        let (lexed, offset) = lex("func main() {\n  add(1, 2, 3, <|>4)\n}\n");
        let site = scan(&lexed, offset).expect("the call is found");
        assert_eq!(active_parameter(&lexed, &site, offset, 2), Some(1));
    }

    #[test]
    fn a_zero_parameter_callable_has_no_active_parameter() {
        let (lexed, offset) = lex("func main() {\n  run(<|>)\n}\n");
        let site = scan(&lexed, offset).expect("the call is found");
        assert_eq!(active_parameter(&lexed, &site, offset, 0), None);
    }
}
