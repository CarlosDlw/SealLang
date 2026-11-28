//! Macro sigil tokens: `$`, `#`, and backtick identifier templates.
//!
//! These spellings are ordinary tokens. The parser rejects them outside a macro
//! definition, but the lexer must produce them so the parser can tell a sigil
//! from an invalid character.

use crate::TokenKind;
use crate::tests::support::Fixture;

#[test]
fn dollar_and_hash_are_single_character_tokens() {
    let fixture = Fixture::new("$ #");
    let lexed = fixture.lex();
    fixture.assert_clean();
    assert_eq!(
        fixture.kinds(&lexed),
        [TokenKind::Dollar, TokenKind::Hash, TokenKind::Eof]
    );
    assert_eq!(fixture.token_texts(&lexed), ["$", "#"]);
}

#[test]
fn sigils_do_not_merge_with_neighbouring_tokens() {
    let fixture = Fixture::new("a$b#c");
    let lexed = fixture.lex();
    fixture.assert_clean();
    assert_eq!(
        fixture.token_texts(&lexed),
        ["a", "$", "b", "#", "c"],
        "a sigil splits the identifier around it"
    );
}

#[test]
fn adjacent_sigils_stay_separate_tokens() {
    let fixture = Fixture::new("#$");
    let lexed = fixture.lex();
    fixture.assert_clean();
    assert_eq!(
        fixture.kinds(&lexed),
        [TokenKind::Hash, TokenKind::Dollar, TokenKind::Eof]
    );
}

#[test]
fn a_backtick_token_carries_its_interned_template() {
    let fixture = Fixture::new("`get_$field`");
    let lexed = fixture.lex();
    fixture.assert_clean();
    let [token, _eof] = lexed.tokens.as_slice() else {
        panic!("expected one template token, got {:?}", lexed.tokens);
    };
    let TokenKind::Backtick(content) = token.kind else {
        panic!("expected a template token, got {:?}", token.kind);
    };
    assert_eq!(fixture.symbol(content), "get_$field");
    assert_eq!(fixture.text(token.span), "`get_$field`");
}

#[test]
fn a_template_closes_at_the_first_closing_backtick() {
    let fixture = Fixture::new("`a``b`");
    let lexed = fixture.lex();
    fixture.assert_clean();
    assert_eq!(fixture.token_texts(&lexed), ["`a`", "`b`"]);
    let contents: Vec<String> = lexed
        .tokens
        .iter()
        .filter_map(|token| match token.kind {
            TokenKind::Backtick(content) => Some(fixture.symbol(content)),
            _ => None,
        })
        .collect();
    assert_eq!(contents, ["a", "b"]);
}

#[test]
fn an_unterminated_template_reports_e1020_and_resumes_after_the_line() {
    let fixture = Fixture::new("`open\nlet x = 1;");
    let lexed = fixture.lex();
    fixture.expect_single("E1020", "closed with a backtick");
    assert_eq!(
        fixture.token_texts(&lexed),
        ["`open", "let", "x", "=", "1", ";"],
        "the template stops at the line break and lexing resumes"
    );
    assert_eq!(lexed.tokens.last().expect("eof").kind, TokenKind::Eof);
}

#[test]
fn a_template_is_not_a_keyword_even_when_its_content_is_one() {
    let fixture = Fixture::new("`func`");
    let lexed = fixture.lex();
    fixture.assert_clean();
    assert!(matches!(lexed.tokens[0].kind, TokenKind::Backtick(_)));
}

#[test]
fn sigils_and_templates_survive_in_one_line() {
    let fixture = Fixture::new("$`x`#`y`$");
    let lexed = fixture.lex();
    fixture.assert_clean();
    assert_eq!(fixture.token_texts(&lexed), ["$", "`x`", "#", "`y`", "$"]);
}
