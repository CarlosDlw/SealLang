//! Lowering of the `size_of_val(value)` and `align_of_val(value)` queries.

use crate::{ExprKind, Res};

use super::support::{Fixture, function, lower_clean, tail};

#[test]
fn value_layout_queries_lower_to_their_dedicated_nodes() {
    let (fixture, hir) = lower_clean(
        "func size<T: ?Sized>(value: *T) -> usize { size_of_val(value) }\n\
         func align<T: ?Sized>(value: *T) -> usize { align_of_val(value) }",
    );

    let (_, size_body) = function(&fixture, &hir, "size");
    let ExprKind::SizeOfVal { operand } = size_body.expr(tail(size_body)).kind else {
        panic!("expected a size_of_val query");
    };
    assert!(matches!(
        size_body.expr(operand).kind,
        ExprKind::Path {
            res: Res::Local(_),
            ..
        }
    ));

    let (_, align_body) = function(&fixture, &hir, "align");
    let ExprKind::AlignOfVal { operand } = align_body.expr(tail(align_body)).kind else {
        panic!("expected an align_of_val query");
    };
    assert!(matches!(
        align_body.expr(operand).kind,
        ExprKind::Path {
            res: Res::Local(_),
            ..
        }
    ));
}

#[test]
fn value_layout_queries_take_one_value_argument_and_no_type_arguments() {
    let fixture = Fixture::new("func main() { let _ = size_of_val::<i32>(&1i32); }");
    let _ = fixture.lower();
    fixture.expect("E2053", "is not generic");

    let fixture = Fixture::new("func main() { let _ = align_of_val(); }");
    let _ = fixture.lower();
    fixture.expect("E3008", "takes exactly one argument");
}
