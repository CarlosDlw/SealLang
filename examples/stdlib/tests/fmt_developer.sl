// Coverage for `@derive(Developer)`: the shapes it accepts, the link between a
// derived implementation and a manual one, and the alternate layout it leaves
// to the structure. A refused shape is a compile error, so it lives in the
// driver's derive suite where a failed build can be pinned.

use std::fmt::Developer;
use std::fmt::Error;
use std::fmt::Format;
use std::fmt::Formatter;
use std::result::Result;

@derive(Developer)
struct Point {
  x: i32,
  y: i32,
}

@derive(Developer)
struct Marker {}

@derive(Developer)
struct Pair<T> {
  left: T,
  right: T,
}

@derive(Developer)
enum Shape<T> {
  Empty,
  Label {
    value: T,
    size: i32,
  },
  Rgb(T, T),
}

/// A struct whose rendered field is itself derived.
@derive(Developer)
struct Line {
  start: Point,
  end: Point,
}

static GLOBAL: i32 = 7;

/// A struct whose region parameter is carried by a field.
@derive(Developer)
struct View<'a> {
  value: *'a i32,
}

/// A struct that keeps an inline bound in its derived implementation.
@derive(Developer)
struct Bounded<T: Clone> {
  value: T,
}

/// A struct with a const parameter and a written where clause.
@derive(Developer)
struct Fixed<const N: usize, T>
where
  T: Clone,
{
  value: T,
}

/// An enum with region, const, and where parameters.
@derive(Developer)
enum Rendered<'a, const N: usize, T>
where
  T: Clone,
{
  Empty,
  Value { view: *'a i32, value: T },
  Tuple(*'a i32),
}

func make_rendered<'a, const N: usize, T>(view: *'a i32, value: T) -> Rendered<'a, N, T>
where
  T: Clone,
{
  Rendered::Value { view: view, value: value }
}

/// The same declaration as `Point`, implemented by hand.
struct ManualPoint {
  x: i32,
  y: i32,
}

impl Format<Developer> for ManualPoint {
  func fmt(self: *ManualPoint, f: *mut Formatter) -> Result<(), Error> {
    let mut s = f.structure("ManualPoint");
    s.field("x", &(*self).x)?;
    s.field("y", &(*self).y)?;
    s.finish()
  }
}

test func a_derived_struct_renders_its_fields_in_declaration_order() {
  let point = Point { x: 1, y: 2 };
  assert_eq(format!("{:?}", point).as_str(), "Point { x: 1, y: 2 }");
}

test func a_derived_unit_struct_renders_its_name() {
  let marker = Marker {};
  assert_eq(format!("{:?}", marker).as_str(), "Marker {}");
}

test func a_derived_generic_struct_renders_its_arguments() {
  let pair: Pair<i32> = Pair { left: 3, right: 4 };
  assert_eq(
    format!("{:?}", pair).as_str(),
    "Pair { left: 3, right: 4 }",
  );
}

test func a_derived_enum_renders_the_active_variant() {
  let empty: Shape<i32> = Shape::Empty;
  let rgb: Shape<i32> = Shape::Rgb(7, 8);
  let label = Shape::Label { value: 5, size: 6 };
  assert_eq(format!("{:?}", empty).as_str(), "Empty");
  assert_eq(format!("{:?}", rgb).as_str(), "Rgb(7, 8)");
  assert_eq(
    format!("{:?}", label).as_str(),
    "Label { value: 5, size: 6 }",
  );
}

test func a_derived_field_renders_through_its_own_implementation() {
  let line = Line {
    start: Point { x: 1, y: 2 },
    end: Point { x: 3, y: 4 },
  };
  assert_eq(
    format!("{:?}", line).as_str(),
    "Line { start: Point { x: 1, y: 2 }, end: Point { x: 3, y: 4 } }",
  );
}

test func a_derived_region_struct_renders_its_field() {
  let view = View { value: &GLOBAL };
  assert_eq(format!("{:?}", view).as_str(), "View { value: 7 }");
}

test func a_derived_bounded_struct_keeps_its_inline_bound() {
  let bounded = Bounded { value: 5 };
  assert_eq(format!("{:?}", bounded).as_str(), "Bounded { value: 5 }");
}

test func a_derived_const_and_where_struct_renders_its_field() {
  let fixed: Fixed<4, i32> = Fixed { value: 6 };
  assert_eq(format!("{:?}", fixed).as_str(), "Fixed { value: 6 }");
}

test func a_derived_region_const_enum_renders_its_variants() {
  let value = make_rendered::<4, i32>(&GLOBAL, 5);
  let empty: Rendered<4, i32> = Rendered::Empty;
  assert_eq(
    format!("{:?}", value).as_str(),
    "Value { view: 7, value: 5 }",
  );
  assert_eq(format!("{:?}", empty).as_str(), "Empty");
}

test func a_manual_implementation_renders_the_same_text() {
  let derived = Point { x: 1, y: 2 };
  let manual = ManualPoint { x: 1, y: 2 };
  assert_eq(format!("{:?}", manual).as_str(), "ManualPoint { x: 1, y: 2 }");
  assert_eq(
    format!("{:#?}", derived).as_str(),
    "Point {\n    x: 1,\n    y: 2,\n}",
  );
  assert_eq(
    format!("{:#?}", manual).as_str(),
    "ManualPoint {\n    x: 1,\n    y: 2,\n}",
  );
}
