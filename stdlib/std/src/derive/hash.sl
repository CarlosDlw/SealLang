//! The `Hash` derive: one `Hash` implementation from a declaration.
//!
//! A struct hashes every field in declaration order. An enum hashes its variant
//! tag first, then the payload of the active variant, so two values of different
//! variants hash differently even when their payloads are equal.
//!
//! A union is refused: only one field is active, and reading another is
//! undefined. A union that needs `Hash` writes the implementation itself.

module derive::hash;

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

/// Derives `Hash` for a struct or an enum.
///
/// ```seal
/// @derive(Hash)
/// struct Key {
///   id: u64,
/// }
/// ```
///
/// Every type parameter receives a `Hash` bound. A field type that does not
/// implement `Hash` is reported by the compiler at the generated call.
@supermacro(form = derive, budget(steps = 20_000_000))
public func Hash(input: DeriveInput) -> Outcome<Items> {
  match input.decl() {
    Decl::Struct(_) => struct_impl(input.target()),
    Decl::Enum(_) => enum_impl(input.target()),
    Decl::Union(_) => fail(
      Diagnostic::error(
        input.derive_span(),
        "a union writes its own Hash: reading an inactive field is undefined",
      ),
    ),
    _ => fail(
      Diagnostic::error(
        input.derive_span(),
        "Hash derives on a struct or on an enum",
      ),
    ),
  }
}

/// Writes the implementation for a struct declaration.
@macro_helper
func struct_impl(target: Node) -> Outcome<Items> {
  let fields = target.fields();
  let mut statements = StreamList::new();
  let mut index: usize = 0;
  while index < fields.len() {
    let access = common::field_access("(*self).", fields.at(index));
    statements.push(statement(access));
    index += 1;
  }
  let body = quote_repeat(statements, quote_text(" "));
  let mut signature = StreamList::new();
  signature.push(quote_text("hash<__H: core::hash::Hasher>("));
  signature.push(common::self_param(target));
  signature.push(quote_text(", state: *mut __H)"));
  let method = common::method(quote_repeat(signature, quote_empty()), body);
  common::finish(common::impl_prefix(target, "core::hash::Hash"), method)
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
    let mut statements = StreamList::new();
    statements.push(statement(index.to_stream()));
    let mut field_index: usize = 0;
    while field_index < fields.len() {
      let binding = common::binding(field_index, "__l");
      bindings.push(binding.to_stream());
      statements.push(statement(binding.to_stream()));
      field_index += 1;
    }
    let pattern = common::variant_pattern(target, variant, bindings);
    let mut arm = StreamList::new();
    arm.push(pattern);
    arm.push(quote_text(" => { "));
    arm.push(quote_repeat(statements, quote_text(" ")));
    arm.push(quote_text(" },"));
    arms.push(quote_repeat(arm, quote_empty()));
    index += 1;
  }
  let mut body = StreamList::new();
  body.push(quote_text("match self { "));
  body.push(quote_repeat(arms, quote_text(" ")));
  body.push(quote_text(" }"));
  let mut signature = StreamList::new();
  signature.push(quote_text("hash<__H: core::hash::Hasher>("));
  signature.push(common::self_param(target));
  signature.push(quote_text(", state: *mut __H)"));
  let method = common::method(
    quote_repeat(signature, quote_empty()),
    quote_repeat(body, quote_empty()),
  );
  common::finish(common::impl_prefix(target, "core::hash::Hash"), method)
}

/// Returns `value.hash(state);`.
@macro_helper
func statement(value: TokenStream) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(common::call(value, "hash", quote_text("state")));
  parts.push(quote_text(";"));
  quote_repeat(parts, quote_empty())
}
