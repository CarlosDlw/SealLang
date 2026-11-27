// Owning unsizing rebuilds a sized wrapper whose one pointer field gains
// length or vtable metadata. The wrapper still owns the pointee; this example
// uses test-local wrapper types and never claims a `Box` API.
// The documented result is 42.

static mut DROPS: i32 = 0;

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

// The changed field is the owning raw pointer. Every sibling stays identical.
struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

// `Owner` reaches the pointer through a nested `Ptr`, so its plan has two
// wrapper levels before the terminal.
struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

// A copyable wrapper has no destructor. Converting it copies the pointer value
// and leaves the source usable.
struct Shared<T: ?Sized> {
  raw: *raw mut T,
}

struct Frame<T: ?Sized> {
  head: i32,
  tail: T,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Shared<U>> for Shared<T> {}

impl<T: ?Sized> Copy for Shared<T> {}

impl<T: ?Sized> Drop for Owner<T> {
  func drop(self: *mut Owner<T>) {
    unsafe { DROPS = DROPS + 1; }
  }
}

func slice_len(value: Owner<[i32]>) -> usize {
  unsafe { value.pointer.raw.len() }
}

func object_value(value: Owner<dyn Meter>) -> i32 {
  let object = unsafe { raw_view(value.pointer.raw) };
  object.value()
}

func main() -> i32 {
  // Array-to-slice terminal: the data address is preserved and the length is
  // appended. `state` is copied, and the source is not dropped separately.
  let mut values: [i32; 3] = [10, 20, 30];
  unsafe { DROPS = 0; }
  {
    let sized = Owner {
      pointer: Ptr { raw: &mut values as *raw mut [i32; 3] },
      state: 9,
    };
    let converted: Owner<[i32]> = sized;
    if converted.state != 9 { return 1; }
    if unsafe { converted.pointer.raw.len() } != 3 { return 2; }
    if unsafe { (*converted.pointer.raw)[1] } != 20 { return 3; }
    if slice_len(converted) != 3 { return 4; }
  };
  if unsafe { DROPS } != 1 { return 5; }

  // Concrete-to-trait-object terminal: the vtable is selected from the
  // concrete pointee, and dynamic dispatch goes through the converted wrapper.
  let mut first = First { value: 4 };
  let mut second = Second { value: 6 };
  unsafe { DROPS = 0; }
  {
    let first_sized: Owner<First> = Owner {
      pointer: Ptr { raw: &mut first as *raw mut First },
      state: 1,
    };
    let first_owner: Owner<dyn Meter> = first_sized;
    if object_value(first_owner) != 4 { return 6; }
  };
  if unsafe { DROPS } != 1 { return 7; }

  let second_sized: Owner<Second> = Owner {
    pointer: Ptr { raw: &mut second as *raw mut Second },
    state: 2,
  };
  let second_owner: Owner<dyn Meter> = second_sized;
  if object_value(second_owner) != 16 { return 8; }

  // Custom-DST terminal: the nested `Frame` tail supplies the length, and the
  // plan keeps the prefix and the converted pointer in sync.
  let mut frame = Frame { head: 7, tail: [10, 20, 30] };
  let frame_pointer: *raw mut Frame<[i32; 3]> =
    &mut frame as *raw mut Frame<[i32; 3]>;
  unsafe { DROPS = 0; }
  {
    let sized: Owner<Frame<[i32; 3]>> = Owner {
      pointer: Ptr { raw: frame_pointer },
      state: 5,
    };
    let converted: Owner<Frame<[i32]>> = sized;
    if converted.state != 5 { return 9; }
    if unsafe { converted.pointer.raw.len() } != 3 { return 10; }
    if unsafe { (*converted.pointer.raw).head } != 7 { return 11; }
    if unsafe { (*converted.pointer.raw).tail[2] } != 30 { return 12; }
  };
  if unsafe { DROPS } != 1 { return 13; }

  // A `Copy` wrapper is duplicated, not moved, and both converted copies keep
  // the same metadata.
  let mut copy_values: [i32; 2] = [1, 2];
  let shared = Shared { raw: &mut copy_values as *raw mut [i32; 2] };
  let left: Shared<[i32]> = shared;
  let right: Shared<[i32]> = shared;
  if unsafe { left.raw.len() } != 2 { return 14; }
  if unsafe { right.raw.len() } != 2 { return 15; }
  if unsafe { (*left.raw)[0] } != 1 { return 16; }
  if unsafe { (*right.raw)[1] } != 2 { return 17; }

  42
}
