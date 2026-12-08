module fmt;

use default::Default;
use option::Option;
use result::Result;

/// The maximum width or precision accepted by a layout operation.
public const MAX_JUSTIFICATION: usize = 65_536;

/// The maximum nesting depth of a structure or list.
public const MAX_DEPTH: usize = 32;

/// The presentation selected for a format argument.
public enum PresentationTag {
  Human,
  Developer,
  Binary,
  Octal,
  LowerHex,
  UpperHex,
  LowerExp,
  UpperExp,
}

/// A presentation marker.
///
/// Presentations are zero-sized types. A `Format<S>` implementation is tied to
/// exactly one marker, so a missing presentation is an ordinary trait-bound
/// error at the argument.
public trait Presentation {
  /// Returns the runtime tag of this presentation.
  func tag() -> PresentationTag;
}

/// User-facing text. Never derived.
public struct Human {}

/// Structural output used by developer formatting and derive.
public struct Developer {}

/// Base-2 integer output.
public struct Binary {}

/// Base-8 integer output.
public struct Octal {}

/// Lowercase base-16 integer output.
public struct LowerHex {}

/// Uppercase base-16 integer output.
public struct UpperHex {}

/// Lowercase scientific output.
public struct LowerExp {}

/// Uppercase scientific output.
public struct UpperExp {}

impl Presentation for Human {
  func tag() -> PresentationTag {
    PresentationTag::Human
  }
}

impl Presentation for Developer {
  func tag() -> PresentationTag {
    PresentationTag::Developer
  }
}

impl Presentation for Binary {
  func tag() -> PresentationTag {
    PresentationTag::Binary
  }
}

impl Presentation for Octal {
  func tag() -> PresentationTag {
    PresentationTag::Octal
  }
}

impl Presentation for LowerHex {
  func tag() -> PresentationTag {
    PresentationTag::LowerHex
  }
}

impl Presentation for UpperHex {
  func tag() -> PresentationTag {
    PresentationTag::UpperHex
  }
}

impl Presentation for LowerExp {
  func tag() -> PresentationTag {
    PresentationTag::LowerExp
  }
}

impl Presentation for UpperExp {
  func tag() -> PresentationTag {
    PresentationTag::UpperExp
  }
}

/// The broad value category used for alignment and structured output.
public enum ValueKind {
  Text,
  Char,
  Bool,
  Int,
  Uint,
  Float,
  Opaque,
}

impl Copy for ValueKind {}

/// A native scalar value exposed to structured backends.
public enum Scalar {
  Int(i128),
  Uint(u128),
  Float(f64),
  Bool(bool),
  Char(char),
}

impl Copy for Scalar {}

/// Horizontal alignment.
public enum Align {
  Default,
  Left,
  Right,
  Center,
}

impl Copy for Align {}

/// Sign policy for numeric presentations.
public enum Sign {
  Default,
  Plus,
  Space,
}

impl Copy for Sign {}

/// The layout parameters of one hole.
public struct Spec {
  public fill: char,
  public align: Align,
  public sign: Sign,
  public alternate: bool,
  public zero: bool,
  public width: usize,
  public precision: Option<usize>,
}

impl Default for Spec {
  func default() -> Spec {
    Spec {
      fill: ' ',
      align: Align::Default,
      sign: Sign::Default,
      alternate: false,
      zero: false,
      width: 0,
      precision: Option::None,
    }
  }
}

impl Spec {
  /// Copies the layout parameters.
  ///
  /// `Spec` is not `Copy` because its precision is an `Option`. This method
  /// copies each field explicitly so a caller can reuse a spec after moving it.
  public func copy(self: *Spec) -> Spec {
    let precision = match (*self).precision {
      Option::Some(value) => Option::Some(value),
      Option::None => Option::None,
    };
    Spec {
      fill: (*self).fill,
      align: (*self).align,
      sign: (*self).sign,
      alternate: (*self).alternate,
      zero: (*self).zero,
      width: (*self).width,
      precision: precision,
    }
  }

  /// Returns the precision when one was written.
  public func precision_value(self: *Spec) -> Option<usize> {
    match (*self).precision {
      Option::Some(value) => Option::Some(value),
      Option::None => Option::None,
    }
  }
}

/// A formatting failure.
public enum Error {
  /// The sink rejected a write.
  WriteFailed,
  /// The presentation does not accept this specification.
  UnsupportedSpec,
  /// A width or precision exceeded `MAX_JUSTIFICATION`.
  JustificationTooLarge,
}

impl Copy for Error {}

/// One formatting protocol for every presentation.
///
/// `fmt` writes content, not outer padding. The formatter applies layout around
/// the complete value. Implementations must be pure: a width measurement may
/// call `fmt` more than once.
public trait Format<S: Presentation = Human> {
  /// Writes the value to `f`.
  func fmt(self: *Self, f: *mut Formatter) -> Result<(), Error>;

  /// Reports whether this presentation accepts `spec`.
  func supports(self: *Self, spec: Spec) -> bool {
    true
  }

  /// Returns the value category.
  func kind(self: *Self) -> ValueKind {
    ValueKind::Opaque
  }

  /// Returns the native scalar when the value has one.
  func scalar(self: *Self) -> Option<Scalar> {
    Option::None
  }
}
