//! Inner documentation comment.
/// Outer documentation comment.
module app::util;

use root::core::option::Option;
use root::core::option::{Option as Maybe, Some as Present};
use module::nested::Item;
public use root::core::option::{Option, Some as Present};
internal use app::util::Point as Vec2;

cfg(feature("extra")) use app::extra::Helper;
cfg(target.os == "linux" && !test) public func platform() -> i32 { 1 }

public struct Point {
  public x: i32,
  private y: i32,
  deprecated(since: "0.3.0", replacement: "y") legacy_y: i32,
}

internal struct Pair<T: Copy + ?Sized>(T, T);

public enum Option<T> {
  Some(T),
  None,
  deprecated(since: "0.2.0", note: "use Some") Legacy(T),
  Multi(T, Point),
  Pair { public x: i32, deprecated(since: "0.4.0") y: i32 },
}

public trait Shape {
  func area(self: *Shape) -> i32;
  func name(self: *Shape) -> *str;
}

impl Shape for Point {
  func area(self: *Shape) -> i32 { 0 }
  func name(self: *Shape) -> *str { "point" }
}

func first<'a>(view: *'a i32) -> *'a i32 {
  view
}

trait Fetch<'a> {
  func get(self: *'a Self) -> *'a i32;
}

func apply(callback: for<'a> func(*'a i32) -> *'a i32, value: *i32) -> i32 {
  *callback(value)
}

func a_view_of_a_static() -> *'static i32 {
  static VALUE: i32 = 7;
  &VALUE
}

func read(object: *dyn Fetch<'static> + 'static) -> *'static i32 {
  object.get()
}

type Callback = unsafe func(i32, *raw u8) -> i32;
type Buffer = [u8; 16];

const LIMIT: usize = 16usize;
static mut COUNTER: i32 = 0i32;

const func constant_answer() -> i32 { 42 }
unsafe func dangerous(pointer: *raw u8) -> i32 { 0 }
private func hidden() -> i32 { 0 }

func as_shape(shape: dyn Shape) -> i32 { 0 }

@test
func attribute_entry() {}

@bench
func attribute_benchmark_entry() {}

@cfg(target.os == "linux")
@deprecated(since: "0.2.0", replacement: "attribute_entry")
func attribute_conditioned_entry() {}

@derive(Copy, Clone)
func attribute_arguments() {}

test func read<T: ?Sized + Copy>(value: *T, callback: func(i32) -> i32) -> i32 where T: Sized {
  let mut total = 0i32;
  let text = c"seal\n";
  let raw = "plain\ttext";
  let character = 's';
  let hex = 0xFFu32;
  let binary = 0b1010u8;
  let octal = 0o755i32;
  let decimal = 1_000i64;
  let float = 1.25f64;
  let closure = move |item: i32| item + 1;
  let inferred = |value: i32| value * 2;
  let pointer: *raw mut u8 = &mut total as *raw mut u8;
  let callback: *raw extern "c" func(i32) -> i32 = 0 as *raw extern "c" func(i32) -> i32;
  let owned = raw_view(&total);
  let nil = 0 as *raw mut c_void;
  let flag = !true || false && true;
  let shifted = 1u32 << 2u32;
  let masked = 0xFFu8 & 0x0Fu8;
  let toggled = 0u8 ^ 1u8;

  if total == 0 {
    total = 1;
  } else if total < LIMIT {
    total += 1;
  } else {
    total -= 1;
  }

  while total > 0 && total <= LIMIT {
    total = total - 1;
    if total == 3 { break; }
    if total == 2 { continue; }
    if !flag { return 0; }
  }

  for item in 0..LIMIT {
    if item == 3 { break; }
  }

  if let Option::Some(value) = Option::Some(total) {
    total = value;
  }

  while let Option::Some(value) = Option::Some(0) {
    total = value;
    break;
  }

  match Option::Some(total) {
    Option::Some(inner) if inner > 0 => inner,
    Option::None => 0,
    Option::Legacy(value) @ 1..=9 => value,
    _ => -1,
  }
}

extern "c" {
  link "m";
  func abs(value: c_int) -> c_int;
  func absolute(value: i32) -> i32 link_name "abs";
  func snprintf(buffer: *raw mut u8, size: usize, format: *raw u8, ...) -> c_int;
  static errno: c_int;
  static mut counter: *raw mut c_int;
}

extern struct CPoint { x: c_int, y: c_int }
extern type File;

export "c" func add(a: i32, b: i32) -> i32 { a + b }

bench func parse_document() -> i32 {
  let buffer = [0u8; 16];
  let slice = &buffer[0..4];
  let value = unsafe { abs(-41) };
  0
}

func destructures((left, right): (i32, i32)) -> i32 {
  let (first, ref second) = (left, right);
  let Some(value) = Some(*second) else { return first; };
  let closure = |(a, ref mut b): (i32, i32)| a + *b;
  first + value + closure((left, right))
}
