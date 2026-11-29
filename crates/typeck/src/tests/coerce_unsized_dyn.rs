//! Owning-wrapper unsizing to a trait-object terminal.

use seal_hir::{Body, ExprKind, HirExprId, StmtKind};

use super::support::{check_clean, check_errors, function, tail};
use crate::results::Coercion;

const WRAPPERS: &str = "\
trait Shape {
  func area(self: *Self) -> i32;
}

struct Circle {
  radius: i32,
}

impl Shape for Circle {
  func area(self: *Circle) -> i32 { (*self).radius }
}

struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}
";

fn assert_owning_coercion(body: &Body, results: &crate::TypeckResults, expr: HirExprId) {
    assert!(
        matches!(
            results.coercion(body, expr),
            Some(Coercion::CoerceUnsized { .. })
        ),
        "expected an owning unsizing coercion on {expr:?}"
    );
}

fn let_init(body: &seal_hir::Body, index: usize) -> HirExprId {
    let statement = body.block(body.root).statements[index];
    match &body.stmt(statement).kind {
        StmtKind::Let {
            init: Some(init), ..
        } => *init,
        other => panic!("expected a let with an initializer, got {other:?}"),
    }
}

fn call_arg(body: &seal_hir::Body, argument: usize) -> HirExprId {
    match &body.expr(tail(body)).kind {
        ExprKind::Call { args, .. } => args[argument],
        other => panic!("expected a call, got {other:?}"),
    }
}

fn field_value(body: &seal_hir::Body, field: usize) -> HirExprId {
    match &body.expr(tail(body)).kind {
        ExprKind::Struct { fields, .. } => fields[field].1,
        other => panic!("expected a struct literal, got {other:?}"),
    }
}

#[test]
fn a_trait_object_terminal_unsizes_at_every_expected_type_boundary() {
    let source = format!(
        "{WRAPPERS}\
         func make(pointer: *raw mut Circle) -> Owner<Circle> {{\
           Owner {{ pointer: Ptr {{ raw: pointer }}, state: 7 }}\
         }}\
         func take(value: Owner<dyn Shape>) -> i32 {{\
           unsafe {{ raw_view(value.pointer.raw).area() }}\
         }}\
         func by_let(pointer: *raw mut Circle) -> Owner<dyn Shape> {{\
           let sized = make(pointer);\
           let converted: Owner<dyn Shape> = sized;\
           converted\
         }}\
         func by_argument(pointer: *raw mut Circle) -> i32 {{ take(make(pointer)) }}\
         func by_return(pointer: *raw mut Circle) -> Owner<dyn Shape> {{ make(pointer) }}\
         struct Holder {{ shape: Owner<dyn Shape> }}\
         func by_field(pointer: *raw mut Circle) -> Holder {{\
           Holder {{ shape: make(pointer) }}\
         }}\
         func by_tuple(pointer: *raw mut Circle) -> (Owner<dyn Shape>,) {{\
           (make(pointer),)\
         }}\
         func by_array(pointer: *raw mut Circle) -> [Owner<dyn Shape>; 1] {{\
           [make(pointer)]\
         }}\
         func by_block(pointer: *raw mut Circle) -> Owner<dyn Shape> {{ {{ make(pointer) }} }}\
         func by_if(flag: bool, first: *raw mut Circle, second: *raw mut Circle) -> Owner<dyn Shape> {{\
           if flag {{ make(first) }} else {{ make(second) }}\
         }}\
         func by_match(flag: bool, first: *raw mut Circle, second: *raw mut Circle) -> Owner<dyn Shape> {{\
           match flag {{ true => make(first), false => make(second) }}\
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);

    let (_, by_argument_body) = function(&fixture, &hir, "by_argument");
    assert_owning_coercion(by_argument_body, &results, call_arg(by_argument_body, 0));

    let (_, by_return_body) = function(&fixture, &hir, "by_return");
    assert_owning_coercion(by_return_body, &results, tail(by_return_body));

    let (_, by_let_body) = function(&fixture, &hir, "by_let");
    assert_owning_coercion(by_let_body, &results, let_init(by_let_body, 1));

    let (_, by_field_body) = function(&fixture, &hir, "by_field");
    assert_owning_coercion(by_field_body, &results, field_value(by_field_body, 0));
}

#[test]
fn a_missing_trait_implementation_is_e3046() {
    let source = format!(
        "{WRAPPERS}\
         struct Plain {{ radius: i32 }}\
         func convert(pointer: *raw mut Plain) -> Owner<dyn Shape> {{\
           let sized = Owner {{ pointer: Ptr {{ raw: pointer }}, state: 7 }};\
           sized\
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3046", "does not implement");
    fixture.expect_help("E3046", "implement the trait");
}

#[test]
fn an_associated_type_binding_disagreement_is_e3131() {
    let source = format!(
        "{WRAPPERS}\
         trait Container {{\
           type Item;\
           func first(self: *Self) -> Self::Item;\
         }}\
         struct Bytes {{ value: u8 }}\
         impl Container for Bytes {{\
           type Item = u8;\
           func first(self: *Bytes) -> u8 {{ (*self).value }}\
         }}\
         func convert(pointer: *raw mut Bytes) -> Owner<dyn Container<Item = i32>> {{\
           let sized = Owner {{ pointer: Ptr {{ raw: pointer }}, state: 7 }};\
           sized\
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect(
        "E3131",
        "is `u8` for `Bytes`, but the trait object requires `i32`",
    );
    fixture.expect_help("E3131", "bind the type the implementation chooses");
}
