//! Borrow checking of closure captures.

use super::support::{check_clean, check_errors};

#[test]
fn a_captured_place_cannot_be_written_while_the_closure_lives() {
    let fixture = check_errors(
        "func main() -> i32 { \
             let mut value = 10; \
             let read = || value; \
             value = 32; \
             read() \
         }",
    );
    fixture.expect("E5001", "cannot assign to `value` because it is borrowed");
}

#[test]
fn a_nested_closure_may_reborrow_a_shared_capture() {
    check_clean(
        "func main() -> i32 { \
             let value = 40; \
             let outer = || { let inner = || value + 2; inner() }; \
             outer() \
         }",
    );
}

#[test]
fn an_fn_mut_closure_may_write_its_capture() {
    check_clean(
        "func main() -> i32 { \
             let mut total = 0; \
             let mut add = |value: i32| { total += value; }; \
             add(2); \
             total \
         }",
    );
}

#[test]
fn a_generic_closure_call_can_reduce_projected_items_in_a_loop() {
    check_clean(
        "trait Reader { \
             type Item; \
             func read(self: *mut Self) -> <Self as Reader>::Item; \
         } \
         struct Number { value: i32 } \
         impl Reader for Number { \
             type Item = i32; \
             func read(self: *mut Number) -> i32 { \
                 let value = (*self).value; \
                 (*self).value += 1; \
                 value \
             } \
         } \
         func merge<R: Reader, F: FnMut( \
             <R as Reader>::Item, \
             <R as Reader>::Item, \
         ) -> <R as Reader>::Item>(reader: *mut R, f: F) -> <R as Reader>::Item { \
             let mut f = f; \
             let mut acc = reader.read(); \
             let mut index = 0; \
             while index < 2 { \
                 let next = reader.read(); \
                 acc = f(acc, next); \
                 index += 1; \
             } \
             acc \
         } \
         func main() -> i32 { \
             let mut number = Number { value: 1 }; \
             let total = merge(&mut number, |left: i32, right: i32| left + right); \
             total \
         }",
    );
}
