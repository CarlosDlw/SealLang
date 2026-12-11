//! The formatting macros and the code they emit.
//!
//! The macro body validates the literal and the argument list, maps every hole
//! to a source argument, and emits ordinary calls to `std::fmt` and `std::io`.
//! Every argument expression is evaluated once into a hidden local before the
//! `Message` is built, so a repeated named hole never repeats its side effects.

module formatting;

use core::option::Option;
use core::result::Result;
use supermacro::Cursor;
use supermacro::Def;
use supermacro::DefKind;
use supermacro::Diagnostic;
use supermacro::Expansion;
use supermacro::Expr;
use supermacro::Ident;
use supermacro::Invocation;
use supermacro::Outcome;
use supermacro::Token;
use supermacro::TokenStream;
use supermacro::TyView;
use supermacro::fresh_ident;
use supermacro::parse_as;
use supermacro::parse_expr;
use supermacro::quote::quote_empty;
use supermacro::quote::quote_join;
use supermacro::quote::quote_text;
use fmt::format_parser::ParsedFormat;
use fmt::format_parser::SpecPlan;
use fmt::format_parser::parse_arguments;
use fmt::format_parser::parse_format;
use fmt::format_scanner::FormatError;
use fmt::format_scanner::FormatProblem;

struct InvocationPlan {
  /// The literal as an expression; the empty literal when none was written.
  literal: TokenStream,
  /// The validated holes and arguments, in cooked offsets and source order.
  parsed: ParsedFormat,
  sink: TokenStream,
  /// The explicit `target:` expression of a logging macro, or empty.
  target: TokenStream,
  kind: usize,
}

/// Reports whether `kind` is one of the logging macros.
///
/// `7` through `11` are `error!`, `warn!`, `info!`, `debug!`, and `trace!`,
/// in severity order. They share this parser because they share the literal and
/// the argument list; they differ in the level they emit and in accepting a
/// `target:` prefix.
@macro_helper
func is_logging(kind: usize) -> bool {
  kind >= 7
}

@macro_helper
internal func format_expansion(input: Invocation, kind: usize) -> Outcome<Expr> {
  let plan = match parse_invocation(input, kind) {
    Result::Ok(plan) => plan,
    Result::Err(error) => {
      return refusal(error, kind);
    }
  };
  emit(plan)
}

/// Splits the invocation, parses its literal, and maps holes to arguments.
///
/// The literal's text stays borrowed inside this function: it is the source the
/// scanner reads, and the plan that leaves holds cooked offsets and argument
/// indices, never a borrow.
@macro_helper
func parse_invocation(input: Invocation, kind: usize) -> Result<InvocationPlan, FormatError> {
  let stream = input.tokens();
  if is_logging(kind) {
    let mut index: usize = 0;
    let mut target = quote_empty();
    // `target:` is only accepted first, before the literal: it is the filter
    // key, so it must be evaluable before any argument.
    if stream.len() >= 2
      && stream.at(0).kind() == 2
      && stream.at(0).text() == "target"
      && stream.at(1).kind() == 41 {
      let rest = stream.slice(2, stream.len());
      let cursor = Cursor::new(rest);
      let target_parsed = parse_expr(&cursor);
      let target_end = cursor.mark();
      if target_end == 0 || target_parsed.consumed() == 0 {
        return Result::Err(FormatError::of(
          FormatProblem::TargetInvalid,
          stream.at(1).span(),
          0,
        ));
      }
      target = rest.slice(0, target_end);
      index = 2 + target_end;
      if index >= stream.len() {
        return Result::Err(FormatError::of(
          FormatProblem::ExpectedLiteral,
          stream.at(0).span(),
          0,
        ));
      }
      if stream.at(index).kind() != 39 {
        return Result::Err(FormatError::of(
          FormatProblem::LiteralComma,
          stream.at(index).span(),
          0,
        ));
      }
      index += 1;
    }
    if index >= stream.len() {
      return empty_invocation(quote_empty(), target, kind);
    }
    let token = stream.at(index);
    if token.kind() != 5 {
      return Result::Err(FormatError::of(FormatProblem::ExpectedLiteral, token.span(), 0));
    }
    index += 1;
    if index < stream.len() {
      if stream.at(index).kind() != 39 {
        return Result::Err(FormatError::of(
          FormatProblem::LiteralComma,
          stream.at(index).span(),
          0,
        ));
      }
      index += 1;
    }
    let parsed = match parse_literal(token.text(), token.span(), stream, index) {
      Result::Ok(parsed) => parsed,
      Result::Err(error) => {
        return Result::Err(error);
      }
    };
    return Result::Ok(InvocationPlan {
      literal: token.to_stream(),
      parsed: parsed,
      sink: quote_empty(),
      target: target,
      kind: kind,
    });
  }

  if kind == 5 || kind == 6 {
    if stream.len() == 0 {
      return Result::Err(FormatError::of(FormatProblem::SinkRequired, 0, 0));
    }
    // The cursor stops after the sink expression, so its position is where the
    // literal starts, in stream positions rather than flattened tokens.
    let sink_cursor = Cursor::new(stream);
    let sink_parsed = parse_expr(&sink_cursor);
    let sink_end = sink_cursor.mark();
    if sink_end == 0 || sink_parsed.consumed() == 0 {
      return Result::Err(FormatError::of(FormatProblem::SinkRequired, 0, 0));
    }
    let sink = stream.slice(0, sink_end);
    let mut index = sink_end;
    if index >= stream.len() {
      return empty_invocation(sink, quote_empty(), kind);
    }
    if stream.at(index).kind() != 39 {
      return Result::Err(FormatError::of(
        FormatProblem::SinkComma,
        stream.at(index).span(),
        0,
      ));
    }
    index += 1;
    if index >= stream.len() {
      return empty_invocation(sink, quote_empty(), kind);
    }
    let token = stream.at(index);
    if token.kind() != 5 {
      return Result::Err(FormatError::of(FormatProblem::ExpectedLiteral, token.span(), 0));
    }
    index += 1;
    if index < stream.len() {
      if stream.at(index).kind() != 39 {
        return Result::Err(FormatError::of(
          FormatProblem::LiteralComma,
          stream.at(index).span(),
          0,
        ));
      }
      index += 1;
    }
    let parsed = match parse_literal(token.text(), token.span(), stream, index) {
      Result::Ok(parsed) => parsed,
      Result::Err(error) => {
        return Result::Err(error);
      }
    };
    return Result::Ok(InvocationPlan {
      literal: token.to_stream(),
      parsed: parsed,
      sink: sink,
      target: quote_empty(),
      kind: kind,
    });
  }

  if stream.len() == 0 {
    return empty_invocation(quote_empty(), quote_empty(), kind);
  }
  let token = stream.at(0);
  if token.kind() != 5 {
    return Result::Err(FormatError::of(FormatProblem::ExpectedLiteral, token.span(), 0));
  }
  let mut index: usize = 1;
  if index < stream.len() {
    if stream.at(index).kind() != 39 {
      return Result::Err(FormatError::of(
        FormatProblem::LiteralComma,
        stream.at(index).span(),
        0,
      ));
    }
    index += 1;
  }
  let parsed = match parse_literal(token.text(), token.span(), stream, index) {
    Result::Ok(parsed) => parsed,
    Result::Err(error) => {
      return Result::Err(error);
    }
  };
  Result::Ok(InvocationPlan {
    literal: token.to_stream(),
    parsed: parsed,
    sink: quote_empty(),
    target: quote_empty(),
    kind: kind,
  })
}

/// Parses one literal and its argument list, then maps holes to arguments.
@macro_helper
func parse_literal(
  text: *str,
  span: usize,
  stream: TokenStream,
  start: usize,
) -> Result<ParsedFormat, FormatError> {
  let mut parsed = match parse_format(text, span) {
    Result::Ok(parsed) => parsed,
    Result::Err(error) => {
      return Result::Err(error);
    }
  };
  let arguments = match parse_arguments(stream, start, span) {
    Result::Ok(arguments) => arguments,
    Result::Err(error) => {
      return Result::Err(error);
    }
  };
  parsed.arguments = arguments.arguments;
  parsed.argument_count = arguments.count;
  match assign_arguments(&mut parsed, text, span) {
    Result::Ok(_) => {}
    Result::Err(error) => {
      return Result::Err(error);
    }
  }
  Result::Ok(parsed)
}

/// Describes an invocation that wrote no format literal at all.
///
/// `println!()` and `write!(sink)` are the empty format: one literal with no
/// pieces and no arguments.
@macro_helper
func empty_invocation(
  sink: TokenStream,
  target: TokenStream,
  kind: usize,
) -> Result<InvocationPlan, FormatError> {
  let parsed = match parse_format("\"\"", 0) {
    Result::Ok(parsed) => parsed,
    Result::Err(error) => {
      return Result::Err(error);
    }
  };
  Result::Ok(InvocationPlan {
    literal: quote_text("\"\""),
    parsed: parsed,
    sink: sink,
    target: target,
    kind: kind,
  })
}

func expects_literal(kind: usize) -> *str {
  if kind == 7 {
    "`error!` expects a string literal after its target"
  } else if kind == 8 {
    "`warn!` expects a string literal after its target"
  } else if kind == 9 {
    "`info!` expects a string literal after its target"
  } else if kind == 10 {
    "`debug!` expects a string literal after its target"
  } else if kind == 11 {
    "`trace!` expects a string literal after its target"
  } else if kind == 0 {
    "`format!` expects a string literal as its first argument"
  } else if kind == 1 {
    "`print!` expects a string literal as its first argument"
  } else if kind == 2 {
    "`println!` expects a string literal as its first argument"
  } else if kind == 3 {
    "`eprint!` expects a string literal as its first argument"
  } else if kind == 4 {
    "`eprintln!` expects a string literal as its first argument"
  } else if kind == 5 {
    "`write!` expects a string literal after its sink"
  } else {
    "`writeln!` expects a string literal after its sink"
  }
}

func write_requires_sink(kind: usize) -> *str {
  if kind == 5 {
    "`write!` requires a sink"
  } else {
    "`writeln!` requires a sink"
  }
}

@macro_helper
func refusal(error: FormatError, kind: usize) -> Outcome<Expr> {
  let message = if error.problem == FormatProblem::ExpectedLiteral {
    expects_literal(kind)
  } else if error.problem == FormatProblem::SinkRequired {
    write_requires_sink(kind)
  } else {
    error.problem.message()
  };
  Outcome::Failed(
    Diagnostic::error(error.span, message)
      .label(error.span, message),
  )
}

@macro_helper
func assign_arguments(
  parsed: *mut ParsedFormat,
  text: *str,
  span: usize,
) -> Result<(), FormatError> {
  // Named selectors record raw offsets into the literal's content, which is the
  // text between the quotes.
  let content = text.slice(1, text.len() - 1);
  let mut positional_count: usize = 0;
  let mut index: usize = 0;
  while index < (*parsed).argument_count {
    if !(*parsed).arguments[index].has_name {
      (*parsed).positional[positional_count] = index;
      positional_count += 1;
    }
    index += 1;
  }
  (*parsed).positional_count = positional_count;

  let mut used: [bool; 32] = [false; 32];
  let mut automatic_seen = false;
  let mut explicit_seen = false;
  let mut automatic_index: usize = 0;
  let mut hole_index: usize = 0;
  while hole_index < (*parsed).hole_count {
    let selector = (*parsed).holes[hole_index].selector;
    let mut argument_index: usize = 0;
    if selector.kind == 0 {
      if explicit_seen {
        return Result::Err(FormatError::of(
          FormatProblem::MixedSelectors,
          span,
          0,
        ));
      }
      if automatic_index >= positional_count {
        return Result::Err(FormatError::of(
          FormatProblem::MissingPositional,
          span,
          0,
        ));
      }
      argument_index = (*parsed).positional[automatic_index];
      automatic_index += 1;
      automatic_seen = true;
    } else if selector.kind == 1 {
      if automatic_seen {
        return Result::Err(FormatError::of(
          FormatProblem::MixedSelectors,
          span,
          0,
        ));
      }
      if selector.index >= positional_count {
        return Result::Err(FormatError::of(
          FormatProblem::MissingPositional,
          span,
          0,
        ));
      }
      argument_index = (*parsed).positional[selector.index];
      explicit_seen = true;
    } else {
      let mut found = false;
      let mut named_index: usize = 0;
      let selector_name = content.slice(selector.name_start, selector.name_end);
      while named_index < (*parsed).argument_count {
        if (*parsed).arguments[named_index].has_name
          && Token::from_handle((*parsed).arguments[named_index].name).text() == selector_name {
          argument_index = named_index;
          found = true;
          break;
        }
        named_index += 1;
      }
      if !found {
        return Result::Err(FormatError::of(
          FormatProblem::MissingNamed,
          span,
          0,
        ));
      }
    }
    (*parsed).holes[hole_index].argument = argument_index;
    used[argument_index] = true;
    hole_index += 1;
  }

  index = 0;
  while index < (*parsed).argument_count {
    if !used[index] {
      if (*parsed).arguments[index].has_name {
        return Result::Err(FormatError::of(
          FormatProblem::UnusedNamed,
          (*parsed).arguments[index].name_span,
          0,
        ));
      }
      return Result::Err(FormatError::of(
        FormatProblem::UnusedPositional,
        (*parsed).arguments[index].value_span,
        0,
      ));
    }
    index += 1;
  }
  Result::Ok(())
}

@macro_helper
func emit(plan: InvocationPlan) -> Outcome<Expr> {
  if is_logging(plan.kind) {
    return emit_logging(plan);
  }
  let parsed = plan.parsed;
  let literal_local = fresh_ident("__fmt_literal", 0);
  let holes_local = fresh_ident("__fmt_holes", 0);
  let arguments_local = fresh_ident("__fmt_arguments", 0);
  let message_local = fresh_ident("__fmt_message", 0);
  let sink_local = fresh_ident("__fmt_sink", 0);
  let mut locals: [Ident; 32] = [fresh_ident("__fmt_arg", 0); 32];
  let mut index: usize = 0;
  while index < parsed.argument_count {
    locals[index] = fresh_ident("__fmt_arg", 0);
    index += 1;
  }

  let mut block = quote_text("{ ");
  // The sink is the first argument of `write!` and `writeln!`, so it is
  // evaluated first, once, before any argument expression.
  if plan.kind == 5 || plan.kind == 6 {
    block = quote_join(block, quote_text("let "));
    block = quote_join(block, sink_local.to_stream());
    block = quote_join(block, quote_text(" = "));
    block = quote_join(block, plan.sink);
    block = quote_join(block, quote_text("; "));
  }
  block = quote_join(block, quote_text("let "));
  block = quote_join(block, literal_local.to_stream());
  block = quote_join(block, quote_text(": *str = "));
  block = quote_join(block, plan.literal.to_stream());
  block = quote_join(block, quote_text("; "));
  index = 0;
  while index < parsed.argument_count {
    block = quote_join(block, quote_text("let "));
    block = quote_join(block, locals[index].to_stream());
    block = quote_join(block, quote_text(" = "));
    // A place is borrowed so formatting never consumes the caller's value; a
    // temporary is moved into the local because the language refuses a
    // reference to a temporary, and the local keeps it alive for the message.
    if is_place(parsed.arguments[index].value) {
      block = quote_join(block, quote_text("&"));
    }
    block = quote_join(
      block,
      TokenStream::from_handle(parsed.arguments[index].value),
    );
    block = quote_join(block, quote_text("; "));
    index += 1;
  }
  block = quote_join(
    block,
    build_holes(&parsed, holes_local, literal_local),
  );
  block = quote_join(
    block,
    build_arguments(&parsed, arguments_local, locals),
  );
  block = quote_join(
    block,
    build_message(message_local, literal_local, holes_local, arguments_local),
  );
  block = quote_join(
    block,
    build_call(plan, sink_local, message_local),
  );
  block = quote_join(block, quote_text(" }"));
  let expansion: Expansion<Expr> = Expansion::of(block);
  Outcome::Ok(expansion)
}

/// Emits the gated block of a logging macro.
///
/// The target is evaluated once before the gate because it is the filter key;
/// everything else — the arguments, the hole table, the fields, and the
/// message — lives inside the `enabled` branch, so a disabled level evaluates
/// no argument, reads no clock, and allocates nothing. The emitted call names
/// the level the macro stands for and passes the fields the named arguments
/// contributed.
@macro_helper
func emit_logging(plan: InvocationPlan) -> Outcome<Expr> {
  let parsed = plan.parsed;
  let literal_local = fresh_ident("__log_literal", 0);
  let holes_local = fresh_ident("__log_holes", 0);
  let arguments_local = fresh_ident("__log_arguments", 0);
  let message_local = fresh_ident("__log_message", 0);
  let target_local = fresh_ident("__log_target", 0);
  let fields_local = fresh_ident("__log_fields", 0);
  let mut locals: [Ident; 32] = [fresh_ident("__log_arg", 0); 32];
  let mut index: usize = 0;
  while index < parsed.argument_count {
    locals[index] = fresh_ident("__log_arg", 0);
    index += 1;
  }

  let mut block = quote_text("{ let ");
  block = quote_join(block, target_local.to_stream());
  block = quote_join(block, quote_text(": *str = "));
  if plan.target.len() == 0 {
    // The module path is a compile-time constant that reports the invocation,
    // so the common case costs nothing at run time.
    block = quote_join(block, quote_text("core::source::module_path()"));
  } else {
    block = quote_join(block, plan.target);
  }
  block = quote_join(block, quote_text("; if log::enabled(log::Level::"));
  block = quote_join(block, log_level_tokens(plan.kind));
  block = quote_join(block, quote_text(", "));
  block = quote_join(block, target_local.to_stream());
  block = quote_join(block, quote_text(") { "));

  block = quote_join(block, quote_text("let "));
  block = quote_join(block, literal_local.to_stream());
  block = quote_join(block, quote_text(": *str = "));
  block = quote_join(block, plan.literal.to_stream());
  block = quote_join(block, quote_text("; "));
  index = 0;
  while index < parsed.argument_count {
    block = quote_join(block, quote_text("let "));
    block = quote_join(block, locals[index].to_stream());
    block = quote_join(block, quote_text(" = "));
    if is_place(parsed.arguments[index].value) {
      block = quote_join(block, quote_text("&"));
    }
    block = quote_join(
      block,
      TokenStream::from_handle(parsed.arguments[index].value),
    );
    block = quote_join(block, quote_text("; "));
    index += 1;
  }
  block = quote_join(
    block,
    build_holes(&parsed, holes_local, literal_local),
  );
  block = quote_join(
    block,
    build_arguments(&parsed, arguments_local, locals),
  );
  block = quote_join(
    block,
    build_log_fields(&parsed, arguments_local, fields_local),
  );
  block = quote_join(
    block,
    build_message(message_local, literal_local, holes_local, arguments_local),
  );
  block = quote_join(block, quote_text("log::emit(log::Level::"));
  block = quote_join(block, log_level_tokens(plan.kind));
  block = quote_join(block, quote_text(", "));
  block = quote_join(block, target_local.to_stream());
  block = quote_join(block, quote_text(", core::source::location(), "));
  block = quote_join(block, message_local.to_stream());
  block = quote_join(block, quote_text(", &"));
  block = quote_join(block, fields_local.to_stream());
  block = quote_join(block, quote_text("[..]); } }"));
  let expansion: Expansion<Expr> = Expansion::of(block);
  Outcome::Ok(expansion)
}

/// Emits the level path component a logging macro stands for.
@macro_helper
func log_level_tokens(kind: usize) -> TokenStream {
  if kind == 7 {
    quote_text("Error")
  } else if kind == 8 {
    quote_text("Warn")
  } else if kind == 9 {
    quote_text("Info")
  } else if kind == 10 {
    quote_text("Debug")
  } else {
    quote_text("Trace")
  }
}

/// Emits the field table of a logging macro.
///
/// Every named argument is a field, named by the `{name}` hole that selected
/// it: the name's bytes are already in the literal, so the field stores cooked
/// offsets into it instead of a generated string. A named argument the literal
/// never mentions was already rejected, so every field has a hole.
@macro_helper
func build_log_fields(
  parsed: *ParsedFormat,
  arguments_local: Ident,
  fields_local: Ident,
) -> TokenStream {
  let mut elements = quote_empty();
  let mut count: usize = 0;
  let mut argument_index: usize = 0;
  while argument_index < (*parsed).argument_count {
    if (*parsed).arguments[argument_index].has_name {
      let mut hole_index: usize = 0;
      let mut selected: usize = 32;
      while hole_index < (*parsed).hole_count {
        let hole = (*parsed).holes[hole_index];
        if hole.selector.kind == 2 && hole.argument == argument_index {
          selected = hole_index;
          break;
        }
        hole_index += 1;
      }
      if selected < 32 {
        let selector = (*parsed).holes[selected].selector;
        if count > 0 {
          elements = quote_join(elements, quote_text(", "));
        }
        let mut entry = quote_text("fmt::Field { start: ");
        entry = quote_join(entry, selector.name_cooked_start.to_stream());
        entry = quote_join(entry, quote_text(", end: "));
        entry = quote_join(entry, selector.name_cooked_end.to_stream());
        entry = quote_join(entry, quote_text(", value: "));
        entry = quote_join(entry, arguments_local.to_stream());
        entry = quote_join(entry, quote_text("["));
        entry = quote_join(entry, selected.to_stream());
        entry = quote_join(entry, quote_text("] }"));
        elements = quote_join(elements, entry);
        count += 1;
      }
    }
    argument_index += 1;
  }
  let mut declaration = quote_text("let ");
  declaration = quote_join(declaration, fields_local.to_stream());
  declaration = quote_join(declaration, quote_text(": [fmt::Field; "));
  declaration = quote_join(declaration, count.to_stream());
  declaration = quote_join(declaration, quote_text("] = ["));
  declaration = quote_join(declaration, elements);
  quote_join(declaration, quote_text("]; "))
}

/// Emits the hole table into one named local with an explicit length.
///
/// The array is a local rather than a temporary so the message can take a slice
/// of it for the whole call, including the empty table of `println!()`.
@macro_helper
func build_holes(
  parsed: *ParsedFormat,
  holes_local: Ident,
  literal_local: Ident,
) -> TokenStream {
  let mut elements = quote_empty();
  let mut index: usize = 0;
  while index < (*parsed).hole_count {
    if index > 0 {
      elements = quote_join(elements, quote_text(", "));
    }
    let hole = (*parsed).holes[index];
    let mut element = quote_text("fmt::Hole { start: ");
    element = quote_join(element, hole.start.to_stream());
    element = quote_join(element, quote_text(", end: "));
    element = quote_join(element, hole.end.to_stream());
    element = quote_join(element, quote_text(", argument: "));
    element = quote_join(element, index.to_stream());
    element = quote_join(element, quote_text(", spec: "));
    element = quote_join(element, build_spec(hole.spec, literal_local));
    element = quote_join(element, quote_text(" }"));
    elements = quote_join(elements, element);
    index += 1;
  }
  let mut declaration = quote_text("let ");
  declaration = quote_join(declaration, holes_local.to_stream());
  declaration = quote_join(declaration, quote_text(": [fmt::Hole; "));
  declaration = quote_join(declaration, (*parsed).hole_count.to_stream());
  declaration = quote_join(declaration, quote_text("] = ["));
  declaration = quote_join(declaration, elements);
  quote_join(declaration, quote_text("]; "))
}

/// Emits one argument value per hole, in hole order.
///
/// Every entry borrows the local of the source argument the hole selected, so a
/// named hole written twice shares one evaluation but keeps its own presentation
/// when the two holes ask for different ones. `Hole::argument` names the entry.
@macro_helper
func build_arguments(
  parsed: *ParsedFormat,
  arguments_local: Ident,
  locals: [Ident; 32],
) -> TokenStream {
  let mut elements = quote_empty();
  let mut index: usize = 0;
  while index < (*parsed).hole_count {
    if index > 0 {
      elements = quote_join(elements, quote_text(", "));
    }
    let hole = (*parsed).holes[index];
    elements = quote_join(
      elements,
      build_argument(
        hole.spec.presentation,
        locals[hole.argument],
        is_place(parsed.arguments[hole.argument].value),
      ),
    );
    index += 1;
  }
  let mut declaration = quote_text("let ");
  declaration = quote_join(declaration, arguments_local.to_stream());
  declaration = quote_join(declaration, quote_text(": [fmt::Argument; "));
  declaration = quote_join(declaration, (*parsed).hole_count.to_stream());
  declaration = quote_join(declaration, quote_text("] = ["));
  declaration = quote_join(declaration, elements);
  quote_join(declaration, quote_text("]; "))
}

@macro_helper
func build_message(
  message_local: Ident,
  literal_local: Ident,
  holes_local: Ident,
  arguments_local: Ident,
) -> TokenStream {
  let mut message = quote_text("let ");
  message = quote_join(message, message_local.to_stream());
  message = quote_join(message, quote_text(" = fmt::Message { literal: "));
  message = quote_join(message, literal_local.to_stream());
  message = quote_join(message, quote_text(", holes: &"));
  message = quote_join(message, holes_local.to_stream());
  message = quote_join(message, quote_text("[..], arguments: &"));
  message = quote_join(message, arguments_local.to_stream());
  quote_join(message, quote_text("[..] }; "))
}

@macro_helper
func build_spec(spec: SpecPlan, literal_local: Ident) -> TokenStream {
  let mut result = quote_text("fmt::Spec { fill: ");
  if spec.has_fill {
    result = quote_join(result, literal_local.to_stream());
    result = quote_join(result, quote_text(".char_at("));
    result = quote_join(result, spec.fill_offset.to_stream());
    result = quote_join(result, quote_text(")"));
  } else {
    result = quote_join(result, quote_text("' '"));
  }
  result = quote_join(result, quote_text(", align: "));
  result = quote_join(result, align_tokens(spec.align));
  result = quote_join(result, quote_text(", sign: "));
  result = quote_join(result, sign_tokens(spec.sign));
  result = quote_join(result, quote_text(", alternate: "));
  result = quote_join(result, spec.alternate.to_stream());
  result = quote_join(result, quote_text(", zero: "));
  result = quote_join(result, spec.zero.to_stream());
  result = quote_join(result, quote_text(", width: "));
  result = quote_join(result, spec.width.to_stream());
  result = quote_join(result, quote_text(", precision: "));
  if spec.has_precision {
    result = quote_join(result, quote_text("core::option::Option::Some("));
    result = quote_join(result, spec.precision.to_stream());
    result = quote_join(result, quote_text(")"));
  } else {
    result = quote_join(result, quote_text("core::option::Option::None"));
  }
  quote_join(result, quote_text(" }"))
}

@macro_helper
func align_tokens(align: usize) -> TokenStream {
  if align == 1 {
    quote_text("fmt::Align::Left")
  } else if align == 2 {
    quote_text("fmt::Align::Right")
  } else if align == 3 {
    quote_text("fmt::Align::Center")
  } else {
    quote_text("fmt::Align::Default")
  }
}

@macro_helper
func sign_tokens(sign: usize) -> TokenStream {
  if sign == 1 {
    quote_text("fmt::Sign::Plus")
  } else if sign == 2 {
    quote_text("fmt::Sign::Space")
  } else {
    quote_text("fmt::Sign::Default")
  }
}

@macro_helper
func build_argument(
  presentation: usize,
  local: Ident,
  borrowed: bool,
) -> TokenStream {
  let mut result = if presentation == 1 {
    quote_text("fmt::Argument::developer(")
  } else if presentation == 2 {
    quote_text("fmt::Argument::binary(")
  } else if presentation == 3 {
    quote_text("fmt::Argument::octal(")
  } else if presentation == 4 {
    quote_text("fmt::Argument::lower_hex(")
  } else if presentation == 5 {
    quote_text("fmt::Argument::upper_hex(")
  } else if presentation == 6 {
    quote_text("fmt::Argument::lower_exp(")
  } else if presentation == 7 {
    quote_text("fmt::Argument::upper_exp(")
  } else {
    quote_text("fmt::Argument::human(")
  };
  if !borrowed {
    // The local owns the temporary, so the constructor takes its address.
    result = quote_join(result, quote_text("&"));
  }
  result = quote_join(result, local.to_stream());
  quote_join(result, quote_text(")"))
}

/// Reports whether an argument expression names a place.
///
/// A place is a path, a binding, a field, an index, or a dereference of one. The
/// expansion borrows those, so the message never takes ownership of a value the
/// caller still holds. Anything else is a temporary and goes into a hidden
/// local; a parenthesized base such as `(*self).field` is a place when its
/// content is.
@macro_helper
func is_place(value: usize) -> bool {
  let stream = TokenStream::from_handle(value);
  if !place_stream(stream) {
    return false;
  }
  // The syntactic walk accepts every path, but a path that names a variant or
  // a function is a value, not storage. Resolution separates those from the
  // declarations the HIR treats as place roots: constants and statics. A name
  // with no declaration, such as a local, keeps the syntactic answer.
  let path = ungrouped(stream);
  // A type-qualified variant such as `Marker::Empty` is not a module path, so
  // the whole-path declaration query refuses it. Ask the prefix first: a
  // variant is a value, not storage, and the failing query must not run while
  // an enclosing macro is still expanding its own fresh names.
  if path_is_variant(path) {
    return false;
  }
  match Def::resolve(path) {
    Result::Ok(definition) => match definition.kind() {
      DefKind::Const => true,
      DefKind::Static => true,
      _ => false,
    },
    // An unresolved name that is not a variant keeps the syntactic answer: a
    // local, a field, or an index has no declaration for the query to find.
    Result::Err(_) => true,
  }
}

/// Reports whether the last path segment names a variant of the enum before it.
///
/// The path must be exactly `Prefix::Name` with no trailing tokens. The prefix
/// resolves as a type, which is the spelling a qualified variant uses.
@macro_helper
func path_is_variant(path: TokenStream) -> bool {
  let length = path.len();
  if length < 3 {
    return false;
  }
  let separator = path.at(length - 2);
  if separator.text() != "::" {
    return false;
  }
  let name = path.at(length - 1).text();
  let prefix = path.slice(0, length - 2);
  let definition = match enum_definition(prefix) {
    Option::Some(value) => value,
    Option::None => { return false; },
  };
  match definition.variants() {
    Result::Ok(variants) => {
      let mut index: usize = 0;
      while index < variants.len() {
        match variants.at(index) {
          Option::Some(variant) => {
            if variant.name() == name {
              return true;
            }
          },
          Option::None => {},
        }
        index += 1;
      }
      false
    },
    Result::Err(_) => false,
  }
}

/// Resolves a path used before `::` to the enum it names.
///
/// A direct enum resolves by declaration. A type alias needs the type query,
/// which follows the alias to the nominal type the variant belongs to.
@macro_helper
func enum_definition(prefix: TokenStream) -> Option<Def> {
  match Def::resolve(prefix) {
    Result::Ok(definition) => match definition.kind() {
      DefKind::Enum => Option::Some(definition),
      DefKind::TypeAlias => match parse_as::<TyView>(Cursor::new(prefix)) {
        Result::Ok(view) => match view.resolved() {
          Result::Ok(ty) => match ty.def() {
            Option::Some(resolved) => match resolved.kind() {
              DefKind::Enum => Option::Some(resolved),
              _ => Option::None,
            },
            Option::None => Option::None,
          },
          Result::Err(_) => Option::None,
        },
        Result::Err(_) => Option::None,
      },
      _ => Option::None,
    },
    Result::Err(_) => Option::None,
  }
}

/// Removes the parentheses that wrap a whole path.
///
/// `place_stream` accepts a parenthesized base, so `(MARKER)` must resolve as
/// `MARKER` before the declaration query runs.
@macro_helper
func ungrouped(stream: TokenStream) -> TokenStream {
  if stream.len() == 1 && stream.at(0).kind() == 0 {
    let cursor = Cursor::new(stream);
    return ungrouped(cursor.ungroup());
  }
  stream
}

@macro_helper
func place_stream(stream: TokenStream) -> bool {
  let length = stream.len();
  if length == 0 {
    return false;
  }
  let first = stream.at(0);
  let mut index: usize = 1;
  if first.kind() == 52 {
    // A dereference of a place is a place.
    return place_stream(stream.slice(1, length));
  }
  if first.kind() == 0 && starts_with(first, '(') {
    let cursor = Cursor::new(stream.slice(0, 1));
    if !place_stream(cursor.ungroup()) {
      return false;
    }
  } else if first.kind() != 2 {
    return false;
  }
  while index < length {
    let token = stream.at(index);
    if token.kind() == 43 {
      if index + 1 >= length {
        return false;
      }
      let next = stream.at(index + 1).kind();
      if next != 2 && next != 3 {
        return false;
      }
      index += 2;
    } else if token.kind() == 42 {
      if index + 1 >= length || stream.at(index + 1).kind() != 2 {
        return false;
      }
      index += 2;
    } else if token.kind() == 0 && starts_with(token, '[') {
      index += 1;
    } else {
      return false;
    }
  }
  true
}

@macro_helper
func starts_with(token: Token, lead: char) -> bool {
  let text = token.text();
  text.len() > 0 && text.char_at(0) == lead
}

@macro_helper
func build_call(
  plan: InvocationPlan,
  sink_local: Ident,
  message_local: Ident,
) -> TokenStream {
  let mut call = if plan.kind == 0 {
    quote_text("fmt::format_message(&")
  } else if plan.kind == 1 {
    quote_text("io::print_message(&")
  } else if plan.kind == 2 {
    quote_text("io::println_message(&")
  } else if plan.kind == 3 {
    quote_text("io::eprint_message(&")
  } else if plan.kind == 4 {
    quote_text("io::eprintln_message(&")
  } else if plan.kind == 6 {
    quote_text("fmt::write_message_newline(")
  } else {
    quote_text("fmt::write_message(")
  };
  if plan.kind == 5 || plan.kind == 6 {
    call = quote_join(call, sink_local.to_stream());
    call = quote_join(call, quote_text(", &"));
  }
  call = quote_join(call, message_local.to_stream());
  quote_join(call, quote_text(")"))
}
