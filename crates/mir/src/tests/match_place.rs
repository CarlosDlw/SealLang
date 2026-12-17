//! Place-based lowering of `match`, `if let`, and `while let` scrutinizes.

use super::support::{Fixture, function, local_named, lower_clean};
use crate::body::{Body, LocalKind};
use crate::operand::Operand;
use crate::place::{Place, Projection};
use crate::rvalue::Rvalue;
use crate::statement::StatementKind;

fn moves(body: &Body) -> Vec<Place> {
    body.blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .filter_map(|statement| match &statement.kind {
            StatementKind::Assign {
                rvalue: Rvalue::Use(Operand::Move(place)),
                ..
            } => Some(place.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_wildcard_match_does_not_move_a_place_scrutinee() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         func main(token: Token) -> i32 { \
           let first = match token { _ => 1 }; \
           let second = match token { _ => 2 }; \
           token.value + first + second \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let token = local_named(&fixture, body, "token");
    assert!(
        moves(body)
            .iter()
            .all(|place| place.local_id() != Some(token)),
        "a wildcard pattern must not move the whole scrutinee"
    );
}

#[test]
fn a_literal_match_reads_a_copy_local_without_moving_it() {
    let (fixture, hir, mir) = lower_clean(
        "func main(value: i32) -> i32 { \
           let first = match value { 0 => 10, _ => 20 }; \
           value + first \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    assert!(
        moves(body).is_empty(),
        "matching a Copy local must not emit a move"
    );
}

#[test]
fn a_binding_moves_only_the_field_it_binds() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         struct Pair { first: Token, second: Token } \
         func consume(pair: Pair) -> Token { \
           match pair { Pair { first, second: _ } => first } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "consume");
    let pair = local_named(&fixture, body, "pair");
    let moved = moves(body);
    assert!(
        moved
            .iter()
            .all(|place| !(place.local_id() == Some(pair) && place.is_whole())),
        "the match must not move the whole scrutinee"
    );
    assert!(
        moved.iter().any(|place| {
            place.local_id() == Some(pair)
                && matches!(
                    place.projections(),
                    [Projection::Field(field)]
                        if fixture.symbol(hir.definitions().name(*field)) == "first"
                )
        }),
        "the binding moves only the `first` field, got {moved:?}"
    );
}

#[test]
fn a_value_scrutinee_is_owned_by_the_match_scope() {
    let fixture = Fixture::new(
        "struct Token { value: i32 } \
         func make() -> Token { Token { value: 1 } } \
         func main() -> i32 { \
           let matched = match make() { Token { value } => value }; \
           matched \
         }",
    );
    let (hir, mir) = fixture.lower_with_destructors(&["Token"]);
    mir.validate_with(&hir).expect("valid MIR");
    let body = function(&fixture, &hir, &mir, "main");
    let temporary = body
        .locals
        .iter_enumerated()
        .find(|(_, declaration)| {
            declaration.kind == LocalKind::Temp
                && matches!(
                    hir.ty_ctxt().kind(declaration.ty),
                    seal_ty::TyKind::Adt { .. }
                )
        })
        .map(|(local, _)| local)
        .expect("a value scrutinee has an owned temporary");
    assert!(
        body.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    &statement.kind,
                    StatementKind::Drop { place, .. } if place.local_id() == Some(temporary)
                )
            })
        }),
        "the match scope drops the temporary scrutinee"
    );
}

#[test]
fn if_let_moves_only_the_payload_field_on_success() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         enum Option { None, Some(Token) } \
         func main(option: Option) -> i32 { \
           if let Option::Some(payload) = option { payload.value } else { 0 } \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let option = local_named(&fixture, body, "option");
    let moved = moves(body);
    assert!(
        moved
            .iter()
            .all(|place| !(place.local_id() == Some(option) && place.is_whole())),
        "if let must not move the whole scrutinee"
    );
    assert!(
        moved.iter().any(|place| {
            place.local_id() == Some(option)
                && place
                    .projections()
                    .iter()
                    .any(|projection| matches!(projection, Projection::VariantField { .. }))
        }),
        "a successful if let moves the payload field, got {moved:?}"
    );
}

#[test]
fn while_let_uses_the_place_and_drops_the_iteration_subject() {
    let fixture = Fixture::new(
        "struct Token { value: i32 } \
         enum Option { None, Some(Token) } \
         func next() -> Option { Option::None } \
         func main() -> i32 { \
           let mut total = 0; \
           while let Option::Some(payload) = next() { total += payload.value; } \
           total \
         }",
    );
    let (hir, mir) = fixture.lower_with_destructors(&["Token"]);
    mir.validate_with(&hir).expect("valid MIR");
    let body = function(&fixture, &hir, &mir, "main");
    let temporary = body
        .locals
        .iter_enumerated()
        .find(|(_, declaration)| {
            declaration.kind == LocalKind::Temp
                && matches!(
                    hir.ty_ctxt().kind(declaration.ty),
                    seal_ty::TyKind::Adt { .. }
                )
        })
        .map(|(local, _)| local)
        .expect("the while let scrutinee has an owned temporary");
    assert!(
        body.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    &statement.kind,
                    StatementKind::Drop { place, .. } if place.local_id() == Some(temporary)
                )
            })
        }),
        "a failed or completed iteration drops its scrutinee"
    );
}

#[test]
fn a_for_pattern_moves_a_bound_field_from_the_element_temporary() {
    let (fixture, hir, mir) = lower_clean(
        "struct Token { value: i32 } \
         struct Pair { first: Token, second: Token } \
         func main(pairs: [Pair; 2]) -> i32 { \
           let mut total = 0; \
           for Pair { first, second: _ } in pairs { total += first.value; } \
           total \
         }",
    );
    let body = function(&fixture, &hir, &mir, "main");
    let element = body
        .locals
        .iter_enumerated()
        .find(|(_, declaration)| {
            declaration.kind == LocalKind::Temp
                && matches!(
                    hir.ty_ctxt().kind(declaration.ty),
                    seal_ty::TyKind::Adt { .. }
                )
                && fixture.ty_text(&hir, declaration.ty) == "Pair"
        })
        .map(|(local, _)| local)
        .expect("the owned array element has a temporary");
    let moved = moves(body);
    assert!(
        moved.iter().any(|place| {
            place.local_id() == Some(element)
                && matches!(
                    place.projections(),
                    [Projection::Field(field)]
                        if fixture.symbol(hir.definitions().name(*field)) == "first"
                )
        }),
        "the for pattern moves the bound field of the element temporary, got {moved:?}"
    );
}
