//! Runtime behavior of values whose type is an associated type.
//!
//! Each scenario compiles and runs a real program at `-O0` and `-O2`, so the
//! observable effect is the value the program computes. `COUNT` folds the tag of
//! every destructor call into one integer, which makes the drop observable.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

/// A value whose tag is folded into a global counter when it is dropped.
const TOKEN: &str = "\
struct Token { tag: i32 } \
impl Drop for Token { \
    func drop(self: *mut Token) { \
        unsafe { COUNT = COUNT * 10 + (*self).tag; } \
    } \
} \
static mut COUNT: i32 = 0;";

fn assert_returns(name: &str, source: &str, expected: i32) {
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new(name);
        compile(source, output.path(), Emit::Executable, opt_level, false)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(expected),
            "{name} returned the wrong value"
        );
    }
}

#[test]
fn a_copy_associated_type_is_reused_by_value() {
    let source = "\
        trait Container { type Item: Copy; func take(self: *Self) -> Self::Item; } \
        struct Bytes { value: u8 } \
        impl Container for Bytes { \
            type Item = u8; \
            func take(self: *Bytes) -> u8 { (*self).value } \
        } \
        func twice<T: Container>(value: *T) -> T::Item { \
            let item = value.take(); \
            let first = item; \
            let second = item; \
            first \
        } \
        func main() -> i32 { \
            let bytes = Bytes { value: 42 }; \
            let item: u8 = twice(&bytes); \
            item as i32 \
        }";
    assert_returns("copy-associated-type", source, 42);
}

#[test]
fn a_droppable_associated_type_runs_its_destructor() {
    let source = format!(
        "{TOKEN} \
         trait Container {{ type Item; func take(self: *Self) -> Self::Item; }} \
         struct Bytes {{ value: u8 }} \
         impl Container for Bytes {{ \
             type Item = Token; \
             func take(self: *Bytes) -> Token {{ Token {{ tag: 1 }} }} \
         }} \
         func scoped<T: Container>(value: *T) {{ \
             let item = value.take(); \
         }} \
         func main() -> i32 {{ \
             let bytes = Bytes {{ value: 0 }}; \
             scoped(&bytes); \
             unsafe {{ COUNT }} \
         }}"
    );
    assert_returns("droppable-associated-type", &source, 1);
}

#[test]
fn a_projection_tail_drops_in_declaration_order() {
    let source = format!(
        "{TOKEN} \
         trait Container {{ type Item: ?Sized; }} \
         struct Three {{ }} \
         impl Container for Three {{ type Item = [Token; 2]; }} \
         struct Tail<T: Container> {{ head: Token, tail: T::Item }} \
         func scoped() {{ \
             let frame: Tail<Three> = Tail {{ tail: [Token {{ tag: 2 }}, Token {{ tag: 3 }}], \
                                             head: Token {{ tag: 1 }} }}; \
         }} \
         func main() -> i32 {{ scoped(); unsafe {{ COUNT }} }}"
    );
    assert_returns("projection-tail-drop", &source, 123);
}

#[test]
fn a_projection_tail_unsizes_and_reads_its_prefix() {
    let source = "\
        trait Container { type Item: ?Sized; } \
        struct Three {} \
        struct Slice {} \
        impl Container for Three { type Item = [i32; 3]; } \
        impl Container for Slice { type Item = [i32]; } \
        struct Tail<T: Container> { head: i32, tail: T::Item } \
        func convert(value: *Tail<Three>) -> *Tail<Slice> { value } \
        func main() -> i32 { \
            let frame: Tail<Three> = Tail { head: 42, tail: [1, 2, 3] }; \
            let view = convert(&frame); \
            let size = size_of_val(view) as i32; \
            let alignment = align_of_val(view) as i32; \
            (*view).head + (size - 16) + (alignment - 4) \
        }";
    assert_returns("projection-tail", source, 42);
}
