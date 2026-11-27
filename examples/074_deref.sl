// `Deref` and `DerefMut` give a type one canonical dereference target. The
// compiler uses that target for the `*` operator, for method and field lookup,
// and for reference coercions at expected-type boundaries.
// The documented result is 42.

struct Counter {
  value: i32,
}

impl Counter {
  func doubled(self: *Counter) -> i32 {
    (*self).value * 2
  }
}

struct Wrapper {
  counter: Counter,
}

// The shared protocol borrows the wrapper and returns a reference to its
// counter. `Target` is the type every implicit step resolves to.
impl Deref for Wrapper {
  type Target = Counter;

  func deref(self: *Wrapper) -> *Counter {
    &(*self).counter
  }
}

// The exclusive protocol must name the same `Target`; it only adds the
// `*mut Self` receiver used by writes and exclusive calls.
impl DerefMut for Wrapper {
  func deref_mut(self: *mut Wrapper) -> *mut Counter {
    &mut (*self).counter
  }
}

func read(counter: *Counter) -> i32 {
  counter.value
}

func main() -> i32 {
  let mut wrapper = Wrapper { counter: Counter { value: 20 } };
  let reference: *Wrapper = &wrapper;

  // A `*Wrapper` coerces to `*Counter` at the call boundary by following the
  // shared `Deref` step once.
  let before = read(reference);
  if before != 20 {
    return 1;
  }

  // A field write and the `*` operator both use `DerefMut` and need a writable
  // binding. `*wrapper` names the counter, not the wrapper.
  wrapper.value += 1;
  *wrapper = Counter { value: 21 };

  // A method call and a field read autodereference through the same target.
  if wrapper.value != 21 {
    return 2;
  }

  wrapper.doubled()
}
