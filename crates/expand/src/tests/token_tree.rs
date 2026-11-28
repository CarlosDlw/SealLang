//! Token tree construction, flattening, and delimiter handling.

use seal_ast::{Delimiter, TokenTree};
use seal_lexer::TokenKind;

use super::support::Fixture;
use crate::{MAX_TREE_DEPTH, TreeError, build, flatten, token_count};

#[test]
fn empty_group_has_the_group_span() {
    let fixture = Fixture::new();
    let tokens = fixture.tokens("()");
    let trees = fixture.trees("()");
    assert_eq!(trees.len(), 1);
    let span = trees[0].span();
    assert_eq!(span.lo(), tokens[0].span.lo());
    assert_eq!(span.hi(), tokens[1].span.hi());
}

#[test]
fn nested_groups_keep_each_delimiter() {
    let fixture = Fixture::new();
    let trees = fixture.trees("({[]})");
    let TokenTree::Group {
        delimiter, tokens, ..
    } = &trees[0]
    else {
        panic!("expected a group");
    };
    assert_eq!(*delimiter, Delimiter::Paren);
    let TokenTree::Group { delimiter, .. } = &tokens[0] else {
        panic!("expected a nested group");
    };
    assert_eq!(*delimiter, Delimiter::Brace);
}

#[test]
fn mixed_delimiters_are_preserved() {
    let fixture = Fixture::new();
    let trees = fixture.trees("(a) [b] {c}");
    let delimiters: Vec<Delimiter> = trees
        .iter()
        .map(|tree| match tree {
            TokenTree::Group { delimiter, .. } => *delimiter,
            TokenTree::Token(_) => panic!("expected only groups"),
        })
        .collect();
    assert_eq!(
        delimiters,
        vec![Delimiter::Paren, Delimiter::Bracket, Delimiter::Brace]
    );
}

#[test]
fn tokens_keep_spans_and_contexts() {
    let fixture = Fixture::new();
    let tokens = fixture.tokens("value");
    let trees = fixture.trees("value");
    let TokenTree::Token(token) = trees[0] else {
        panic!("expected a token");
    };
    assert_eq!(token.span, tokens[0].span);
    assert_eq!(token.ctx, tokens[0].ctx);
}

#[test]
fn a_mismatched_closer_is_rejected() {
    let fixture = Fixture::new();
    let error = build(&fixture.tokens("(]")).expect_err("mismatched closer");
    assert!(matches!(
        error,
        TreeError::MismatchedCloser {
            opened: Delimiter::Paren,
            found: Delimiter::Bracket,
            ..
        }
    ));
    assert_eq!(error.code().code(), "E2200");
}

#[test]
fn an_unclosed_group_is_rejected() {
    let fixture = Fixture::new();
    let error = build(&fixture.tokens("(a")).expect_err("unclosed group");
    assert!(matches!(
        error,
        TreeError::Unclosed {
            opened: Delimiter::Paren,
            ..
        }
    ));
}

#[test]
fn constructor_does_not_reorder_tokens() {
    let fixture = Fixture::new();
    let source = "a , b , c";
    let trees = fixture.trees(source);
    let flat = flatten(&trees);
    assert!(
        fixture.spells(&flat, "a , b , c"),
        "{}",
        fixture.printed(&flat)
    );
}

#[test]
fn groups_compare_structurally() {
    let fixture = Fixture::new();
    let left = fixture.trees("(a (b))");
    let right = fixture.trees("(a (b))");
    let other = fixture.trees("(a (c))");
    assert_eq!(left, right);
    assert_ne!(left, other);
}

#[test]
fn a_group_is_one_tt_even_when_empty() {
    let fixture = Fixture::new();
    let trees = fixture.trees("()");
    assert_eq!(trees.len(), 1);
    assert_eq!(token_count(&trees), 2);
}

#[test]
fn a_single_token_is_one_tt() {
    let fixture = Fixture::new();
    let trees = fixture.trees("x");
    assert_eq!(trees.len(), 1);
    assert!(matches!(trees[0], TokenTree::Token(_)));
}

#[test]
fn a_comment_is_not_in_the_tree() {
    let fixture = Fixture::new();
    let lexed = fixture.lexed("a // comment\nb");
    let trees = build(&lexed.tokens).expect("balanced");
    assert_eq!(trees.len(), 2);
    assert!(!fixture.printed(&flatten(&trees)).contains("comment"));
}

#[test]
fn punctuation_is_one_token() {
    let fixture = Fixture::new();
    let tokens = fixture.tokens("a :: b");
    assert_eq!(tokens.len(), 3);
    assert_eq!(tokens[1].kind, TokenKind::ColonColon);
}

#[test]
fn nested_empty_groups() {
    let fixture = Fixture::new();
    let trees = fixture.trees("(()())");
    assert_eq!(trees.len(), 1);
    let TokenTree::Group { tokens, .. } = &trees[0] else {
        panic!("expected a group");
    };
    assert_eq!(tokens.len(), 2);
    assert_eq!(token_count(&trees), 6);
}

#[test]
fn braces_inside_brackets() {
    let fixture = Fixture::new();
    let trees = fixture.trees("[{ a }]");
    let TokenTree::Group {
        delimiter, tokens, ..
    } = &trees[0]
    else {
        panic!("expected a group");
    };
    assert_eq!(*delimiter, Delimiter::Bracket);
    assert!(matches!(
        tokens[0],
        TokenTree::Group {
            delimiter: Delimiter::Brace,
            ..
        }
    ));
}

#[test]
fn span_of_a_group_covers_both_delimiters() {
    let fixture = Fixture::new();
    let tokens = fixture.tokens("(a b)");
    let trees = fixture.trees("(a b)");
    let span = trees[0].span();
    assert_eq!(span.lo(), tokens[0].span.lo());
    assert_eq!(span.hi(), tokens[3].span.hi());
}

#[test]
fn token_ctx_survives_clone() {
    let fixture = Fixture::new();
    let tokens = fixture.tokens("value");
    let cloned = tokens[0];
    assert_eq!(cloned.ctx, tokens[0].ctx);
    assert_eq!(cloned.span, tokens[0].span);
    assert_eq!(cloned.kind, tokens[0].kind);
}

#[test]
fn deep_nesting_is_bounded() {
    let fixture = Fixture::new();
    let source = format!(
        "{}{}",
        "(".repeat(MAX_TREE_DEPTH + 2),
        ")".repeat(MAX_TREE_DEPTH + 2)
    );
    let error = build(&fixture.tokens(&source)).expect_err("too deep");
    assert!(matches!(error, TreeError::TooDeep { .. }));
}

#[test]
fn no_panic_on_arbitrary_token_slices() {
    let fixture = Fixture::new();
    let tokens = fixture.tokens("a ( b [ c ] d ) e { f } , ; + (");
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    for case in 0..200 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let start = (seed as usize) % tokens.len();
        let end = start + (seed.rotate_left(11) as usize) % (tokens.len() - start + 1);
        let _ = build(&tokens[start..end]);
        let _ = case;
    }
}
