//! The `Copy` derive: one marker implementation from a declaration.
//!
//! `Copy` has no methods. The compiler checks that every field is `Copy`, so
//! the derive writes only the implementation header and the bound every type
//! parameter needs.
//!
//! A union is accepted: the compiler's field check is the same one a manual
//! implementation receives, and a union whose fields are all `Copy` may be
//! copied as a whole.

module derive::copy;

use supermacro::Decl;
use supermacro::DeriveInput;
use supermacro::Diagnostic;
use supermacro::Items;
use supermacro::Node;
use supermacro::Outcome;
use supermacro::fail;
use supermacro::quote::quote_empty;
use derive::common;

/// Derives `Copy` for a struct, an enum, or a union.
///
/// ```seal
/// @derive(Copy)
/// struct Id {
///   value: u32,
/// }
/// ```
///
/// Every type parameter receives a `Copy` bound. A field type that does not
/// implement `Copy` is reported by the compiler at the generated
/// implementation.
@supermacro(form = derive, budget(steps = 20_000_000))
public func Copy(input: DeriveInput) -> Outcome<Items> {
  match input.decl() {
    Decl::Struct(_) => marker(input.target()),
    Decl::Enum(_) => marker(input.target()),
    Decl::Union(_) => marker(input.target()),
    _ => fail(
      Diagnostic::error(
        input.derive_span(),
        "Copy derives on a struct, an enum, or a union",
      ),
    ),
  }
}

/// Writes the marker implementation for `target`.
@macro_helper
func marker(target: Node) -> Outcome<Items> {
  common::finish(common::impl_prefix(target, "Copy"), quote_empty())
}
