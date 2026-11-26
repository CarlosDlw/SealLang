// Associated types are chosen per implementation. These tests exercise both
// definition spellings, the shorthand and qualified projections, a trait-object
// binding, a `Copy` declaration, and a `?Sized` projection used as a struct
// tail.

trait Container {
  type Item;
  func first(self: *Self) -> Self::Item;
}

struct Numbers {
  value: i32,
}

impl Container for Numbers {
  type Item = i32;

  func first(self: *Numbers) -> i32 {
    (*self).value
  }
}

struct Byte {
  value: u8,
}

// The header spelling supplies the definition without a body item.
impl Container<Item = u8> for Byte {
  func first(self: *Byte) -> u8 {
    (*self).value
  }
}

func read<T: Container>(value: *T) -> T::Item {
  value.first()
}

func read_qualified<T: Container>(value: *T) -> <T as Container>::Item {
  value.first()
}

trait CopyContainer {
  type Item: Copy;
  func first(self: *Self) -> Self::Item;
}

struct Count {
  value: u8,
}

impl CopyContainer for Count {
  type Item = u8;

  func first(self: *Count) -> u8 {
    (*self).value
  }
}

func doubled<T: CopyContainer>(value: *T) -> T::Item {
  let item = value.first();
  let first = item;
  let second = item;
  first
}

trait Split {
  type Part: ?Sized;
}

struct Three {}

impl Split for Three {
  type Part = [i32; 3];
}

struct Slice {}

impl Split for Slice {
  type Part = [i32];
}

struct Prefix<T: Split> {
  head: i32,
  tail: T::Part,
}

func narrow(value: *Prefix<Three>) -> *Prefix<Slice> {
  value
}

@test func a_body_definition_chooses_the_item() {
  let numbers = Numbers { value: 7 };
  assert(read(&numbers) == 7);
  assert(read_qualified(&numbers) == 7);
}

@test func a_header_binding_chooses_the_item() {
  let byte = Byte { value: 9 };
  assert(read(&byte) == 9);
  assert(read_qualified(&byte) == 9);
}

@test func an_object_binding_dispatches() {
  let numbers = Numbers { value: 42 };
  let object: *dyn Container<Item = i32> = &numbers;
  assert(object.first() == 42);
}

@test func a_copy_projection_is_reused_by_value() {
  let count = Count { value: 21 };
  assert(doubled(&count) * 2 == 42);
}

@test func a_projection_tail_unsizes_and_reads_its_prefix() {
  let frame: Prefix<Three> = Prefix { head: 41, tail: [2, 3, 4] };
  let view = narrow(&frame);
  assert((*view).head == 41);
  assert(size_of_val(view) == 16);
}
