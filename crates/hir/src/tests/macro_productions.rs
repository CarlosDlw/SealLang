//! What an invocation produced, recorded at the call it replaced.
//!
//! Lowering substitutes an expansion in place, so the produced node carries the
//! fragment's spans and nothing in the tree points back at the call. These tests
//! pin the link the body keeps instead: the call's span, the node it became, and
//! the fact that a call which never expanded leaves no link at all.

use crate::{ExprKind, PatternKind, Produced, StmtKind};

use super::support::{Fixture, function, lower_clean, tail};

#[test]
fn an_expression_call_records_the_node_it_produced() {
    let source = "macro doubled -> expr { ($value:expr) => $value + $value }\n\
                  func main() -> i32 { doubled!(1) }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let productions = main.macro_productions();
    assert_eq!(productions.len(), 1, "one call, one record");
    let Produced::Expr(produced) = productions[0].produced else {
        panic!("an expression call produces an expression");
    };
    assert_eq!(
        produced,
        tail(main),
        "the record names the expression the call stands for"
    );
    assert!(
        matches!(main.expr(produced).kind, ExprKind::Binary { .. }),
        "the produced node is the template's expression"
    );
    let record = hir
        .expansions()
        .first()
        .expect("the declarative expansion is recorded");
    assert_eq!(
        productions[0].call, record.call_span,
        "the record is keyed by the span of the call"
    );
}

#[test]
fn a_type_call_records_the_type_it_produced() {
    let source = "macro number -> ty { () => u64 }\n\
                  func main() -> i32 { let value: number!() = 1; 0 }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let productions = main.macro_productions();
    assert_eq!(productions.len(), 1);
    let Produced::Ty(produced) = productions[0].produced else {
        panic!("a type call produces a type");
    };
    assert!(
        matches!(
            hir.ty_ctxt().kind(produced),
            seal_ty::TyKind::Uint(seal_ty::UintTy::U64)
        ),
        "the produced type is the one the template spells"
    );
}

#[test]
fn a_pattern_call_records_the_pattern_it_produced() {
    let source = "macro any -> pat { () => _ }\n\
                  func main() -> i32 { match 1 { any!() => 0 } }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let productions = main.macro_productions();
    assert_eq!(productions.len(), 1);
    let Produced::Pattern(produced) = productions[0].produced else {
        panic!("a pattern call produces a pattern");
    };
    assert!(
        matches!(main.pattern(produced).kind, PatternKind::Wildcard),
        "the produced pattern is the one the template spells"
    );
}

#[test]
fn a_statement_call_records_the_run_it_produced() {
    let source = "macro declare -> stmt { () => { let first = 1; let second = 2; } }\n\
                  func main() -> i32 { declare!(); 0 }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let productions = main.macro_productions();
    assert_eq!(productions.len(), 1);
    let Produced::Statements { first, count } = productions[0].produced else {
        panic!("a statement call produces a statement run");
    };
    assert_eq!(count, 2, "the record counts the statements the call wrote");
    assert!(
        matches!(main.stmt(first).kind, StmtKind::Let { .. }),
        "the record names the first statement of the run"
    );
}

#[test]
fn a_call_that_never_expanded_records_nothing() {
    // The argument list does not match the only rule, so no fragment exists and
    // there is no node for the call to name. The diagnostic is the whole report.
    let fixture = Fixture::new(
        "macro doubled -> expr { ($value:expr) => $value }\n\
         func main() -> i32 { doubled!() }",
    );
    let hir = fixture.lower();
    let codes = fixture.codes();
    assert_eq!(
        codes.len(),
        1,
        "one diagnostic for one wrong call: {codes:?}"
    );

    let (_, main) = function(&fixture, &hir, "main");
    assert!(
        main.macro_productions().is_empty(),
        "a failed expansion produces no node to record"
    );
    assert!(matches!(main.expr(tail(main)).kind, ExprKind::Error));
}

#[test]
fn a_nested_call_records_its_own_production() {
    // The inner call is written by the outer template, so its produced node is
    // the one the outer expansion lowered there.
    let source = "macro inner -> expr { () => 2 }\n\
                  macro outer -> expr { () => inner!() + 1 }\n\
                  func main() -> i32 { outer!() }";
    let (fixture, hir) = lower_clean(source);

    let (_, main) = function(&fixture, &hir, "main");
    let productions = main.macro_productions();
    assert_eq!(productions.len(), 2, "both calls are linked");
    assert!(
        productions
            .iter()
            .any(|production| matches!(production.produced, Produced::Expr(_))),
        "each record names an expression"
    );
    assert_eq!(
        hir.expansions().len(),
        productions.len(),
        "every expansion record has a production"
    );
}
