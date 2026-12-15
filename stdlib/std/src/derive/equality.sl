//! The `PartialEq` and `Eq` derives.
//!
//! `PartialEq` compares a struct field by field and an enum variant by variant:
//! two values of different variants differ, and two values of the same variant
//! compare their payloads in declaration order. `Eq` has no methods, so its
//! derive writes only the marker implementation and the bound every type
//! parameter needs.
//!
//! A union is refused for `PartialEq`, because only one field is active and
//! reading another is undefined. `Eq` is a marker, so a union may derive it when
//! it already implements `PartialEq`; the compiler checks that requirement.

module derive::equality;

use supermacro::Decl;
use supermacro::DeriveInput;
use supermacro::Diagnostic;
use supermacro::Items;
use supermacro::Node;
use supermacro::Outcome;
use supermacro::StreamList;
use supermacro::fail;
use supermacro::quote::quote_empty;
use supermacro::quote::quote_repeat;
use supermacro::quote::quote_text;
use derive::common;

/// Derives `PartialEq` for a struct or an enum.
///
/// ```seal
/// @derive(PartialEq)
/// struct Point {
///   x: i32,
///   y: i32,
/// }
/// ```
///
/// Every type parameter receives a `PartialEq` bound. A field type that does
/// not implement `PartialEq` is reported by the compiler at the generated
/// comparison.
@supermacro(form = derive, budget(steps = 20_000_000))
public func PartialEq(input: DeriveInput) -> Outcome<Items> {
  match input.decl() {
    Decl::Struct(_) => struct_impl(input.target()),
    Decl::Enum(_) => enum_impl(input.target()),
    Decl::Union(_) => fail(
      Diagnostic::error(
        input.derive_span(),
        "a union writes its own PartialEq: reading an inactive field is undefined",
      ),
    ),
    _ => fail(
      Diagnostic::error(
        input.derive_span(),
        "PartialEq derives on a struct or on an enum",
      ),
    ),
  }
}

/// Derives `Eq` for a struct, an enum, or a union.
///
/// `Eq` promises that `eq` is reflexive, symmetric, and transitive. The derive
/// writes the marker implementation; the compiler reports a missing
/// `PartialEq` implementation or a field that does not implement `Eq`.
@supermacro(form = derive, budget(steps = 20_000_000))
public func Eq(input: DeriveInput) -> Outcome<Items> {
  match input.decl() {
    Decl::Struct(_) => marker(input.target()),
    Decl::Enum(_) => marker(input.target()),
    Decl::Union(_) => marker(input.target()),
    _ => fail(
      Diagnostic::error(
        input.derive_span(),
        "Eq derives on a struct, an enum, or a union",
      ),
    ),
  }
}

/// Writes the `PartialEq` implementation for a struct declaration.
@macro_helper
func struct_impl(target: Node) -> Outcome<Items> {
  let fields = target.fields();
  let mut comparisons = StreamList::new();
  let mut index: usize = 0;
  while index < fields.len() {
    let field = fields.at(index);
    let left = common::field_access("(*self).", field);
    let right = common::field_access("(*other).", field);
    comparisons.push(common::compare(left, right, "eq"));
    index += 1;
  }
  let body = common::and_all(comparisons);
  let mut signature = StreamList::new();
  signature.push(quote_text("eq("));
  signature.push(common::self_param(target));
  signature.push(quote_text(", other: *"));
  signature.push(common::self_type(target));
  signature.push(quote_text(") -> bool"));
  let method = common::method(quote_repeat(signature, quote_empty()), body);
  common::finish(common::impl_prefix(target, "core::cmp::PartialEq"), method)
}

/// Writes the `PartialEq` implementation for an enum declaration.
@macro_helper
func enum_impl(target: Node) -> Outcome<Items> {
  let variants = target.variants();
  let mut arms = StreamList::new();
  let mut index: usize = 0;
  while index < variants.len() {
    let variant = variants.at(index);
    let fields = variant.fields();
    let mut left_bindings = StreamList::new();
    let mut right_bindings = StreamList::new();
    let mut comparisons = StreamList::new();
    let mut field_index: usize = 0;
    while field_index < fields.len() {
      let left = common::binding(field_index, "__l");
      let right = common::binding(field_index, "__r");
      left_bindings.push(left.to_stream());
      right_bindings.push(right.to_stream());
      comparisons.push(common::compare(left.to_stream(), right.to_stream(), "eq"));
      field_index += 1;
    }
    let left_pattern = common::variant_pattern(target, variant, left_bindings);
    let body = common::and_all(comparisons);
    let right_pattern = common::variant_pattern(target, variant, right_bindings);
    let mut inner = StreamList::new();
    inner.push(quote_text("match other { "));
    inner.push(right_pattern);
    inner.push(quote_text(" => "));
    inner.push(body);
    inner.push(quote_text(", _ => false }"));
    let arm_body = quote_repeat(inner, quote_empty());
    let mut arm = StreamList::new();
    arm.push(left_pattern);
    arm.push(quote_text(" => "));
    arm.push(arm_body);
    arm.push(quote_text(","));
    arms.push(quote_repeat(arm, quote_empty()));
    index += 1;
  }
  let mut body = StreamList::new();
  body.push(quote_text("match self { "));
  body.push(quote_repeat(arms, quote_text(" ")));
  body.push(quote_text(" }"));
  let mut signature = StreamList::new();
  signature.push(quote_text("eq("));
  signature.push(common::self_param(target));
  signature.push(quote_text(", other: *"));
  signature.push(common::self_type(target));
  signature.push(quote_text(") -> bool"));
  let method = common::method(
    quote_repeat(signature, quote_empty()),
    quote_repeat(body, quote_empty()),
  );
  common::finish(common::impl_prefix(target, "core::cmp::PartialEq"), method)
}

/// Writes the marker implementation for `target`.
@macro_helper
func marker(target: Node) -> Outcome<Items> {
  common::finish(common::impl_prefix(target, "core::cmp::Eq"), quote_empty())
}
