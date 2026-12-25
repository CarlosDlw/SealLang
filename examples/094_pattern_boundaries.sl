// Binding a value as a whole always works; structural patterns apply only to
// aggregates and references with a defined shape. `str`, `dyn Trait`, function
// pointers, closures, opaque types, and raw pointers have no structural
// pattern, so this example binds them whole and uses an explicit operation
// instead of destructuring. The type checker rejects a structural pattern on
// each of those types; a custom DST prefix still destructures through a
// reference. The documented result is 42.

trait Named {
  func value(self: *Self) -> i32;
}

struct Token {
  value: i32,
}

impl Named for Token {
  func value(self: *Token) -> i32 {
    (*self).value
  }
}

struct View<T: ?Sized> {
  head: i32,
  tail: T,
}

func plus_one(value: i32) -> i32 {
  value + 1
}

func read_raw(pointer: *raw i32) -> i32 {
  unsafe { *pointer }
}

func read_dyn(named: *dyn Named) -> i32 {
  named.value()
}

func read_view(view: *View<[i32]>) -> i32 {
  let View { head, ref tail } = view;
  head + tail[0]
}

func main() -> i32 {
  let value = 40;
  let pointer: *raw i32 = &value as *raw i32;
  let bound_pointer = pointer;
  if read_raw(bound_pointer) != 40 {
    return 1;
  }

  let function: func(i32) -> i32 = plus_one;
  if function(41) != 42 {
    return 2;
  }

  let closure = |item: i32| item + 1;
  if closure(41) != 42 {
    return 3;
  }

  let text: *str = "seal";
  let bound_text = text;
  if bound_text.len() != 4 || bound_text != "seal" {
    return 4;
  }

  let token = Token { value: 42 };
  let named: *dyn Named = &token;
  let bound_named = named;
  if read_dyn(bound_named) != 42 {
    return 5;
  }

  let storage = View { head: 40, tail: [2, 3] };
  let view: *View<[i32]> = &storage;
  let bound_view = view;
  if read_view(bound_view) != 42 {
    return 6;
  }

  42
}
