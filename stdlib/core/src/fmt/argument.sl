module fmt;

use io::Write;
use option::Option;
use result::Result;

/// One typed argument in a message.
///
/// Each variant is a borrowed trait object. The enum is `Copy` because every
/// variant is a fat pointer; copying it does not copy the value.
public enum Argument {
  Human(*dyn Format<Human>),
  Developer(*dyn Format<Developer>),
  Binary(*dyn Format<Binary>),
  Octal(*dyn Format<Octal>),
  LowerHex(*dyn Format<LowerHex>),
  UpperHex(*dyn Format<UpperHex>),
  LowerExp(*dyn Format<LowerExp>),
  UpperExp(*dyn Format<UpperExp>),
}

impl Copy for Argument {}

impl Argument {
  /// Wraps a human-presented value.
  public func human<T: Format<Human>>(value: *T) -> Argument {
    let object: *dyn Format<Human> = value;
    Argument::Human(object)
  }

  /// Wraps an already-erased human-presented value.
  public func human_object(value: *dyn Format<Human>) -> Argument {
    Argument::Human(value)
  }

  /// Wraps a developer-presented value.
  public func developer<T: Format<Developer>>(value: *T) -> Argument {
    let object: *dyn Format<Developer> = value;
    Argument::Developer(object)
  }

  /// Wraps an already-erased developer-presented value.
  public func developer_object(value: *dyn Format<Developer>) -> Argument {
    Argument::Developer(value)
  }

  /// Wraps a binary-presented value.
  public func binary<T: Format<Binary>>(value: *T) -> Argument {
    let object: *dyn Format<Binary> = value;
    Argument::Binary(object)
  }

  /// Wraps an already-erased binary-presented value.
  public func binary_object(value: *dyn Format<Binary>) -> Argument {
    Argument::Binary(value)
  }

  /// Wraps an octal-presented value.
  public func octal<T: Format<Octal>>(value: *T) -> Argument {
    let object: *dyn Format<Octal> = value;
    Argument::Octal(object)
  }

  /// Wraps an already-erased octal-presented value.
  public func octal_object(value: *dyn Format<Octal>) -> Argument {
    Argument::Octal(value)
  }

  /// Wraps a lowercase-hex-presented value.
  public func lower_hex<T: Format<LowerHex>>(value: *T) -> Argument {
    let object: *dyn Format<LowerHex> = value;
    Argument::LowerHex(object)
  }

  /// Wraps an already-erased lowercase-hex-presented value.
  public func lower_hex_object(value: *dyn Format<LowerHex>) -> Argument {
    Argument::LowerHex(value)
  }

  /// Wraps an uppercase-hex-presented value.
  public func upper_hex<T: Format<UpperHex>>(value: *T) -> Argument {
    let object: *dyn Format<UpperHex> = value;
    Argument::UpperHex(object)
  }

  /// Wraps an already-erased uppercase-hex-presented value.
  public func upper_hex_object(value: *dyn Format<UpperHex>) -> Argument {
    Argument::UpperHex(value)
  }

  /// Wraps a lowercase-scientific-presented value.
  public func lower_exp<T: Format<LowerExp>>(value: *T) -> Argument {
    let object: *dyn Format<LowerExp> = value;
    Argument::LowerExp(object)
  }

  /// Wraps an already-erased lowercase-scientific-presented value.
  public func lower_exp_object(value: *dyn Format<LowerExp>) -> Argument {
    Argument::LowerExp(value)
  }

  /// Wraps an uppercase-scientific-presented value.
  public func upper_exp<T: Format<UpperExp>>(value: *T) -> Argument {
    let object: *dyn Format<UpperExp> = value;
    Argument::UpperExp(object)
  }

  /// Wraps an already-erased uppercase-scientific-presented value.
  public func upper_exp_object(value: *dyn Format<UpperExp>) -> Argument {
    Argument::UpperExp(value)
  }

  /// Writes the value with the formatter's active spec.
  public func write(self: *Argument, f: *mut Formatter) -> Result<(), Error> {
    match self {
      Argument::Human(value) => value.fmt(f),
      Argument::Developer(value) => value.fmt(f),
      Argument::Binary(value) => value.fmt(f),
      Argument::Octal(value) => value.fmt(f),
      Argument::LowerHex(value) => value.fmt(f),
      Argument::UpperHex(value) => value.fmt(f),
      Argument::LowerExp(value) => value.fmt(f),
      Argument::UpperExp(value) => value.fmt(f),
    }
  }

  /// Reports whether the selected presentation accepts `spec`.
  public func supports(self: *Argument, spec: Spec) -> bool {
    match self {
      Argument::Human(value) => value.supports(spec),
      Argument::Developer(value) => value.supports(spec),
      Argument::Binary(value) => value.supports(spec),
      Argument::Octal(value) => value.supports(spec),
      Argument::LowerHex(value) => value.supports(spec),
      Argument::UpperHex(value) => value.supports(spec),
      Argument::LowerExp(value) => value.supports(spec),
      Argument::UpperExp(value) => value.supports(spec),
    }
  }

  /// Returns the value category.
  public func kind(self: *Argument) -> ValueKind {
    match self {
      Argument::Human(value) => value.kind(),
      Argument::Developer(value) => value.kind(),
      Argument::Binary(value) => value.kind(),
      Argument::Octal(value) => value.kind(),
      Argument::LowerHex(value) => value.kind(),
      Argument::UpperHex(value) => value.kind(),
      Argument::LowerExp(value) => value.kind(),
      Argument::UpperExp(value) => value.kind(),
    }
  }

  /// Returns the native scalar when the value has one.
  public func scalar(self: *Argument) -> Option<Scalar> {
    match self {
      Argument::Human(value) => value.scalar(),
      Argument::Developer(value) => value.scalar(),
      Argument::Binary(value) => value.scalar(),
      Argument::Octal(value) => value.scalar(),
      Argument::LowerHex(value) => value.scalar(),
      Argument::UpperHex(value) => value.scalar(),
      Argument::LowerExp(value) => value.scalar(),
      Argument::UpperExp(value) => value.scalar(),
    }
  }
}

/// One hole in a format literal.
///
/// The offsets are cooked byte offsets into `Message::literal`; `start` names
/// the opening brace and `end` names the byte just after the closing brace.
public struct Hole {
  public start: usize,
  public end: usize,
  public argument: usize,
  public spec: Spec,
}

/// A literal plus its hole table and argument array.
///
/// The fields are public because the macro expansion lives in the caller's
/// package. A caller must keep the literal, holes, and arguments alive for the
/// whole call and must provide offsets that split the literal at UTF-8
/// boundaries.
public struct Message {
  public literal: *str,
  public holes: *[Hole],
  public arguments: *[Argument],
}

impl Message {
  /// Returns the argument at `index`.
  public func argument(self: *Message, index: usize) -> Argument {
    (*self).arguments[index]
  }
}

/// One named field in a structured message.
public struct Field {
  public start: usize,
  public end: usize,
  public value: Argument,
}

impl Field {
  /// Returns the field name from the message literal.
  public func name(self: *Field, message: *Message) -> *str {
    (*message).literal.slice((*self).start, (*self).end)
  }
}

/// Formats one argument with `spec` into `sink`.
///
/// The result is exactly what a hole in a message writes: the presentation
/// renders the value and the formatter applies width, alignment, fill, sign,
/// and precision around it. A backend that renders a value outside a message
/// uses this entry point instead of driving `Formatter` by hand, so padding and
/// unsupported-specification diagnostics stay identical to `write!`'s.
public func write_argument(
  sink: *mut dyn Write,
  argument: Argument,
  spec: Spec,
) -> Result<(), Error> {
  let mut formatter = Formatter::new(sink);
  format_argument(&mut formatter, argument, spec)?;
  formatter.finish()
}

/// Writes every literal piece and argument of `message`.
///
/// The function does not flush the sink. It returns the first formatting or
/// write failure and leaves later output unwritten.
public func write_message<W: Write>(
  sink: *mut W,
  message: *Message,
) -> Result<(), Error> {
  write_message_dyn(sink, message)
}

/// Writes a message through an already-erased writer.
public func write_message_dyn(
  sink: *mut dyn Write,
  message: *Message,
) -> Result<(), Error> {
  let mut formatter = Formatter::new(sink);
  let literal = (*message).literal;
  let mut cursor: usize = 0;
  let mut index: usize = 0;

  while index < (*message).holes.len() {
    cursor = write_hole(&mut formatter, message, literal, index, cursor)?;
    index += 1;
  }

  write_message_tail(&mut formatter, literal, cursor)?;
  formatter.finish()
}

func write_hole(
  formatter: *mut Formatter,
  message: *Message,
  literal: *str,
  index: usize,
  cursor: usize,
) -> Result<usize, Error> {
  let start = (*message).holes[index].start;
  let end = (*message).holes[index].end;
  let argument_index = (*message).holes[index].argument;
  let spec = (*message).holes[index].spec.copy();
  formatter.write_message_text(literal.slice(cursor, start))?;
  format_argument(formatter, message.argument(argument_index), spec)?;
  Result::Ok(end)
}

func write_message_tail(
  formatter: *mut Formatter,
  literal: *str,
  cursor: usize,
) -> Result<(), Error> {
  formatter.write_message_text(literal.slice(cursor, literal.len()))
}

/// Applies the spec and outer layout to one argument.
func format_argument(
  formatter: *mut Formatter,
  argument: Argument,
  spec: Spec,
) -> Result<(), Error> {
  if spec.width > MAX_JUSTIFICATION {
    return Result::Err(Error::JustificationTooLarge);
  }
  match spec.precision_value() {
    Option::Some(value) => {
      if value > MAX_JUSTIFICATION {
        return Result::Err(Error::JustificationTooLarge);
      }
    }
    Option::None => {}
  }
  if !argument.supports(spec.copy()) {
    return Result::Err(Error::UnsupportedSpec);
  }

  let kind = argument.kind();
  let numeric = match kind {
    ValueKind::Int => true,
    ValueKind::Uint => true,
    ValueKind::Float => true,
    ValueKind::Text => false,
    ValueKind::Char => false,
    ValueKind::Bool => false,
    ValueKind::Opaque => false,
  };

  if spec.width == 0 || numeric {
    formatter.set_spec(spec);
    return argument.write(formatter);
  }

  let mut count = CountingSink::new();
  measure_argument(argument, spec.copy(), &mut count)?;

  formatter.set_spec(spec.copy());
  if count.newline {
    return argument.write(formatter);
  }

  formatter.write_padding_before(&spec, count.scalars, kind)?;
  argument.write(formatter)?;
  formatter.write_padding_after(&spec, count.scalars, kind)
}

func measure_argument(
  argument: Argument,
  spec: Spec,
  sink: *mut CountingSink,
) -> Result<(), Error> {
  let mut measure = Formatter::new(sink);
  measure.set_spec(spec);
  argument.write(&mut measure)
}
