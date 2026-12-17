//! Borrow checking of guard borrows and post-guard moves.

use seal_def::DefKind;
use seal_hir::Hir;
use seal_index::IndexVec;
use seal_mir::{
    BasicBlock, BasicBlockId, Body, BodyKind, LocalDecl, LocalId, LocalKind, Operand, Place,
    Rvalue, Statement, Terminator, TerminatorKind,
};
use seal_span::Span;
use seal_ty::{IntTy, TyId, TyKind};

use super::support::{Fixture, check_clean, main_owner};

#[test]
fn a_guard_shared_loan_ends_before_the_post_guard_move() {
    check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func check(token: *Token) -> bool { (*token).value > 0 } \
         func consume(token: Token) -> i32 { token.value } \
         func pick(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) if check(&token) => consume(token), \
             Holder::Full(token) => consume(token), \
             Holder::Empty => 0, \
           } \
         }",
    );
}

#[test]
fn an_or_pattern_guard_loan_ends_before_the_post_guard_move() {
    check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token), Other(Token) } \
         func check(token: *Token) -> bool { (*token).value > 0 } \
         func consume(token: Token) -> i32 { token.value } \
         func pick(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) | Holder::Other(token) if check(&token) => consume(token), \
             Holder::Full(_) => 2, \
             Holder::Other(_) => 3, \
             Holder::Empty => 0, \
           } \
         }",
    );
}

#[test]
fn a_reference_binding_guard_borrow_keeps_the_scrutinee_readable() {
    check_clean(
        "struct Token { value: i32 } \
         struct Holder { token: Token } \
         func check(token: *Token) -> bool { (*token).value > 0 } \
         func pick(holder: *Holder) -> i32 { \
           match holder { \
             Holder { token } if check(token) => (*token).value, \
             _ => 0, \
           } \
         }",
    );
}

#[test]
fn a_guard_closure_borrow_ends_before_the_post_guard_move() {
    check_clean(
        r#"
struct Token { value: i32 }
enum Holder { Empty, Full(Token) }
func consume(token: Token) -> i32 { token.value }
func pick(holder: Holder) -> i32 {
  match holder {
    Holder::Full(token) if (|| token.value > 0)() => consume(token),
    _ => 0,
  }
}
"#,
    );
}

#[test]
fn a_nested_match_in_a_guard_keeps_the_outer_binding_readable() {
    check_clean(
        "struct Token { value: i32 } \
         enum Holder { Empty, Full(Token) } \
         func consume(token: Token) -> i32 { token.value } \
         func pick(holder: Holder) -> i32 { \
           match holder { \
             Holder::Full(token) if match token.value { 0 => false, _ => true } => consume(token), \
             _ => 0, \
           } \
         }",
    );
}

fn local_id(index: u32) -> LocalId {
    LocalId::from_u32(index).expect("test locals have small indices")
}

fn local(ty: TyId, kind: LocalKind) -> LocalDecl {
    LocalDecl {
        ty,
        name: None,
        kind,
        span: Span::default(),
    }
}

fn assign(place: LocalId, rvalue: Rvalue) -> Statement {
    Statement::assign(Place::local(place), rvalue, Span::default())
}

fn int_type(hir: &Hir) -> TyId {
    hir.ty_ctxt()
        .lookup(TyKind::Int(IntTy::I32))
        .expect("HIR lowering interns `i32`")
}

fn token_type(fixture: &Fixture, hir: &Hir) -> TyId {
    let definition = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Struct && fixture.symbol(data.name) == "Token")
        .map(|(id, _)| id)
        .expect("the fixture declares `Token`");
    let adt = hir.adt(definition).expect("Token is an aggregate");
    hir.ty_ctxt().adt_ty(adt)
}

#[test]
fn a_moved_source_on_the_guard_failure_path_is_rejected() {
    let fixture = Fixture::new("struct Token { value: i32 }\nfunc main() {}\n");
    let (hir, _) = fixture.lower();
    let owner = main_owner(&hir);
    let int = int_type(&hir);
    let token = token_type(&fixture, &hir);
    let locals = vec![
        local(int, LocalKind::Return),
        local(token, LocalKind::Arg),
        local(token, LocalKind::Temp),
    ];
    let fail = BasicBlockId::from_u32(1).expect("one is a valid block");
    let blocks = IndexVec::from_raw(vec![
        BasicBlock {
            statements: vec![assign(
                local_id(2),
                Rvalue::Use(Operand::Move(Place::local(local_id(1)))),
            )],
            terminator: Terminator {
                kind: TerminatorKind::Goto(fail),
                span: Span::default(),
            },
        },
        BasicBlock {
            statements: vec![assign(
                local_id(0),
                Rvalue::Use(Operand::Copy(Place::local(local_id(1)))),
            )],
            terminator: Terminator {
                kind: TerminatorKind::Return,
                span: Span::default(),
            },
        },
    ]);
    let body = Body {
        owner,
        kind: BodyKind::Function,
        is_const: false,
        arg_count: 1,
        locals: IndexVec::from_raw(locals),
        blocks,
        entry: BasicBlockId::from_u32(0).expect("zero is a valid block"),
        guard_regions: Vec::new(),
    };
    fixture.check_body(&hir, &body);
    fixture.expect("E5005", "moved");
}
