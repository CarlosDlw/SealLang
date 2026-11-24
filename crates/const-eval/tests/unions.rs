//! Constant evaluation of union values.
//!
//! A union constant holds exactly one active field, and a read must be proven
//! active. Anything else is rejected with `E4037` instead of guessing bytes.

mod support;

use seal_const_eval::ConstValue;
use support::{Fixture, clean};

const VALUE: &str = "union Value { a: u32, b: u32, f: f32 }";

fn int(fixture: &Fixture, name: &str) -> u128 {
    match fixture.value(name) {
        ConstValue::Int { bits, .. } => *bits,
        other => panic!("`{name}` is not an integer: {other:?}"),
    }
}

fn active_field(fixture: &Fixture, name: &str) -> String {
    match fixture.value(name) {
        ConstValue::Union { field, .. } => fixture.symbol(fixture.hir.definitions().name(*field)),
        other => panic!("`{name}` is not a union: {other:?}"),
    }
}

#[test]
fn a_union_constant_keeps_its_active_field() {
    let fixture = clean(&format!(
        "{VALUE} \
         const SLOT: Value = Value {{ a: 7u32 }}; \
         const ACTIVE: u32 = unsafe {{ SLOT.a }};"
    ));
    assert_eq!(active_field(&fixture, "SLOT"), "a");
    assert_eq!(int(&fixture, "ACTIVE"), 7);
    assert!(matches!(
        fixture.value("SLOT"),
        ConstValue::Union { value, .. } if matches!(**value, ConstValue::Int { bits: 7, .. })
    ));
}

#[test]
fn reading_an_inactive_field_is_e4037() {
    let fixture = Fixture::compile(&format!(
        "{VALUE} \
         const SLOT: Value = Value {{ a: 1u32 }}; \
         const WRONG: u32 = unsafe {{ SLOT.b }};"
    ));
    fixture.expect_code("E4037");
    let messages: Vec<String> = fixture
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("but `a` is the active field")),
        "unexpected messages: {messages:?}"
    );
}

#[test]
fn an_enum_held_field_reads_the_active_variant_field() {
    let fixture = clean(&format!(
        "{VALUE} \
         const SLOT: Value = Value {{ f: 1.5 }}; \
         const ACTIVE: f32 = unsafe {{ SLOT.f }};"
    ));
    assert_eq!(active_field(&fixture, "SLOT"), "f");
    assert!(matches!(fixture.value("ACTIVE"), ConstValue::Float { .. }));
}

#[test]
fn a_const_function_writes_the_active_field() {
    let fixture = clean(&format!(
        "{VALUE} \
         const func build(value: u32) -> Value {{ \
           let mut slot = Value {{ a: 0u32 }}; \
           slot.b = value; \
           slot \
         }} \
         const BUILT: Value = build(9); \
         const READ: u32 = unsafe {{ BUILT.b }};"
    ));
    assert_eq!(active_field(&fixture, "BUILT"), "b");
    assert_eq!(int(&fixture, "READ"), 9);
}

#[test]
fn a_copy_union_constant_is_readable_without_being_consumed() {
    let fixture = clean(&format!(
        "{VALUE} \
         impl Copy for Value {{}} \
         const SLOT: Value = Value {{ a: 3u32 }}; \
         const COPY: Value = SLOT; \
         const FIRST: u32 = unsafe {{ SLOT.a }}; \
         const SECOND: u32 = unsafe {{ COPY.a }};"
    ));
    assert_eq!(active_field(&fixture, "COPY"), "a");
    assert_eq!(int(&fixture, "FIRST"), 3);
    assert_eq!(int(&fixture, "SECOND"), 3);
}

#[test]
fn a_static_union_initializes_at_compile_time() {
    let fixture = clean(&format!(
        "{VALUE} \
         static GLOBAL: Value = Value {{ a: 11u32 }}; \
         const READ: u32 = unsafe {{ GLOBAL.a }};"
    ));
    assert_eq!(active_field(&fixture, "GLOBAL"), "a");
    assert_eq!(int(&fixture, "READ"), 11);
}

#[test]
fn a_mutable_static_union_initializes_at_compile_time() {
    let fixture = clean(&format!(
        "{VALUE} \
         static mut SLOT: Value = Value {{ b: 12u32 }};"
    ));
    assert_eq!(active_field(&fixture, "SLOT"), "b");
}

#[test]
fn a_zero_sized_union_holds_its_field() {
    let fixture = clean(
        "union Empty { unit: (), flag: () } \
         const EMPTY: Empty = Empty { flag: () };",
    );
    assert_eq!(active_field(&fixture, "EMPTY"), "flag");
    assert!(matches!(
        fixture.value("EMPTY"),
        ConstValue::Union { value, .. } if matches!(**value, ConstValue::Unit)
    ));
}

#[test]
fn a_union_inside_an_array_keeps_one_active_field_per_element() {
    let fixture = clean(&format!(
        "{VALUE} \
         impl Copy for Value {{}} \
         const SLOTS: [Value; 2] = [Value {{ a: 1u32 }}, Value {{ b: 2u32 }}]; \
         const FIRST: u32 = unsafe {{ SLOTS[0].a }}; \
         const SECOND: u32 = unsafe {{ SLOTS[1].b }};"
    ));
    assert_eq!(int(&fixture, "FIRST"), 1);
    assert_eq!(int(&fixture, "SECOND"), 2);
    let ConstValue::Array(elements) = fixture.value("SLOTS") else {
        panic!("SLOTS is an array: {:?}", fixture.value("SLOTS"));
    };
    assert_eq!(elements.len(), 2);
    assert!(matches!(elements[0], ConstValue::Union { .. }));
    assert!(matches!(elements[1], ConstValue::Union { .. }));
}

#[test]
fn a_pointer_to_a_union_constant_keeps_the_union_type() {
    let fixture = clean(&format!(
        "{VALUE} \
         static SLOT: Value = Value {{ a: 7u32 }}; \
         const POINTER: *raw Value = &SLOT as *raw Value;"
    ));
    let ConstValue::RawPtr {
        pointee, offset, ..
    } = fixture.value("POINTER")
    else {
        panic!("POINTER is a raw pointer: {:?}", fixture.value("POINTER"));
    };
    assert_eq!(*offset, 0, "a union starts at offset zero");
    assert_eq!(
        fixture
            .hir
            .ty_ctxt()
            .display_with(*pointee, &fixture.interner)
            .to_string(),
        "Value",
        "the pointer names the union, not its active field"
    );
}

#[test]
fn the_same_source_produces_the_same_union_value() {
    let source = format!(
        "{VALUE} \
         const SLOT: Value = Value {{ b: 7u32 }}; \
         const COPY: Value = SLOT;"
    );
    let first = clean(&source);
    let second = clean(&source);
    assert_eq!(
        format!("{:?}", first.value("SLOT")),
        format!("{:?}", second.value("SLOT")),
        "the evaluated union value is reproducible"
    );
    assert_eq!(
        format!("{:?}", first.value("COPY")),
        format!("{:?}", second.value("COPY")),
        "a whole-union copy is reproducible"
    );
}

#[test]
fn a_union_constant_inside_a_struct_keeps_both_fields() {
    let fixture = clean(&format!(
        "{VALUE} \
         struct Holder {{ slot: Value, tag: u32 }} \
         const HOLDER: Holder = Holder {{ slot: Value {{ b: 4u32 }}, tag: 2u32 }}; \
         const TAG: u32 = HOLDER.tag; \
         const SLOT: u32 = unsafe {{ HOLDER.slot.b }};"
    ));
    assert_eq!(int(&fixture, "TAG"), 2);
    assert_eq!(int(&fixture, "SLOT"), 4);
    let ConstValue::Struct { fields, .. } = fixture.value("HOLDER") else {
        panic!("HOLDER is a struct: {:?}", fixture.value("HOLDER"));
    };
    assert!(matches!(fields[0].1, ConstValue::Union { .. }));
}

#[test]
fn a_raw_pointer_view_addresses_the_inner_value_of_a_wrapped_field() {
    let fixture = clean(
        "struct Wrapper<T> { value: T } \
         union Slot { value: Wrapper<u32>, uninit: () } \
         static SLOT: Slot = Slot { value: Wrapper { value: 42u32 } }; \
         const POINTER: *raw u32 = &SLOT as *raw Slot as *raw u32; \
         const VALUE: u32 = unsafe { POINTER.read() };",
    );
    assert_eq!(int(&fixture, "VALUE"), 42);
}
