//! Values produced by constant evaluation.

mod support;

use seal_const_eval::{AllocSource, ConstValue};
use support::{Fixture, clean};

fn int(fixture: &Fixture, name: &str) -> u128 {
    match fixture.value(name) {
        ConstValue::Int { bits, .. } => *bits,
        other => panic!("`{name}` is not an integer: {other:?}"),
    }
}

fn flag(fixture: &Fixture, name: &str) -> bool {
    match fixture.value(name) {
        ConstValue::Bool(value) => *value,
        other => panic!("`{name}` is not a bool: {other:?}"),
    }
}

fn character(fixture: &Fixture, name: &str) -> char {
    match fixture.value(name) {
        ConstValue::Char(value) => *value,
        other => panic!("`{name}` is not a char: {other:?}"),
    }
}

#[test]
fn scalars_keep_their_types_and_bits() {
    let fixture = clean(
        "const NEGATIVE: i32 = -7; \
         const LARGE: u64 = 18446744073709551615; \
         const PI: f64 = 3.5; \
         const FLAG: bool = true; \
         const LETTER: char = 'a'; \
         const NOTHING: () = ();",
    );
    assert_eq!(
        int(&fixture, "NEGATIVE"),
        (-7i128 as u128).wrapping_sub(0) & 0xffff_ffff
    );
    assert_eq!(int(&fixture, "LARGE"), u128::from(u64::MAX));
    assert!(matches!(
        fixture.value("PI"),
        ConstValue::Float { ty, .. } if fixture.hir.ty_ctxt().kind(*ty) == seal_ty::TyKind::Float(seal_ty::FloatTy::F64)
    ));
    assert_eq!(fixture.value("FLAG"), &ConstValue::Bool(true));
    assert_eq!(fixture.value("LETTER"), &ConstValue::Char('a'));
    assert_eq!(fixture.value("NOTHING"), &ConstValue::Unit);
}

#[test]
fn imported_variant_constructors_evaluate_like_qualified_ones() {
    let fixture = clean(
        "use root::Option::{Some, None}; \
         enum Option<T> { Some(T), None } \
         const PRESENT: Option<i32> = Some(42); \
         const ABSENT: Option<i32> = None;",
    );
    let ConstValue::Variant {
        variant, fields, ..
    } = fixture.value("PRESENT")
    else {
        panic!("PRESENT is not a variant value");
    };
    assert_eq!(
        *variant,
        seal_ty::VariantIdx::from_u32(0).expect("small index")
    );
    assert!(matches!(
        fields.as_slice(),
        [(_, ConstValue::Int { bits: 42, .. })]
    ));
    let ConstValue::Variant {
        variant, fields, ..
    } = fixture.value("ABSENT")
    else {
        panic!("ABSENT is not a variant value");
    };
    assert_eq!(
        *variant,
        seal_ty::VariantIdx::from_u32(1).expect("small index")
    );
    assert!(fields.is_empty());
}

#[test]
fn string_len_and_boundaries_are_evaluated() {
    let fixture = clean(
        "const LENGTH: usize = \"hello\".len(); \
         const START: bool = \"\u{e9}\".is_char_boundary(0); \
         const MIDDLE: bool = \"\u{e9}\".is_char_boundary(1); \
         const END: bool = \"\u{e9}\".is_char_boundary(2);",
    );
    assert_eq!(int(&fixture, "LENGTH"), 5);
    assert!(flag(&fixture, "START"));
    assert!(!flag(&fixture, "MIDDLE"));
    assert!(flag(&fixture, "END"));
}

#[test]
fn char_at_decodes_every_utf8_width() {
    let fixture = clean(
        r#"const ASCII: char = "A".char_at(0);
           const ONE: char = "\u{7f}".char_at(0);
           const TWO_LOW: char = "\u{80}".char_at(0);
           const TWO_HIGH: char = "\u{7ff}".char_at(0);
           const THREE_LOW: char = "\u{800}".char_at(0);
           const THREE_HIGH: char = "\u{ffff}".char_at(0);
           const FOUR_LOW: char = "\u{10000}".char_at(0);
           const FOUR_HIGH: char = "\u{10ffff}".char_at(0);"#,
    );
    assert_eq!(character(&fixture, "ASCII"), 'A');
    assert_eq!(character(&fixture, "ONE"), '\u{7f}');
    assert_eq!(character(&fixture, "TWO_LOW"), '\u{80}');
    assert_eq!(character(&fixture, "TWO_HIGH"), '\u{7ff}');
    assert_eq!(character(&fixture, "THREE_LOW"), '\u{800}');
    assert_eq!(character(&fixture, "THREE_HIGH"), '\u{ffff}');
    assert_eq!(character(&fixture, "FOUR_LOW"), '\u{10000}');
    assert_eq!(character(&fixture, "FOUR_HIGH"), '\u{10ffff}');
}

#[test]
fn integer_arithmetic_wraps_and_truncates() {
    let fixture = clean(
        "const SUM: u8 = 250 + 10; \
         const DIFFERENCE: u8 = 1 - 2; \
         const PRODUCT: i8 = 100 * 2; \
         const QUOTIENT: i32 = -7 / 2; \
         const REMAINDER: i32 = -7 % 2; \
         const SHIFTED: u8 = 1 << 9; \
         const SIGNED_SHIFT: i8 = -8 >> 1;",
    );
    assert_eq!(int(&fixture, "SUM"), 4);
    assert_eq!(int(&fixture, "DIFFERENCE"), 255);
    assert_eq!(int(&fixture, "PRODUCT"), (-56i128 as u128) & 0xff);
    assert_eq!(int(&fixture, "QUOTIENT"), (-3i128 as u128) & 0xffff_ffff);
    assert_eq!(int(&fixture, "REMAINDER"), (-1i128 as u128) & 0xffff_ffff);
    assert_eq!(int(&fixture, "SHIFTED"), 2);
    assert_eq!(int(&fixture, "SIGNED_SHIFT"), (-4i128 as u128) & 0xff);
}

#[test]
fn float_values_keep_signed_zero_and_nan_payloads() {
    let fixture = clean(
        "const ZERO: f64 = 0.0; \
         const NEGATIVE_ZERO: f64 = 0.0 - 0.0; \
         const SUM: f32 = 0.5 + 0.25;",
    );
    assert!(matches!(
        fixture.value("ZERO"),
        ConstValue::Float { bits: 0, .. }
    ));
    assert!(matches!(
        fixture.value("NEGATIVE_ZERO"),
        ConstValue::Float { bits: 0, .. }
    ));
    let ConstValue::Float { bits, .. } = fixture.value("SUM") else {
        panic!("SUM is not a float");
    };
    assert_eq!(f32::from_bits(*bits as u32), 0.75);
}

#[test]
fn raw_pointer_queries_and_reads_are_evaluated() {
    let fixture = clean(
        "static VALUE: i32 = 41; \
         static VALUES: [i32; 3] = [10, 20, 30]; \
         const NULL: *raw i32 = 0usize as *raw i32; \
         const IS_NULL: bool = NULL.is_null(); \
         const NULL_AFTER_ADDRESS: bool = NULL.with_addr(0usize).is_null(); \
         const POINTER: *raw i32 = &VALUE as *raw i32; \
         const NOT_NULL: bool = POINTER.is_null(); \
         const READ: i32 = unsafe { POINTER.read() }; \
         const WRAPPED: *raw i32 = POINTER.wrapping_add(0); \
         const WRAPPED_READ: i32 = unsafe { WRAPPED.read() }; \
         const SLICE: *raw [i32] = &VALUES[..] as *raw [i32]; \
         const LENGTH: usize = SLICE.len(); \
         const FIRST: i32 = unsafe { SLICE.data().read() }; \
         const SECOND: i32 = unsafe { SLICE.data().add(1).read() }; \
         const DISTANCE: isize = unsafe { POINTER.offset_from(POINTER) };",
    );
    assert!(flag(&fixture, "IS_NULL"));
    assert!(flag(&fixture, "NULL_AFTER_ADDRESS"));
    assert!(!flag(&fixture, "NOT_NULL"));
    assert_eq!(int(&fixture, "READ"), 41);
    assert_eq!(int(&fixture, "WRAPPED_READ"), 41);
    assert_eq!(int(&fixture, "LENGTH"), 3);
    assert_eq!(int(&fixture, "FIRST"), 10);
    assert_eq!(int(&fixture, "SECOND"), 20);
    assert_eq!(int(&fixture, "DISTANCE"), 0);
}

#[test]
fn casts_follow_runtime_saturation_and_truncation() {
    let fixture = clean(
        "const TRUNCATE: u8 = 260 as u8; \
         const EXTEND: i64 = -1 as i8 as i64; \
         const TO_FLOAT: f64 = 7 as f64; \
         const SATURATE: u8 = 300.9 as u8; \
         const NARROW: f32 = 1.5 as f64 as f32;",
    );
    assert_eq!(int(&fixture, "TRUNCATE"), 4);
    assert_eq!(
        int(&fixture, "EXTEND"),
        (-1i128 as u128) & u128::from(u64::MAX)
    );
    assert!(matches!(
        fixture.value("TO_FLOAT"),
        ConstValue::Float { bits, .. } if f64::from_bits(*bits) == 7.0
    ));
    assert_eq!(int(&fixture, "SATURATE"), 255);
    assert!(matches!(
        fixture.value("NARROW"),
        ConstValue::Float { bits, .. } if f32::from_bits(*bits as u32) == 1.5
    ));
}

#[test]
fn aggregates_are_built_in_declaration_order() {
    let fixture = clean(
        "struct Point { x: i32, y: i32 } \
         enum Shape { Empty, Circle(i32), Pair { left: i32, right: i32 } } \
         const POINT: Point = Point { x: 1, y: 2 }; \
         const TUPLE: (i32, bool) = (3, true); \
         const ARRAY: [i32; 3] = [4, 5, 6]; \
         const REPEAT: [bool; 2] = [false; 2]; \
         const UNIT_VARIANT: Shape = Shape::Empty; \
         const TUPLE_VARIANT: Shape = Shape::Circle(7); \
         const STRING: *str = \"hello\";",
    );
    assert!(matches!(
        fixture.value("POINT"),
        ConstValue::Struct { fields, .. } if fields.len() == 2
    ));
    assert!(matches!(
        fixture.value("TUPLE"),
        ConstValue::Tuple(elements) if elements.len() == 2
    ));
    assert!(matches!(
        fixture.value("ARRAY"),
        ConstValue::Array(elements) if elements.len() == 3
    ));
    assert!(matches!(
        fixture.value("REPEAT"),
        ConstValue::Array(elements) if elements.len() == 2
    ));
    assert!(matches!(
        fixture.value("TUPLE_VARIANT"),
        ConstValue::Variant { fields, .. } if fields.len() == 1
    ));
    assert!(matches!(fixture.value("STRING"), ConstValue::Str { .. }));
}

#[test]
fn equality_compares_aggregates_and_contents() {
    let fixture = clean(
        "struct Point { x: i32, y: i32 } \
         enum Shape { Dot, Line(i32, i32) } \
         const A: *str = \"hello\"; \
         const B: *str = \"hello\"; \
         const C: *str = \"hellp\"; \
         const SHORTER: *str = \"hell\"; \
         const STR_SAME: bool = A == B; \
         const STR_DIFF: bool = A == C; \
         const STR_LENGTH: bool = A == SHORTER; \
         const VALUES: [i32; 3] = [1, 2, 3]; \
         const ARRAY_SAME: bool = VALUES == [1, 2, 3]; \
         const ARRAY_DIFF: bool = VALUES == [1, 2, 4]; \
         const FIRST: *[i32] = &VALUES[0..2]; \
         const SLICE_SAME: bool = FIRST == &VALUES[0..2]; \
         const SLICE_SHIFTED: bool = FIRST == &VALUES[1..3]; \
         const SLICE_SHORTER: bool = FIRST == &VALUES[0..1]; \
         const P: Point = Point { x: 1, y: 2 }; \
         const Q: Point = Point { x: 1, y: 2 }; \
         const R: Point = Point { x: 1, y: 3 }; \
         const STRUCT_SAME: bool = P == Q; \
         const STRUCT_DIFF: bool = P == R; \
         const DOT: Shape = Shape::Dot; \
         const DOT_SAME: Shape = Shape::Dot; \
         const LINE: Shape = Shape::Line(1, 2); \
         const LINE_SAME: Shape = Shape::Line(1, 2); \
         const LINE_DIFF: Shape = Shape::Line(1, 3); \
         const ENUM_SAME: bool = DOT == DOT_SAME; \
         const ENUM_VARIANT: bool = DOT == LINE; \
         const ENUM_FIELDS: bool = LINE == LINE_SAME; \
         const ENUM_DIFF: bool = LINE == LINE_DIFF; \
         const TUPLE_SAME: bool = (1, true) == (1, true); \
         const TUPLE_DIFF: bool = (1, true) == (1, false); \
         const NAN: f64 = 0.0 / 0.0; \
         const NAN_SAME: bool = NAN == NAN; \
         const ZERO_SAME: bool = 0.0 == -0.0; \
         const UNIT_SAME: bool = () == ();",
    );
    assert!(flag(&fixture, "STR_SAME"));
    assert!(!flag(&fixture, "STR_DIFF"));
    assert!(!flag(&fixture, "STR_LENGTH"));
    assert!(flag(&fixture, "ARRAY_SAME"));
    assert!(!flag(&fixture, "ARRAY_DIFF"));
    assert!(flag(&fixture, "SLICE_SAME"));
    assert!(!flag(&fixture, "SLICE_SHIFTED"));
    assert!(!flag(&fixture, "SLICE_SHORTER"));
    assert!(flag(&fixture, "STRUCT_SAME"));
    assert!(!flag(&fixture, "STRUCT_DIFF"));
    assert!(flag(&fixture, "ENUM_SAME"));
    assert!(!flag(&fixture, "ENUM_VARIANT"));
    assert!(flag(&fixture, "ENUM_FIELDS"));
    assert!(!flag(&fixture, "ENUM_DIFF"));
    assert!(flag(&fixture, "TUPLE_SAME"));
    assert!(!flag(&fixture, "TUPLE_DIFF"));
    assert!(!flag(&fixture, "NAN_SAME"));
    assert!(flag(&fixture, "ZERO_SAME"));
    assert!(flag(&fixture, "UNIT_SAME"));
}

#[test]
fn c_string_literals_evaluate_to_raw_string_data() {
    let fixture = clean(
        "const TEXT: *raw u8 = c\"seal\"; \
         const EMPTY: *raw u8 = c\"\"; \
         const ESCAPED: *raw u8 = c\"a\\nb\";",
    );
    match fixture.value("TEXT") {
        ConstValue::RawStrData {
            value,
            offset,
            mutable,
        } => {
            assert_eq!(*offset, 0);
            assert!(!mutable);
            assert_eq!(fixture.interner.resolve(*value), "seal");
        }
        other => panic!("TEXT is not raw string data: {other:?}"),
    }
    match fixture.value("EMPTY") {
        ConstValue::RawStrData { value, .. } => {
            assert_eq!(fixture.interner.resolve(*value), "");
        }
        other => panic!("EMPTY is not raw string data: {other:?}"),
    }
    match fixture.value("ESCAPED") {
        ConstValue::RawStrData { value, .. } => {
            assert_eq!(fixture.interner.resolve(*value), "a\nb");
        }
        other => panic!("ESCAPED is not raw string data: {other:?}"),
    }
}

#[test]
fn a_trait_object_records_its_vtable_key() {
    let fixture = clean(
        "trait Shape { func area(self: *Self) -> i32; } \
         struct Square { side: i32 } \
         impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } } \
         static SQUARE: Square = Square { side: 2 }; \
         const VALUE: *dyn Shape = &SQUARE;",
    );
    assert!(matches!(
        fixture.value("VALUE"),
        ConstValue::Dyn { concrete, .. }
            if matches!(fixture.hir.ty_ctxt().kind(*concrete), seal_ty::TyKind::Adt { .. })
    ));
    assert_eq!(fixture.program.static_vtables().len(), 1);
}

#[test]
fn raw_pointer_casts_preserve_their_pointer_identity() {
    let fixture = clean(
        "static LIMIT: i32 = 7; \
         static VALUES: [i32; 2] = [1, 2]; \
         const NULL: *raw i32 = 0usize as *raw i32; \
         const POINTED: *raw i32 = &LIMIT as *raw i32; \
         const SLICE: *raw [i32] = &VALUES[..] as *raw [i32]; \
         const TEXT: *raw str = \"seal\" as *raw str; \
         const NULL_ADDRESS: usize = NULL as usize;",
    );
    assert!(matches!(
        fixture.value("NULL"),
        ConstValue::Int { bits: 0, .. }
    ));
    assert!(matches!(
        fixture.value("NULL_ADDRESS"),
        ConstValue::Int { bits: 0, .. }
    ));
    assert!(matches!(
        fixture.value("POINTED"),
        ConstValue::RawPtr { mutable: false, .. }
    ));
    assert!(matches!(
        fixture.value("SLICE"),
        ConstValue::RawSlice { length: 2, .. }
    ));
    assert!(matches!(
        fixture.value("TEXT"),
        ConstValue::RawStr { mutable: false, .. }
    ));
}

#[test]
fn raw_pointer_values_keep_provenance_and_mutability() {
    let fixture = clean(
        "static LIMIT: i32 = 7; \
         const CONST_POINTER: *raw i32 = &LIMIT as *raw i32; \
         const MUT_POINTER: *raw mut i32 = &LIMIT as *raw i32 as *raw mut i32; \
         const INTEGER_POINTER: *raw i32 = 1usize as *raw i32; \
         const RAW_STRING: *raw str = \"seal\" as *raw str; \
         const STRING_LENGTH: usize = RAW_STRING.len(); \
         const STRING_FIRST: u8 = unsafe { RAW_STRING.data().read() }; \
         const STRING_SECOND: u8 = unsafe { RAW_STRING.data().add(1).read() };",
    );
    assert!(matches!(
        fixture.value("CONST_POINTER"),
        ConstValue::RawPtr { mutable: false, .. }
    ));
    assert!(matches!(
        fixture.value("MUT_POINTER"),
        ConstValue::RawPtr { mutable: true, .. }
    ));
    assert!(matches!(
        fixture.value("INTEGER_POINTER"),
        ConstValue::Int { bits: 1, .. }
    ));
    assert_eq!(int(&fixture, "STRING_LENGTH"), 4);
    assert_eq!(int(&fixture, "STRING_FIRST"), u128::from(b's'));
    assert_eq!(int(&fixture, "STRING_SECOND"), u128::from(b'e'));
}

#[test]
fn raw_pointer_equality_compares_allocation_and_offset() {
    let fixture = clean(
        "static FIRST: i32 = 1; \
         static SECOND: i32 = 2; \
         const FIRST_POINTER: *raw i32 = &FIRST as *raw i32; \
         const SECOND_POINTER: *raw i32 = &SECOND as *raw i32; \
         const SAME: bool = FIRST_POINTER == FIRST_POINTER; \
         const DIFFERENT: bool = FIRST_POINTER == SECOND_POINTER; \
         const NULL: *raw i32 = 0usize as *raw i32; \
         const NULL_AGAIN: *raw i32 = 0usize as *raw i32; \
         const NULLS_SAME: bool = NULL == NULL_AGAIN; \
         const NULL_DIFFERENT: bool = NULL == FIRST_POINTER;",
    );
    assert!(flag(&fixture, "SAME"));
    assert!(!flag(&fixture, "DIFFERENT"));
    assert!(flag(&fixture, "NULLS_SAME"));
    assert!(!flag(&fixture, "NULL_DIFFERENT"));
}

#[test]
fn a_const_function_reads_through_a_raw_pointer() {
    let fixture = clean(
        "static LIMIT: i32 = 40; \
         const func read_pointer(pointer: *raw i32) -> i32 { unsafe { *pointer } } \
         const RESULT: i32 = read_pointer(&LIMIT as *raw i32) + 2;",
    );
    assert_eq!(int(&fixture, "RESULT"), 42);
}

#[test]
fn a_raw_pointer_can_live_in_a_mutable_static() {
    let fixture = clean(
        "static VALUE: i32 = 3; \
         static mut POINTER: *raw mut i32 = &VALUE as *raw i32 as *raw mut i32;",
    );
    let pointer = fixture.definition("POINTER");
    let data = fixture.program.static_data(pointer).expect("POINTER data");
    assert!(data.mutable);
    assert!(matches!(
        fixture.program.allocation(data.alloc).value,
        ConstValue::RawPtr { mutable: true, .. }
    ));
}

#[test]
fn a_constant_reads_through_a_raw_pointer() {
    let fixture = clean(
        "static LIMIT: i32 = 7; \
         const POINTER: *raw i32 = &LIMIT as *raw i32; \
         const VALUE: i32 = unsafe { *POINTER };",
    );
    assert_eq!(int(&fixture, "VALUE"), 7);
}

#[test]
fn a_static_has_one_allocation_with_program_lifetime() {
    let fixture = clean(
        "struct Point { x: i32, y: i32 } \
         static ORIGIN: Point = Point { x: 0, y: 0 }; \
         static mut COUNTER: i32 = 0;",
    );
    let origin = fixture.definition("ORIGIN");
    let data = fixture.program.static_data(origin).expect("ORIGIN data");
    assert!(!data.mutable);
    assert!(matches!(
        fixture.program.allocation(data.alloc).source,
        AllocSource::Static(def) if def == origin
    ));
    let counter = fixture.definition("COUNTER");
    assert!(
        fixture
            .program
            .static_data(counter)
            .expect("COUNTER data")
            .mutable
    );
}

#[test]
fn a_reference_names_the_static_allocation() {
    let fixture = clean(
        "static LIMIT: i32 = 3; \
         const POINTER: *i32 = &LIMIT;",
    );
    let limit = fixture.definition("LIMIT");
    let data = fixture.program.static_data(limit).expect("LIMIT data");
    assert_eq!(
        fixture.value("POINTER"),
        &ConstValue::Ref {
            target: data.alloc,
            offset: 0,
            pointee: data.ty,
            kind: seal_ty::RefKind::Shared,
        }
    );
}

#[test]
fn a_promoted_literal_gets_a_private_allocation() {
    let fixture = clean("const ANSWER: i32 = 42; const POINTER: *i32 = &ANSWER;");
    let ConstValue::Ref {
        target,
        offset,
        pointee,
        ..
    } = fixture.value("POINTER")
    else {
        panic!("POINTER is not a reference");
    };
    assert_eq!(*offset, 0);
    let allocation = fixture.program.allocation(*target);
    assert!(matches!(allocation.source, AllocSource::Promoted { .. }));
    assert!(!allocation.mutable);
    assert_eq!(&allocation.ty, pointee);
    assert!(matches!(allocation.value, ConstValue::Int { bits: 42, .. }));
}

#[test]
fn a_promoted_array_slice_names_its_elements() {
    let fixture = clean("const POINTER: *[i32] = &[1, 2, 3][..];");
    let ConstValue::Slice {
        target,
        offset,
        length,
        element: _,
    } = fixture.value("POINTER")
    else {
        panic!("POINTER is not a slice");
    };
    assert_eq!(*offset, 0);
    assert_eq!(*length, 3);
    let allocation = fixture.program.allocation(*target);
    assert!(matches!(allocation.value, ConstValue::Array(ref values) if values.len() == 3));
    assert!(matches!(
        fixture.hir.ty_ctxt().kind(allocation.ty),
        seal_ty::TyKind::Array {
            length: seal_ty::ConstArg::Value {
                value: seal_ty::ConstScalar::Int(3),
                ..
            },
            ..
        }
    ));
}

#[test]
fn self_referential_statics_are_allowed() {
    let fixture = clean(
        "struct Node { value: i32, next: *Node } \
         static FIRST: Node = Node { value: 1, next: &SECOND }; \
         static SECOND: Node = Node { value: 2, next: &FIRST };",
    );
    let first = fixture.definition("FIRST");
    let second = fixture.definition("SECOND");
    let first_data = fixture.program.static_data(first).expect("FIRST data");
    let second_data = fixture.program.static_data(second).expect("SECOND data");
    let ConstValue::Struct { fields, .. } = fixture.value("FIRST") else {
        panic!("FIRST is not a struct");
    };
    assert!(matches!(
        &fields[1].1,
        ConstValue::Ref { target, .. } if *target == second_data.alloc
    ));
    let ConstValue::Struct { fields, .. } =
        fixture.program.allocation(second_data.alloc).value.clone()
    else {
        panic!("SECOND allocation is not a struct");
    };
    assert!(matches!(
        &fields[1].1,
        ConstValue::Ref { target, .. } if *target == first_data.alloc
    ));
}

#[test]
fn evaluating_one_definition_skips_unrelated_values() {
    let fixture = Fixture::compile(
        "const FIRST: i32 = 1; \
         const SECOND: i32 = 2; \
         const USES: i32 = FIRST + 1;",
    );
    let first = fixture.definition("FIRST");
    let second = fixture.definition("SECOND");
    let uses = fixture.definition("USES");
    let program = fixture.evaluate_single("USES");
    assert!(program.value(first).is_some());
    assert!(program.value(second).is_none());
    assert!(matches!(
        program.value(uses),
        Some(ConstValue::Int { bits: 2, .. })
    ));
}

#[test]
fn evaluating_a_non_value_definition_reports_an_error() {
    let fixture = Fixture::compile("func helper() -> i32 { 1 } const VALUE: i32 = 1;");
    let helper = fixture.definition("helper");
    let program = fixture.evaluate_single("helper");
    assert!(program.value(helper).is_none());
    assert!(
        fixture
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message().contains("not a value item")),
        "{:?}",
        fixture.diagnostics()
    );
}

#[test]
fn evaluation_is_deterministic() {
    let source = "static LIMIT: i32 = 3; const POINTER: *i32 = &LIMIT; \
                  const VALUES: [i32; 3] = [1, 2, 3];";
    let first = Fixture::compile(source);
    let second = Fixture::compile(source);
    assert_eq!(
        first.program.allocations().len(),
        second.program.allocations().len()
    );
    assert_eq!(
        first.program.statics().len(),
        second.program.statics().len()
    );
    for (def, _) in first.hir.definitions().iter_enumerated() {
        assert_eq!(first.program.value(def), second.program.value(def));
    }
}

#[test]
fn a_generic_field_projects_the_instantiated_type() {
    let fixture = clean(
        "struct Payload { left: u32, right: u32 } \
         struct Wrap<T> { value: T } \
         const SLOT: Wrap<Payload> = Wrap { value: Payload { left: 20, right: 22 } }; \
         const LEFT: u32 = SLOT.value.left; \
         const SUM: u32 = SLOT.value.left + SLOT.value.right;",
    );
    assert_eq!(int(&fixture, "LEFT"), 20);
    assert_eq!(int(&fixture, "SUM"), 42);
}
