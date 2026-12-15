//! The `Clone` derive: one `Clone` implementation from a declaration.
//!
//! A struct clones every field in declaration order. An enum matches the active
//! variant and rebuilds the same variant from cloned fields, so the variant and
//! its payload stay together.
//!
//! A union is refused: only one field is active, and reading any other is
//! undefined. A union that needs `Clone` writes the implementation itself.

module derive::clone;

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

/// Derives `Clone` for a struct or an enum.
///
/// ```seal
/// @derive(Clone)
/// struct Point {
///   x: i32,
///   y: i32,
/// }
/// ```
///
/// Every type parameter receives a `Clone` bound, so a generic field clones
/// through its own implementation. A field type that does not implement
/// `Clone` is reported by the compiler at the generated call.
@supermacro(form = derive, budget(steps = 20_000_000))
public func Clone(input: DeriveInput) -> Outcome<Items> {
  match input.decl() {
    Decl::Struct(_) => struct_impl(input.target()),
    Decl::Enum(_) => enum_impl(input.target()),
    Decl::Union(_) => fail(
      Diagnostic::error(
        input.derive_span(),
        "a union writes its own Clone: reading an inactive field is undefined",
      ),
    ),
    _ => fail(
      Diagnostic::error(
        input.derive_span(),
        "Clone derives on a struct or on an enum",
      ),
    ),
  }
}

/// Writes the implementation for a struct declaration.
@macro_helper
func struct_impl(target: Node) -> Outcome<Items> {
  let fields = target.fields();
  let mut values = StreamList::new();
  let mut index: usize = 0;
  while index < fields.len() {
    let access = common::field_access("(*self).", fields.at(index));
    values.push(common::call(access, "clone", quote_empty()));
    index += 1;
  }
  let body = common::struct_constructor(target, values);
  let mut signature = StreamList::new();
  signature.push(quote_text("clone("));
  signature.push(common::self_param(target));
  signature.push(quote_text(") -> "));
  signature.push(common::self_type(target));
  let method = common::method(quote_repeat(signature, quote_empty()), body);
  common::finish(common::impl_prefix(target, "core::clone::Clone"), method)
}

/// Writes the implementation for an enum declaration.
@macro_helper
func enum_impl(target: Node) -> Outcome<Items> {
  let variants = target.variants();
  let mut arms = StreamList::new();
  let mut index: usize = 0;
  while index < variants.len() {
    let variant = variants.at(index);
    let fields = variant.fields();
    let mut bindings = StreamList::new();
    let mut values = StreamList::new();
    let mut field_index: usize = 0;
    while field_index < fields.len() {
      let binding = common::binding(field_index, "__l");
      bindings.push(binding.to_stream());
      values.push(common::call(binding.to_stream(), "clone", quote_empty()));
      field_index += 1;
    }
    let pattern = common::variant_pattern(target, variant, bindings);
    let constructor = common::variant_constructor(target, variant, values);
    let mut arm = StreamList::new();
    arm.push(pattern);
    arm.push(quote_text(" => "));
    arm.push(constructor);
    arm.push(quote_text(","));
    arms.push(quote_repeat(arm, quote_empty()));
    index += 1;
  }
  let mut body = StreamList::new();
  body.push(quote_text("match self { "));
  body.push(quote_repeat(arms, quote_text(" ")));
  body.push(quote_text(" }"));
  let mut signature = StreamList::new();
  signature.push(quote_text("clone("));
  signature.push(common::self_param(target));
  signature.push(quote_text(") -> "));
  signature.push(common::self_type(target));
  let method = common::method(
    quote_repeat(signature, quote_empty()),
    quote_repeat(body, quote_empty()),
  );
  common::finish(common::impl_prefix(target, "core::clone::Clone"), method)
}
