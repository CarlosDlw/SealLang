// A trait may declare an associated type, and each implementation chooses the
// concrete type it stands for. A generic body names the associated type through
// its bound (`T::Item`), a trait object states it as a binding
// (`*dyn Container<Item = i32>`), and monomorphization replaces every
// projection with the chosen type before layout and code generation.
// The documented result is 42.

trait Container {
  type Item;

  func first(self: *Self) -> Self::Item;

  // A default body may name the associated type too; on a concrete type the
  // call becomes the implementation's own function.
  func doubled(self: *Self) -> Self::Item {
    self.first()
  }
}

struct Numbers {
  value: i32,
}

impl Container for Numbers {
  // The implementation writes the concrete type where the trait declares the
  // projection. The signature of `first` is accepted because it normalizes to
  // the same type.
  type Item = i32;

  func first(self: *Numbers) -> i32 {
    (*self).value
  }
}

// The return type is a projection through the bound. The generic body cannot
// use it as a number, because nothing there says which type it is; the caller
// sees the chosen type once the instance is concrete.
func twice<T: Container>(value: *T) -> <T as Container>::Item {
  value.doubled()
}

// A trait object binds the associated type, so the vtable is complete and the
// virtual call reads a value of the type the object promises.
func through_object(value: *dyn Container<Item = i32>) -> i32 {
  value.doubled()
}

func main() -> i32 {
  let numbers = Numbers { value: 2 };
  let object: *dyn Container<Item = i32> = &numbers;
  twice(&numbers) * 20 + through_object(object)
}
