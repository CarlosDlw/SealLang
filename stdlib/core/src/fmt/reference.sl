module fmt;

use option::Option;
use result::Result;

impl<T: Format<Human>> Format<Human> for *T {
  func fmt(self: **T, f: *mut Formatter) -> Result<(), Error> {
    let value: *T = *self;
    value.fmt(f)
  }

  func supports(self: **T, spec: Spec) -> bool {
    let value: *T = *self;
    value.supports(spec)
  }

  func kind(self: **T) -> ValueKind {
    let value: *T = *self;
    value.kind()
  }

  func scalar(self: **T) -> Option<Scalar> {
    let value: *T = *self;
    value.scalar()
  }
}

impl<T: Format<Developer>> Format<Developer> for *T {
  func fmt(self: **T, f: *mut Formatter) -> Result<(), Error> {
    let value: *T = *self;
    value.fmt(f)
  }

  func supports(self: **T, spec: Spec) -> bool {
    let value: *T = *self;
    value.supports(spec)
  }

  func kind(self: **T) -> ValueKind {
    let value: *T = *self;
    value.kind()
  }

  func scalar(self: **T) -> Option<Scalar> {
    let value: *T = *self;
    value.scalar()
  }
}

impl<T: Format<Binary>> Format<Binary> for *T {
  func fmt(self: **T, f: *mut Formatter) -> Result<(), Error> {
    let value: *T = *self;
    value.fmt(f)
  }

  func supports(self: **T, spec: Spec) -> bool {
    let value: *T = *self;
    value.supports(spec)
  }

  func kind(self: **T) -> ValueKind {
    let value: *T = *self;
    value.kind()
  }

  func scalar(self: **T) -> Option<Scalar> {
    let value: *T = *self;
    value.scalar()
  }
}

impl<T: Format<Octal>> Format<Octal> for *T {
  func fmt(self: **T, f: *mut Formatter) -> Result<(), Error> {
    let value: *T = *self;
    value.fmt(f)
  }

  func supports(self: **T, spec: Spec) -> bool {
    let value: *T = *self;
    value.supports(spec)
  }

  func kind(self: **T) -> ValueKind {
    let value: *T = *self;
    value.kind()
  }

  func scalar(self: **T) -> Option<Scalar> {
    let value: *T = *self;
    value.scalar()
  }
}

impl<T: Format<LowerHex>> Format<LowerHex> for *T {
  func fmt(self: **T, f: *mut Formatter) -> Result<(), Error> {
    let value: *T = *self;
    value.fmt(f)
  }

  func supports(self: **T, spec: Spec) -> bool {
    let value: *T = *self;
    value.supports(spec)
  }

  func kind(self: **T) -> ValueKind {
    let value: *T = *self;
    value.kind()
  }

  func scalar(self: **T) -> Option<Scalar> {
    let value: *T = *self;
    value.scalar()
  }
}

impl<T: Format<UpperHex>> Format<UpperHex> for *T {
  func fmt(self: **T, f: *mut Formatter) -> Result<(), Error> {
    let value: *T = *self;
    value.fmt(f)
  }

  func supports(self: **T, spec: Spec) -> bool {
    let value: *T = *self;
    value.supports(spec)
  }

  func kind(self: **T) -> ValueKind {
    let value: *T = *self;
    value.kind()
  }

  func scalar(self: **T) -> Option<Scalar> {
    let value: *T = *self;
    value.scalar()
  }
}

impl<T: Format<LowerExp>> Format<LowerExp> for *T {
  func fmt(self: **T, f: *mut Formatter) -> Result<(), Error> {
    let value: *T = *self;
    value.fmt(f)
  }

  func supports(self: **T, spec: Spec) -> bool {
    let value: *T = *self;
    value.supports(spec)
  }

  func kind(self: **T) -> ValueKind {
    let value: *T = *self;
    value.kind()
  }

  func scalar(self: **T) -> Option<Scalar> {
    let value: *T = *self;
    value.scalar()
  }
}

impl<T: Format<UpperExp>> Format<UpperExp> for *T {
  func fmt(self: **T, f: *mut Formatter) -> Result<(), Error> {
    let value: *T = *self;
    value.fmt(f)
  }

  func supports(self: **T, spec: Spec) -> bool {
    let value: *T = *self;
    value.supports(spec)
  }

  func kind(self: **T) -> ValueKind {
    let value: *T = *self;
    value.kind()
  }

  func scalar(self: **T) -> Option<Scalar> {
    let value: *T = *self;
    value.scalar()
  }
}
