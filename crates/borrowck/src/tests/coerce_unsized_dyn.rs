//! Loan behavior around an owning unsizing move.

use super::support::{check_clean, check_errors};

const WRAPPERS: &str = "\
trait Shape {
  func area(self: *Self) -> i32;
}

struct Circle {
  radius: i32,
}

impl Shape for Circle {
  func area(self: *Circle) -> i32 { (*self).radius }
}

struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}
";

#[test]
fn a_target_field_borrow_keeps_the_converted_wrapper_alive() {
    let source = format!(
        "{WRAPPERS}\
         func convert(value: Owner<Circle>) -> i32 {{\
           let converted: Owner<dyn Shape> = value;\
           let state = &converted.state;\
           *state\
         }}"
    );
    check_clean(&source);
}

#[test]
fn moving_the_wrapper_while_a_field_view_is_live_is_rejected() {
    let source = format!(
        "{WRAPPERS}\
         func convert(value: Owner<Circle>) -> i32 {{\
           let state = &value.state;\
           let converted: Owner<dyn Shape> = value;\
           converted.state + *state\
         }}"
    );
    let fixture = check_errors(&source);
    fixture.expect("E5002", "because it is borrowed");
}
