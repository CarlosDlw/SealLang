//! Failures reported by constant evaluation.

mod support;

use seal_const_eval::EvalLimits;
use seal_mir::{Body, BodyKind, Constant, Operand, Rvalue, StatementKind};
use support::Fixture;

#[test]
fn division_and_remainder_by_zero_are_reported() {
    let divide = Fixture::compile("const VALUE: i32 = 7 / 0;");
    divide.expect_code("E4002");
    let remainder = Fixture::compile("const VALUE: i32 = 7 % 0;");
    remainder.expect_code("E4003");
}

#[test]
fn dividing_the_signed_minimum_by_minus_one_is_reported() {
    let fixture = Fixture::compile("const VALUE: i32 = -2147483648 / -1;");
    fixture.expect_code("E4004");
}

#[test]
fn char_at_rejects_a_continuation_index_in_a_constant() {
    let fixture = Fixture::compile("const VALUE: char = \"é\".char_at(1);");
    fixture.expect_code("E4027");
}

#[test]
fn char_at_rejects_an_out_of_bounds_index_in_a_constant() {
    let fixture = Fixture::compile("const VALUE: char = \"abc\".char_at(3);");
    fixture.expect_code("E4027");
}

#[test]
fn string_views_are_constant_with_their_runtime_checks() {
    let fixture = Fixture::compile(
        "const VIEW: *str = \"hello\".slice(1, 4);\n\
         const BYTES: *[u8] = \"hello\".as_bytes();",
    );
    assert!(fixture.codes().is_empty(), "{:?}", fixture.codes());
    match fixture.value("VIEW") {
        seal_const_eval::ConstValue::Str { value, .. } => {
            assert_eq!(fixture.symbol(*value), "ell");
        }
        other => panic!("expected substring string, found {other:?}"),
    }
    match fixture.value("BYTES") {
        seal_const_eval::ConstValue::Slice {
            length, element, ..
        } => {
            assert_eq!(*length, 5);
            assert!(matches!(
                fixture.hir.ty_ctxt().kind(*element),
                seal_ty::TyKind::Uint(seal_ty::UintTy::U8)
            ));
        }
        other => panic!("expected byte slice, found {other:?}"),
    }

    let bounds = Fixture::compile("const VIEW: *str = \"hello\".slice(0, 9);");
    bounds.expect_code("E4027");
    let boundary = Fixture::compile("const VIEW: *str = \"é\".slice(1, 2);");
    boundary.expect_code("E4027");
}

#[test]
fn a_pointer_address_is_not_computable_in_a_constant() {
    let fixture = Fixture::compile(
        "static LIMIT: i32 = 7; \
         const POINTER: *raw i32 = &LIMIT as *raw i32; \
         const ADDRESS: usize = POINTER as usize;",
    );
    fixture.expect_code("E4030");
}

#[test]
fn a_constant_cannot_write_through_a_raw_pointer() {
    let fixture = Fixture::compile(
        "const POINTER: *raw mut i32 = 0usize as *raw mut i32; \
         const VALUE: i32 = unsafe { POINTER.write(1); 0 };",
    );
    fixture.expect_code("E4031");
}

#[test]
fn an_external_call_is_not_constant() {
    let fixture = Fixture::compile(
        "extern \"c\" { func abs(value: i32) -> i32; } \
         const VALUE: i32 = unsafe { abs(-1) };",
    );
    fixture.expect_code("E4033");
}

#[test]
fn a_function_value_is_not_constant() {
    let fixture = Fixture::compile(
        "func double(value: i32) -> i32 { value * 2 } \
         const F: func(i32) -> i32 = double;",
    );
    fixture.expect_code("E4033");
}

#[test]
fn a_closure_value_is_not_constant() {
    let fixture = Fixture::compile("const F: func() -> i32 = || 1;");
    fixture.expect_code("E4033");
}

#[test]
fn a_call_through_a_function_pointer_is_not_constant() {
    let fixture = Fixture::compile(
        "func double(value: i32) -> i32 { value * 2 } \
         const VALUE: i32 = { \
             let f: func(i32) -> i32 = double; \
             f(21) \
         };",
    );
    fixture.expect_code("E4033");
}

#[test]
fn a_closure_call_is_not_constant() {
    let fixture =
        Fixture::compile("const VALUE: i32 = { let base = 40; let add = || base + 2; add() };");
    fixture.expect_code("E4033");
}

#[test]
fn an_external_static_is_not_constant() {
    let fixture = Fixture::compile(
        "extern \"c\" { static errno: i32; } \
         const VALUE: i32 = unsafe { errno };",
    );
    fixture.expect_code("E4034");
}

#[test]
fn an_owned_view_is_not_constant() {
    let fixture = Fixture::compile(
        "static DATA: [i32; 1] = [7];\n\
         const VIEW: *i32 = unsafe { owned_view(DATA, &DATA[0] as *raw i32) };",
    );
    fixture.expect_code("E4035");
}

#[test]
fn a_raw_view_is_not_constant() {
    let fixture = Fixture::compile(
        "static DATA: [i32; 1] = [7];\n\
         const VIEW: *i32 = unsafe { raw_view(&DATA[0] as *raw i32) };",
    );
    fixture.expect_code("E4036");
}

#[test]
fn with_len_and_as_str_are_not_constant() {
    let fixture = Fixture::compile(
        r#"const P: *raw u8 = c"abc";
           const S: *raw [u8] = unsafe { P.with_len(3) };"#,
    );
    fixture.expect_code("E4032");

    let fixture = Fixture::compile(
        r#"const P: *raw [u8] = &[97u8, 98, 99][..] as *raw [u8];
           const S: *raw str = unsafe { P.as_str() };"#,
    );
    fixture.expect_code("E4032");
}

#[test]
fn a_constant_cannot_read_through_an_integer_pointer() {
    let fixture = Fixture::compile(
        "const POINTER: *raw i32 = 0usize as *raw i32; \
         const VALUE: i32 = unsafe { POINTER.read() };",
    );
    fixture.expect_code("E4032");
}

#[test]
fn dereferencing_a_null_raw_pointer_is_reported() {
    let fixture = Fixture::compile(
        "const POINTER: *raw i32 = 0usize as *raw i32; \
         const VALUE: i32 = unsafe { *POINTER };",
    );
    fixture.expect_code("E4032");
}

#[test]
fn dereferencing_a_misaligned_raw_pointer_is_reported() {
    let fixture = Fixture::compile(
        "static BYTES: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7]; \
         const POINTER: *raw i32 = &BYTES[1] as *raw u8 as *raw i32; \
         const VALUE: i32 = unsafe { *POINTER };",
    );
    fixture.expect_code("E4032");
}

#[test]
fn dereferencing_a_pointer_outside_its_allocation_is_reported() {
    let fixture = Fixture::compile(
        "static VALUES: [i32; 2] = [1, 2]; \
         const POINTER: *raw i32 = &VALUES[1] as *raw i32; \
         const PAST_END: *raw i32 = unsafe { POINTER.add(1) }; \
         const VALUE: i32 = unsafe { *PAST_END };",
    );
    fixture.expect_code("E4032");
}

#[test]
fn in_bounds_pointer_arithmetic_stops_at_the_allocation() {
    let fixture = Fixture::compile(
        "static VALUES: [i32; 3] = [1, 2, 3]; \
         const POINTER: *raw i32 = &VALUES[2] as *raw i32; \
         const PAST_END: *raw i32 = unsafe { POINTER.add(1) }; \
         const BEYOND: *raw i32 = unsafe { POINTER.add(2) }; \
         const VALUE: i32 = unsafe { PAST_END.read() };",
    );
    fixture.expect_code("E4032");
}

#[test]
fn a_constant_cannot_inspect_a_raw_pointer_address() {
    let fixture = Fixture::compile(
        "static VALUE: i32 = 7; \
         const POINTER: *raw i32 = &VALUE as *raw i32; \
         const ADDRESS: usize = POINTER.addr();",
    );
    fixture.expect_code("E4030");
}

#[test]
fn a_value_cycle_is_reported_with_both_items() {
    let fixture = Fixture::compile("const A: i32 = B; const B: i32 = A;");
    fixture.expect_code("E4007");
    let messages: Vec<String> = fixture
        .diagnostics()
        .into_iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("A") && message.contains("B")),
        "cycle message lists both items: {messages:?}"
    );
}

#[test]
fn the_step_limit_stops_runaway_evaluation() {
    let limits = EvalLimits {
        steps: 1,
        ..EvalLimits::default()
    };
    let fixture = Fixture::compile_with(
        "static VALUES: [i32; 3] = [1, 2, 3]; static FIRST: i32 = VALUES[0];",
        limits,
    );
    fixture.expect_code("E4008");
}

#[test]
fn the_call_depth_limit_is_enforced() {
    let limits = EvalLimits {
        call_depth: 0,
        ..EvalLimits::default()
    };
    let fixture = Fixture::compile_with("const VALUE: i32 = 1;", limits);
    fixture.expect_code("E4009");
}

#[test]
fn the_allocation_limit_is_enforced() {
    let limits = EvalLimits {
        allocations: 1,
        ..EvalLimits::default()
    };
    let fixture = Fixture::compile_with("static FIRST: i32 = 1; static SECOND: i32 = 2;", limits);
    fixture.expect_code("E4010");
}

#[test]
fn the_value_size_limit_is_enforced() {
    let limits = EvalLimits {
        value_bytes: 0,
        ..EvalLimits::default()
    };
    let fixture = Fixture::compile_with("static VALUE: i32 = 1;", limits);
    fixture.expect_code("E4025");
}

#[test]
fn a_reference_to_a_binding_cannot_escape() {
    let fixture = Fixture::compile("const POINTER: *i32 = { let value = 5; &value };");
    fixture.expect_code("E4013");
}

#[test]
fn out_of_bounds_indexing_is_reported() {
    let fixture = Fixture::compile(
        "const INDEX: usize = 5; \
         const VALUE: i32 = { let values = [1, 2, 3]; values[INDEX] };",
    );
    fixture.expect_code("E4027");
    let messages: Vec<String> = fixture
        .diagnostics()
        .into_iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("index out of bounds")),
        "bounds panic names the failure: {messages:?}"
    );
}

#[test]
fn a_reversed_slice_range_is_reported() {
    let fixture = Fixture::compile(
        "static VALUES: [i32; 3] = [1, 2, 3]; const SLICE: *[i32] = &VALUES[2..1];",
    );
    fixture.expect_code("E4027");
    let messages: Vec<String> = fixture
        .diagnostics()
        .into_iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("slice range")),
        "bounds panic names the failure: {messages:?}"
    );
}

#[test]
fn a_custom_dst_pointer_is_not_a_constant() {
    let fixture = Fixture::compile(
        "struct SliceBox<T: ?Sized> { head: i32, tail: T } \
         static DATA: SliceBox<[i32; 3]> = SliceBox { head: 1, tail: [1, 2, 3] }; \
         const VIEW: *raw SliceBox<[i32]> = &DATA as *raw SliceBox<[i32]>;",
    );
    fixture.expect_code("E4027");
    let messages: Vec<String> = fixture
        .diagnostics()
        .into_iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert!(
        messages.iter().any(|message| {
            message.contains("custom dynamically sized values are not supported in constants")
        }),
        "the diagnostic names the custom DST limitation: {messages:?}"
    );
}

#[test]
fn owning_unsizing_is_rejected_in_a_constant_initializer() {
    let fixture = Fixture::compile_edited("const VALUE: i32 = 1;", |_, mir| {
        replace_first_assignment(mir, |body| body.kind == BodyKind::Const);
    });
    fixture.expect_code("E3137");
    assert!(
        fixture
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message().contains("owning unsizing")),
        "the invariant names owning unsizing: {:?}",
        fixture
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.message().to_owned())
            .collect::<Vec<_>>()
    );
}

#[test]
fn owning_unsizing_is_rejected_inside_a_const_function() {
    let fixture = Fixture::compile_edited(
        "const func produce() -> i32 { 1 } \
         const RESULT: i32 = produce();",
        |_, mir| {
            replace_first_assignment(mir, |body| body.kind == BodyKind::Function && body.is_const);
        },
    );
    fixture.expect_code("E3137");
    assert!(
        fixture
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message().contains("owning unsizing")),
        "the invariant names owning unsizing: {:?}",
        fixture
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.message().to_owned())
            .collect::<Vec<_>>()
    );
}

/// Rewrites the first assignment of a selected body into a `CoerceUnsized`
/// rvalue that no source program can reach, so the evaluator's defensive arm is
/// exercised directly.
fn replace_first_assignment(mir: &mut seal_mir::Mir, select: impl Fn(&Body) -> bool) {
    let body = mir
        .bodies_mut()
        .find(|body| select(body))
        .expect("the fixture has the selected body");
    let ty = body.locals[Body::return_local()].ty;
    let statement = body.blocks[body.entry]
        .statements
        .first_mut()
        .expect("the fixture body starts with an assignment");
    let StatementKind::Assign { rvalue, .. } = &mut statement.kind else {
        panic!("the fixture body starts with an assignment");
    };
    *rvalue = Rvalue::CoerceUnsized {
        source: Operand::Constant(Constant::Int { value: 1, ty }),
        source_ty: ty,
        target_ty: ty,
    };
}

#[test]
fn a_panic_terminator_is_reported() {
    let fixture = Fixture::compile(
        "const INDEX: usize = 9; \
         const VALUE: i32 = { let values = [1]; values[INDEX] };",
    );
    fixture.expect_code("E4027");
}
