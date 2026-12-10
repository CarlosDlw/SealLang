//! The `Developer` derive: one `Format<Developer>` implementation from a declaration.
//!
//! The derive reads the annotated declaration and writes the implementation a
//! person would write by hand: a struct renders its fields in declaration order
//! under its own name, and an enum renders the active variant under the
//! variant's name. `Structure` and its tuple counterpart own the layout, so a
//! derived implementation and a manual one produce the same bytes, alternate
//! layout included.
//!
//! What the derive refuses is as much a decision as what it accepts. A union
//! writes its own implementation, because reading a field that was not written
//! is undefined. `Human` is never derived, because human text is a domain
//! decision rather than a mechanical rendering. A type that already implements
//! `Format<Developer>` needs nothing: the compiler's duplicate-implementation
//! error is the report.
//!
//! The generated items name their paths in full (`core::fmt::Format`), so the
//! expansion does not depend on what the caller imported. Only the annotated
//! type and its field types come from the caller.

module fmt::developer;

use supermacro::Decl;
use supermacro::DeriveInput;
use supermacro::Diagnostic;
use supermacro::Expansion;
use supermacro::Items;
use supermacro::Node;
use supermacro::NodeList;
use supermacro::Outcome;
use supermacro::fail;
use supermacro::ok;
use supermacro::quote::quote_text;
use string::String;

/// Writes the implementation of `input` and returns it as emitted items.
///
/// The declaration decides the shape: a struct is one `Structure`, an enum is a
/// `match` over its variants, and a union is refused with the reason.
@macro_helper
internal func derive(input: DeriveInput) -> Outcome<Items> {
  match input.decl() {
    Decl::Struct(_) => struct_impl(input.target()),
    Decl::Enum(_) => enum_impl(input.target()),
    Decl::Union(_) => fail(
      Diagnostic::error(
        input.derive_span(),
        "a union writes its own Format<Developer>: reading an inactive field is undefined",
      ),
    ),
    _ => fail(
      Diagnostic::error(
        input.derive_span(),
        "Developer derives on a struct or on an enum",
      ),
    ),
  }
}

/// Writes the implementation for a struct declaration.
@macro_helper
func struct_impl(target: Node) -> Outcome<Items> {
  let name = target.name().text();
  let fields = target.fields();
  let mut body = String::new();
  header(&mut body, target, name);
  if fields.len() == 0 {
    body.push_str("    f.structure(\"");
    body.push_str(name);
    body.push_str("\").finish()\n");
  } else {
    structure_body(&mut body, name, fields, "    ", "(*self).");
  }
  body.push_str("  }\n}\n");
  emitted(&mut body)
}

/// Writes the implementation for an enum declaration.
@macro_helper
func enum_impl(target: Node) -> Outcome<Items> {
  let name = target.name().text();
  let variants = target.variants();
  let mut body = String::new();
  header(&mut body, target, name);
  body.push_str("    match self {\n");
  let mut index: usize = 0;
  while index < variants.len() {
    arm(&mut body, name, variants.at(index));
    index += 1;
  }
  body.push_str("    }\n  }\n}\n");
  emitted(&mut body)
}

/// Writes one `match` arm for `variant`.
///
/// A variant without fields renders its name, a tuple variant renders its
/// elements in order, and a named variant renders its fields by name.
@macro_helper
func arm(body: *mut String, name: *str, variant: Node) {
  let variant_name = variant.name().text();
  let fields = variant.fields();
  body.push_str("      ");
  body.push_str(name);
  body.push_str("::");
  body.push_str(variant_name);
  let shape = variant.field_shape();
  if shape == 0 {
    body.push_str(" => f.write_literal(\"");
    body.push_str(variant_name);
    body.push_str("\"),\n");
    return;
  }
  if shape == 1 {
    body.push_str("(");
    let mut index: usize = 0;
    while index < fields.len() {
      if index > 0 {
        body.push_str(", ");
      }
      binding(body, index);
      index += 1;
    }
    body.push_str(") => {\n        let mut s = f.tuple_struct(\"");
    body.push_str(variant_name);
    body.push_str("\");\n");
    index = 0;
    while index < fields.len() {
      body.push_str("        s.element(&");
      binding(body, index);
      body.push_str(")?;\n");
      index += 1;
    }
    body.push_str("        s.finish()\n      },\n");
    return;
  }
  body.push_str(" { ");
  let mut index: usize = 0;
  while index < fields.len() {
    if index > 0 {
      body.push_str(", ");
    }
    body.push_str(fields.at(index).name().text());
    index += 1;
  }
  body.push_str(" } => {\n");
  structure_body(body, variant_name, fields, "        ", "");
  body.push_str("      },\n");
}

/// Writes a `Structure` over `fields`, reading them through `prefix`.
///
/// `prefix` is how the value is reached: `(*self).` inside a struct's method and
/// nothing inside a match arm, where the fields are already bound.
@macro_helper
func structure_body(
  body: *mut String,
  name: *str,
  fields: NodeList,
  indent: *str,
  prefix: *str,
) {
  body.push_str(indent);
  body.push_str("let mut s = f.structure(\"");
  body.push_str(name);
  body.push_str("\");\n");
  let mut index: usize = 0;
  while index < fields.len() {
    let field = fields.at(index).name().text();
    body.push_str(indent);
    body.push_str("s.field(\"");
    body.push_str(field);
    body.push_str("\", &");
    body.push_str(prefix);
    body.push_str(field);
    body.push_str(")?;\n");
    index += 1;
  }
  body.push_str(indent);
  body.push_str("s.finish()\n");
}

/// Writes the name of the binding for a tuple field at `index`.
@macro_helper
func binding(body: *mut String, index: usize) {
  body.push_str("__f");
  write_number(body, index);
}

/// Writes `value` in decimal, without building a string first.
@macro_helper
func write_number(body: *mut String, value: usize) {
  let digits: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
  if value >= 10 {
    write_number(body, value / 10);
  }
  body.push(digits[value % 10]);
}

/// Writes `impl ... for Name<...>` and the method signature that follows it.
@macro_helper
func header(body: *mut String, target: Node, name: *str) {
  body.push_str("impl");
  generics(body, target);
  body.push_str(" core::fmt::Format<core::fmt::Developer> for ");
  body.push_str(name);
  generics(body, target);
  bounds(body, target);
  body.push_str(" {\n  func fmt(self: *");
  body.push_str(name);
  generics(body, target);
  body.push_str(
    ", f: *mut core::fmt::Formatter) -> core::result::Result<(), core::fmt::Error> {\n",
  );
}

/// Writes the declaration's generic parameter list, or nothing when it has none.
@macro_helper
func generics(body: *mut String, target: Node) {
  let params = target.generics();
  if params.len() == 0 {
    return;
  }
  body.push_str("<");
  let mut index: usize = 0;
  while index < params.len() {
    if index > 0 {
      body.push_str(", ");
    }
    body.push_str(params.at(index).name().text());
    index += 1;
  }
  body.push_str(">");
}

/// Writes the bound every type parameter needs to be rendered.
///
/// A field of a generic type carries the same requirement the field's own type
/// has: the argument has to implement `Format<Developer>` for the implementation
/// to construct a value of it.
@macro_helper
func bounds(body: *mut String, target: Node) {
  let params = target.generics();
  if params.len() == 0 {
    return;
  }
  body.push_str(" where ");
  let mut index: usize = 0;
  while index < params.len() {
    if index > 0 {
      body.push_str(", ");
    }
    body.push_str(params.at(index).name().text());
    body.push_str(": core::fmt::Format<core::fmt::Developer>");
    index += 1;
  }
}

/// Parses the written text as items and returns the expansion.
@macro_helper
func emitted(body: *mut String) -> Outcome<Items> {
  let expansion: Expansion<Items> = Expansion::of(quote_text(body.as_str()));
  ok(expansion)
}
