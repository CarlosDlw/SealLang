//! Const generic parameters, arguments, defaults, and array lengths.

use seal_hir::ExprKind;

use super::support::{
    check_clean, check_errors, check_errors_with_width, check_with_width, expr_ty, function,
    let_binding, local_ty, statements, tail, ty_text_with,
};

#[test]
fn type_level_pointer_literals_follow_the_target_pointer_width() {
    let unsigned = "func count<const N: usize>() -> usize { N } \
         func main() { let _x = count::<5000000000>(); }";
    let (wide, _, _) = check_with_width(unsigned, 64);
    wide.assert_clean();
    let (narrow, _, _) = check_errors_with_width(unsigned, 32);
    narrow.expect(
        "E3155",
        "the const value `5000000000` does not fit in `usize`",
    );

    let boundary = "func count<const N: usize>() -> usize { N } \
         func main() { let _x = count::<4294967295>(); }";
    let (wide, _, _) = check_with_width(boundary, 64);
    wide.assert_clean();
    let (narrow, _, _) = check_with_width(boundary, 32);
    narrow.assert_clean();

    let over_boundary = "func count<const N: usize>() -> usize { N } \
         func main() { let _x = count::<4294967296>(); }";
    let (wide, _, _) = check_with_width(over_boundary, 64);
    wide.assert_clean();
    let (narrow, _, _) = check_errors_with_width(over_boundary, 32);
    narrow.expect(
        "E3155",
        "the const value `4294967296` does not fit in `usize`",
    );

    let signed = "func count<const N: isize>() -> isize { N } \
         func main() { let _x = count::<-3000000000>(); }";
    let (wide, _, _) = check_with_width(signed, 64);
    wide.assert_clean();
    let (narrow, _, _) = check_errors_with_width(signed, 32);
    narrow.expect(
        "E3155",
        "the const value `-3000000000` does not fit in `isize`",
    );

    let max = "func count<const N: isize>() -> isize { N } \
         func main() { let _x = count::<2147483647>(); }";
    let (narrow, _, _) = check_with_width(max, 32);
    narrow.assert_clean();

    let too_large = "func count<const N: isize>() -> isize { N } \
         func main() { let _x = count::<2147483648>(); }";
    let (wide, _, _) = check_with_width(too_large, 64);
    wide.assert_clean();
    let (narrow, _, _) = check_errors_with_width(too_large, 32);
    narrow.expect(
        "E3155",
        "the const value `2147483648` does not fit in `isize`",
    );

    let defaulted = "struct S<const N: usize = 5000000000> { marker: u8 } \
         func main() { let _x: S = S { marker: 0 }; }";
    let (wide, _, _) = check_with_width(defaulted, 64);
    wide.assert_clean();
    let (narrow, _, _) = check_errors_with_width(defaulted, 32);
    narrow.expect(
        "E3155",
        "the const value `5000000000` does not fit in `usize`",
    );
}

#[test]
fn a_negative_const_literal_suffix_must_match_the_parameter_type() {
    let (fixture, _, _) = check_errors(
        "func count<const N: i32>() -> i32 { N } \
         func main() { let _x = count::<-1i64>(); }",
    );
    fixture.expect("E3155", "the const argument has type `i64`, expected `i32`");

    let (fixture, _, _) = check_errors(
        "func count<const N: i32>() -> i32 { N } \
         func main() { let _x = count::<-2147483648i32>(); }",
    );
    fixture.assert_clean();
}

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

#[test]
fn type_level_expressions_check_against_the_expected_scalar() {
    let (fixture, _, _) =
        check_errors("func bad<const N: usize>() { let _value: [u8; { 1u32 }]; }");
    fixture.expect("E3155", "the const expression has type `u32`");

    let (fixture, _, _) = check_errors(
        "func bad<const N: usize>(value: [u8; { N + 1 }]) -> [u8; { 1 + N }] { value }",
    );
    fixture.expect("E3001", "mismatched types");
    fixture.expect_label(
        "E3001",
        "expected `[u8; {(1 + N)}]`, found `[u8; {(N + 1)}]`",
    );
    fixture.expect_help("E3001", "not structurally equal");

    let (fixture, _, _) = check_errors("func fill<const N: usize>() -> [u8; N] { [7; { N + 1 }] }");
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn symbolic_const_expressions_stay_structural_and_accepted() {
    let (fixture, hir, _results) = check_clean(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         func fill<const N: usize>() -> [u8; { N * 2 }] { [7; { N * 2 }] } \
         func first<const N: usize>(buffer: Buffer<{ N + 1 }>) -> u8 { buffer.data[0] } \
         func main() { let buffer: Buffer<2> = Buffer { data: [1, 2] }; } \
         trait Marker {} \
         impl<const N: usize> Marker for Buffer<N> {}",
    );
    let _ = fixture;
    let texts: Vec<String> = hir
        .definitions()
        .iter_enumerated()
        .filter(|(_, data)| data.kind == seal_def::DefKind::ConstExpr)
        .filter_map(|(def, _)| hir.ty_ctxt().const_expr_text(def))
        .collect();
    assert!(
        texts.iter().any(|text| text.contains("N")),
        "diagnostic text should name the const parameter: {texts:?}"
    );
}

#[test]
fn layout_queries_and_impl_headers_reject_dependent_const_expressions() {
    let (fixture, _, _) =
        check_errors("func size<const N: usize>() -> usize { size_of::<[u8; { N + 1 }]>() }");
    fixture.expect("E3159", "needs a concrete type");
    fixture.expect_help("E3159", "instantiate the const parameter");

    let (fixture, _, _) = check_errors(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         trait Marker {} \
         impl<const N: usize> Marker for Buffer<{ N + 1 }> {}",
    );
    fixture.expect(
        "E3160",
        "a const expression is not allowed in an implementation header",
    );
    fixture.expect_help("E3160", "bare const parameter");

    let (fixture, _, _) = check_errors(
        "struct Buffer<const N: usize> { marker: u8 } \
         trait Marker {} \
         impl Marker for Buffer<{ 1 + 1 }> {}",
    );
    fixture.assert_clean();
}

#[test]
fn a_const_inference_hole_needs_a_concrete_annotation_or_argument() {
    let (fixture, _, _) = check_errors(
        "struct Buffer<const N: usize> { marker: u8 } \
         func main() { let value: Buffer<_> = Buffer { marker: 0 }; }",
    );
    fixture.expect("E3038", "cannot infer const parameter `N`");

    let (fixture, _, _) = check_clean(
        "func main() { \
           let a: [u8; _] = [1, 2, 3]; \
           let b: [u8; _] = [4; 2]; \
         }",
    );
    let _ = fixture;
}

#[test]
fn method_calls_resolve_symbolic_and_inferred_const_arguments() {
    let (fixture, hir, results) = check_clean(
        "struct M {} \
         impl M { \
           func value<const N: usize>(self: *Self) -> usize { N } \
           func make<const N: usize>(self: *Self) -> [u8; N] { [9; N] } \
           func add<const N: usize, const K: usize>(self: *Self) -> usize { N + K } \
           func typed<T, const N: usize>(self: *Self) -> usize { N } \
         } \
         func outer<const N: usize>(m: *M) -> usize { \
           m.value::<N>() + m.add::<N, { N + 1 }>() \
         } \
         func main() -> i32 { \
           let m = M {}; \
           let a: [u8; 3] = m.make::<_>(); \
           let total = m.value::<4>() + a[2] as usize + outer::<2>(&m) \
             + m.typed::<u8, 5>() + m.value::<{ 1 + 3 }>(); \
           total as i32 \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let list = statements(body);
    let array = local_ty(&results, let_binding(body, list[1]));
    let total = local_ty(&results, let_binding(body, list[2]));
    assert_eq!(ty_text_with(&fixture, &hir, array), "[u8; 3]");
    assert!(
        hir.ty_ctxt()
            .same_type(total, hir.ty_ctxt().uint_ty(seal_ty::UintTy::Usize))
    );
}

#[test]
fn method_const_argument_kind_and_holes_are_diagnosed() {
    let (fixture, _, _) = check_errors(
        "struct M {} \
         impl M { func typed<T>(self: *Self) -> usize { 1 } } \
         func main() { let m = M {}; let _value = m.typed::<2>(); }",
    );
    fixture.expect(
        "E3157",
        "a const argument was supplied where a type argument is required",
    );
    assert_eq!(fixture.codes(), ["E3157"]);

    let (fixture, _, _) = check_errors(
        "struct M {} \
         impl M { func value<const N: usize>(self: *Self) -> usize { N } } \
         func main() { let m = M {}; let _value = m.value::<u8>(); }",
    );
    fixture.expect(
        "E3157",
        "a type was supplied where a const argument is required",
    );
    assert_eq!(fixture.codes(), ["E3157"]);

    let (fixture, _, _) = check_errors(
        "struct M {} \
         impl M { func value<const N: usize>(self: *Self) -> usize { N } } \
         func main() { let m = M {}; let _value = m.value::<_>(); }",
    );
    fixture.expect("E3038", "cannot infer const parameter `N`");
    assert_eq!(fixture.codes(), ["E3038"]);
}

#[test]
fn trait_const_arguments_select_qualified_methods_and_associated_constants() {
    let (fixture, hir, results) = check_clean(
        "trait Bits<const N: usize> { \
           const WIDTH: usize; \
           func value(self: *Self) -> usize; \
         } \
         struct Word {} \
         impl Bits<2> for Word { \
           const WIDTH: usize = 10; \
           func value(self: *Self) -> usize { <Word as Bits<2>>::WIDTH } \
         } \
         impl Bits<4> for Word { \
           const WIDTH: usize = 20; \
           func value(self: *Self) -> usize { <Word as Bits<4>>::WIDTH } \
         } \
         struct Pair<const N: usize> { marker: u8 } \
         impl<const N: usize> Bits<N> for Pair<N> { \
           const WIDTH: usize = N * 3; \
           func value(self: *Self) -> usize { <Pair<N> as Bits<N>>::WIDTH } \
         } \
         trait Factory { func make<const N: usize>() -> usize; } \
         struct Maker {} \
         impl Factory for Maker { \
           func make<const N: usize>() -> usize { N + 1 } \
         } \
         trait Val<const N: usize> { \
           func value(self: *Self) -> usize { N } \
         } \
         struct Impl {} \
         impl<const K: usize> Val<K> for Impl {} \
         trait Base<const N: usize> { \
           func base(self: *Self) -> usize; \
         } \
         trait Sub<const N: usize>: Base<N> { \
           func sub(self: *Self) -> usize; \
         } \
         impl<const N: usize> Base<N> for Maker { \
           func base(self: *Self) -> usize { N } \
         } \
         impl<const N: usize> Sub<N> for Maker { \
           func sub(self: *Self) -> usize { N + 10 } \
         } \
         func read<T: Sub<4>>(value: *T) -> usize { \
           value.base() + value.sub() \
         } \
         func main() -> i32 { \
           let word = Word {}; \
           let pair: Pair<4> = Pair { marker: 0 }; \
           let maker = Maker {}; \
           let impl_value = Impl {}; \
           let object: *dyn Val<3> = &impl_value; \
           let x = <Word as Bits<2>>::WIDTH + <Word as Bits<4>>::WIDTH \
             + <Pair<4> as Bits<4>>::WIDTH \
             + <Word as Bits<2>>::value(&word) \
             + <Pair<4> as Bits<4>>::value(&pair) \
             + <Maker as Factory>::make::<4>() + Maker::make::<5>() \
             + object.value() + read::<Maker>(&maker); \
           x as i32 \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let list = statements(body);
    let pair = local_ty(&results, let_binding(body, list[1]));
    let object = local_ty(&results, let_binding(body, list[4]));
    let x = local_ty(&results, let_binding(body, list[5]));
    assert_eq!(ty_text_with(&fixture, &hir, pair), "Pair<4>");
    assert_eq!(ty_text_with(&fixture, &hir, object), "*dyn Val<3>");
    assert!(
        hir.ty_ctxt()
            .same_type(x, hir.ty_ctxt().uint_ty(seal_ty::UintTy::Usize))
    );
}

#[test]
fn const_defaults_fill_struct_alias_and_trait_arguments() {
    let (fixture, hir, results) = check_clean(
        "struct Wrapper<T = u8, const N: usize = 2> { \
           data: [T; N], \
         } \
         type Fixed<T = u16, const N: usize = 3> = [T; N]; \
         trait Takes<const N: usize = 2> { \
           const MARK: usize; \
           func value(self: *Self) -> usize; \
         } \
         struct Impl {} \
         impl Takes for Impl { \
           const MARK: usize = 5; \
           func value(self: *Self) -> usize { <Impl as Takes>::MARK } \
         } \
         func main() -> i32 { \
           let wrap: Wrapper = Wrapper { data: [1, 2] }; \
           let typed: Wrapper<u16, 3> = Wrapper { data: [1, 2, 3] }; \
           let fixed: Fixed = [4, 5, 6]; \
           wrap.data[1] as i32 + typed.data[2] as i32 + fixed[2] as i32 \
             + <Impl as Takes>::MARK as i32 + Impl {}.value() as i32 \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let list = statements(body);
    let wrap = local_ty(&results, let_binding(body, list[0]));
    let typed = local_ty(&results, let_binding(body, list[1]));
    let fixed = local_ty(&results, let_binding(body, list[2]));
    assert_eq!(ty_text_with(&fixture, &hir, wrap), "Wrapper<u8, 2>");
    assert_eq!(ty_text_with(&fixture, &hir, typed), "Wrapper<u16, 3>");
    assert_eq!(ty_text_with(&fixture, &hir, fixed), "[u16; 3]");
}

#[test]
fn implementation_const_parameters_must_be_determined_by_the_header() {
    let (fixture, _, _) = check_errors(
        "trait Marker { func value(self: *Self) -> usize; } \
         struct S {} \
         impl<const K: usize> Marker for S { \
           func value(self: *Self) -> usize { K } \
         } \
         func main() {}",
    );
    fixture.expect(
        "E3159",
        "the const parameter `K` is not determined by the header of this implementation",
    );
    fixture.expect_help("E3159", "use `K` in the self type or trait arguments");

    let (fixture, _, _) = check_errors(
        "trait Has<const N: usize> { func value(self: *Self) -> usize; } \
         struct S {} \
         impl Has<2> for S { func value(self: *Self) -> usize { 1 } } \
         impl Has<2> for S { func value(self: *Self) -> usize { 2 } } \
         func main() {}",
    );
    fixture.expect("E2021", "the trait `Has` is already implemented for `S`");

    let (fixture, _, _) = check_errors(
        "trait Has<const N: usize> { func value(self: *Self) -> usize; } \
         struct S<const K: usize> { marker: u8 } \
         impl<const K: usize> Has<K> for S<K> { \
           func value(self: *Self) -> usize { K } \
         } \
         impl Has<2> for S<2> { func value(self: *Self) -> usize { 9 } } \
         func main() {}",
    );
    fixture.expect("E2058", "overlaps with an earlier implementation");

    let (fixture, _, _) = check_clean(
        "trait Has<const N: usize> { func value(self: *Self) -> usize; } \
         trait Marker { func mark(self: *Self) -> usize; } \
         struct S {} \
         struct Other {} \
         struct G<const K: usize> { marker: u8 } \
         impl<const K: usize> Has<K> for S { \
           func value(self: *Self) -> usize { K } \
         } \
         impl Has<2> for Other { func value(self: *Self) -> usize { 2 } } \
         impl<const K: usize> Marker for G<K> { \
           func mark(self: *Self) -> usize { K } \
         } \
         func main() {}",
    );
    let _ = fixture;
}

#[test]
fn trait_const_arguments_enforce_supertraits_and_object_safety() {
    let (fixture, _, _) = check_errors(
        "trait Base<const N: usize> { func base(self: *Self) -> usize; } \
         trait Sub: Base<3> { func sub(self: *Self) -> usize; } \
         struct S {} \
         impl Base<2> for S { func base(self: *Self) -> usize { 2 } } \
         impl Sub for S { func sub(self: *Self) -> usize { 1 } } \
         func main() {}",
    );
    fixture.expect(
        "E3153",
        "the implementation of `Sub` for `S` requires `Base<3>`",
    );

    let (fixture, _, _) = check_errors(
        "trait Maker { \
           func make<const N: usize>(self: *Self) -> usize; \
         } \
         struct S {} \
         impl Maker for S { \
           func make<const N: usize>(self: *Self) -> usize { N } \
         } \
         func use_it(v: *dyn Maker) -> usize { v.make::<3>() } \
         func main() {}",
    );
    fixture.expect("E2065", "cannot be used as a trait object");
}

#[test]
fn block_scope_constants_size_local_arrays() {
    let (fixture, _, _) = check_clean(
        "func main() -> i32 { \
           const SIZE: usize = 30; \
           let content: [i32; SIZE] = [0; SIZE]; \
           content[29] + content[0] \
         }",
    );
    let _ = fixture;
}

#[test]
fn symbolic_arrays_support_copy_unsize_and_repeat() {
    let (fixture, _, _) = check_clean(
        "func copy_identity<const N: usize>(a: [u8; N]) -> [u8; N] { \
           let b = a; \
           let c = a; \
           let _ = b[0] as i32 + c[0] as i32; \
           b \
         } \
         func first<const N: usize>(a: *[u8; N]) -> u8 { \
           let s: *[u8] = &*a; \
           s[0] \
         } \
         func fill<const N: usize>(value: u8) -> [u8; N] { \
           [value; N] \
         } \
         func main() -> i32 { \
           let a = fill::<4>(9); \
           let b = copy_identity(a); \
           let c = fill::<2>(5); \
           first(&b) as i32 + b[3] as i32 + c[1] as i32 \
         }",
    );
    let _ = fixture;
}
