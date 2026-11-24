//! End-to-end behavior of `union` values.
//!
//! Every runtime scenario compiles the real program at `-O0` and `-O2`, so the
//! observable effect is what the program computes. A union is untagged: every
//! field lives at offset zero, and the layout is the largest field rounded up to
//! the strictest alignment.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

const VALUE: &str = "union Value { a: u32, b: u32 }";

/// Compiles `source` at both optimization levels and asserts the exit status.
fn assert_returns(source: &str, expected: i32) {
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new("unions");
        compile(source, output.path(), Emit::Executable, opt_level, false)
            .unwrap_or_else(|error| panic!("the program failed at {opt_level:?}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(expected),
            "the program returned the wrong value at {opt_level:?}"
        );
    }
}

#[test]
fn a_union_builds_and_reads_its_active_field() {
    assert_returns(
        &format!(
            "{VALUE} func main() -> i32 {{ let value = Value {{ a: 42u32 }}; value.a as i32 }}"
        ),
        42,
    );
}

#[test]
fn writing_a_field_selects_it() {
    assert_returns(
        &format!(
            "{VALUE} \
             func main() -> i32 {{ \
               let mut value = Value {{ a: 1u32 }}; \
               value.b = 42u32; \
               value.b as i32 \
             }}"
        ),
        42,
    );
}

#[test]
fn overwriting_the_active_field_replaces_the_value() {
    assert_returns(
        &format!(
            "{VALUE} \
             func main() -> i32 {{ \
               let mut value = Value {{ a: 1u32 }}; \
               value.a = 42u32; \
               value.a as i32 \
             }}"
        ),
        42,
    );
}

#[test]
fn every_field_lives_at_offset_zero() {
    assert_returns(
        "union Pun { integer: u32, float: f32 } \
         func main() -> i32 { \
           let mut value = Pun { integer: 0u32 }; \
           value.float = 1.0f32; \
           let bits = unsafe { value.integer }; \
           if bits == 1065353216u32 { 42 } else { 1 } \
         }",
        42,
    );
}

#[cfg(target_endian = "little")]
#[test]
fn an_array_field_puns_the_bytes_of_an_integer() {
    assert_returns(
        "union Bytes { word: u32, bytes: [u8; 4] } \
         func main() -> i32 { \
           let mut value = Bytes { word: 0u32 }; \
           value.word = 67305985u32; \
           let bytes = unsafe { value.bytes }; \
           if bytes[0] == 1 && bytes[1] == 2 && bytes[2] == 3 && bytes[3] == 4 { 42 } else { 1 } \
         }",
        42,
    );
}

#[test]
fn a_non_copy_union_moves_its_field_out_once() {
    assert_returns(
        "struct Pair { x: u32, y: u32 } \
         union Value { pair: Pair, tag: u32 } \
         func main() -> i32 { \
           let value = Value { pair: Pair { x: 40u32, y: 2u32 } }; \
           let pair = unsafe { value.pair }; \
           let fresh = Value { tag: 0u32 }; \
           (pair.x + pair.y) as i32 + fresh.tag as i32 \
         }",
        42,
    );
}

#[test]
fn matching_a_union_field_reads_the_active_value() {
    assert_returns(
        &format!(
            "{VALUE} \
             func score(value: Value) -> i32 {{ \
               unsafe {{ \
                 match value {{ \
                   Value {{ b }} => b as i32, \
                 }} \
               }} \
             }} \
             func main() -> i32 {{ score(Value {{ b: 42u32 }}) }}"
        ),
        42,
    );
}

#[test]
fn a_copy_union_keeps_each_copy_independent() {
    assert_returns(
        &format!(
            "{VALUE} \
             impl Copy for Value {{}} \
             func main() -> i32 {{ \
               let mut first = Value {{ a: 40u32 }}; \
               let second = first; \
               first.a = 2u32; \
               (second.a + first.a) as i32 \
             }}"
        ),
        42,
    );
}

#[test]
fn a_union_destructor_runs_once() {
    let source = "\
        union Token { tag: i32, code: u8 } \
        impl Drop for Token { \
            func drop(self: *mut Token) { \
                unsafe { COUNT = COUNT * 10 + (*self).tag; } \
            } \
        } \
        static mut COUNT: i32 = 0; \
        func release() { let token = Token { tag: 7 }; } \
        func main() -> i32 { release(); unsafe { COUNT } }";
    assert_returns(source, 7);
}

#[test]
fn a_whole_union_assignment_drops_the_previous_value() {
    let source = "\
        union Payload { tag: u8, code: u32 } \
        impl Drop for Payload { \
            func drop(self: *mut Payload) { \
                unsafe { COUNT += 1; } \
            } \
        } \
        static mut COUNT: i32 = 0; \
        func main() -> i32 { \
          let mut payload = Payload { tag: 1u8 }; \
          payload = Payload { tag: 2u8 }; \
          let replaced = unsafe { COUNT }; \
          if replaced == 1 { 42 } else { 1 } \
        }";
    assert_returns(source, 42);
}

#[test]
fn a_static_union_reads_its_compile_time_image() {
    let source = format!(
        "{VALUE} \
         impl Copy for Value {{}} \
         static GLOBAL: Value = Value {{ a: 40u32 }}; \
         func main() -> i32 {{ \
           let value = GLOBAL; \
           (unsafe {{ value.a }} + 2u32) as i32 \
         }}"
    );
    assert_returns(&source, 42);
}

#[test]
fn introspection_names_a_union_and_its_arguments() {
    assert_returns(
        "union Slot<T: Copy> { value: T, other: u8 } \
         func label_of<T>() -> *str { type_name::<T>() } \
         func main() -> i32 { \
           let mut score = 0; \
           if type_name::<Slot<u32>>() == \"Slot<u32>\" { score += 40; } \
           if label_of::<Slot<u8>>() == \"Slot<u8>\" { score += 2; } \
           score \
         }",
        42,
    );
}

#[test]
fn a_generic_union_holds_a_concrete_field() {
    assert_returns(
        "union Slot<T: Copy> { value: T } \
         func main() -> i32 { \
           let slot: Slot<u32> = Slot { value: 42u32 }; \
           let value = unsafe { slot.value }; \
           value as i32 \
         }",
        42,
    );
}

#[test]
fn a_nested_union_reads_through_both_levels() {
    assert_returns(
        "union Inner { value: u32, other: u8 } \
         union Outer { inner: Inner, tag: u32 } \
         func main() -> i32 { \
           let outer = Outer { inner: Inner { value: 42u32 } }; \
           let value = unsafe { outer.inner.value }; \
           value as i32 \
         }",
        42,
    );
}

#[test]
fn a_union_layout_is_the_largest_field_rounded_to_its_alignment() {
    assert_returns(
        "union Mixed { byte: u8, word: u32, wide: u64 } \
         func main() -> i32 { \
           let size = size_of::<Mixed>(); \
           let align = align_of::<Mixed>(); \
           if size == 8 && align == 8 { 42 } else { 1 } \
         }",
        42,
    );
}

#[test]
fn a_zero_sized_union_occupies_no_bytes() {
    assert_returns(
        "union Empty { unit: (), flag: () } \
         func main() -> i32 { \
           let size = size_of::<Empty>(); \
           let align = align_of::<Empty>(); \
           let empty = Empty { flag: () }; \
           if size == 0 && align == 1 { let _ = unsafe { empty.unit }; 42 } else { 1 } \
         }",
        42,
    );
}

#[test]
fn a_union_field_holds_a_pointer_value() {
    assert_returns(
        "union Slots { number: u32, pointer: *raw u32 } \
         func main() -> i32 { \
           let mut number = 42u32; \
           let mut slots = Slots { number: 0u32 }; \
           slots.pointer = &mut number as *raw mut u32 as *raw u32; \
           let pointer = unsafe { slots.pointer }; \
           let number = unsafe { *pointer }; \
           number as i32 \
         }",
        42,
    );
}
