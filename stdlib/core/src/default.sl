module default;

/// A type with a canonical default value.
///
/// `Default` is implemented by the scalar types, `Option<T>`, `MaybeUninit<T>`,
/// `ManuallyDrop<T>` when `T: Default`, tuples, and the empty string and null
/// raw pointers. A user type implements the trait explicitly:
///
/// ```seal
/// struct Config {
///   retries: u32,
/// }
///
/// impl Default for Config {
///   func default() -> Config {
///     Config { retries: 3 }
///   }
/// }
/// ```
///
/// The supported call forms are `Type::default()` on a concrete type and
/// `T::default()` inside a generic function with `T: Default`. The trait name
/// itself is not a type, so the qualified `Default::default()` spelling is not
/// accepted by the current language.
public trait Default {
  /// Returns the canonical default value for `Self`.
  func default() -> Self;
}

impl Default for () {
  func default() -> () {
    ()
  }
}

impl Default for bool {
  func default() -> bool {
    false
  }
}

impl Default for char {
  func default() -> char {
    '\0'
  }
}

impl Default for i8 {
  func default() -> i8 {
    0
  }
}

impl Default for i16 {
  func default() -> i16 {
    0
  }
}

impl Default for i32 {
  func default() -> i32 {
    0
  }
}

impl Default for i64 {
  func default() -> i64 {
    0
  }
}

impl Default for i128 {
  func default() -> i128 {
    0
  }
}

impl Default for isize {
  func default() -> isize {
    0
  }
}

impl Default for u8 {
  func default() -> u8 {
    0
  }
}

impl Default for u16 {
  func default() -> u16 {
    0
  }
}

impl Default for u32 {
  func default() -> u32 {
    0
  }
}

impl Default for u64 {
  func default() -> u64 {
    0
  }
}

impl Default for u128 {
  func default() -> u128 {
    0
  }
}

impl Default for usize {
  func default() -> usize {
    0
  }
}

impl Default for f32 {
  func default() -> f32 {
    0.0f32
  }
}

impl Default for f64 {
  func default() -> f64 {
    0.0f64
  }
}
