//! Shared token construction for the standard derives.
//!
//! Every derive writes an `impl` header from the annotated declaration and then
//! fills the body with tokens the caller wrote. The helpers here keep that
//! header in one place: the parameter list, the self type, the `where` clause,
//! and the variant patterns are the same for every trait, and a change to one
//! of them must not drift between the eight derives.
//!
//! The helpers never re-lex a caller's type or name. A field type is spliced as
//! the tokens the caller wrote, so a name resolves where the declaration was
//! written, not where the macro is defined.

module derive::common;

use supermacro::Expansion;
use supermacro::Ident;
use supermacro::Items;
use supermacro::Node;
use supermacro::Outcome;
use supermacro::StreamList;
use supermacro::TokenStream;
use supermacro::fresh_ident;
use supermacro::ok;
use supermacro::quote::quote_empty;
use supermacro::quote::quote_join;
use supermacro::quote::quote_repeat;
use supermacro::quote::quote_text;
use string::String;

/// The tag of a `where` clause in the syntax tree.
const WHERE_CLAUSE: usize = 27;

/// The tag of a lifetime token.
const LIFETIME: usize = 89;

/// The tag of a comma token.
const COMMA: usize = 39;

/// The tag of the `const` keyword token.
const CONST: usize = 30;

/// Returns whether `param` is a region parameter.
///
/// A region is a `GenericParam` node whose first token is a lifetime, so the
/// same list holds both kinds and a derive can skip the regions when it adds
/// trait bounds.
@macro_helper
internal func is_region(param: Node) -> bool {
  let tokens = param.tokens();
  if tokens.is_empty() {
    return false;
  }
  tokens.at(0).kind() == LIFETIME
}

/// Returns whether `param` is a const parameter.
///
/// A const parameter is a `GenericParam` node whose first token is `const`;
/// it is instantiated by a value, not a type, and receives no trait bound.
@macro_helper
internal func is_const_parameter(param: Node) -> bool {
  let tokens = param.tokens();
  if tokens.is_empty() {
    return false;
  }
  tokens.at(0).kind() == CONST
}

/// Returns whether `param` is a type parameter.
///
/// Regions and const parameters share the declaration's generic list with type
/// parameters, but only a type parameter receives a derived trait bound.
@macro_helper
internal func is_type_parameter(param: Node) -> bool {
  !is_region(param) && !is_const_parameter(param)
}

/// Returns the parameter list of `target`, or nothing when it wrote none.
///
/// The list keeps every parameter as the caller wrote it: inline bounds stay,
/// and a default type is already outside the parameter's span, so the emitted
/// `impl` never repeats a default.
@macro_helper
internal func generics(target: Node) -> TokenStream {
  let params = target.generics();
  if params.len() == 0 {
    return quote_empty();
  }
  let mut values = StreamList::new();
  let mut index: usize = 0;
  while index < params.len() {
    values.push(params.at(index).tokens());
    index += 1;
  }
  let mut parts = StreamList::new();
  parts.push(quote_text("<"));
  parts.push(quote_repeat(values, quote_text(", ")));
  parts.push(quote_text(">"));
  quote_repeat(parts, quote_empty())
}

/// Returns the self type of `target`, with every parameter as an argument.
///
/// A region argument is the region token itself and a type argument is the
/// parameter's name, so `Held<'a, T>` becomes `Held<'a, T>` in the `impl`.
@macro_helper
internal func self_type(target: Node) -> TokenStream {
  let name = target.name().to_stream();
  let params = target.generics();
  if params.len() == 0 {
    return name;
  }
  let mut values = StreamList::new();
  let mut index: usize = 0;
  while index < params.len() {
    values.push(params.at(index).name().to_stream());
    index += 1;
  }
  let mut parts = StreamList::new();
  parts.push(name);
  parts.push(quote_text("<"));
  parts.push(quote_repeat(values, quote_text(", ")));
  parts.push(quote_text(">"));
  quote_repeat(parts, quote_empty())
}

/// Returns the `where` clause of `target`, extended with `trait_path` bounds.
///
/// The written predicates come first, in their original order, and every type
/// parameter then receives the bound the derived implementation needs. A
/// region or const parameter receives none: neither is instantiated by a type
/// that can implement a trait.
@macro_helper
internal func where_clause(target: Node, trait_path: *str) -> TokenStream {
  let params = target.generics();
  let mut predicates = StreamList::new();
  let children = target.children();
  let mut index: usize = 0;
  while index < children.len() {
    let child = children.at(index);
    if child.kind().tag() == WHERE_CLAUSE {
      let tokens = child.tokens();
      let mut end = tokens.len();
      if end > 1 && tokens.at(end - 1).kind() == COMMA {
        end -= 1;
      }
      if end > 1 {
        predicates.push(tokens.slice(1, end));
      }
    }
    index += 1;
  }
  index = 0;
  while index < params.len() {
    let param = params.at(index);
    if is_type_parameter(param) {
      let mut parts = StreamList::new();
      parts.push(param.name().to_stream());
      parts.push(quote_text(": "));
      parts.push(quote_text(trait_path));
      predicates.push(quote_repeat(parts, quote_empty()));
    }
    index += 1;
  }
  if predicates.len() == 0 {
    return quote_empty();
  }
  let mut parts = StreamList::new();
  parts.push(quote_text("where "));
  parts.push(quote_repeat(predicates, quote_text(", ")));
  quote_repeat(parts, quote_empty())
}

/// Returns `impl<...> Trait for Name<...> where ...`.
@macro_helper
internal func impl_prefix(target: Node, trait_path: *str) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(quote_text("impl"));
  parts.push(generics(target));
  parts.push(quote_text(" "));
  parts.push(quote_text(trait_path));
  parts.push(quote_text(" for "));
  parts.push(self_type(target));
  parts.push(where_clause(target, trait_path));
  quote_repeat(parts, quote_empty())
}

/// Returns `self: *SelfTy`, the receiver every derived method writes.
@macro_helper
internal func self_param(target: Node) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(quote_text("self: *"));
  parts.push(self_type(target));
  quote_repeat(parts, quote_empty())
}

/// Returns `func signature { body }`.
@macro_helper
internal func method(signature: TokenStream, body: TokenStream) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(quote_text("func "));
  parts.push(signature);
  parts.push(quote_text(" { "));
  parts.push(body);
  parts.push(quote_text(" }"));
  quote_repeat(parts, quote_empty())
}

/// Wraps `prefix` and `body` as one emitted `impl` item.
@macro_helper
internal func finish(prefix: TokenStream, body: TokenStream) -> Outcome<Items> {
  let mut parts = StreamList::new();
  parts.push(prefix);
  parts.push(quote_text(" { "));
  parts.push(body);
  parts.push(quote_text(" }"));
  let expansion: Expansion<Items> = Expansion::of(quote_repeat(parts, quote_empty()));
  ok(expansion)
}

/// Returns `Name::Variant`.
@macro_helper
internal func variant_path(target: Node, variant: Node) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(target.name().to_stream());
  parts.push(quote_text("::"));
  parts.push(variant.name().to_stream());
  quote_repeat(parts, quote_empty())
}

/// Returns a pattern for `variant` that binds its fields in `bindings`.
///
/// A unit variant has no payload, a tuple variant binds positionally, and a
/// named variant binds each field by name. `bindings` must hold one stream per
/// field, in declaration order.
@macro_helper
internal func variant_pattern(
  target: Node,
  variant: Node,
  bindings: StreamList,
) -> TokenStream {
  let path = variant_path(target, variant);
  let shape = variant.field_shape();
  if shape == 0 {
    return path;
  }
  let mut parts = StreamList::new();
  parts.push(path);
  if shape == 1 {
    parts.push(quote_text("("));
    parts.push(quote_repeat(bindings, quote_text(", ")));
    parts.push(quote_text(")"));
    return quote_repeat(parts, quote_empty());
  }
  let fields = variant.fields();
  let mut values = StreamList::new();
  let mut index: usize = 0;
  while index < fields.len() {
    let mut pair = StreamList::new();
    pair.push(fields.at(index).name().to_stream());
    pair.push(quote_text(": "));
    pair.push(bindings.at(index));
    values.push(quote_repeat(pair, quote_empty()));
    index += 1;
  }
  parts.push(quote_text(" { "));
  parts.push(quote_repeat(values, quote_text(", ")));
  parts.push(quote_text(" }"));
  quote_repeat(parts, quote_empty())
}

/// Returns a pattern for `variant` that ignores every field.
@macro_helper
internal func variant_pattern_ignored(target: Node, variant: Node) -> TokenStream {
  let path = variant_path(target, variant);
  let shape = variant.field_shape();
  if shape == 0 {
    return path;
  }
  let fields = variant.fields();
  let mut parts = StreamList::new();
  parts.push(path);
  if shape == 1 {
    let mut values = StreamList::new();
    let mut index: usize = 0;
    while index < fields.len() {
      values.push(quote_text("_"));
      index += 1;
    }
    parts.push(quote_text("("));
    parts.push(quote_repeat(values, quote_text(", ")));
    parts.push(quote_text(")"));
    return quote_repeat(parts, quote_empty());
  }
  let mut values = StreamList::new();
  let mut index: usize = 0;
  while index < fields.len() {
    let mut pair = StreamList::new();
    pair.push(fields.at(index).name().to_stream());
    pair.push(quote_text(": _"));
    values.push(quote_repeat(pair, quote_empty()));
    index += 1;
  }
  parts.push(quote_text(" { "));
  parts.push(quote_repeat(values, quote_text(", ")));
  parts.push(quote_text(" }"));
  quote_repeat(parts, quote_empty())
}

/// Returns a constructor for `variant` from `values`.
@macro_helper
internal func variant_constructor(
  target: Node,
  variant: Node,
  values: StreamList,
) -> TokenStream {
  let path = variant_path(target, variant);
  let shape = variant.field_shape();
  if shape == 0 {
    return path;
  }
  let mut parts = StreamList::new();
  parts.push(path);
  if shape == 1 {
    parts.push(quote_text("("));
    parts.push(quote_repeat(values, quote_text(", ")));
    parts.push(quote_text(")"));
    return quote_repeat(parts, quote_empty());
  }
  let fields = variant.fields();
  let mut pairs = StreamList::new();
  let mut index: usize = 0;
  while index < fields.len() {
    let mut pair = StreamList::new();
    pair.push(fields.at(index).name().to_stream());
    pair.push(quote_text(": "));
    pair.push(values.at(index));
    pairs.push(quote_repeat(pair, quote_empty()));
    index += 1;
  }
  parts.push(quote_text(" { "));
  parts.push(quote_repeat(pairs, quote_text(", ")));
  parts.push(quote_text(" }"));
  quote_repeat(parts, quote_empty())
}

/// Returns a constructor for `target` from one value per field.
@macro_helper
internal func struct_constructor(target: Node, values: StreamList) -> TokenStream {
  let fields = target.fields();
  let mut parts = StreamList::new();
  parts.push(target.name().to_stream());
  if fields.len() == 0 {
    parts.push(quote_text(" { }"));
    return quote_repeat(parts, quote_empty());
  }
  let mut pairs = StreamList::new();
  let mut index: usize = 0;
  while index < fields.len() {
    let mut pair = StreamList::new();
    pair.push(fields.at(index).name().to_stream());
    pair.push(quote_text(": "));
    pair.push(values.at(index));
    pairs.push(quote_repeat(pair, quote_empty()));
    index += 1;
  }
  parts.push(quote_text(" { "));
  parts.push(quote_repeat(pairs, quote_text(", ")));
  parts.push(quote_text(" }"));
  quote_repeat(parts, quote_empty())
}

/// Returns a fresh binding named `prefix` followed by `index`.
///
/// The binding is fresh, so a field named `__l0` in the caller cannot capture
/// it, and the same value is used in the pattern and in the body.
@macro_helper
internal func binding(index: usize, prefix: *str) -> Ident {
  let mut name = String::new();
  name.push_str(prefix);
  write_number(&mut name, index);
  fresh_ident(name.as_str(), 0)
}

/// Returns `prefix` followed by the field's name.
@macro_helper
internal func field_access(prefix: *str, field: Node) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(quote_text(prefix));
  parts.push(field.name().to_stream());
  quote_repeat(parts, quote_empty())
}

/// Returns `left.method(args)`.
@macro_helper
internal func call(left: TokenStream, method_name: *str, args: TokenStream) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(left);
  parts.push(quote_text("."));
  parts.push(quote_text(method_name));
  parts.push(quote_text("("));
  parts.push(args);
  parts.push(quote_text(")"));
  quote_repeat(parts, quote_empty())
}

/// Returns `left.method(&right)`.
@macro_helper
internal func compare(left: TokenStream, right: TokenStream, method_name: *str) -> TokenStream {
  call(left, method_name, quote_join(quote_text("&"), right))
}

/// Returns every expression joined with `&&`, or `true` when there is none.
@macro_helper
internal func and_all(expressions: StreamList) -> TokenStream {
  if expressions.len() == 0 {
    return quote_text("true");
  }
  quote_repeat(expressions, quote_text(" && "))
}

/// Writes `value` in decimal, without building a string first.
@macro_helper
internal func write_number(body: *mut String, value: usize) {
  let digits: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
  if value >= 10 {
    write_number(body, value / 10);
  }
  body.push(digits[value % 10]);
}
