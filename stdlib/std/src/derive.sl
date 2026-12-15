//! The standard derives.
//!
//! A derive writes the implementation a person would write by hand for one of
//! the core traits. The declaration decides the shape: a struct reads its fields
//! in declaration order, an enum matches its active variant, and a union is
//! refused where reading an inactive field would be undefined.
//!
//! The derives are ordinary `@supermacro(form = derive)` declarations, so a
//! caller writes them exactly like any other derive:
//!
//! ```seal
//! @derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)
//! struct Point {
//!   x: i32,
//!   y: i32,
//! }
//! ```
//!
//! Every type parameter receives the bound the derived implementation needs, so
//! a generic declaration derives without a second `where` clause. A field type
//! that does not implement the trait is reported by the compiler at the
//! generated call.
//!
//! `Default` selects an enum variant through the `@default` helper on exactly
//! one unit variant. The other derives read no helper.
//!
//! A union may derive `Copy` and `Eq`, because both are markers the compiler
//! checks against the fields and the supertraits. `Clone`, `PartialEq`,
//! `PartialOrd`, `Ord`, `Hash`, and `Default` are refused for a union: only one
//! field is active, and reading another is undefined.

module derive;

public use derive::clone::Clone;
public use derive::copy::Copy;
public use derive::default::Default;
public use derive::equality::Eq;
public use derive::equality::PartialEq;
public use derive::hash::Hash;
public use derive::ordering::Ord;
public use derive::ordering::PartialOrd;
