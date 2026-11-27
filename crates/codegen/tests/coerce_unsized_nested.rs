//! End-to-end owning unsizing for nested, custom-DST, and `Copy` wrappers.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

fn run_at(name: &str, source: &str, opt_level: OptLevel) -> i32 {
    let output = TempOutput::new(name);
    match compile(source, output.path(), Emit::Executable, opt_level, false) {
        Ok(()) => run(output.path())
            .code()
            .unwrap_or_else(|| panic!("{name} terminated without an exit code")),
        Err(error) => panic!("{name} failed to compile: {error:?}"),
    }
}

fn run_both_levels(name: &str, source: &str) {
    assert_eq!(run_at(&format!("{name}-o0"), source, OptLevel::O0), 0);
    assert_eq!(run_at(&format!("{name}-o2"), source, OptLevel::O2), 0);
}

const NESTED_PROGRAM: &str = "\
static mut DROPS: i32 = 0;

struct Marker {}

struct Layer<T: ?Sized> {
  raw: *raw mut T,
  marker: Marker,
  state: i32,
}

struct Outer<T: ?Sized> {
  layer: Layer<T>,
  tail: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Layer<U>> for Layer<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Outer<U>> for Outer<T> {}

impl<T: ?Sized> Drop for Outer<T> {
  func drop(self: *mut Outer<T>) {
    unsafe { DROPS = DROPS + 1; }
  }
}

func make(values: *mut [i32; 3]) -> Outer<[i32; 3]> {
  Outer {
    layer: Layer {
      raw: values as *raw mut [i32; 3],
      marker: Marker {},
      state: 11,
    },
    tail: 22,
  }
}

func convert(values: *mut [i32; 3]) -> i32 {
  let sized = make(values);
  let converted: Outer<[i32]> = sized;
  if converted.layer.state != 11 { return 1; }
  if converted.tail != 22 { return 2; }
  if unsafe { converted.layer.raw.len() } != 3 { return 3; }
  if unsafe { (*converted.layer.raw)[2] } != 30 { return 4; }
  0
}

func main() -> i32 {
  let mut values: [i32; 3] = [10, 20, 30];
  unsafe { DROPS = 0; }
  let result = convert(&mut values);
  if result != 0 { return result; }
  if unsafe { DROPS } != 1 { return 5; }
  0
}
";

const CUSTOM_DST_PROGRAM: &str = "\
struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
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

func main() -> i32 {
  let mut boxed = SliceBox { head: 7, tail: [10, 20, 30] };
  let raw: *raw mut SliceBox<[i32; 3]> =
    &mut boxed as *raw mut SliceBox<[i32; 3]>;
  let sized = Owner { pointer: Ptr { raw: raw }, state: 9 };
  let converted: Owner<SliceBox<[i32]>> = sized;
  if converted.state != 9 { return 1; }
  if unsafe { (*converted.pointer.raw).head } != 7 { return 2; }
  if unsafe { converted.pointer.raw.len() } != 3 { return 3; }
  if unsafe { (*converted.pointer.raw).tail[1] } != 20 { return 4; }
  0
}
";

const GENERIC_PROGRAM: &str = "\
trait Meter {
  func value(self: *Self) -> i32;
}

struct First { value: i32 }
struct Second { value: i32 }

impl Meter for First {
  func value(self: *First) -> i32 { (*self).value }
}

impl Meter for Second {
  func value(self: *Second) -> i32 { (*self).value + 10 }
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

func convert<T: Meter>(value: Owner<T>) -> Owner<dyn Meter> {
  value
}

func main() -> i32 {
  let mut first = First { value: 4 };
  let mut second = Second { value: 6 };
  let first_owner: Owner<dyn Meter> = convert(Owner {
    pointer: Ptr { raw: &mut first as *raw mut First },
    state: 1,
  });
  let second_owner: Owner<dyn Meter> = convert(Owner {
    pointer: Ptr { raw: &mut second as *raw mut Second },
    state: 2,
  });
  let first_object = unsafe { raw_view(first_owner.pointer.raw) };
  let second_object = unsafe { raw_view(second_owner.pointer.raw) };
  if first_object.value() != 4 { return 1; }
  if second_object.value() != 16 { return 2; }
  if first_owner.state != 1 { return 3; }
  if second_owner.state != 2 { return 4; }
  0
}
";

const COPY_PROGRAM: &str = "\
struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized> Copy for Ptr<T> {}

impl<T: ?Sized> Copy for Owner<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}

func main() -> i32 {
  let mut values: [i32; 3] = [10, 20, 30];
  let sized = Owner {
    pointer: Ptr { raw: &mut values as *raw mut [i32; 3] },
    state: 7,
  };
  let first: Owner<[i32]> = sized;
  let second: Owner<[i32]> = sized;
  if sized.state != 7 { return 1; }
  if first.state != 7 { return 2; }
  if second.state != 7 { return 3; }
  if unsafe { first.pointer.raw.len() } != 3 { return 4; }
  if unsafe { second.pointer.raw.len() } != 3 { return 5; }
  0
}
";

#[test]
fn a_nested_wrapper_with_a_zero_sized_sibling_drops_once() {
    run_both_levels("coerce-unsized-nested", NESTED_PROGRAM);
}

#[test]
fn a_custom_dst_terminal_keeps_its_tail_metadata() {
    run_both_levels("coerce-unsized-custom-dst", CUSTOM_DST_PROGRAM);
}

#[test]
fn a_generic_pointee_dispatches_per_instance() {
    run_both_levels("coerce-unsized-generic", GENERIC_PROGRAM);
}

#[test]
fn a_copy_wrapper_is_copied_and_stays_usable() {
    run_both_levels("coerce-unsized-copy", COPY_PROGRAM);
}
