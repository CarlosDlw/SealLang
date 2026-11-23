// A relaxed type parameter fixes only what every pointer shares: the pointee is
// reached through the pointer. Each instance chooses the pointer's shape and
// the operations the body may perform. A sized pointee keeps one word, while a
// string, a slice, and a trait object add a metadata word. The program has no
// allocation and exits with the documented status 42.

struct Handle<T: ?Sized> {
  pointer: *raw T,
}

trait Area {
  func area(self: *Self) -> i32;
}

struct Square {
  side: i32,
}

impl Area for Square {
  func area(self: *Square) -> i32 {
    (*self).side * (*self).side
  }
}

// Copying, returning, and taking the address are always legal: they read the
// pointer value and never inspect the pointee's metadata.
func keep<T: ?Sized>(pointer: *T) -> *T {
  pointer
}

func keep_raw<T: ?Sized>(pointer: *raw T) -> *raw T {
  pointer
}

func address<T: ?Sized>(pointer: *raw T) -> usize {
  pointer.addr()
}

// The size is fixed per instance: one word for a sized pointee and two for a
// string, a slice, or a trait object.
func pointer_words<T: ?Sized>() -> usize {
  size_of::<*T>()
}

// A generic aggregate that stores the pointer is sized in every instance, even
// when the pointee itself is unsized.
func handle_words<T: ?Sized>() -> usize {
  size_of::<Handle<T>>()
}

// A trait bound combines with the relaxation. A concrete instance dispatches
// statically; a trait object dispatches through its vtable.
func area_of<T: ?Sized + Area>(pointer: *T) -> i32 {
  pointer.area()
}

func area_of_mut<T: ?Sized + Area>(pointer: *mut T) -> i32 {
  pointer.area()
}

func main() -> i32 {
  let word = size_of::<usize>();

  // A sized pointee keeps the one-word shape.
  if pointer_words::<i32>() != word { return 1; }

  // A string and a slice add a length; a trait object adds a vtable.
  if pointer_words::<str>() != 2 * word { return 2; }
  if pointer_words::<[i32]>() != 2 * word { return 3; }
  if pointer_words::<dyn Area>() != 2 * word { return 4; }

  // The aggregate is sized because it stores the pointer, not the pointee.
  if handle_words::<i32>() != word { return 5; }
  if handle_words::<str>() != 2 * word { return 6; }

  // The same generic body accepts all three unsized pointees.
  let text: *str = "seal";
  if keep(text).len() != 4 { return 7; }
  let values = [3, 5, 7, 11];
  let numbers: *[i32] = &values[..];
  if keep(numbers).len() != 4 { return 8; }

  // A concrete instance dispatch is resolved statically.
  let square = Square { side: 3 };
  if area_of(&square) != 9 { return 9; }

  // A trait object passes through the same generic function, and the call
  // resolves through the receiver's vtable.
  let object: *dyn Area = &square;
  if area_of(object) != 9 { return 10; }

  // An exclusive pointer keeps the same contract.
  let mut mutable = Square { side: 5 };
  let mutable_object: *mut dyn Area = &mut mutable;
  if area_of_mut(mutable_object) != 25 { return 11; }

  // The aggregate stores a two-word string pointer and a one-word sized
  // pointer; the generic body cannot tell the difference until instantiation.
  let owned: Handle<str> = Handle { pointer: "seal" as *raw str };
  if owned.pointer.len() != 4 { return 12; }
  let number = 7;
  let held: Handle<i32> = Handle { pointer: &number as *raw i32 };
  if unsafe { keep_raw(held.pointer).read() } != 7 { return 13; }
  if address(held.pointer) != address(keep_raw(held.pointer)) { return 14; }

  42
}
