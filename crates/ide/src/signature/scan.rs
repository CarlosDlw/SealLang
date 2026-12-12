//! The call site under the caret, found by a token scan.
//!
//! A signature-help request arrives mid-edit, where the parse is recovered at
//! best. The scan therefore walks the lexed tokens instead of the tree: it
//! tracks bracket depth up to the caret and reports the nearest unclosed
//! parenthesis that starts a call. An unclosed call, a broken statement, or a
//! half-typed argument list still answers.
//!
//! Two kinds of parenthesis never start a call: the ones inside an attribute
//! (`#[inline(always)]`) and the ones inside a macro invocation's token tree
//! (`log!(value)`), because no signature describes either. A `(` directly
//! inside a group that a `!` opened is skipped the same way, so the scan never
//! attributes a macro's tokens to a source call.

use seal_ast::Ast;
use seal_lexer::{Lexed, TokenKind};
use seal_vfs::TextRange;

/// One open call parenthesis and the callee token before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CallSite {
    /// The index of the open parenthesis in the token stream.
    pub(crate) open_index: usize,
    /// The byte offset of the open parenthesis.
    pub(crate) open: u32,
    /// The index of the callee's last segment, which is its name.
    pub(crate) name_index: usize,
    /// The range of the callee's last segment, which is its name.
    pub(crate) name: TextRange,
    /// The range of the whole written callee path.
    pub(crate) callee: TextRange,
    /// The range of the receiver expression before `.`, for a method call.
    pub(crate) receiver: Option<TextRange>,
}

/// One open bracket in the scan, with the depths outside it.
#[derive(Clone, Copy)]
struct Open {
    index: usize,
    kind: TokenKind,
    /// Attribute groups outside this one, where a parenthesis is never a call.
    outer_attribute: usize,
    /// Macro invocation groups outside this one, where a parenthesis is a
    /// macro's token and never a call.
    outer_macro: usize,
}

/// The group nesting known while scanning.
#[derive(Clone, Copy, Default)]
struct Depths {
    attribute: usize,
    macro_invocation: usize,
    /// Whether the previous token was a `#` that may open an attribute.
    attribute_pending: bool,
}

/// Returns the innermost open call whose argument list contains `offset`.
///
/// Returns `None` when the caret is not inside a call's parentheses: at top
/// level, inside an attribute, inside a macro invocation's token tree, inside a
/// grouping parenthesis such as `if (`, or after a closed call.
pub(crate) fn scan(lexed: &Lexed, ast: Option<&Ast>, offset: u32, text: &str) -> Option<CallSite> {
    let mut stack: Vec<Open> = Vec::new();
    let mut depths = Depths::default();
    for (index, token) in lexed.tokens.iter().enumerate() {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        let opens_attribute = depths.attribute_pending && token.kind == TokenKind::LBracket;
        depths.attribute_pending = token.kind == TokenKind::Hash && !opens_attribute;
        let opens_group = matches!(
            token.kind,
            TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket
        );
        match token.kind {
            TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket => {
                stack.push(Open {
                    index,
                    kind: token.kind,
                    outer_attribute: depths.attribute,
                    outer_macro: depths.macro_invocation,
                });
                if opens_attribute {
                    depths.attribute += 1;
                }
                if opens_group && opens_macro(lexed, index) {
                    depths.macro_invocation += 1;
                }
            }
            TokenKind::RParen => {
                // An editor that closes brackets for the user reports the caret
                // right after the `)` it inserted. Nothing was typed inside the
                // pair, so the argument list the caret is filling is still
                // open: consuming the closer would answer nothing exactly when
                // the tooltip is due.
                if !auto_closed_at(lexed, index, offset) {
                    pop(&mut stack, TokenKind::LParen, &mut depths);
                }
            }
            TokenKind::RBracket => pop(&mut stack, TokenKind::LBracket, &mut depths),
            TokenKind::RBrace => pop(&mut stack, TokenKind::LBrace, &mut depths),
            _ => {}
        }
    }
    for open in stack.iter().rev() {
        if open.kind != TokenKind::LParen || open.outer_attribute > 0 || open.outer_macro > 0 {
            continue;
        }
        if let Some(site) = call_at(lexed, ast, open.index, text) {
            return Some(site);
        }
    }
    None
}

/// Returns whether `index` is an empty `()` pair the editor inserted, with the
/// caret sitting immediately after it.
///
/// Both halves are required: the caret must be exactly at the closer's end, and
/// the parenthesis must be directly before it, so a list that already has an
/// argument stays closed.
fn auto_closed_at(lexed: &Lexed, index: usize, offset: u32) -> bool {
    let closer = &lexed.tokens[index];
    if closer.span.hi().to_u32() != offset {
        return false;
    }
    let Some(open) = index.checked_sub(1) else {
        return false;
    };
    let opener = &lexed.tokens[open];
    opener.kind == TokenKind::LParen && opener.span.hi().to_u32() == closer.span.lo().to_u32()
}

/// Returns whether the group at `index` belongs to a macro invocation.
///
/// The opener is preceded by `!`, which is preceded by the macro name, which is
/// a path segment rather than a member: `value.then!(...)` is a negation of a
/// call, not a macro invocation.
fn opens_macro(lexed: &Lexed, index: usize) -> bool {
    let Some(bang) = index.checked_sub(1) else {
        return false;
    };
    if lexed.tokens[bang].kind != TokenKind::Bang {
        return false;
    }
    let Some(name) = bang.checked_sub(1) else {
        return false;
    };
    if !matches!(lexed.tokens[name].kind, TokenKind::Ident(_)) {
        return false;
    }
    name.checked_sub(1)
        .is_none_or(|before| lexed.tokens[before].kind != TokenKind::Dot)
}

/// Closes the group `kind`, ignoring a mismatched closer on broken input.
fn pop(stack: &mut Vec<Open>, kind: TokenKind, depths: &mut Depths) {
    let Some(top) = stack.last() else {
        return;
    };
    if top.kind != kind {
        return;
    }
    if let Some(open) = stack.pop() {
        depths.attribute = open.outer_attribute;
        depths.macro_invocation = open.outer_macro;
    }
}

/// Builds a call site for the parenthesis at `index`, when it starts a call.
fn call_at(lexed: &Lexed, ast: Option<&Ast>, index: usize, text: &str) -> Option<CallSite> {
    let tokens = &lexed.tokens;
    let previous = index.checked_sub(1)?;
    let open = range_of(lexed, index);
    match tokens[previous].kind {
        TokenKind::Ident(_) => Some(CallSite {
            open_index: index,
            open: open.start,
            name_index: previous,
            name: range_of(lexed, previous),
            callee: path_start(lexed, previous),
            receiver: receiver_of(lexed, ast, previous, text),
        }),
        // A closing bracket makes the callee an expression, not a name: the
        // whole group is what the call applies to, so the range covers it. The
        // candidate layer resolves the expression inside.
        TokenKind::RParen | TokenKind::RBracket => {
            let start = matching_open(lexed, previous, tokens[previous].kind)?;
            Some(CallSite {
                open_index: index,
                open: open.start,
                name_index: previous,
                name: range_of(lexed, previous),
                callee: TextRange::new(
                    tokens[start].span.lo().to_u32(),
                    tokens[previous].span.hi().to_u32(),
                ),
                receiver: None,
            })
        }
        TokenKind::Gt | TokenKind::Shr => turbofish_call(lexed, ast, index, open, text),
        _ => None,
    }
}

/// Returns the call site of `callee::<...>(`, where the token before `(` closes
/// the turbofish.
fn turbofish_call(
    lexed: &Lexed,
    ast: Option<&Ast>,
    index: usize,
    open: TextRange,
    text: &str,
) -> Option<CallSite> {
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
        name_index,
        name: range_of(lexed, name_index),
        callee: path_start(lexed, name_index),
        receiver: receiver_of(lexed, ast, name_index, text),
    })
}

/// Returns the index of the bracket that opens the group `close` ends.
///
/// The scan already knows every bracket before the caret balances on broken
/// input only in the tolerant sense: an unmatched closer is ignored, and a
/// group that never closes yields no callee expression.
fn matching_open(lexed: &Lexed, close: usize, kind: TokenKind) -> Option<usize> {
    let (open, closed) = match kind {
        TokenKind::RParen => (TokenKind::LParen, TokenKind::RParen),
        _ => (TokenKind::LBracket, TokenKind::RBracket),
    };
    let mut depth = 0usize;
    let mut cursor = close;
    while cursor > 0 {
        cursor -= 1;
        let kind = lexed.tokens[cursor].kind;
        if kind == closed {
            depth += 1;
        } else if kind == open {
            if depth == 0 {
                return Some(cursor);
            }
            depth -= 1;
        }
    }
    None
}

/// Returns the receiver expression of `receiver.name(`, if the dot is there.
fn receiver_of(lexed: &Lexed, ast: Option<&Ast>, name: usize, text: &str) -> Option<TextRange> {
    let dot = name.checked_sub(1)?;
    if lexed.tokens[dot].kind != TokenKind::Dot {
        return None;
    }
    crate::completion::receiver_range(lexed, ast, dot, text)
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
        scan(&lexed, None, offset, "")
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
    fn a_parenthesized_callee_covers_its_group() {
        let site = scan_of("func main() {\n  (|| 1)(<|>)\n}\n").expect("the call is found");
        assert_eq!(site.callee.start, 16);
        assert_eq!(site.callee.end, 22);
        let site = scan_of("func main() {\n  (handlers[0])(<|>)\n}\n").expect("the call is found");
        assert_eq!(site.callee.start, 16);
        assert_eq!(site.callee.end, 29);
    }

    #[test]
    fn a_caret_after_an_auto_closed_pair_is_a_call() {
        let site = scan_of("func main() {\n  add()<|>\n}\n").expect("the call is found");
        assert_eq!(site.name.start, 16);
        assert_eq!(site.name.end, 19);
        // The tolerance keeps a nested auto-closed pair on the innermost call.
        let site = scan_of("func main() {\n  add(one()<|>\n}\n").expect("the call is found");
        assert_eq!(site.name.start, 20);
        assert_eq!(site.name.end, 23);
        // A pair that already holds an argument is a closed call.
        assert!(scan_of("func main() {\n  add(1)<|>\n}\n").is_none());
        assert!(scan_of("func main() {\n  add(one())<|>\n}\n").is_none());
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
    fn an_offset_past_the_end_still_finds_the_call() {
        let (lexed, _) = lex("func main() {\n  add(1, <|>2\n");
        let offset = lexed
            .tokens
            .last()
            .map_or(0, |token| token.span.hi().to_u32())
            + 4;
        let site = scan(&lexed, None, offset, "").expect("the call is found");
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
    fn a_call_result_is_the_method_receiver() {
        let site = scan_of("func main() {\n  make().scale(<|>)\n}\n").expect("the call is found");
        let receiver = site.receiver.expect("the receiver is recorded");
        assert_eq!(receiver.start, 16);
        assert_eq!(receiver.end, 22);
    }

    #[test]
    fn a_literal_is_a_method_receiver() {
        let site = scan_of("func main() {\n  \"text\".count(<|>)\n}\n").expect("the call is found");
        let receiver = site.receiver.expect("the receiver is recorded");
        assert_eq!(receiver.start, 16);
        assert_eq!(receiver.end, 22);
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
    fn a_call_inside_a_macro_argument_is_not_a_call() {
        assert!(scan_of("func main() {\n  log!(add(<|>1, 2))\n}\n").is_none());
        assert!(scan_of("func main() {\n  log!({ add(<|>1) })\n}\n").is_none());
        assert!(scan_of("func main() {\n  app::log!(add(<|>1))\n}\n").is_none());
    }

    #[test]
    fn a_call_inside_a_negated_group_is_still_a_call() {
        let site =
            scan_of("func main() {\n  value.then(!(add(<|>1)))\n}\n").expect("the call is found");
        assert_eq!(site.name.start, 29);
        assert_eq!(site.name.end, 32);
    }

    #[test]
    fn a_member_named_like_a_macro_is_not_a_macro() {
        let site =
            scan_of("func main() {\n  value.then!(add(<|>1))\n}\n").expect("the call is found");
        assert_eq!(site.name.start, 28);
        assert_eq!(site.name.end, 31);
    }

    #[test]
    fn commas_at_the_outer_depth_count() {
        let (lexed, offset) = lex("func main() {\n  add(1, <|>2)\n}\n");
        let site = scan(&lexed, None, offset, "").expect("the call is found");
        assert_eq!(argument_index(&lexed, &site, offset), 1);
    }

    #[test]
    fn nested_calls_and_groups_do_not_count() {
        let (lexed, offset) = lex("func main() {\n  add(one(1, 2), [3, 4], <|>5)\n}\n");
        let site = scan(&lexed, None, offset, "").expect("the call is found");
        assert_eq!(argument_index(&lexed, &site, offset), 2);
    }

    #[test]
    fn a_trailing_comma_advances_the_parameter() {
        let (lexed, offset) = lex("func main() {\n  add(1, <|>)\n}\n");
        let site = scan(&lexed, None, offset, "").expect("the call is found");
        assert_eq!(active_parameter(&lexed, &site, offset, 2), Some(1));
    }

    #[test]
    fn the_active_parameter_clamps_to_the_last_declared_one() {
        let (lexed, offset) = lex("func main() {\n  add(1, 2, 3, <|>4)\n}\n");
        let site = scan(&lexed, None, offset, "").expect("the call is found");
        assert_eq!(active_parameter(&lexed, &site, offset, 2), Some(1));
    }

    #[test]
    fn a_zero_parameter_callable_has_no_active_parameter() {
        let (lexed, offset) = lex("func main() {\n  run(<|>)\n}\n");
        let site = scan(&lexed, None, offset, "").expect("the call is found");
        assert_eq!(active_parameter(&lexed, &site, offset, 0), None);
    }
}
