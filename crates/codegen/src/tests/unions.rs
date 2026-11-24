//! IR-level tests for union types.
//!
//! The integration tests run union programs and check their results; these
//! tests assert the declaration shape that a union needs in LLVM and in debug
//! information: no tag, and every member at offset zero.

use super::support::{front_end, lowered_debug_module_ir};

const SOURCE: &str = "union Value { small: u32, wide: f64 }\n\
                      static VALUE: Value = Value { small: 1u32 };\n\
                      func main() -> i32 {\n\
                        let word = unsafe { VALUE.small };\n\
                        if word == 1u32 { 0 } else { 1 }\n\
                      }";

/// Returns the debug record of the union type as one IR line.
fn union_record(ir: &str) -> &str {
    ir.lines()
        .find(|line| line.contains("DW_TAG_union_type") && line.contains("name: \"Value\""))
        .unwrap_or_else(|| panic!("no debug record for the union:\n{ir}"))
}

#[test]
fn debug_information_describes_a_union_at_offset_zero() {
    let ir = lowered_debug_module_ir(&front_end(SOURCE));
    let record = union_record(&ir);
    assert!(
        record.contains("size: 64"),
        "the union takes the largest field size: {record}"
    );
    assert!(
        record.contains("align: 64"),
        "the union takes the strictest field alignment: {record}"
    );
    for member in ["small", "wide"] {
        let line = ir
            .lines()
            .find(|line| {
                line.contains("DW_TAG_member") && line.contains(&format!("name: \"{member}\""))
            })
            .unwrap_or_else(|| panic!("no debug member for `{member}`:\n{ir}"));
        // The printer omits a zero offset, so a member without an offset
        // field and one with `offset: 0` both mean offset zero.
        assert!(
            !line.contains("offset: ") || line.contains("offset: 0"),
            "`{member}` must start at offset zero: {line}"
        );
    }
}

#[test]
fn a_union_declares_no_tag_and_no_payload_member() {
    let ir = lowered_debug_module_ir(&front_end(SOURCE));
    assert!(
        !ir.contains("name: \"tag\"") && !ir.contains("name: \"payload\""),
        "a native union has no runtime tag or payload member:\n{ir}"
    );
}
