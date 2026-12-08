//! Borrow checking around modifying intrinsic methods.

use super::support::{check_clean, check_errors};

#[test]
fn a_method_call_after_a_loop_reaches_a_liveness_fixpoint() {
    check_clean(
        "struct Big { limbs: [u32; 4], len: usize } \
         impl Big { \
             func normalize(self: *mut Big) { \
                 while (*self).len > 1 && (*self).limbs[(*self).len - 1] == 0 { \
                     (*self).len -= 1; \
                 } \
             } \
             func bump(self: *mut Big) { \
                 let mut index = 0; \
                 while index < 3 { \
                     (*self).len += 1; \
                     index += 1; \
                 } \
                 (*self).normalize(); \
             } \
         } \
         func f() -> i32 { \
             let mut big = Big { limbs: [1u32; 4], len: 1 }; \
             big.bump(); \
             big.len as i32 \
         }",
    );
}

#[test]
fn an_automatic_exclusive_receiver_conflicts_with_a_live_shared_borrow() {
    let fixture = check_errors(
        "struct Point { x: i32 } \
         impl Point { func shift(self: *mut Point) { (*self).x += 1; } } \
         func f() -> i32 { \
             let mut point = Point { x: 0 }; \
             let view = &point; \
             point.shift(); \
             (*view).x \
         }",
    );
    fixture.expect("E5008", "already borrowed");
}

#[test]
fn an_automatic_shared_receiver_conflicts_with_a_live_exclusive_borrow() {
    let fixture = check_errors(
        "struct Point { x: i32 } \
         impl Point { func read(self: *Point) -> i32 { (*self).x } } \
         func f() -> i32 { \
             let mut point = Point { x: 0 }; \
             let view = &mut point; \
             let value = point.read(); \
             value + (*view).x \
         }",
    );
    fixture.expect("E5008", "already borrowed");
}

#[test]
fn a_method_receiver_may_borrow_after_the_previous_loan_ends() {
    check_clean(
        "struct Point { x: i32 } \
         impl Point { \
             func read(self: *Point) -> i32 { (*self).x } \
             func shift(self: *mut Point) { (*self).x += 1; } \
         } \
         func f() -> i32 { \
             let mut point = Point { x: 0 }; \
             let view = &point; \
             let value = view.read(); \
             point.shift(); \
             value + point.read() \
         }",
    );
}

#[test]
fn a_value_receiver_moves_the_struct() {
    check_clean(
        "struct Token { value: i32 } \
         impl Token { func consume(self: Token) -> i32 { self.value } } \
         func f() -> i32 { Token { value: 41 }.consume() + 1 }",
    );
}

#[test]
fn a_modifying_method_conflicts_with_a_live_shared_borrow() {
    let fixture =
        check_errors("func f() -> i32 { let mut a = [1, 2, 3]; let r = &a; a.reverse(); r[0] }");
    fixture.expect("E5008", "already borrowed");
}

#[test]
fn a_modifying_method_is_allowed_after_the_shared_borrow_ends() {
    check_clean(
        "func f() -> i32 { let mut a = [1, 2, 3]; let r = &a; let x = r[0]; a.reverse(); x }",
    );
}

#[test]
fn calling_a_default_with_an_exclusive_receiver_conflicts_with_a_live_loan() {
    let fixture = check_errors(
        "struct Item { value: i32 } \
         trait Counter { func bump(self: *mut Self) { } } \
         impl Counter for Item {} \
         func f() -> i32 { \
             let mut item = Item { value: 0 }; \
             let view = &item; \
             item.bump(); \
             (*view).value \
         }",
    );
    fixture.expect("E5008", "already borrowed");
}

#[test]
fn a_default_body_borrow_checks_its_own_receiver_calls() {
    check_clean(
        "struct Item { value: i32 } \
         trait Counter { \
             func read(self: *Self) -> i32; \
             func twice(self: *Self) -> i32 { self.read() * 2 } \
         } \
         impl Counter for Item { func read(self: *Item) -> i32 { (*self).value } } \
         func f() -> i32 { \
             let item = Item { value: 3 }; \
             item.twice() \
         }",
    );
}

#[test]
fn an_exclusive_slice_receiver_permits_modification() {
    check_clean("func f(values: *mut [i32]) { values.reverse(); }");
}

#[test]
fn an_exclusive_scalar_receiver_permits_toggle() {
    check_clean("func f(flag: *mut bool) { flag.toggle(); }");
}

#[test]
fn an_exclusive_array_reference_permits_modification() {
    check_clean("func f(values: *mut [i32; 3]) { values.fill(1); }");
}
