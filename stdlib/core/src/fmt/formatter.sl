module fmt;

use io::Write;
use io::WriteError;
use option::Option;
use result::Result;

/// A writer that counts scalar values without storing output.
///
/// It is used for width measurement and for deciding whether a value spans
/// multiple lines. Every write from `Formatter` is valid UTF-8, so counting
/// non-continuation bytes is the scalar count.
struct CountingSink {
  scalars: usize,
  newline: bool,
}

impl CountingSink {
  func new() -> CountingSink {
    CountingSink { scalars: 0, newline: false }
  }
}

impl Write for CountingSink {
  func write(self: *mut CountingSink, bytes: *[u8]) -> Result<usize, WriteError> {
    let mut index: usize = 0;
    while index < bytes.len() {
      let byte = bytes[index];
      if byte == 0x0a {
        (*self).newline = true;
      }
      if (byte & 0xc0) != 0x80 {
        (*self).scalars += 1;
      }
      index += 1;
    }
    Result::Ok(bytes.len())
  }
}

/// The formatter owns layout and writes content to a byte sink.
///
/// `Format` implementations write content; `write_message` and `Structure` use
/// this type to apply precision, width, fill, alignment, and numeric padding.
public struct Formatter {
  sink: *mut dyn Write,
  spec: Spec,
  depth: usize,
  truncated: bool,
  failed: bool,
}

impl Formatter {
  /// Creates a formatter over `sink` with the default spec.
  public func new(sink: *mut dyn Write) -> Formatter {
    Formatter {
      sink: sink,
      spec: Spec::default(),
      depth: 0,
      truncated: false,
      failed: false,
    }
  }

  /// Replaces the active layout specification.
  public func set_spec(self: *mut Formatter, spec: Spec) {
    (*self).spec = spec;
  }

  /// Returns a copy of the active specification.
  public func spec(self: *Formatter) -> Spec {
    (*self).spec.copy()
  }

  /// Returns the current nesting depth.
  public func current_depth(self: *Formatter) -> usize {
    (*self).depth
  }

  /// Reports whether precision or the depth guard truncated content.
  public func is_truncated(self: *Formatter) -> bool {
    (*self).truncated
  }

  /// Finishes the message and reports a sticky write failure.
  public func finish(self: *Formatter) -> Result<(), Error> {
    if (*self).failed {
      Result::Err(Error::WriteFailed)
    } else {
      Result::Ok(())
    }
  }

  /// Writes bytes without applying any layout.
  public func write_bytes(self: *mut Formatter, bytes: *[u8]) -> Result<(), Error> {
    if (*self).failed {
      return Result::Err(Error::WriteFailed);
    }
    match (*self).sink.write_all(bytes) {
      Result::Ok(_) => Result::Ok(()),
      Result::Err(_) => {
        (*self).failed = true;
        Result::Err(Error::WriteFailed)
      }
    }
  }

  /// Writes literal message text without precision or padding.
  public func write_literal(self: *mut Formatter, text: *str) -> Result<(), Error> {
    self.write_bytes(text.as_bytes())
  }

  /// Writes a piece of a format literal, collapsing `{{` and `}}`.
  ///
  /// The two doubled braces are the only escape the format grammar leaves in the
  /// cooked literal, and they stand for one brace. Only message text goes
  /// through this path: a value written by a `Format` implementation keeps every
  /// brace it holds, which is why `write_literal` stays escape-free.
  public func write_message_text(self: *mut Formatter, text: *str) -> Result<(), Error> {
    let bytes = text.as_bytes();
    let open = '{'.to_u32() as u8;
    let close = '}'.to_u32() as u8;
    let mut start: usize = 0;
    let mut index: usize = 0;
    while index < bytes.len() {
      let byte = bytes[index];
      if (byte == open || byte == close)
        && index + 1 < bytes.len()
        && bytes[index + 1] == byte {
        if start < index {
          self.write_bytes(&bytes[start..index])?;
        }
        self.write_bytes(&bytes[index..index + 1])?;
        index += 2;
        start = index;
        continue;
      }
      index += 1;
    }
    if start < bytes.len() {
      self.write_bytes(&bytes[start..bytes.len()])?;
    }
    Result::Ok(())
  }

  /// Writes a value's text, applying precision in Unicode scalar values.
  public func text(self: *mut Formatter, text: *str) -> Result<(), Error> {
    match (*self).spec.precision {
      Option::None => self.write_literal(text),
      Option::Some(limit) => self.write_text_prefix(text, limit),
    }
  }

  /// Writes text with developer quoting and escapes.
  public func debug_text(self: *mut Formatter, text: *str) -> Result<(), Error> {
    self.write_quoted(text, '"')
  }

  /// Writes one scalar as text.
  public func character(self: *mut Formatter, value: char) -> Result<(), Error> {
    self.write_char(value)
  }

  /// Writes one scalar as developer text.
  public func char_debug(self: *mut Formatter, value: char) -> Result<(), Error> {
    self.write_literal("'");
    self.write_escaped(value, '\'');
    self.write_literal("'")
  }

  /// Writes a boolean.
  public func boolean(self: *mut Formatter, value: bool) -> Result<(), Error> {
    if value {
      self.write_literal("true")
    } else {
      self.write_literal("false")
    }
  }

  /// Writes the unit value.
  public func unit(self: *mut Formatter) -> Result<(), Error> {
    self.write_literal("()")
  }

  /// Writes a signed decimal integer.
  public func integer(self: *mut Formatter, value: i128, bits: usize) -> Result<(), Error> {
    let _ = bits;
    let mut buffer: [u8; 160] = zero_bytes();
    let negative = value < 0;
    let magnitude = if negative {
      0u128.wrapping_sub(value as u128)
    } else {
      value as u128
    };
    let length = unsigned_digits(magnitude, 10, false, &mut buffer);
    let sign = if negative {
      '-'.to_u32() as u8
    } else {
      match (*self).spec.sign {
        Sign::Plus => '+'.to_u32() as u8,
        Sign::Space => ' '.to_u32() as u8,
        Sign::Default => 0u8,
      }
    };
    self.write_field(sign, "", &buffer[0..length], 0)
  }

  /// Writes an unsigned decimal integer.
  public func unsigned(self: *mut Formatter, value: u128, bits: usize) -> Result<(), Error> {
    let _ = bits;
    let mut buffer: [u8; 160] = zero_bytes();
    let length = unsigned_digits(value, 10, false, &mut buffer);
    let sign = match (*self).spec.sign {
      Sign::Plus => '+'.to_u32() as u8,
      Sign::Space => ' '.to_u32() as u8,
      Sign::Default => 0u8,
    };
    self.write_field(sign, "", &buffer[0..length], 0)
  }

  /// Writes an integer in base 2.
  public func binary(self: *mut Formatter, value: u128, bits: usize) -> Result<(), Error> {
    self.radix(value, bits, 2, false, "0b")
  }

  /// Writes an integer in base 8.
  public func octal(self: *mut Formatter, value: u128, bits: usize) -> Result<(), Error> {
    self.radix(value, bits, 8, false, "0o")
  }

  /// Writes an integer in lowercase base 16.
  public func lower_hex(self: *mut Formatter, value: u128, bits: usize) -> Result<(), Error> {
    self.radix(value, bits, 16, false, "0x")
  }

  /// Writes an integer in uppercase base 16.
  public func upper_hex(self: *mut Formatter, value: u128, bits: usize) -> Result<(), Error> {
    self.radix(value, bits, 16, true, "0X")
  }

  func radix(
    self: *mut Formatter,
    value: u128,
    bits: usize,
    base: u32,
    uppercase: bool,
    prefix: *str,
  ) -> Result<(), Error> {
    let _ = bits;
    let mut buffer: [u8; 160] = zero_bytes();
    let length = unsigned_digits(value, base, uppercase, &mut buffer);
    let alternate = (*self).spec.alternate;
    self.write_field(0u8, if alternate { prefix } else { "" }, &buffer[0..length], 0)
  }

  func write_field(
    self: *mut Formatter,
    sign: u8,
    prefix: *str,
    body: *[u8],
    tail: usize,
  ) -> Result<(), Error> {
    let mut empty: [u8; 0] = [0u8; 0];
    self.write_segmented_field(sign, prefix, body, tail, &empty[0..0])
  }

  /// Writes a field whose zero run sits between two body segments.
  ///
  /// Floats in scientific form need the padded fraction digits before the
  /// exponent suffix, so the outer layout must see the complete width.
  func write_segmented_field(
    self: *mut Formatter,
    sign: u8,
    prefix: *str,
    before: *[u8],
    tail: usize,
    after: *[u8],
  ) -> Result<(), Error> {
    let spec = (*self).spec.copy();
    if spec.width > MAX_JUSTIFICATION {
      return Result::Err(Error::JustificationTooLarge);
    }
    let sign_width: usize = if sign == 0 { 0 } else { 1 };
    let content = sign_width + prefix.len() + before.len() + tail + after.len();
    let padding = if spec.width > content { spec.width - content } else { 0 };

    if padding == 0 {
      if sign != 0 {
        self.write_byte(sign)?;
      }
      self.write_literal(prefix)?;
      self.write_bytes(before)?;
      self.write_repeat_byte('0'.to_u32() as u8, tail)?;
      return self.write_bytes(after);
    }

    if spec.zero {
      if sign != 0 {
        self.write_byte(sign)?;
      }
      self.write_literal(prefix)?;
      self.write_repeat_byte('0'.to_u32() as u8, padding)?;
      self.write_bytes(before)?;
      self.write_repeat_byte('0'.to_u32() as u8, tail)?;
      return self.write_bytes(after);
    }

    let align = match spec.align {
      Align::Default => Align::Right,
      Align::Left => Align::Left,
      Align::Right => Align::Right,
      Align::Center => Align::Center,
    };
    let left: usize = match align {
      Align::Left => 0,
      Align::Right => padding,
      Align::Center => padding / 2,
      Align::Default => padding,
    };
    self.write_fill(spec.fill, left)?;
    if sign != 0 {
      self.write_byte(sign)?;
    }
    self.write_literal(prefix)?;
    self.write_bytes(before)?;
    self.write_repeat_byte('0'.to_u32() as u8, tail)?;
    self.write_bytes(after)?;
    self.write_fill(spec.fill, padding - left)
  }

  /// Writes padding before a value. Used by `format_argument`.
  func write_padding_before(
    self: *mut Formatter,
    spec: *Spec,
    content: usize,
    kind: ValueKind,
  ) -> Result<(), Error> {
    if (*spec).width > MAX_JUSTIFICATION {
      return Result::Err(Error::JustificationTooLarge);
    }
    if (*spec).width <= content {
      return Result::Ok(());
    }
    let padding = (*spec).width - content;
    let align = match (*spec).align {
      Align::Default => default_align(kind),
      Align::Left => Align::Left,
      Align::Right => Align::Right,
      Align::Center => Align::Center,
    };
    let left: usize = match align {
      Align::Left => 0,
      Align::Right => padding,
      Align::Center => padding / 2,
      Align::Default => 0,
    };
    self.write_fill((*spec).fill, left)
  }

  /// Writes padding after a value. Used by `format_argument`.
  func write_padding_after(
    self: *mut Formatter,
    spec: *Spec,
    content: usize,
    kind: ValueKind,
  ) -> Result<(), Error> {
    if (*spec).width <= content {
      return Result::Ok(());
    }
    let padding = (*spec).width - content;
    let align = match (*spec).align {
      Align::Default => default_align(kind),
      Align::Left => Align::Left,
      Align::Right => Align::Right,
      Align::Center => Align::Center,
    };
    let left: usize = match align {
      Align::Left => 0,
      Align::Right => padding,
      Align::Center => padding / 2,
      Align::Default => 0,
    };
    self.write_fill((*spec).fill, padding - left)
  }

  func write_fill(self: *mut Formatter, fill: char, count: usize) -> Result<(), Error> {
    if count == 0 {
      return Result::Ok(());
    }
    let mut encoded: [u8; 4] = zero_bytes4();
    let length = encode_char(fill, &mut encoded);
    let bytes = &encoded[0..length];
    let mut index: usize = 0;
    while index < count {
      self.write_bytes(bytes)?;
      index += 1;
    }
    Result::Ok(())
  }

  func write_repeat_byte(self: *mut Formatter, byte: u8, count: usize) -> Result<(), Error> {
    if count == 0 {
      return Result::Ok(());
    }
    let mut buffer: [u8; 64] = zero_bytes64();
    let mut index: usize = 0;
    while index < 64 {
      buffer[index] = byte;
      index += 1;
    }
    let mut remaining = count;
    while remaining > 0 {
      let chunk: usize = if remaining > 64 { 64 } else { remaining };
      self.write_bytes(&buffer[0..chunk])?;
      remaining -= chunk;
    }
    Result::Ok(())
  }

  func write_byte(self: *mut Formatter, byte: u8) -> Result<(), Error> {
    let mut buffer: [u8; 1] = [byte];
    self.write_bytes(&buffer[0..1])
  }

  func write_text_prefix(
    self: *mut Formatter,
    text: *str,
    limit: usize,
  ) -> Result<(), Error> {
    let mut offset: usize = 0;
    let mut count: usize = 0;
    while offset < text.len() {
      if count >= limit {
        (*self).truncated = true;
        return Result::Ok(());
      }
      let width = text.char_at(offset).len_utf8();
      self.write_bytes(text.slice(offset, offset + width).as_bytes())?;
      offset += width;
      count += 1;
    }
    Result::Ok(())
  }

  func write_quoted(self: *mut Formatter, text: *str, quote: char) -> Result<(), Error> {
    self.write_char(quote)?;
    let limit = match (*self).spec.precision {
      Option::Some(value) => value,
      Option::None => max_usize(),
    };
    let mut offset: usize = 0;
    let mut count: usize = 0;
    while offset < text.len() {
      if count >= limit {
        (*self).truncated = true;
        break;
      }
      let value = text.char_at(offset);
      self.write_escaped(value, quote)?;
      offset += value.len_utf8();
      count += 1;
    }
    self.write_char(quote)
  }

  func write_escaped(self: *mut Formatter, value: char, quote: char) -> Result<(), Error> {
    if value == quote {
      self.write_literal("\\")?;
      return self.write_char(value);
    }
    if value == '\\' {
      return self.write_literal("\\\\");
    }
    if value == '\0' {
      return self.write_literal("\\0");
    }
    if value == '\t' {
      return self.write_literal("\\t");
    }
    if value == '\n' {
      return self.write_literal("\\n");
    }
    if value == '\r' {
      return self.write_literal("\\r");
    }
    let code = value.to_u32();
    if code < 0x20 || code == 0x7f {
      return self.write_unicode_escape(code);
    }
    self.write_char(value)
  }

  func write_unicode_escape(self: *mut Formatter, code: u32) -> Result<(), Error> {
    let mut digits: [u8; 8] = zero_bytes8();
    let mut value = code;
    let mut length: usize = 0;
    if value == 0 {
      digits[0] = '0'.to_u32() as u8;
      length = 1;
    } else {
      while value != 0 {
        let digit = (value & 0x0f) as u8;
        digits[7 - length] = if digit < 10u8 {
          digit + '0'.to_u32() as u8
        } else {
          digit - 10u8 + 'a'.to_u32() as u8
        };
        length += 1;
        value >>= 4;
      }
    }
    self.write_literal("\\u{")?;
    self.write_bytes(&digits[8 - length..8])?;
    self.write_literal("}")
  }

  func write_char(self: *mut Formatter, value: char) -> Result<(), Error> {
    let mut buffer: [u8; 4] = zero_bytes4();
    let length = encode_char(value, &mut buffer);
    self.write_bytes(&buffer[0..length])
  }

  /// Starts a named structure.
  public func structure(self: *mut Formatter, name: *str) -> Structure {
    Structure::new(self, name, false)
  }

  /// Starts a tuple-like structure such as `Some(...)`.
  public func tuple_struct(self: *mut Formatter, name: *str) -> Structure {
    Structure::new(self, name, true)
  }

  /// Starts a list.
  public func list(self: *mut Formatter) -> List {
    List::new(self, '['.to_u32() as u8, ']'.to_u32() as u8, false)
  }

  /// Starts a tuple list.
  public func tuple_list(self: *mut Formatter) -> List {
    List::new(self, '('.to_u32() as u8, ')'.to_u32() as u8, true)
  }
}

/// A named or tuple-like developer structure.
public struct Structure {
  formatter: *mut Formatter,
  depth: usize,
  count: usize,
  pretty: bool,
  tuple: bool,
  active: bool,
  closed: bool,
}

impl Structure {
  func new(formatter: *mut Formatter, name: *str, tuple: bool) -> Structure {
    let depth = (*formatter).depth;
    if depth >= MAX_DEPTH {
      let _ = formatter.write_literal("...");
      (*formatter).truncated = true;
      return Structure {
        formatter: formatter,
        depth: depth,
        count: 0,
        pretty: false,
        tuple: tuple,
        active: false,
        closed: true,
      };
    }
    let pretty = (*formatter).spec.alternate;
    let _ = formatter.write_literal(name);
    if tuple {
      let _ = formatter.write_literal("(");
    } else {
      let _ = formatter.write_literal(" {");
    }
    (*formatter).depth = depth + 1;
    Structure {
      formatter: formatter,
      depth: depth + 1,
      count: 0,
      pretty: pretty,
      tuple: tuple,
      active: true,
      closed: false,
    }
  }

  /// Writes one named field.
  public func field<T: Format<Developer> + ?Sized>(
    self: *mut Structure,
    name: *str,
    value: *T,
  ) -> Result<(), Error> {
    if !(*self).active {
      return Result::Ok(());
    }
    if (*self).tuple {
      return self.element(value);
    }
    let formatter = (*self).formatter;
    // The alternate layout separates the fields with the comma each one writes
    // after itself, so the leading comma belongs to the inline layout only.
    if (*self).pretty {
      let _ = formatter.write_literal("\n");
      write_indent(formatter, (*self).depth);
    } else {
      if (*self).count > 0 {
        let _ = formatter.write_literal(",");
      }
      let _ = formatter.write_literal(" ");
    }
    let _ = formatter.write_literal(name);
    let _ = formatter.write_literal(": ");
    format_nested::<Developer, T>(formatter, value)?;
    (*self).count += 1;
    if (*self).pretty {
      let _ = formatter.write_literal(",");
    }
    Result::Ok(())
  }

  /// Writes one tuple element.
  public func element<T: Format<Developer> + ?Sized>(
    self: *mut Structure,
    value: *T,
  ) -> Result<(), Error> {
    if !(*self).active {
      return Result::Ok(());
    }
    let formatter = (*self).formatter;
    if (*self).pretty {
      let _ = formatter.write_literal("\n");
      write_indent(formatter, (*self).depth);
    } else if (*self).count > 0 {
      let _ = formatter.write_literal(", ");
    }
    format_nested::<Developer, T>(formatter, value)?;
    (*self).count += 1;
    if (*self).pretty {
      let _ = formatter.write_literal(",");
    }
    Result::Ok(())
  }

  /// Finishes the structure.
  public func finish(self: *mut Structure) -> Result<(), Error> {
    if !(*self).active || (*self).closed {
      return Result::Ok(());
    }
    (*self).closed = true;
    let formatter = (*self).formatter;
    if (*self).pretty && (*self).count > 0 {
      let _ = formatter.write_literal("\n");
      write_indent(formatter, (*self).depth - 1);
    } else if !(*self).pretty && !(*self).tuple && (*self).count > 0 {
      let _ = formatter.write_literal(" ");
    }
    (*formatter).depth = (*self).depth - 1;
    if (*self).tuple {
      formatter.write_literal(")")
    } else {
      formatter.write_literal("}")
    }
  }
}

/// A bracket-delimited list.
public struct List {
  formatter: *mut Formatter,
  depth: usize,
  count: usize,
  pretty: bool,
  close: u8,
  single_trailing_comma: bool,
  active: bool,
  closed: bool,
}

impl List {
  func new(
    formatter: *mut Formatter,
    open: u8,
    close: u8,
    single_trailing_comma: bool,
  ) -> List {
    let depth = (*formatter).depth;
    if depth >= MAX_DEPTH {
      let _ = formatter.write_literal("...");
      (*formatter).truncated = true;
      return List {
        formatter: formatter,
        depth: depth,
        count: 0,
        pretty: false,
        close: close,
        single_trailing_comma: single_trailing_comma,
        active: false,
        closed: true,
      };
    }
    let pretty = (*formatter).spec.alternate;
    let _ = formatter.write_byte(open);
    (*formatter).depth = depth + 1;
    List {
      formatter: formatter,
      depth: depth + 1,
      count: 0,
      pretty: pretty,
      close: close,
      single_trailing_comma: single_trailing_comma,
      active: true,
      closed: false,
    }
  }

  /// Writes one element with the list's presentation.
  public func element<S: Presentation, T: Format<S> + ?Sized>(
    self: *mut List,
    value: *T,
  ) -> Result<(), Error> {
    if !(*self).active {
      return Result::Ok(());
    }
    let formatter = (*self).formatter;
    if (*self).pretty {
      let _ = formatter.write_literal("\n");
      write_indent(formatter, (*self).depth);
    } else if (*self).count > 0 {
      let _ = formatter.write_literal(", ");
    }
    format_nested::<S, T>(formatter, value)?;
    (*self).count += 1;
    if (*self).pretty {
      let _ = formatter.write_literal(",");
    }
    Result::Ok(())
  }

  /// Finishes the list.
  public func finish(self: *mut List) -> Result<(), Error> {
    if !(*self).active || (*self).closed {
      return Result::Ok(());
    }
    (*self).closed = true;
    let formatter = (*self).formatter;
    if (*self).pretty && (*self).count > 0 {
      let _ = formatter.write_literal("\n");
      write_indent(formatter, (*self).depth - 1);
    }
    if (*self).single_trailing_comma && !(*self).pretty && (*self).count == 1 {
      let _ = formatter.write_literal(",");
    }
    (*formatter).depth = (*self).depth - 1;
    formatter.write_byte((*self).close)
  }
}

/// Formats a nested developer value with the default spec.
func format_nested<S: Presentation, T: Format<S> + ?Sized>(
  formatter: *mut Formatter,
  value: *T,
) -> Result<(), Error> {
  let saved = (*formatter).spec.copy();
  (*formatter).set_spec(Spec::default());
  let result = value.fmt(formatter);
  let restored = saved;
  (*formatter).set_spec(restored);
  result
}

func write_indent(formatter: *mut Formatter, depth: usize) {
  let _ = formatter.write_repeat_byte(' '.to_u32() as u8, depth * 4);
}

func max_usize() -> usize {
  0usize.wrapping_sub(1)
}

func default_align(kind: ValueKind) -> Align {
  match kind {
    ValueKind::Int => Align::Right,
    ValueKind::Uint => Align::Right,
    ValueKind::Float => Align::Right,
    ValueKind::Text => Align::Left,
    ValueKind::Char => Align::Left,
    ValueKind::Bool => Align::Left,
    ValueKind::Opaque => Align::Left,
  }
}

func zero_bytes() -> [u8; 160] {
  let mut value: [u8; 160] = [0u8; 160];
  value
}

func zero_bytes4() -> [u8; 4] {
  let mut value: [u8; 4] = [0u8; 4];
  value
}

func zero_bytes8() -> [u8; 8] {
  let mut value: [u8; 8] = [0u8; 8];
  value
}

func zero_bytes64() -> [u8; 64] {
  let mut value: [u8; 64] = [0u8; 64];
  value
}

func encode_char(value: char, buffer: *mut [u8]) -> usize {
  let code = value.to_u32();
  if code < 0x80 {
    buffer[0] = code as u8;
    1
  } else if code < 0x800 {
    buffer[0] = (0xc0u32 | (code >> 6)) as u8;
    buffer[1] = (0x80u32 | (code & 0x3f)) as u8;
    2
  } else if code < 0x10000 {
    buffer[0] = (0xe0u32 | (code >> 12)) as u8;
    buffer[1] = (0x80u32 | ((code >> 6) & 0x3f)) as u8;
    buffer[2] = (0x80u32 | (code & 0x3f)) as u8;
    3
  } else {
    buffer[0] = (0xf0u32 | (code >> 18)) as u8;
    buffer[1] = (0x80u32 | ((code >> 12) & 0x3f)) as u8;
    buffer[2] = (0x80u32 | ((code >> 6) & 0x3f)) as u8;
    buffer[3] = (0x80u32 | (code & 0x3f)) as u8;
    4
  }
}

/// Writes `value` in `base`, returning the length in `buffer`.
func unsigned_digits(value: u128, base: u32, uppercase: bool, buffer: *mut [u8]) -> usize {
  let mut current = value;
  let mut length: usize = 0;
  if current == 0 {
    buffer[0] = '0'.to_u32() as u8;
    return 1;
  }
  while current != 0 {
    let digit = (current % base as u128) as u8;
    current /= base as u128;
    buffer[159 - length] = if digit < 10u8 {
      digit + '0'.to_u32() as u8
    } else if uppercase {
      digit - 10u8 + 'A'.to_u32() as u8
    } else {
      digit - 10u8 + 'a'.to_u32() as u8
    };
    length += 1;
  }
  let mut index: usize = 0;
  while index < length {
    buffer[index] = buffer[160 - length + index];
    index += 1;
  }
  length
}
