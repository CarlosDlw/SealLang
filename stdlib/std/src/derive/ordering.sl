//! The `PartialOrd` and `Ord` derives.
//!
//! A struct compares its fields lexicographically: the first field that is not
//! equal decides, and a value with no deciding field is equal. An enum compares
//! its variant tag first, in declaration order, and then the payload of the
//! shared variant the same way.
//!
//! `PartialOrd` returns `Option<Ordering>`, so a field whose comparison has no
//! answer makes the whole comparison have no answer. `Ord` returns `Ordering`
//! directly and requires `Eq` and `PartialOrd`; the compiler checks those
//! supertraits.
//!
//! A union is refused for both traits: only one field is active, and reading
//! another is undefined.

module derive::ordering;

use supermacro::Decl;
use supermacro::DeriveInput;
use supermacro::Diagnostic;
use supermacro::Items;
use supermacro::Node;
use supermacro::Outcome;
use supermacro::StreamList;
use supermacro::TokenStream;
use supermacro::fail;
use supermacro::quote::quote_empty;
use supermacro::quote::quote_repeat;
use supermacro::quote::quote_text;
use derive::common;

/// Derives `PartialOrd` for a struct or an enum.
///
/// ```seal
/// @derive(PartialEq, PartialOrd)
/// struct Point {
///   x: i32,
///   y: i32,
/// }
/// ```
///
/// Every type parameter receives a `PartialOrd` bound. A field type that does
/// not implement `PartialOrd` is reported by the compiler at the generated
/// comparison.
@supermacro(form = derive, budget(steps = 20_000_000))
public func PartialOrd(input: DeriveInput) -> Outcome<Items> {
  match input.decl() {
    Decl::Struct(_) => partial_struct_impl(input.target()),
    Decl::Enum(_) => partial_enum_impl(input.target()),
    Decl::Union(_) => fail(
      Diagnostic::error(
        input.derive_span(),
        "a union writes its own PartialOrd: reading an inactive field is undefined",
      ),
    ),
    _ => fail(
      Diagnostic::error(
        input.derive_span(),
        "PartialOrd derives on a struct or on an enum",
      ),
    ),
  }
}

/// Derives `Ord` for a struct or an enum.
///
/// `Ord` requires `Eq` and `PartialOrd`; derive those too, or write them by
/// hand. Every type parameter receives an `Ord` bound.
@supermacro(form = derive, budget(steps = 20_000_000))
public func Ord(input: DeriveInput) -> Outcome<Items> {
  match input.decl() {
    Decl::Struct(_) => total_struct_impl(input.target()),
    Decl::Enum(_) => total_enum_impl(input.target()),
    Decl::Union(_) => fail(
      Diagnostic::error(
        input.derive_span(),
        "a union writes its own Ord: reading an inactive field is undefined",
      ),
    ),
    _ => fail(
      Diagnostic::error(
        input.derive_span(),
        "Ord derives on a struct or on an enum",
      ),
    ),
  }
}

/// Writes the `PartialOrd` implementation for a struct declaration.
@macro_helper
func partial_struct_impl(target: Node) -> Outcome<Items> {
  let fields = target.fields();
  let mut expression = quote_text("core::option::Option::Some(core::cmp::Ordering::Equal)");
  let mut index = fields.len();
  while index > 0 {
    index -= 1;
    let field = fields.at(index);
    let left = common::field_access("(*self).", field);
    let right = common::field_access("(*other).", field);
    let comparison = common::compare(left, right, "partial_cmp");
    let binding = common::binding(index, "__ord");
    expression = partial_match(comparison, expression, binding.to_stream());
  }
  let mut signature = StreamList::new();
  signature.push(quote_text("partial_cmp("));
  signature.push(common::self_param(target));
  signature.push(quote_text(", other: *"));
  signature.push(common::self_type(target));
  signature.push(quote_text(") -> core::option::Option<core::cmp::Ordering>"));
  let method = common::method(quote_repeat(signature, quote_empty()), expression);
  common::finish(common::impl_prefix(target, "core::cmp::PartialOrd"), method)
}

/// Writes the `PartialOrd` implementation for an enum declaration.
@macro_helper
func partial_enum_impl(target: Node) -> Outcome<Items> {
  let variants = target.variants();
  let mut self_tags = StreamList::new();
  let mut other_tags = StreamList::new();
  let mut index: usize = 0;
  while index < variants.len() {
    let pattern = common::variant_pattern_ignored(target, variants.at(index));
    let mut arm = StreamList::new();
    arm.push(pattern);
    arm.push(quote_text(" => "));
    arm.push(index.to_stream());
    arm.push(quote_text(","));
    let arm = quote_repeat(arm, quote_empty());
    self_tags.push(arm);
    other_tags.push(arm);
    index += 1;
  }
  let mut body = StreamList::new();
  body.push(quote_text("let __self_tag = match self { "));
  body.push(quote_repeat(self_tags, quote_text(" ")));
  body.push(quote_text(" }; let __other_tag = match other { "));
  body.push(quote_repeat(other_tags, quote_text(" ")));
  body.push(quote_text(
    " }; if __self_tag < __other_tag { return core::option::Option::Some(core::cmp::Ordering::Less); } if __self_tag > __other_tag { return core::option::Option::Some(core::cmp::Ordering::Greater); } match self { ",
  ));
  let mut arms = StreamList::new();
  index = 0;
  while index < variants.len() {
    let variant = variants.at(index);
    let fields = variant.fields();
    let mut left_bindings = StreamList::new();
    let mut right_bindings = StreamList::new();
    let mut field_index: usize = 0;
    while field_index < fields.len() {
      left_bindings.push(common::binding(field_index, "__l").to_stream());
      right_bindings.push(common::binding(field_index, "__r").to_stream());
      field_index += 1;
    }
    let left_pattern = common::variant_pattern(target, variant, left_bindings);
    let equal = quote_text("core::option::Option::Some(core::cmp::Ordering::Equal)");
    let arm_body = if fields.len() == 0 {
      equal
    } else {
      let right_pattern = common::variant_pattern(target, variant, right_bindings);
      let comparison = partial_chain(left_bindings, right_bindings);
      let mut inner = StreamList::new();
      inner.push(quote_text("match other { "));
      inner.push(right_pattern);
      inner.push(quote_text(" => "));
      inner.push(comparison);
      inner.push(quote_text(", _ => "));
      inner.push(equal);
      inner.push(quote_text(" }"));
      quote_repeat(inner, quote_empty())
    };
    let mut arm = StreamList::new();
    arm.push(left_pattern);
    arm.push(quote_text(" => "));
    arm.push(arm_body);
    arm.push(quote_text(","));
    arms.push(quote_repeat(arm, quote_empty()));
    index += 1;
  }
  body.push(quote_repeat(arms, quote_text(" ")));
  body.push(quote_text(" }"));
  let mut signature = StreamList::new();
  signature.push(quote_text("partial_cmp("));
  signature.push(common::self_param(target));
  signature.push(quote_text(", other: *"));
  signature.push(common::self_type(target));
  signature.push(quote_text(") -> core::option::Option<core::cmp::Ordering>"));
  let method = common::method(
    quote_repeat(signature, quote_empty()),
    quote_repeat(body, quote_empty()),
  );
  common::finish(common::impl_prefix(target, "core::cmp::PartialOrd"), method)
}

/// Writes the `Ord` implementation for a struct declaration.
@macro_helper
func total_struct_impl(target: Node) -> Outcome<Items> {
  let fields = target.fields();
  let mut expression = quote_text("core::cmp::Ordering::Equal");
  let mut index = fields.len();
  while index > 0 {
    index -= 1;
    let field = fields.at(index);
    let left = common::field_access("(*self).", field);
    let right = common::field_access("(*other).", field);
    let comparison = common::compare(left, right, "cmp");
    let binding = common::binding(index, "__ord");
    expression = total_match(comparison, expression, binding.to_stream());
  }
  let mut signature = StreamList::new();
  signature.push(quote_text("cmp("));
  signature.push(common::self_param(target));
  signature.push(quote_text(", other: *"));
  signature.push(common::self_type(target));
  signature.push(quote_text(") -> core::cmp::Ordering"));
  let method = common::method(quote_repeat(signature, quote_empty()), expression);
  common::finish(common::impl_prefix(target, "core::cmp::Ord"), method)
}

/// Writes the `Ord` implementation for an enum declaration.
@macro_helper
func total_enum_impl(target: Node) -> Outcome<Items> {
  let variants = target.variants();
  let mut self_tags = StreamList::new();
  let mut other_tags = StreamList::new();
  let mut index: usize = 0;
  while index < variants.len() {
    let pattern = common::variant_pattern_ignored(target, variants.at(index));
    let mut arm = StreamList::new();
    arm.push(pattern);
    arm.push(quote_text(" => "));
    arm.push(index.to_stream());
    arm.push(quote_text(","));
    let arm = quote_repeat(arm, quote_empty());
    self_tags.push(arm);
    other_tags.push(arm);
    index += 1;
  }
  let mut body = StreamList::new();
  body.push(quote_text("let __self_tag = match self { "));
  body.push(quote_repeat(self_tags, quote_text(" ")));
  body.push(quote_text(" }; let __other_tag = match other { "));
  body.push(quote_repeat(other_tags, quote_text(" ")));
  body.push(quote_text(
    " }; if __self_tag < __other_tag { return core::cmp::Ordering::Less; } if __self_tag > __other_tag { return core::cmp::Ordering::Greater; } match self { ",
  ));
  let mut arms = StreamList::new();
  index = 0;
  while index < variants.len() {
    let variant = variants.at(index);
    let fields = variant.fields();
    let mut left_bindings = StreamList::new();
    let mut right_bindings = StreamList::new();
    let mut field_index: usize = 0;
    while field_index < fields.len() {
      left_bindings.push(common::binding(field_index, "__l").to_stream());
      right_bindings.push(common::binding(field_index, "__r").to_stream());
      field_index += 1;
    }
    let left_pattern = common::variant_pattern(target, variant, left_bindings);
    let equal = quote_text("core::cmp::Ordering::Equal");
    let arm_body = if fields.len() == 0 {
      equal
    } else {
      let right_pattern = common::variant_pattern(target, variant, right_bindings);
      let comparison = total_chain(left_bindings, right_bindings);
      let mut inner = StreamList::new();
      inner.push(quote_text("match other { "));
      inner.push(right_pattern);
      inner.push(quote_text(" => "));
      inner.push(comparison);
      inner.push(quote_text(", _ => "));
      inner.push(equal);
      inner.push(quote_text(" }"));
      quote_repeat(inner, quote_empty())
    };
    let mut arm = StreamList::new();
    arm.push(left_pattern);
    arm.push(quote_text(" => "));
    arm.push(arm_body);
    arm.push(quote_text(","));
    arms.push(quote_repeat(arm, quote_empty()));
    index += 1;
  }
  body.push(quote_repeat(arms, quote_text(" ")));
  body.push(quote_text(" }"));
  let mut signature = StreamList::new();
  signature.push(quote_text("cmp("));
  signature.push(common::self_param(target));
  signature.push(quote_text(", other: *"));
  signature.push(common::self_type(target));
  signature.push(quote_text(") -> core::cmp::Ordering"));
  let method = common::method(
    quote_repeat(signature, quote_empty()),
    quote_repeat(body, quote_empty()),
  );
  common::finish(common::impl_prefix(target, "core::cmp::Ord"), method)
}

/// Returns a `match` that continues with `rest` when the comparison is equal.
@macro_helper
func partial_match(comparison: TokenStream, rest: TokenStream, binding: TokenStream) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(quote_text("match "));
  parts.push(comparison);
  parts.push(quote_text(" { core::option::Option::Some(core::cmp::Ordering::Equal) => "));
  parts.push(rest);
  parts.push(quote_text(", "));
  parts.push(binding);
  parts.push(quote_text(" => "));
  parts.push(binding);
  parts.push(quote_text(" }"));
  quote_repeat(parts, quote_empty())
}

/// Returns a `match` that continues with `rest` when the comparison is equal.
@macro_helper
func total_match(comparison: TokenStream, rest: TokenStream, binding: TokenStream) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(quote_text("match "));
  parts.push(comparison);
  parts.push(quote_text(" { core::cmp::Ordering::Equal => "));
  parts.push(rest);
  parts.push(quote_text(", "));
  parts.push(binding);
  parts.push(quote_text(" => "));
  parts.push(binding);
  parts.push(quote_text(" }"));
  quote_repeat(parts, quote_empty())
}

/// Returns the lexicographic `partial_cmp` of a variant's bound fields.
@macro_helper
func partial_chain(left_bindings: StreamList, right_bindings: StreamList) -> TokenStream {
  let mut expression = quote_text("core::option::Option::Some(core::cmp::Ordering::Equal)");
  let mut index = left_bindings.len();
  while index > 0 {
    index -= 1;
    let left = left_bindings.at(index);
    let right = right_bindings.at(index);
    let comparison = common::compare(left, right, "partial_cmp");
    let binding = common::binding(index, "__ord");
    expression = partial_match(comparison, expression, binding.to_stream());
  }
  expression
}

/// Returns the lexicographic `cmp` of a variant's bound fields.
@macro_helper
func total_chain(left_bindings: StreamList, right_bindings: StreamList) -> TokenStream {
  let mut expression = quote_text("core::cmp::Ordering::Equal");
  let mut index = left_bindings.len();
  while index > 0 {
    index -= 1;
    let left = left_bindings.at(index);
    let right = right_bindings.at(index);
    let comparison = common::compare(left, right, "cmp");
    let binding = common::binding(index, "__ord");
    expression = total_match(comparison, expression, binding.to_stream());
  }
  expression
}
