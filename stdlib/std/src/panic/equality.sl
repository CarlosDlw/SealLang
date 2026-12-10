//! What `assert_eq!` and `assert_ne!` emit.
//!
//! Both values are read once, exactly as `==` and `!=` read them: a place is
//! borrowed, so the caller's value is still usable after the assertion, and a
//! temporary is moved into a local, so a side effect in it runs once. The
//! report formats the two operands with the developer presentation, which is the
//! same requirement the ordinary equality read places on them.

module panic::equality;

use supermacro::Cursor;
use supermacro::Diagnostic;
use supermacro::Expansion;
use supermacro::Expr;
use supermacro::Ident;
use supermacro::Invocation;
use supermacro::Outcome;
use supermacro::TokenStream;
use supermacro::fresh_ident;
use supermacro::parse_expr;
use supermacro::quote::quote_empty;
use supermacro::quote::quote_group;
use supermacro::quote::quote_join;
use supermacro::quote::quote_string;
use supermacro::quote::quote_text;
use panic::call::report_call;

/// Returns the tokens of one equality assertion.
///
/// `equal` selects `assert_eq!` from `assert_ne!`: the operator, the text the
/// report names, and the direction of the comparison.
@macro_helper
internal func equality_expansion(input: Invocation, equal: bool) -> Outcome<Expr> {
  let name = if equal { "assert_eq!" } else { "assert_ne!" };
  let operator = if equal { " == " } else { " != " };
  let claim = if equal { "left == right" } else { "left != right" };
  let stream = input.tokens();
  let cursor = Cursor::new(stream);
  let left = parse_expr(&cursor);
  let left_end = cursor.mark();
  if left_end == 0 || left.consumed() == 0 {
    return Outcome::Failed(
      Diagnostic::error(0, message(name))
        .help("pass the two values to compare, as in `assert_eq!(left, right)`"),
    );
  }
  if left_end >= stream.len() || stream.at(left_end).kind() != 39 {
    return Outcome::Failed(
      Diagnostic::error(stream.at(left_end - 1).span(), "expected `,` after the first value")
        .help("pass the two values to compare, as in `assert_eq!(left, right)`"),
    );
  }
  let right_start = left_end + 1;
  if right_start >= stream.len() {
    return Outcome::Failed(
      Diagnostic::error(stream.at(left_end).span(), message(name))
        .help("pass the two values to compare, as in `assert_eq!(left, right)`"),
    );
  }
  let right_cursor = Cursor::new(stream.slice(right_start, stream.len()));
  let right = parse_expr(&right_cursor);
  let right_end = right_cursor.mark();
  if right_end == 0 || right.consumed() == 0 {
    return Outcome::Failed(
      Diagnostic::error(stream.at(right_start).span(), "this is not a value")
        .help("pass the two values to compare, as in `assert_eq!(left, right)`"),
    );
  }
  let mut custom = quote_empty();
  let after = right_start + right_end;
  if after < stream.len() {
    if stream.at(after).kind() != 39 {
      return Outcome::Failed(
        Diagnostic::error(stream.at(after).span(), "expected `,` after the second value")
          .help("separate the values from their message with `,`"),
      );
    }
    custom = stream.slice(after + 1, stream.len());
  }
  let left_tokens = stream.slice(0, left_end);
  let right_tokens = stream.slice(right_start, right_start + right_end);
  Outcome::Ok(Expansion::of(block(
    &left_tokens,
    &right_tokens,
    custom,
    operator,
    claim,
    input.span(),
  )))
}

/// Returns the tokens of the assertion body.
@macro_helper
func block(
  left: *TokenStream,
  right: *TokenStream,
  custom: TokenStream,
  operator: *str,
  claim: *str,
  span: usize,
) -> TokenStream {
  let left_local = fresh_ident("__assert_left", 0);
  let right_local = fresh_ident("__assert_right", 0);
  let left_place = is_place(*left);
  let right_place = is_place(*right);
  let mut body = quote_text("{ let ");
  body = quote_join(body, left_local.to_stream());
  body = quote_join(body, quote_text(" = "));
  if left_place {
    body = quote_join(body, quote_text("&"));
  }
  body = quote_join(body, *left);
  body = quote_join(body, quote_text("; let "));
  body = quote_join(body, right_local.to_stream());
  body = quote_join(body, quote_text(" = "));
  if right_place {
    body = quote_join(body, quote_text("&"));
  }
  body = quote_join(body, *right);
  body = quote_join(body, quote_text("; if !("));
  body = quote_join(body, operand(left_local, left_place));
  body = quote_join(body, quote_text(operator));
  body = quote_join(body, operand(right_local, right_place));
  body = quote_join(body, quote_text(") { "));
  body = quote_join(
    body,
    report(
      custom,
      operand(left_local, left_place),
      operand(right_local, right_place),
      claim,
      span,
    ),
  );
  quote_join(body, quote_text(" } }"))
}

/// Returns the report the failure runs.
///
/// A custom message comes first, on its own line, and the claim follows with the
/// two values the way the developer presentation writes them.
@macro_helper
func report(
  custom: TokenStream,
  left: TokenStream,
  right: TokenStream,
  claim: *str,
  span: usize,
) -> TokenStream {
  let report_local = fresh_ident("__assert_report", 0);
  let mut literal = string::String::with_capacity(96);
  let mut preamble = quote_empty();
  let mut arguments = quote_empty();
  if !custom.is_empty() {
    let custom_local = fresh_ident("__assert_custom", 0);
    literal.push_str("{}\n");
    let mut declaration = quote_text("let ");
    declaration = quote_join(declaration, custom_local.to_stream());
    declaration = quote_join(declaration, quote_text(": string::String = fmt::format!"));
    declaration = quote_join(declaration, quote_group(custom));
    preamble = quote_join(declaration, quote_text("; "));
    let mut first = custom_local.to_stream();
    first = quote_join(first, quote_text(", "));
    arguments = first;
  }
  literal.push_str("assertion `");
  literal.push_str(claim);
  literal.push_str("` failed\n  left: {:?}\n  right: {:?}");
  let mut block = quote_text("{ ");
  block = quote_join(block, preamble);
  block = quote_join(block, quote_text("let "));
  block = quote_join(block, report_local.to_stream());
  block = quote_join(block, quote_text(": string::String = fmt::format!("));
  block = quote_join(block, quote_string(literal.as_str()));
  block = quote_join(block, quote_text(", "));
  block = quote_join(block, arguments);
  block = quote_join(block, left);
  block = quote_join(block, quote_text(", "));
  block = quote_join(block, right);
  block = quote_join(block, quote_text("); "));
  // The report call carries the invocation's span, so the run names the line the
  // program wrote; the literal and the operands keep the spans they arrived
  // with, which is where a diagnostic about either belongs.
  block = quote_join(block, report_call(report_local, span));
  quote_join(block, quote_text(" }"))
}

/// Returns the tokens that read one stored value.
@macro_helper
func operand(value: Ident, borrowed: bool) -> TokenStream {
  if borrowed {
    let mut tokens = quote_text("*");
    return quote_join(tokens, value.to_stream());
  }
  value.to_stream()
}

/// Reports whether `stream` names a place.
///
/// The rule is the formatting macro's: a path, a dereference, or a grouped form
/// of either names a place, and anything else is a temporary the assertion own
/// value must keep alive.
@macro_helper
func is_place(stream: TokenStream) -> bool {
  let length = stream.len();
  if length == 0 {
    return false;
  }
  let first = stream.at(0);
  if first.kind() == 52 {
    return is_place(stream.slice(1, length));
  }
  if first.kind() != 2 {
    return false;
  }
  let mut index: usize = 1;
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
    } else {
      return false;
    }
  }
  true
}

/// Returns the report for a call with the wrong values.
@macro_helper
func message(name: *str) -> *str {
  if name == "assert_eq!" {
    "`assert_eq!` needs two values to compare"
  } else {
    "`assert_ne!` needs two values to compare"
  }
}
