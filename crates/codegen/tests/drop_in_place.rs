//! Code generation for `core::ptr::drop_in_place` on sized and unsized
//! pointees.
//!
//! The program returns a distinct non-zero code for each failed order check,
//! so a failure names the shape whose glue is wrong.

mod support;

use seal_codegen::Emit;
use seal_session::OptLevel;
use support::{TempOutput, compile_with_core, run};

fn assert_returns(source: &str, expected: i32) {
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new("drop-in-place");
        compile_with_core(source, output.path(), Emit::Executable, opt_level, false)
            .unwrap_or_else(|error| panic!("compilation failed at {opt_level:?}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(expected),
            "the program returned the wrong value at {opt_level:?}"
        );
    }
}

#[test]
fn drop_in_place_drops_sized_values_and_slice_tails_in_order() {
    let source = "\
use core::ptr::drop_in_place;
use core::mem::forget;

static mut ORDER: i32 = 0;

struct Token { tag: i32 }

impl Drop for Token {
  func drop(self: *mut Token) {
    unsafe { ORDER = ORDER * 10 + (*self).tag; }
  }
}

struct Head<T: ?Sized> { head: Token, tail: T }

impl<T: ?Sized> Drop for Head<T> {
  func drop(self: *mut Head<T>) {
    unsafe { ORDER = ORDER * 10 + 9; }
  }
}

func main() -> i32 {
  let mut token = Token { tag: 7 };
  unsafe { drop_in_place(&mut token); }
  if unsafe { ORDER } != 7 { return 1; }
  forget(token);

  unsafe { ORDER = 0; }
  let mut sized = Head { head: Token { tag: 1 }, tail: Token { tag: 2 } };
  unsafe { drop_in_place(&mut sized); }
  if unsafe { ORDER } != 912 { return 2; }
  forget(sized);

  unsafe { ORDER = 0; }
  let mut value = Head {
    head: Token { tag: 1 },
    tail: [Token { tag: 2 }, Token { tag: 3 }],
  };
  let pointer: *mut Head<[Token]> = &mut value;
  unsafe { drop_in_place(pointer); }
  if unsafe { ORDER } != 9123 { return 3; }
  forget(value);
  0
}";
    assert_returns(source, 0);
}

#[test]
fn drop_in_place_reads_str_and_vtable_metadata_without_treating_bytes_as_elements() {
    let source = "\
use core::ptr::drop_in_place;
use core::mem::forget;

static mut ORDER: i32 = 0;
static mut POINTER_CALLS: i32 = 0;

struct Token { tag: i32 }

impl Drop for Token {
  func drop(self: *mut Token) {
    unsafe { ORDER = ORDER * 10 + (*self).tag; }
  }
}

trait Marked { func tag(self: *Self) -> i32; }

impl Marked for Token {
  func tag(self: *Token) -> i32 { (*self).tag }
}

struct Head<T: ?Sized> { head: Token, tail: T }

impl<T: ?Sized> Drop for Head<T> {
  func drop(self: *mut Head<T>) {
    unsafe { ORDER = ORDER * 10 + 9; }
  }
}

struct Plain<T: ?Sized> { head: i32, tail: T }

func once<T: ?Sized>(pointer: *mut T) -> *mut T {
  unsafe { POINTER_CALLS += 1; }
  pointer
}

func main() -> i32 {
  let mut text = Head { head: Token { tag: 1 }, tail: [115u8, 101u8] };
  let bytes: *raw mut Head<[u8]> = &mut text as *raw mut Head<[u8]>;
  let text_pointer: *raw mut Head<str> = bytes as *raw mut Head<str>;
  let pointer: *mut Head<str> = unsafe { raw_view(text_pointer) };
  unsafe { drop_in_place(pointer); }
  if unsafe { ORDER } != 91 { return 1; }
  forget(text);

  unsafe { ORDER = 0; }
  let mut dynamic = Head { head: Token { tag: 1 }, tail: Token { tag: 2 } };
  let pointer: *mut Head<dyn Marked> = &mut dynamic;
  unsafe { drop_in_place(pointer); }
  if unsafe { ORDER } != 912 { return 2; }
  forget(dynamic);

  unsafe { ORDER = 0; }
  let mut values = [Token { tag: 1 }, Token { tag: 2 }];
  let slice: *mut [Token] = &mut values;
  unsafe { drop_in_place(slice); }
  if unsafe { ORDER } != 12 { return 3; }
  forget(values);

  unsafe { ORDER = 0; }
  let mut object = Token { tag: 3 };
  let dynamic: *mut dyn Marked = &mut object;
  unsafe { drop_in_place(dynamic); }
  if unsafe { ORDER } != 3 { return 4; }
  forget(object);

  let mut plain = Plain { head: 1, tail: [4, 5] };
  let pointer: *mut Plain<[i32]> = &mut plain;
  unsafe { drop_in_place(once(pointer)); }
  if unsafe { POINTER_CALLS } != 1 { return 5; }
  forget(plain);
  0
}";
    assert_returns(source, 0);
}
