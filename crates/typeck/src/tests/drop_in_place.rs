//! Type checking for the core-private `__drop_in_place` intrinsic.

use super::support::{Fixture, check_core_clean};

fn check_core_errors(source: &str) -> (Fixture, seal_hir::Hir) {
    let fixture = Fixture::new(source);
    let (hir, _results) = fixture.check_in_package("core", 64);
    (fixture, hir)
}

#[test]
fn every_supported_pointee_shape_is_accepted() {
    let source = "\
struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
}

trait Show {
  func show(self: *Self) -> i32;
}

impl Show for i32 {
  func show(self: *i32) -> i32 { *self }
}

public unsafe func drop_in_place<T: ?Sized>(pointer: *mut T) {
  __drop_in_place(pointer);
}

func sized(pointer: *mut i32) { __drop_in_place(pointer); }
func text(pointer: *mut str) { __drop_in_place(pointer); }
func slice(pointer: *mut [i32]) { __drop_in_place(pointer); }
func object(pointer: *mut dyn Show) { __drop_in_place(pointer); }
func custom(pointer: *mut SliceBox<[i32]>) { __drop_in_place(pointer); }
func generic<T: ?Sized>(pointer: *mut T) { __drop_in_place(pointer); }
";
    check_core_clean(source);
}

#[test]
fn a_shared_reference_is_rejected() {
    let source = "\
func bad(pointer: *i32) {
  __drop_in_place(pointer);
}
";
    let (fixture, _hir) = check_core_errors(source);
    fixture.expect("E3075", "exclusive reference");
}

#[test]
fn a_const_function_cannot_drop_in_place() {
    let source = "\
const func bad<T: ?Sized>(pointer: *mut T) {
  __drop_in_place(pointer);
}
";
    let (fixture, _hir) = check_core_errors(source);
    fixture.expect("E4018", "non-`const`");
}

#[test]
fn a_non_pointer_value_is_rejected() {
    let source = "\
func bad(value: i32) {
  __drop_in_place(value);
}
";
    let (fixture, _hir) = check_core_errors(source);
    fixture.expect("E3075", "exclusive reference");
}
