//! The `Default` derive: one `Default` implementation from a declaration.
//!
//! A struct builds every field from `core::default::default_of`, so a field
//! type needs a `Default` implementation and a generic field uses its type
//! parameter's bound. An enum has no canonical variant, so the declaration
//! marks exactly one unit variant with `@default`; the derive builds that
//! variant.
//!
//! A union is refused: only one field is active, and a default value cannot
//! choose which one. A union that needs `Default` writes the implementation
//! itself.

module derive::default;

use supermacro::Decl;
use supermacro::DeriveInput;
use supermacro::Diagnostic;
use supermacro::Items;
use supermacro::MemberRef;
use supermacro::Node;
use supermacro::Outcome;
use supermacro::StreamList;
use supermacro::TokenStream;
use supermacro::fail;
use supermacro::quote::quote_empty;
use supermacro::quote::quote_repeat;
use supermacro::quote::quote_text;
use derive::common;

/// Derives `Default` for a struct or an enum.
///
/// ```seal
/// @derive(Default)
/// struct Config {
///   retries: u32,
/// }
///
/// @derive(Default)
/// enum Mode {
///   @default
///   Automatic,
///   Manual,
/// }
/// ```
///
/// The helper is written `@default` on the selected unit variant. A second
/// `@default`, a helper on a field, or a selected variant with a payload is
/// reported at the attribute or the variant.
@supermacro(form = derive, helper(default), budget(steps = 20_000_000))
public func Default(input: DeriveInput) -> Outcome<Items> {
  match input.decl() {
    Decl::Struct(_) => struct_impl(input, input.target()),
    Decl::Enum(_) => enum_impl(input, input.target()),
    Decl::Union(_) => fail(
      Diagnostic::error(
        input.derive_span(),
        "a union writes its own Default: a default value cannot choose an active field",
      ),
    ),
    _ => fail(
      Diagnostic::error(
        input.derive_span(),
        "Default derives on a struct or on an enum",
      ),
    ),
  }
}

/// Writes the implementation for a struct declaration.
@macro_helper
func struct_impl(input: DeriveInput, target: Node) -> Outcome<Items> {
  let fields = target.fields();
  let mut values = StreamList::new();
  let mut index: usize = 0;
  while index < fields.len() {
    let helpers = input.helpers(MemberRef::Field(index));
    if helpers.len() > 0 {
      return fail(
        Diagnostic::error(
          helpers.at(0).span(),
          "the `default` helper applies to an enum variant, not to a field",
        ),
      );
    }
    values.push(default_value(fields.at(index)));
    index += 1;
  }
  let body = common::struct_constructor(target, values);
  let mut signature = StreamList::new();
  signature.push(quote_text("default() -> "));
  signature.push(common::self_type(target));
  let method = common::method(quote_repeat(signature, quote_empty()), body);
  common::finish(common::impl_prefix(target, "core::default::Default"), method)
}

/// Writes the implementation for an enum declaration.
@macro_helper
func enum_impl(input: DeriveInput, target: Node) -> Outcome<Items> {
  let variants = target.variants();
  let mut marked: usize = variants.len();
  let mut marked_span: usize = 0;
  let mut field_index: usize = 0;
  let mut index: usize = 0;
  while index < variants.len() {
    let variant = variants.at(index);
    let helpers = input.helpers(MemberRef::Variant(index));
    let mut helper_index: usize = 0;
    while helper_index < helpers.len() {
      let helper = helpers.at(helper_index);
      if helper.path().text() != "default" {
        return fail(
          Diagnostic::error(
            helper.span(),
            "the only helper a derived Default reads is `@default`",
          ),
        );
      }
      if marked != variants.len() {
        return fail(
          Diagnostic::error(
            helper.span(),
            "a derived Default selects one variant; remove the extra `@default`",
          ),
        );
      }
      marked = index;
      marked_span = helper.span();
      helper_index += 1;
    }
    let fields = variant.fields();
    let mut variant_field: usize = 0;
    while variant_field < fields.len() {
      let field_helpers = input.helpers(MemberRef::Field(field_index));
      if field_helpers.len() > 0 {
        return fail(
          Diagnostic::error(
            field_helpers.at(0).span(),
            "the `default` helper applies to an enum variant, not to a field",
          ),
        );
      }
      field_index += 1;
      variant_field += 1;
    }
    index += 1;
  }
  if marked == variants.len() {
    return fail(
      Diagnostic::error(
        input.derive_span(),
        "a derived Default needs one unit variant marked `@default`",
      ),
    );
  }
  let variant = variants.at(marked);
  if variant.field_shape() != 0 || variant.fields().len() != 0 {
    return fail(
      Diagnostic::error(
        marked_span,
        "the variant a derived Default selects must be a unit variant",
      ),
    );
  }
  let body = common::variant_path(target, variant);
  let mut signature = StreamList::new();
  signature.push(quote_text("default() -> "));
  signature.push(common::self_type(target));
  let method = common::method(quote_repeat(signature, quote_empty()), body);
  common::finish(common::impl_prefix(target, "core::default::Default"), method)
}

/// Returns `core::default::default_of::<FieldTy>()`.
@macro_helper
func default_value(field: Node) -> TokenStream {
  let mut parts = StreamList::new();
  parts.push(quote_text("core::default::default_of::<"));
  parts.push(field.type_syntax().tokens());
  parts.push(quote_text(">()"));
  quote_repeat(parts, quote_empty())
}
