module fmt;

use option::Option;
use result::Result;

/// Returns the low `bits` bits of `value`.
func low_bits(value: u128, bits: usize) -> u128 {
  if bits >= 128 {
    value
  } else {
    value & ((1u128 << (bits as u128)) - 1u128)
  }
}

/// Accepts the layout parameters an integer presentation supports.
func integer_supports(spec: Spec) -> bool {
  match spec.precision {
    Option::Some(_) => false,
    Option::None => true,
  }
}

/// Accepts the layout parameters a radix presentation supports.
func radix_supports(spec: Spec) -> bool {
  let precision_ok = match spec.precision {
    Option::Some(_) => false,
    Option::None => true,
  };
  match spec.sign {
    Sign::Default => precision_ok,
    Sign::Plus => false,
    Sign::Space => false,
  }
}

/// Accepts the layout parameters text supports.
func text_supports(spec: Spec) -> bool {
  if spec.zero || spec.alternate {
    return false;
  }
  match spec.sign {
    Sign::Default => true,
    Sign::Plus => false,
    Sign::Space => false,
  }
}

/// Accepts the layout parameters a scalar character supports.
func char_supports(spec: Spec) -> bool {
  match spec.precision {
    Option::Some(_) => false,
    Option::None => text_supports(spec),
  }
}

/// Accepts the layout parameters a container presentation supports.
///
/// Containers own their delimiters and indentation, so zero padding, an
/// explicit sign, and a text precision have no meaning.
func container_supports(spec: Spec) -> bool {
  let mut supported = !spec.zero;
  match spec.precision {
    Option::Some(_) => supported = false,
    Option::None => {}
  }
  match spec.sign {
    Sign::Default => {}
    Sign::Plus => supported = false,
    Sign::Space => supported = false,
  }
  supported
}

impl Format<Human> for bool {
  func fmt(self: *bool, f: *mut Formatter) -> Result<(), Error> {
    f.boolean(*self)
  }

  func supports(self: *bool, spec: Spec) -> bool {
    match spec.precision {
      Option::Some(_) => false,
      Option::None => text_supports(spec),
    }
  }

  func kind(self: *bool) -> ValueKind {
    ValueKind::Bool
  }

  func scalar(self: *bool) -> Option<Scalar> {
    Option::Some(Scalar::Bool(*self))
  }
}

impl Format<Developer> for bool {
  func fmt(self: *bool, f: *mut Formatter) -> Result<(), Error> {
    f.boolean(*self)
  }

  func supports(self: *bool, spec: Spec) -> bool {
    match spec.precision {
      Option::Some(_) => false,
      Option::None => text_supports(spec),
    }
  }

  func kind(self: *bool) -> ValueKind {
    ValueKind::Bool
  }

  func scalar(self: *bool) -> Option<Scalar> {
    Option::Some(Scalar::Bool(*self))
  }
}

impl Format<Human> for char {
  func fmt(self: *char, f: *mut Formatter) -> Result<(), Error> {
    f.character(*self)
  }

  func supports(self: *char, spec: Spec) -> bool {
    char_supports(spec)
  }

  func kind(self: *char) -> ValueKind {
    ValueKind::Char
  }

  func scalar(self: *char) -> Option<Scalar> {
    Option::Some(Scalar::Char(*self))
  }
}

impl Format<Developer> for char {
  func fmt(self: *char, f: *mut Formatter) -> Result<(), Error> {
    f.char_debug(*self)
  }

  func supports(self: *char, spec: Spec) -> bool {
    char_supports(spec)
  }

  func kind(self: *char) -> ValueKind {
    ValueKind::Char
  }

  func scalar(self: *char) -> Option<Scalar> {
    Option::Some(Scalar::Char(*self))
  }
}

impl Format<Human> for () {
  func fmt(self: *(), f: *mut Formatter) -> Result<(), Error> {
    f.unit()
  }

  func supports(self: *(), spec: Spec) -> bool {
    match spec.precision {
      Option::Some(_) => false,
      Option::None => text_supports(spec),
    }
  }

  func kind(self: *()) -> ValueKind {
    ValueKind::Opaque
  }
}

impl Format<Developer> for () {
  func fmt(self: *(), f: *mut Formatter) -> Result<(), Error> {
    f.unit()
  }

  func supports(self: *(), spec: Spec) -> bool {
    match spec.precision {
      Option::Some(_) => false,
      Option::None => text_supports(spec),
    }
  }

  func kind(self: *()) -> ValueKind {
    ValueKind::Opaque
  }
}

/// Defines every signed integer presentation for one width.
macro signed_integer -> item {
  ($ty:ty, $bits:expr) => {
    impl Format<Human> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.integer((*self) as i128, $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        integer_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Int
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Int((*self) as i128))
      }
    }

    impl Format<Developer> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.integer((*self) as i128, $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        integer_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Int
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Int((*self) as i128))
      }
    }

    impl Format<Binary> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.binary(low_bits((*self) as u128, $bits), $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        radix_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Int
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Int((*self) as i128))
      }
    }

    impl Format<Octal> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.octal(low_bits((*self) as u128, $bits), $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        radix_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Int
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Int((*self) as i128))
      }
    }

    impl Format<LowerHex> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.lower_hex(low_bits((*self) as u128, $bits), $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        radix_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Int
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Int((*self) as i128))
      }
    }

    impl Format<UpperHex> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.upper_hex(low_bits((*self) as u128, $bits), $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        radix_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Int
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Int((*self) as i128))
      }
    }
  }
}

/// Defines every unsigned integer presentation for one width.
macro unsigned_integer -> item {
  ($ty:ty, $bits:expr) => {
    impl Format<Human> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.unsigned((*self) as u128, $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        integer_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Uint
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Uint((*self) as u128))
      }
    }

    impl Format<Developer> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.unsigned((*self) as u128, $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        integer_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Uint
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Uint((*self) as u128))
      }
    }

    impl Format<Binary> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.binary((*self) as u128, $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        radix_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Uint
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Uint((*self) as u128))
      }
    }

    impl Format<Octal> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.octal((*self) as u128, $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        radix_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Uint
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Uint((*self) as u128))
      }
    }

    impl Format<LowerHex> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.lower_hex((*self) as u128, $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        radix_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Uint
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Uint((*self) as u128))
      }
    }

    impl Format<UpperHex> for $ty {
      func fmt(self: *$ty, f: *mut Formatter) -> Result<(), Error> {
        f.upper_hex((*self) as u128, $bits)
      }

      func supports(self: *$ty, spec: Spec) -> bool {
        radix_supports(spec)
      }

      func kind(self: *$ty) -> ValueKind {
        ValueKind::Uint
      }

      func scalar(self: *$ty) -> Option<Scalar> {
        Option::Some(Scalar::Uint((*self) as u128))
      }
    }
  }
}

signed_integer!(i8, 8);
signed_integer!(i16, 16);
signed_integer!(i32, 32);
signed_integer!(i64, 64);
signed_integer!(i128, 128);
signed_integer!(isize, 64);

unsigned_integer!(u8, 8);
unsigned_integer!(u16, 16);
unsigned_integer!(u32, 32);
unsigned_integer!(u64, 64);
unsigned_integer!(u128, 128);
unsigned_integer!(usize, 64);
