//! Invocation shape: which position each mode produces, and how positions read.

use crate::def::{Mode, Position};

const MODES: [Mode; 7] = [
    Mode::Expr,
    Mode::Item,
    Mode::Stmt,
    Mode::Ty,
    Mode::Pat,
    Mode::Items,
    Mode::Tokens,
];

const POSITIONS: [Position; 5] = [
    Position::Expr,
    Position::Ty,
    Position::Pat,
    Position::Stmt,
    Position::Item,
];

#[test]
fn a_mode_accepts_the_position_it_produces() {
    assert!(Mode::Expr.accepts(Position::Expr));
    assert!(Mode::Ty.accepts(Position::Ty));
    assert!(Mode::Pat.accepts(Position::Pat));
    assert!(Mode::Stmt.accepts(Position::Stmt));
    assert!(Mode::Item.accepts(Position::Item));
    assert!(Mode::Items.accepts(Position::Item));
    for position in POSITIONS {
        assert!(
            Mode::Tokens.accepts(position),
            "raw tokens can be parsed as {}",
            position.name()
        );
    }
}

#[test]
fn every_other_pair_is_refused() {
    let accepted = [
        (Mode::Expr, Position::Expr),
        (Mode::Ty, Position::Ty),
        (Mode::Pat, Position::Pat),
        (Mode::Stmt, Position::Stmt),
        (Mode::Item, Position::Item),
        (Mode::Items, Position::Item),
        (Mode::Tokens, Position::Expr),
        (Mode::Tokens, Position::Ty),
        (Mode::Tokens, Position::Pat),
        (Mode::Tokens, Position::Stmt),
        (Mode::Tokens, Position::Item),
    ];
    for mode in MODES {
        for position in POSITIONS {
            let expected = accepted.contains(&(mode, position));
            assert_eq!(
                mode.accepts(position),
                expected,
                "{} in {}",
                mode.name(),
                position.name()
            );
        }
    }
}

#[test]
fn every_position_accepts_raw_tokens() {
    for position in POSITIONS {
        assert!(
            Mode::Tokens.accepts(position),
            "raw tokens can be parsed as {}",
            position.name()
        );
    }
}

#[test]
fn a_misplaced_expression_mode_is_refused_everywhere_else() {
    for position in [Position::Ty, Position::Pat, Position::Stmt, Position::Item] {
        assert!(
            !Mode::Expr.accepts(position),
            "an expression macro cannot be used as {}",
            position.name()
        );
    }
}

#[test]
fn every_position_has_a_name() {
    for position in POSITIONS {
        assert!(!position.name().is_empty());
        assert!(
            position.name().starts_with("a"),
            "a position is named with its article: {}",
            position.name()
        );
    }
}
