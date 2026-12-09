//! The compile-time parser behind the formatting macros.
//!
//! The parser reads the caller's literal as raw text, records every hole in
//! cooked byte offsets, and keeps its result in fixed arrays. It never builds a
//! `String` or a `Vec`: macro units run without the allocator's generic
//! machinery, and a format literal is bounded by `MAX_FORMAT_BYTES`.

module fmt::format_parser;

use core::result::Result;
use supermacro::Cursor;
use supermacro::Token;
use supermacro::TokenStream;
use supermacro::parse_expr;
use fmt::format_scanner::FormatError;
use fmt::format_scanner::FormatProblem;
use fmt::format_scanner::Step;
use fmt::format_scanner::is_align;
use fmt::format_scanner::is_digit;
use fmt::format_scanner::is_name_continue;
use fmt::format_scanner::is_name_start;
use fmt::format_scanner::scan_step;

/// The most holes one format literal may contain.
/// Which argument a hole selects.
internal struct SelectorPlan {
  /// `0` automatic, `1` explicit index, `2` named.
  public kind: usize,
  /// The explicit index, or zero for the other kinds.
  public index: usize,
  /// The raw offset where a named selector starts.
  public name_start: usize,
  /// The raw offset where a named selector ends.
  public name_end: usize,
  /// The cooked offset where a named selector starts.
  ///
  /// The raw offsets compare the name with the argument that declared it;
  /// these map the same bytes into the cooked literal a `Message` carries, so
  /// a structured field can slice its name out of the literal.
  public name_cooked_start: usize,
  /// The cooked offset where a named selector ends.
  public name_cooked_end: usize,
}

impl Copy for SelectorPlan {}

/// One parsed layout specification.
internal struct SpecPlan {
  /// Whether a fill scalar was written.
  public has_fill: bool,
  /// The cooked byte offset of the fill scalar.
  public fill_offset: usize,
  /// `0` default, `1` left, `2` right, `3` centre.
  public align: usize,
  /// `0` default, `1` plus, `2` space.
  public sign: usize,
  /// Whether the alternate flag was written.
  public alternate: bool,
  /// Whether the zero flag was written.
  public zero: bool,
  /// The written width, or zero.
  public width: usize,
  /// Whether a precision was written.
  public has_precision: bool,
  /// The written precision.
  public precision: usize,
  /// `0` human, `1` developer, then the numeric presentations.
  public presentation: usize,
}

impl Copy for SpecPlan {}

/// One parsed hole.
internal struct HolePlan {
  /// The cooked offset of the opening brace.
  public start: usize,
  /// The cooked offset just after the closing brace.
  public end: usize,
  /// The argument index this hole selects.
  public argument: usize,
  /// The selector written in the hole.
  public selector: SelectorPlan,
  /// The layout specification.
  public spec: SpecPlan,
}

impl Copy for HolePlan {}

/// One argument expression and its optional name.
internal struct ArgumentPlan {
  /// The name token handle, or zero for a positional argument.
  public name: usize,
  /// Whether the argument was written as `name = expression`.
  public has_name: bool,
  /// The source span of the name, or zero for a positional argument.
  public name_span: usize,
  /// The source span of the expression.
  public value_span: usize,
  /// The token stream holding the expression.
  public value: usize,
}

impl Copy for ArgumentPlan {}

/// The parsed literal plus its bounded table of holes.
internal struct ParsedFormat {
  /// The holes in source order.
  public holes: [HolePlan; 32],
  /// The number of holes in `holes`.
  public hole_count: usize,
  /// The source arguments in source order.
  public arguments: [ArgumentPlan; 32],
  /// The number of arguments in `arguments`.
  public argument_count: usize,
  /// The source indices of the positional arguments.
  public positional: [usize; 32],
  /// The number of positional arguments.
  public positional_count: usize,
}

impl Copy for ParsedFormat {}

/// The parsed argument list alone, before it is paired with a literal.
internal struct ArgumentPlanList {
  /// The source arguments in source order.
  public arguments: [ArgumentPlan; 32],
  /// The number of arguments in `arguments`.
  public count: usize,
}

func empty_selector() -> SelectorPlan {
  SelectorPlan {
    kind: 0,
    index: 0,
    name_start: 0,
    name_end: 0,
    name_cooked_start: 0,
    name_cooked_end: 0,
  }
}

func empty_spec() -> SpecPlan {
  SpecPlan {
    has_fill: false,
    fill_offset: 0,
    align: 0,
    sign: 0,
    alternate: false,
    zero: false,
    width: 0,
    has_precision: false,
    precision: 0,
    presentation: 0,
  }
}

func empty_hole() -> HolePlan {
  HolePlan {
    start: 0,
    end: 0,
    argument: 0,
    selector: empty_selector(),
    spec: empty_spec(),
  }
}

func empty_argument() -> ArgumentPlan {
  ArgumentPlan {
    name: 0,
    has_name: false,
    name_span: 0,
    value_span: 0,
    value: 0,
  }
}

func empty_arguments() -> ArgumentPlanList {
  ArgumentPlanList {
    arguments: [empty_argument(); 32],
    count: 0,
  }
}

/// Parses one ordinary string literal into its hole table.
///
/// The caller passes the literal's source text and the span to report against,
/// so a macro with no literal at all parses the empty literal `""` through the
/// same path. The caller checks the token's kind and reports a non-literal first
/// argument before calling this function.
@macro_helper
internal func parse_format(
  text: *str,
  span: usize,
) -> Result<ParsedFormat, FormatError> {
  let raw_literal = text;
  if raw_literal.len() < 2
    || raw_literal.char_at(0) != '"'
    || raw_literal.char_at(raw_literal.len() - 1) != '"' {
    return Result::Err(FormatError::of(
      FormatProblem::NotLiteral,
      span,
      0,
    ));
  }
  let content = raw_literal.slice(1, raw_literal.len() - 1);
  if content.len() > 16_384 {
    return Result::Err(FormatError::of(
      FormatProblem::TooLarge,
      span,
      0,
    ));
  }

  let mut parsed = ParsedFormat {
    holes: [empty_hole(); 32],
    hole_count: 0,
    arguments: [empty_argument(); 32],
    argument_count: 0,
    positional: [0; 32],
    positional_count: 0,
  };
  let mut raw: usize = 0;
  let mut cooked: usize = 0;
  while raw < content.len() {
    let step = scan_step(content, raw)?;
    if !step.escaped && step.value == '{' {
      if raw + 1 < content.len() && content.char_at(raw + 1) == '{' {
        // A doubled brace stands for one brace in the message, but both bytes
        // stay in the cooked literal: the runtime collapses them. The eaten
        // text therefore keeps its two offsets.
        raw += 2;
        cooked += 2;
        continue;
      }
      if parsed.hole_count >= 32 {
        return Result::Err(FormatError::of(
          FormatProblem::TooManyHoles,
          span,
          raw,
        ));
      }
      let hole_start = cooked;
      let mut cursor = raw + 1;
      let mut hole_cooked = cooked + 1;
      let mut close = content.len();
      while cursor < content.len() {
        let inner = scan_step(content, cursor)?;
        if !inner.escaped && inner.value == '}' {
          close = cursor;
          break;
        }
        if !inner.escaped && inner.value == '{' {
          return Result::Err(FormatError::of(
            FormatProblem::NestedBrace,
            span,
            cursor,
          ));
        }
        hole_cooked += inner.cooked;
        cursor = inner.next;
      }
      if close >= content.len() {
        return Result::Err(FormatError::of(
          FormatProblem::UnterminatedHole,
          span,
          raw,
        ));
      }
      parsed.holes[parsed.hole_count] = parse_hole(
        content,
        raw + 1,
        close,
        cooked + 1,
        hole_start,
        hole_cooked + 1,
        span,
      )?;
      parsed.hole_count += 1;
      raw = close + 1;
      cooked = hole_cooked + 1;
      continue;
    }
    if !step.escaped && step.value == '}' {
      if raw + 1 < content.len() && content.char_at(raw + 1) == '}' {
        raw += 2;
        cooked += 2;
        continue;
      }
      return Result::Err(FormatError::of(
        FormatProblem::UnmatchedBrace,
        span,
        raw,
      ));
    }
    raw = step.next;
    cooked += step.cooked;
  }
  Result::Ok(parsed)
}

func parse_hole(
  content: *str,
  raw_start: usize,
  raw_end: usize,
  cooked_start: usize,
  start: usize,
  end: usize,
  span: usize,
) -> Result<HolePlan, FormatError> {
  let mut raw = raw_start;
  let mut cooked = cooked_start;
  let mut selector = empty_selector();
  if raw < raw_end {
    let first = scan_step(content, raw)?;
    if first.escaped {
      return Result::Err(FormatError::of(
        FormatProblem::EscapedSelector,
        span,
        raw,
      ));
    }
    if is_digit(first.value) {
      selector.kind = 1;
      let mut value: usize = 0;
      while raw < raw_end {
        let step = scan_step(content, raw)?;
        if step.escaped || !is_digit(step.value) {
          break;
        }
        let digit = (step.value.to_u32() - '0'.to_u32()) as usize;
        if value > (32 - digit) / 10 {
          return Result::Err(FormatError::of(
            FormatProblem::SelectorOutOfRange,
            span,
            raw,
          ));
        }
        value = value * 10 + digit;
        raw = step.next;
        cooked += step.cooked;
      }
      selector.index = value;
    } else if is_name_start(first.value) {
      selector.kind = 2;
      while raw < raw_end {
        let step = scan_step(content, raw)?;
        if step.escaped || !is_name_continue(step.value) {
          break;
        }
        raw = step.next;
        cooked += step.cooked;
      }
      selector.name_start = raw_start;
      selector.name_end = raw;
      selector.name_cooked_start = cooked_start;
      selector.name_cooked_end = cooked;
    } else if first.value != ':' {
      return Result::Err(FormatError::of(
        FormatProblem::MissingSelector,
        span,
        raw,
      ));
    }
  }

  let mut spec = empty_spec();
  if raw < raw_end {
    let colon = scan_step(content, raw)?;
    if colon.escaped || colon.value != ':' {
      return Result::Err(FormatError::of(
        FormatProblem::SpecColon,
        span,
        raw,
      ));
    }
    raw = colon.next;
    cooked += colon.cooked;
    spec = parse_spec(content, raw, raw_end, cooked, span)?;
  }
  Result::Ok(HolePlan {
    start: start,
    end: end,
    argument: 0,
    selector: selector,
    spec: spec,
  })
}

func parse_spec(
  content: *str,
  spec_start: usize,
  spec_end: usize,
  cooked_start: usize,
  span: usize,
) -> Result<SpecPlan, FormatError> {
  let mut spec = empty_spec();
  let mut raw = spec_start;
  let mut cooked = cooked_start;
  if raw >= spec_end {
    return Result::Ok(spec);
  }

  let first = scan_step(content, raw)?;
  let has_second = first.next < spec_end;
  let mut second = Step {
    next: first.next,
    cooked: 0,
    value: '\0',
    escaped: true,
  };
  if has_second {
    second = scan_step(content, first.next)?;
  }
  if has_second && !second.escaped && is_align(second.value) {
    spec.has_fill = true;
    spec.fill_offset = cooked;
    spec.align = align_tag(second.value);
    raw = second.next;
    cooked += first.cooked + second.cooked;
  } else if !first.escaped && is_align(first.value) {
    spec.align = align_tag(first.value);
    raw = first.next;
    cooked += first.cooked;
  }

  if raw < spec_end {
    let step = scan_step(content, raw)?;
    if !step.escaped && (step.value == '+' || step.value == '-' || step.value == ' ') {
      if step.value == '+' {
        spec.sign = 1;
      } else if step.value == ' ' {
        spec.sign = 2;
      }
      raw = step.next;
      cooked += step.cooked;
    }
  }
  if raw < spec_end {
    let step = scan_step(content, raw)?;
    if !step.escaped && step.value == '#' {
      spec.alternate = true;
      raw = step.next;
      cooked += step.cooked;
    }
  }
  if raw < spec_end {
    let step = scan_step(content, raw)?;
    if !step.escaped && step.value == '0' {
      spec.zero = true;
      raw = step.next;
      cooked += step.cooked;
    }
  }
  if raw < spec_end {
    let step = scan_step(content, raw)?;
    if !step.escaped && is_digit(step.value) {
      let number = read_number(content, raw, spec_end, span)?;
      spec.width = number.value;
      raw = number.next;
      cooked += number.cooked;
    }
  }
  if raw < spec_end {
    let step = scan_step(content, raw)?;
    if !step.escaped && step.value == '.' {
      raw = step.next;
      cooked += step.cooked;
      let number = read_number(content, raw, spec_end, span)?;
      spec.has_precision = true;
      spec.precision = number.value;
      raw = number.next;
      cooked += number.cooked;
    }
  }
  if raw < spec_end {
    let step = scan_step(content, raw)?;
    if step.escaped {
      return Result::Err(FormatError::of(
        FormatProblem::EscapedPresentation,
        span,
        raw,
      ));
    }
    if step.value == '?' {
      spec.presentation = 1;
    } else if step.value == 'b' {
      spec.presentation = 2;
    } else if step.value == 'o' {
      spec.presentation = 3;
    } else if step.value == 'x' {
      spec.presentation = 4;
    } else if step.value == 'X' {
      spec.presentation = 5;
    } else if step.value == 'e' {
      spec.presentation = 6;
    } else if step.value == 'E' {
      spec.presentation = 7;
    } else {
      let next_is_number = step.next < spec_end
        && is_digit(content.char_at(step.next));
      if next_is_number {
        return Result::Err(FormatError::of(
          FormatProblem::FillWithoutAlign,
          span,
          raw,
        ));
      }
      return Result::Err(FormatError::of(
        FormatProblem::UnknownPresentation,
        span,
        raw,
      ));
    }
    raw = step.next;
    cooked += step.cooked;
  }
  if raw != spec_end {
    return Result::Err(FormatError::of(
      FormatProblem::TrailingSpec,
      span,
      raw,
    ));
  }
  Result::Ok(spec)
}

struct Number {
  value: usize,
  next: usize,
  cooked: usize,
}

func read_number(
  content: *str,
  start: usize,
  end: usize,
  span: usize,
) -> Result<Number, FormatError> {
  let mut raw = start;
  let mut cooked: usize = 0;
  let mut value: usize = 0;
  let mut digits: usize = 0;
  while raw < end {
    let step = scan_step(content, raw)?;
    if step.escaped || !is_digit(step.value) {
      break;
    }
    let digit = (step.value.to_u32() - '0'.to_u32()) as usize;
    if value > (65_536 - digit) / 10 {
      return Result::Err(FormatError::of(
        FormatProblem::JustificationTooLarge,
        span,
        raw,
      ));
    }
    value = value * 10 + digit;
    digits += 1;
    raw = step.next;
    cooked += step.cooked;
  }
  if digits == 0 {
    return Result::Err(FormatError::of(
      FormatProblem::PrecisionDigits,
      span,
      start,
    ));
  }
  Result::Ok(Number {
    value: value,
    next: raw,
    cooked: cooked,
  })
}

func align_tag(value: char) -> usize {
  if value == '<' {
    1
  } else if value == '>' {
    2
  } else if value == '^' {
    3
  } else {
    0
  }
}

/// Parses the caller's argument list into bounded expression entries.
@macro_helper
internal func parse_arguments(
  stream: TokenStream,
  start: usize,
  span: usize,
) -> Result<ArgumentPlanList, FormatError> {
  let mut list = empty_arguments();
  let mut index = start;
  while index < stream.len() {
    if list.count >= 32 {
      return Result::Err(FormatError::of(
        FormatProblem::TooManyArguments,
        span,
        index,
      ));
    }
    let mut argument = empty_argument();
    let mut value_start = index;
    if index + 1 < stream.len()
      && stream.at(index).kind() == 2
      && stream.at(index + 1).kind() == 57 {
      let name = stream.at(index);
      argument.has_name = true;
      argument.name = name.handle();
      argument.name_span = name.span();
      value_start = index + 2;
      if value_start >= stream.len() {
        return Result::Err(FormatError::of(
          FormatProblem::NamedArgumentExpression,
          span,
          index,
        ));
      }
      if stream.at(value_start).kind() == 39 {
        return Result::Err(FormatError::of(
          FormatProblem::NamedArgumentExpression,
          span,
          value_start,
        ));
      }
    }
    if stream.at(value_start).kind() == 39 {
      return Result::Err(FormatError::of(
        FormatProblem::EmptyArgument,
        span,
        value_start,
      ));
    }
    // The cursor stops after the expression, so its position is the length in
    // stream positions. `Parsed::consumed` counts flattened tokens instead,
    // which disagrees with the stream as soon as the expression holds a group.
    let cursor = Cursor::new(stream.slice(value_start, stream.len()));
    let parsed = parse_expr(&cursor);
    if parsed.consumed() == 0 {
      return Result::Err(FormatError::of(
        FormatProblem::NotAnExpression,
        span,
        value_start,
      ));
    }
    let value_end = value_start + cursor.mark();
    argument.value = stream.slice(value_start, value_end).handle();
    argument.value_span = stream.at(value_start).span();
    let mut previous: usize = 0;
    while previous < list.count {
      if argument.has_name
        && list.arguments[previous].has_name
        && Token::from_handle(list.arguments[previous].name).text()
          == Token::from_handle(argument.name).text() {
        return Result::Err(FormatError::of(
          FormatProblem::DuplicateNamed,
          argument.name_span,
          0,
        ));
      }
      previous += 1;
    }
    list.arguments[list.count] = argument;
    list.count += 1;
    index = value_end;
    if index < stream.len() {
      if stream.at(index).kind() != 39 {
        return Result::Err(FormatError::of(
          FormatProblem::MissingComma,
          span,
          index,
        ));
      }
      index += 1;
      if index >= stream.len() {
        break;
      }
    }
  }
  Result::Ok(list)
}
