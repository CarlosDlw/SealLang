//! Aggregates: structs, tuples, arrays, enums, and unions.
//!
//! An aggregate that lives in a slot is a typed tree, and the interpreter reads it
//! without any layout. The same aggregate inside a heap region is bytes, and there
//! the offsets have to be the ones `seal-layout` computes, because code generation
//! uses the same numbers. Every test here writes a value one way and reads it the
//! other, so a disagreement between the two modes shows up as a wrong value rather
//! than as a passing test.

use super::support::{Arg, Fixture, int};
use crate::VmError;

#[test]
fn a_struct_field_projection_reads_the_right_offset() {
    let fixture = Fixture::clean(
        "struct Record { first: u8, second: u32, third: u16 }\n\
         func projected() -> i32 {\n\
           let record = Record { first: 17, second: 1144201745, third: 26231 };\n\
           record.second as i32\n\
         }\n\
         func size() -> usize { size_of::<Record>() }\n\
         func through_bytes(offset: usize) -> i32 {\n\
           let record = Record { first: 17, second: 1144201745, third: 26231 };\n\
           let whole = &record as *raw Record;\n\
           let base = whole as *raw u8;\n\
           unsafe { base.add(offset).read() as i32 }\n\
         }",
    );
    // Reading the field through the place is the value the literal gave.
    assert_eq!(
        int(&fixture.call("projected", &[]).expect("projected")),
        1_144_201_745
    );
    let (_, adt, ty) = fixture.aggregate("Record");
    let size = fixture
        .layouts()
        .layout_of(ty)
        .expect("the record has a layout")
        .size();
    assert_eq!(
        int(&fixture.call("size", &[]).expect("size")),
        u128::from(size),
        "the program and the layout crate agree on the size"
    );

    // Reading the same field through the address `seal-layout` gives proves the
    // interpreter wrote it where code generation would look for it.
    let fields = fixture
        .layouts()
        .field_layouts(adt)
        .expect("the record has a layout");
    let offset = fields[1].offset;
    let bytes = 1_144_201_745i32.to_le_bytes();
    for (index, expected) in bytes.iter().enumerate() {
        let at = offset + index as u64;
        let read = fixture
            .call("through_bytes", &[Arg::Int(u128::from(at))])
            .expect("the byte is readable");
        assert_eq!(
            int(&read),
            u128::from(*expected),
            "byte {index} of the field at offset {at}"
        );
    }
}

#[test]
fn a_tuple_is_layout_compatible_with_codegen() {
    let fixture = Fixture::clean(
        "func pair() -> (u8, u32, bool) { (3, 1000, true) }\n\
         func through_bytes(offset: usize) -> i32 {\n\
           let pair = (3u8, 1000u32, true);\n\
           let whole = &pair as *raw (u8, u32, bool);\n\
           let base = whole as *raw u8;\n\
           unsafe { base.add(offset).read() as i32 }\n\
         }",
    );
    let ty = fixture.return_ty("pair");
    let layouts = fixture.layouts();
    let fields = layouts
        .tuple_field_layouts(ty)
        .expect("the tuple has a layout");
    let size = layouts.layout_of(ty).expect("the tuple has a size").size();
    // A tuple is laid out like a struct with the same fields, so the wide element
    // does not start at byte one.
    assert_eq!(fields[0].offset, 0);
    assert_eq!(fields[1].offset, 4);
    assert_eq!(size, 12);

    let read = fixture
        .call(
            "through_bytes",
            &[Arg::Int(u128::from(fields[1].offset + 1))],
        )
        .expect("the byte is readable");
    assert_eq!(int(&read), u128::from(1000u32.to_le_bytes()[1]));

    let value = fixture.call("pair", &[]).expect("pair");
    assert_eq!(
        value,
        seal_interp::ConstValue::Tuple(vec![
            seal_interp::ConstValue::Int {
                bits: 3,
                ty: fixture.tcx().uint_ty(seal_ty::UintTy::U8),
            },
            seal_interp::ConstValue::Int {
                bits: 1000,
                ty: fixture.tcx().uint_ty(seal_ty::UintTy::U32),
            },
            seal_interp::ConstValue::Bool(true),
        ])
    );
}

#[test]
fn an_array_index_is_checked() {
    let fixture = Fixture::clean(
        "func read(index: usize) -> i32 {\n\
           let values = [10, 20, 30];\n\
           let view = &values;\n\
           view[index]\n\
         }",
    );
    assert_eq!(
        int(&fixture.call("read", &[Arg::Int(2)]).expect("read")),
        30
    );
    // The language checks the index before the projection, so an index past the
    // end is the program's own panic and names the length.
    let error = fixture.expect_code("read", &[Arg::Int(3)], "E2320");
    match &error {
        VmError::Panic(report) => {
            assert_eq!(report.message, "index out of bounds: the length is 3");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn an_array_is_layout_compatible_with_codegen() {
    let fixture = Fixture::clean(
        "func size() -> usize { size_of::<[i32; 2]>() }
         func constant() -> i32 {
           let values = [7, 8, 9, 10];
           values[2]
         }
         func dynamic(index: usize) -> i32 {
           let values = [7, 8, 9, 10];
           let view = &values;
           view[index]
         }
         func byte_at(offset: usize) -> i32 {
           let values = [700, 800];
           let first = &values[0] as *raw i32;
           let base = first as *raw u8;
           unsafe { base.add(offset).read() as i32 }
         }",
    );
    let layouts = fixture.layouts();
    let element = fixture.tcx().int_ty(seal_ty::IntTy::I32);
    let stride = layouts
        .layout_of(element)
        .expect("an i32 has a layout")
        .size();
    assert_eq!(stride, 4);
    assert_eq!(
        int(&fixture.call("size", &[]).expect("size")),
        u128::from(stride * 2),
        "two elements are two strides wide"
    );

    // A literal index is resolved by the lowering and a runtime one by the
    // interpreter, and both name the same element.
    assert_eq!(int(&fixture.call("constant", &[]).expect("constant")), 9);
    assert_eq!(
        int(&fixture.call("dynamic", &[Arg::Int(3)]).expect("dynamic")),
        10
    );

    // The elements sit one stride apart, where the layout crate says they do.
    for (index, value) in [700i32, 800].iter().enumerate() {
        for (byte, expected) in value.to_le_bytes().iter().enumerate() {
            let at = (index as u64) * stride + byte as u64;
            let read = fixture
                .call("byte_at", &[Arg::Int(u128::from(at))])
                .expect("the byte is readable");
            assert_eq!(int(&read), u128::from(*expected), "byte {at}");
        }
    }
}

#[test]
fn a_raw_pointer_deref_reads_the_bytes_it_names() {
    // `*pointer` is a raw dereference: it reads and writes the bytes the pointer
    // names, wherever the value they belong to now lives.
    let fixture = Fixture::clean(
        "func bump() -> i32 {
           let mut value = 41;
           let pointer = &mut value as *raw mut i32;
           unsafe {
             *pointer = *pointer + 1;
             *pointer
           }
         }",
    );
    assert_eq!(int(&fixture.call("bump", &[]).expect("bump")), 42);
}

#[test]
fn an_enum_tag_selects_one_payload() {
    let fixture = Fixture::clean(
        "enum Shape { Dot, Line(i32), Pair(i32, i32) }\n\
         func selected(kind: i32) -> i32 {\n\
           let shape = if kind == 0 { Shape::Dot } else { if kind == 1 { Shape::Line(7) } else { Shape::Pair(2, 3) } };\n\
           match shape {\n\
             Shape::Dot => 0,\n\
             Shape::Line(value) => value,\n\
             Shape::Pair(left, right) => left * 10 + right,\n\
           }\n\
         }\n\
         func size() -> usize { size_of::<Shape>() }\n\
         func tag(kind: i32) -> i32 {\n\
           let shape = if kind == 0 { Shape::Dot } else { if kind == 1 { Shape::Line(7) } else { Shape::Pair(2, 3) } };\n\
           let whole = &shape as *raw Shape;\n\
           let base = whole as *raw u8;\n\
           unsafe { base.read() as i32 }\n\
         }",
    );
    assert_eq!(
        int(&fixture.call("selected", &[Arg::Int(0)]).expect("dot")),
        0
    );
    assert_eq!(
        int(&fixture.call("selected", &[Arg::Int(1)]).expect("line")),
        7
    );
    assert_eq!(
        int(&fixture.call("selected", &[Arg::Int(2)]).expect("pair")),
        23
    );

    // The layout crate and the naming of the variants agree: the tag is one byte
    // at the start of the value, and the payload follows it.
    let (_, adt, _) = fixture.aggregate("Shape");
    let layouts = fixture.layouts();
    let layout = layouts
        .enum_layout_with(adt, fixture.tcx().empty_substs())
        .expect("the enum has a layout");
    assert_eq!(layout.tag.size(), 1);
    assert_eq!(layout.payload_size, 8);
    assert!(layout.payload_offset >= layout.tag.size());
    assert_eq!(
        int(&fixture.call("size", &[]).expect("size")),
        u128::from(layout.layout.size()),
        "the program and the layout crate agree on the size"
    );

    // The discriminant sits at the start of the value, in variant order.
    for (kind, expected) in [(0u128, 0), (1, 1), (2, 2)] {
        let tag = fixture
            .call("tag", &[Arg::Int(kind)])
            .expect("the tag is readable");
        assert_eq!(int(&tag), expected);
    }
}

#[test]
fn a_union_field_overlaps_as_declared() {
    let fixture = Fixture::clean(
        "union Word { integer: u32, byte: u8 }\n\
         func overlap() -> i32 {\n\
           let mut word = Word { integer: 1144201745u32 };\n\
           unsafe {
             word.byte = 255u8;
             word.integer as i32
           }
\
         }\n\
         func read_byte() -> i32 {\n\
           let word = Word { integer: 1144201745u32 };\n\
           unsafe { word.byte as i32 }\n\
         }",
    );
    // Both fields start at byte zero, so writing the byte replaced the low byte of
    // the integer and left the other three alone.
    assert_eq!(
        int(&fixture.call("overlap", &[]).expect("overlap")),
        1_144_201_983
    );
    assert_eq!(int(&fixture.call("read_byte", &[]).expect("byte")), 0x11);

    let (_, _, ty) = fixture.aggregate("Word");
    let size = fixture
        .layouts()
        .layout_of(ty)
        .expect("the union has a layout")
        .size();
    assert_eq!(size, 4, "the union is as wide as its widest field");
}
