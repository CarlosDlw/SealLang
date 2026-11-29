//! Owning-wrapper unsizing at expected-type boundaries.

use seal_hir::{Body, ExprKind, HirExprId, StmtKind};

use super::support::{check_clean, check_errors, function, tail};
use crate::results::Coercion;

const WRAPPERS: &str = "\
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
fn a_sized_wrapper_unsizes_at_let_argument_return_and_field() {
    let source = format!(
        "{WRAPPERS}\
         func make(value: *mut [i32; 3]) -> Owner<[i32; 3]> {{\n\
           Owner {{ pointer: Ptr {{ raw: value as *raw mut [i32; 3] }}, state: 7 }}\n\
         }}\n\
         func read(value: Owner<[i32]>) -> i32 {{\n\
           unsafe {{ (*value.pointer.raw)[0] + value.state }}\n\
         }}\n\
         func by_let(value: *mut [i32; 3]) -> Owner<[i32]> {{\n\
           let sized = make(value);\n\
           let converted: Owner<[i32]> = sized;\n\
           converted\n\
         }}\n\
         func by_argument(value: *mut [i32; 3]) -> i32 {{\n\
           read(make(value))\n\
         }}\n\
         func by_return(value: *mut [i32; 3]) -> Owner<[i32]> {{\n\
           make(value)\n\
         }}\n\
         struct Holder {{ view: Owner<[i32]> }}\n\
         func by_field(value: *mut [i32; 3]) -> Holder {{\n\
           Holder {{ view: make(value) }}\n\
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);

    for name in ["by_let", "by_argument", "by_return"] {
        let (_, body) = function(&fixture, &hir, name);
        let expression = match name {
            "by_let" => let_init(body, 1),
            "by_argument" => call_arg(body, 0),
            _ => tail(body),
        };
        assert_owning_coercion(body, &results, expression);
    }

    let (_, body) = function(&fixture, &hir, "by_field");
    assert_owning_coercion(body, &results, field_value(body, 0));
}

#[test]
fn a_generic_expected_parameter_does_not_require_an_owning_marker() {
    let source = "\
        struct Boxed<T> {\n  value: T,\n}\n\
        func unwrap<T>(value: Boxed<T>) -> T { value.value }\n\
        func main() -> u32 { unwrap(Boxed { value: 42u32 }) }";
    check_clean(source);
}

#[test]
fn a_missing_implementation_falls_back_to_a_type_mismatch() {
    let source = format!(
        "{WRAPPERS}\
         struct Plain<T: ?Sized> {{\n  pointer: Ptr<T>,\n}}\n\
         func convert(value: *mut [i32; 3]) -> Plain<[i32]> {{\n\
           let sized = Plain {{ pointer: Ptr {{ raw: value as *raw mut [i32; 3] }} }};\n\
           sized\n\
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3001", "mismatched types");
    fixture.expect_help("E3001", "implement `CoerceUnsized`");
}

#[test]
fn an_invalid_structural_terminal_is_rejected() {
    let source = format!(
        "{WRAPPERS}\
         func convert(value: *mut [i32; 3]) -> Ptr<*raw [i32]> {{\n\
           let sized = Ptr {{ raw: value as *raw mut [i32; 3] }};\n\
           sized\n\
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3047", "owning layouts do not agree");
}

#[test]
fn a_constant_initializer_cannot_own_unsize() {
    let source = format!(
        "{WRAPPERS}\
         const BAD: Owner<[i32]> = {{\n\
           let sized = Owner {{ pointer: Ptr {{ raw: 0usize as *raw mut [i32; 3] }}, state: 7 }};\n\
           sized\n\
         }};\n\
         func main() {{}}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3137", "constant context");
    fixture.expect_help("E3137", "construct the wrapper at run time");
}

#[test]
fn a_const_function_cannot_own_unsize() {
    let source = format!(
        "{WRAPPERS}\
         const func bad(value: *mut [i32; 3]) -> Owner<[i32]> {{\n\
           let sized = Owner {{ pointer: Ptr {{ raw: value as *raw mut [i32; 3] }}, state: 7 }};\n\
           sized\n\
         }}\n\
         func main() {{}}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3137", "constant context");
}
