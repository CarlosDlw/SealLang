//! Const generic parameters, arguments, defaults, and array lengths.

use seal_hir::ExprKind;

use super::support::{
    check_clean, check_errors, expr_ty, function, let_binding, local_ty, statements, tail,
    ty_text_with,
};

#[test]
fn concrete_const_arguments_instantiate_distinct_types_and_infer() {
    let (fixture, hir, results) = check_clean(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         struct Defaulted<const N: usize = 3> { data: [u8; N] } \
         impl<const N: usize> Buffer<N> { \
           func new(data: [u8; N]) -> Buffer<N> { Buffer { data: data } } \
           func len(self: *Buffer<N>) -> usize { N } \
         } \
         func count<const N: usize>() -> usize { N } \
         func first_byte<const N: usize>(buffer: Buffer<N>) -> u8 { buffer.data[0] } \
         func main() -> i32 { \
           let two: Buffer<2> = Buffer::<2>::new([3, 4]); \
           let three: Buffer<3> = Buffer { data: [5, 6, 7] }; \
           let defaulted: Defaulted = Defaulted { data: [1, 2, 3] }; \
           let inferred = first_byte(two); \
           let len = three.len(); \
           count::<5>() as i32 + inferred as i32 + len as i32 + defaulted.data[2] as i32 \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let list = statements(body);
    let two = local_ty(&results, let_binding(body, list[0]));
    let three = local_ty(&results, let_binding(body, list[1]));
    let defaulted = local_ty(&results, let_binding(body, list[2]));
    let inferred = local_ty(&results, let_binding(body, list[3]));
    let len = local_ty(&results, let_binding(body, list[4]));

    assert_eq!(ty_text_with(&fixture, &hir, two), "Buffer<2>");
    assert_eq!(ty_text_with(&fixture, &hir, three), "Buffer<3>");
    assert_execution_type(&fixture, &hir, two, three);
    assert_eq!(ty_text_with(&fixture, &hir, defaulted), "Defaulted<3>");
    assert!(
        hir.ty_ctxt()
            .same_type(inferred, hir.ty_ctxt().uint_ty(seal_ty::UintTy::U8))
    );
    assert!(
        hir.ty_ctxt()
            .same_type(len, hir.ty_ctxt().uint_ty(seal_ty::UintTy::Usize))
    );
    assert!(hir.ty_ctxt().same_type(
        expr_ty(&results, body, tail(body)),
        hir.ty_ctxt().int_ty(seal_ty::IntTy::I32)
    ));
}

fn assert_execution_type(
    fixture: &super::support::Fixture,
    hir: &crate::Hir,
    left: seal_ty::TyId,
    right: seal_ty::TyId,
) {
    assert_ne!(
        ty_text_with(fixture, hir, left),
        ty_text_with(fixture, hir, right)
    );
    assert!(!hir.ty_ctxt().same_type(left, right));
}

#[test]
fn symbolic_array_lengths_mismatch_and_infer_from_arguments() {
    let (fixture, hir, results) = check_clean(
        "func identity<const N: usize>(value: [u8; N]) -> [u8; N] { value } \
         func main() -> u8 { \
           let three: [u8; 3] = [1, 2, 3]; \
           let same = identity(three); \
           same[1] \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let list = statements(body);
    let same = local_ty(&results, let_binding(body, list[1]));
    assert_eq!(ty_text_with(&fixture, &hir, same), "[u8; 3]");

    let (fixture, _, _) = check_errors(
        "func identity<const N: usize>(value: [u8; N]) -> [u8; N] { value } \
         func main() { \
           let three: [u8; 3] = [1, 2, 3]; \
           let two: [u8; 2] = identity(three); \
         }",
    );
    fixture.expect("E3001", "mismatched types");

    let (fixture, _, _) = check_errors(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         func byte<const N: usize>(buffer: Buffer<N>) -> u8 { buffer.data[0] } \
         func main() { \
           let two: Buffer<2> = Buffer { data: [1, 2] }; \
           let three: Buffer<3> = byte(two); \
         }",
    );
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn unresolved_and_mistyped_const_arguments_are_rejected() {
    let (fixture, _, _) = check_errors(
        "func count<const N: usize>() -> usize { N } \
         func main() { let value = count(); }",
    );
    fixture.expect("E3038", "cannot infer const parameter `N`");

    let (fixture, _, _) = check_errors(
        "struct Buffer<const N: usize> {} \
         func main() { let value: Buffer<true> = Buffer {}; }",
    );
    fixture.expect("E3155", "const");

    let (fixture, _, _) = check_errors("func bad<const B: bool>() { let value: [u8; B]; }");
    fixture.expect(
        "E3155",
        "const parameter `B` has type `bool`, expected `usize`",
    );
}

#[test]
fn trait_impls_and_methods_match_const_arguments() {
    let (fixture, hir, results) = check_clean(
        "trait Has<const N: usize> { func tag(self: *Self) -> usize; } \
         struct Pair<const N: usize> { marker: u8 } \
         impl<const N: usize> Has<N> for Pair<N> { \
           func tag(self: *Self) -> usize { N } \
         } \
         func main() -> usize { \
           let pair: Pair<4> = Pair { marker: 0 }; \
           pair.tag() \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert!(hir.ty_ctxt().same_type(
        expr_ty(&results, body, tail(body)),
        hir.ty_ctxt().uint_ty(seal_ty::UintTy::Usize)
    ));
}

#[test]
fn const_generic_function_results_cast_like_concrete_values() {
    let (_fixture, hir, results) = check_clean(
        "func letter_value<const C: char>() -> char { C } \
         func letter_match<const C: char>() -> i32 { if letter_value::<C>() == C { 1 } else { 0 } } \
         func count<const N: usize>() -> usize { N } \
         func count_code<const N: usize>() -> i32 { count::<N>() as i32 } \
         func main() -> i32 { letter_match::<'A'>() + count_code::<4>() }",
    );
    for body in hir.bodies().iter() {
        for (expr, data) in body.exprs().iter_enumerated() {
            if matches!(data.kind, ExprKind::Cast { .. }) {
                assert!(
                    results.cast_kind(body, expr).is_some(),
                    "cast {expr:?} in {:?} has no recorded kind",
                    hir.definitions().name(body.owner)
                );
            }
        }
    }
}
