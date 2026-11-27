//! Owning-wrapper unsizing across lowering, code generation, and execution.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

fn build_and_run(name: &str, source: &str) -> i32 {
    let output = TempOutput::new(name);
    match compile(source, output.path(), Emit::Executable, OptLevel::O0, false) {
        Ok(()) => run(output.path())
            .code()
            .unwrap_or_else(|| panic!("{name} terminated without an exit code")),
        Err(error) => panic!("{name} failed to compile: {error:?}"),
    }
}

fn build_and_run_o2(name: &str, source: &str) -> i32 {
    let output = TempOutput::new(name);
    match compile(source, output.path(), Emit::Executable, OptLevel::O2, false) {
        Ok(()) => run(output.path())
            .code()
            .unwrap_or_else(|| panic!("{name} terminated without an exit code")),
        Err(error) => panic!("{name} failed to compile: {error:?}"),
    }
}

const PROGRAM: &str = "\
static mut DROPS: i32 = 0;

struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}

impl<T: ?Sized> Drop for Owner<T> {
  func drop(self: *mut Owner<T>) {
    unsafe { DROPS = DROPS + 1; }
  }
}

func make(values: *mut [i32; 3]) -> Owner<[i32; 3]> {
  Owner { pointer: Ptr { raw: values as *raw mut [i32; 3] }, state: 7 }
}

func first(value: Owner<[i32]>) -> i32 {
  unsafe { (*value.pointer.raw)[0] }
}

func total(value: Owner<[i32]>) -> i32 {
  let state = value.state;
  first(value) + state
}

func by_return(values: *mut [i32; 3]) -> Owner<[i32]> {
  make(values)
}

func main() -> i32 {
  let mut values: [i32; 3] = [10, 20, 30];

  let sized = make(&mut values);
  let let_bound: Owner<[i32]> = sized;
  if let_bound.state != 7 { return 1; }
  if unsafe { let_bound.pointer.raw.len() } != 3 { return 2; }
  if unsafe { (*let_bound.pointer.raw)[0] } != 10 { return 3; }
  if unsafe { (*let_bound.pointer.raw)[2] } != 30 { return 4; }

  if total(make(&mut values)) != 17 { return 5; }

  let returned = by_return(&mut values);
  if returned.state != 7 { return 6; }
  if unsafe { (*returned.pointer.raw)[1] } != 20 { return 7; }

  unsafe { DROPS = 0; }
  {
    let scoped = make(&mut values);
    let converted: Owner<[i32]> = scoped;
    if converted.state != 7 { return 8; }
  };
  if unsafe { DROPS } != 1 { return 9; }

  0
}
";

const TRAIT_OBJECT_PROGRAM: &str = "\
static mut DROPS: i32 = 0;

trait Meter {
  type Item;
  func value(self: *Self) -> Self::Item;
}

struct Concrete { value: i32 }

impl Meter for Concrete {
  type Item = i32;
  func value(self: *Concrete) -> i32 { (*self).value }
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

impl<T: ?Sized> Drop for Owner<T> {
  func drop(self: *mut Owner<T>) {
    unsafe { DROPS = DROPS + 1; }
  }
}

func convert(pointer: *raw mut Concrete) -> Owner<dyn Meter<Item = i32>> {
  let sized = Owner { pointer: Ptr { raw: pointer }, state: 7 };
  sized
}

func main() -> i32 {
  let mut concrete = Concrete { value: 35 };
  unsafe { DROPS = 0; }
  {
    let converted = convert(&mut concrete as *raw mut Concrete);
    if converted.state != 7 { return 1; }
    let object = unsafe { raw_view(converted.pointer.raw) };
    if object.value() != 35 { return 2; }
  };
  if unsafe { DROPS } != 1 { return 3; }
  0
}
";

#[test]
fn an_owning_wrapper_dispatches_to_a_trait_object_at_o0_and_o2() {
    assert_eq!(
        build_and_run("coerce-unsized-dyn-o0", TRAIT_OBJECT_PROGRAM),
        0
    );
    assert_eq!(
        build_and_run_o2("coerce-unsized-dyn-o2", TRAIT_OBJECT_PROGRAM),
        0
    );
}

#[test]
fn an_owning_wrapper_unsizes_at_o0() {
    assert_eq!(build_and_run("coerce-unsized-o0", PROGRAM), 0);
}

#[test]
fn an_owning_wrapper_unsizes_at_o2() {
    assert_eq!(build_and_run_o2("coerce-unsized-o2", PROGRAM), 0);
}
