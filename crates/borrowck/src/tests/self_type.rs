//! Borrow checking of shorthand receivers and concrete `Self` values.

use super::support::{check_clean, check_errors};

#[test]
fn a_shorthand_exclusive_receiver_conflicts_with_a_live_shared_borrow() {
    let fixture = check_errors(
        "struct Point { x: i32 } \
         impl Point { func shift(*mut self) { (*self).x += 1; } } \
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
fn a_shorthand_shared_receiver_conflicts_with_a_live_exclusive_borrow() {
    let fixture = check_errors(
        "struct Point { x: i32 } \
         impl Point { func read(*self) -> i32 { (*self).x } } \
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
fn self_construction_preserves_borrowed_fields_and_moves() {
    check_clean(
        "struct Held<'a> { value: *'a i32 } \
         impl<'a> Held<'a> { \
             func new(value: *'a i32) -> Self { Self { value: value } } \
             func get(self) -> i32 { *self.value } \
         } \
         enum Mode { Idle, Code(i32), Named { value: i32 } } \
         impl Mode { \
             func idle() -> Self { Self::Idle } \
             func code(value: i32) -> Self { Self::Code(value) } \
             func named(value: i32) -> Self { Self::Named { value: value } } \
             func label(self) -> i32 { \
                 match self { \
                     Self::Idle => 0, \
                     Self::Code(value) => value, \
                     Self::Named { value } => value, \
                 } \
             } \
         } \
         func main() -> i32 { \
             let number = 41; \
             let held = Held::new(&number); \
             let left = held.get(); \
             let right = Mode::named(1).label(); \
             left + right \
         }",
    );
}

#[test]
fn self_construction_moves_each_field_once() {
    let fixture = check_errors(
        "struct Pair { left: i32, right: i32 } \
         impl Pair { \
             func make(left: i32, right: i32) -> Self { \
                 Self { left: left, right: right } \
             } \
         } \
         func consume(pair: Pair) -> i32 { pair.left + pair.right } \
         func f() -> i32 { \
             let pair = Pair::make(1, 2); \
             let value = consume(pair); \
             consume(pair) + value \
         }",
    );
    fixture.expect("E5005", "was moved");
}
