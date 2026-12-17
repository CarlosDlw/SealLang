// The standard derives: `Clone`, `Copy`, `Default`, `PartialEq`, `Eq`,
// `PartialOrd`, `Ord`, and `Hash`.
//
// The tests compile the derived implementations and run them over structs,
// enums, generics, a written `where` clause, a lifetime parameter, a const
// parameter, and a union.

use std::hash::DefaultHasher;
use std::hash::Hash;
use std::string::String;

static GLOBAL: i32 = 7;

@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Point {
  x: i32,
  y: i32,
}

@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Empty {}

@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Full<T>
where
  T: Default,
{
  value: T,
  count: i32,
}

@derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Wrapper<T> {
  value: T,
}

@derive(Clone, PartialEq)
struct Constrained<T>
where
  T: Clone,
{
  value: T,
}

@derive(Clone, PartialEq)
struct Label {
  text: String,
}

@derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Container {
  point: Point,
  flag: bool,
}

@derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)
enum Shape {
  Dot,
  Circle(i32),
  Rect {
    width: i32,
    height: i32,
  },
}

@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
enum Mode {
  Manual,
  @default
  Auto,
  Fixed(i32),
}

@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
enum Maybe<T> {
  @default
  None,
  Some(T),
}

@derive(Copy)
struct View<'a> {
  value: *'a i32,
}

@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Fixed<const N: usize> {
  value: i32,
}

@derive(Copy)
union Bits {
  whole: u32,
  half: u16,
}

func digest<T: Hash>(value: *T) -> u64 {
  let mut hasher = DefaultHasher::new();
  value.hash(&mut hasher);
  hasher.finish()
}

test func a_struct_derives_every_trait() {
  let origin = Point { x: 0, y: 0 };
  let zero = Point::default();
  assert(zero.eq(&origin));

  let first = Point { x: 1, y: 2 };
  let different = Point { x: 2, y: 1 };
  let copy = first;
  let second = first.clone();
  assert(first.eq(&copy));
  assert(first.eq(&second));
  assert(first.ne(&different));
  assert(first.cmp(&copy).is_eq());
  assert(first.partial_cmp(&second).unwrap().is_eq());

  let smaller = Point { x: 1, y: 1 };
  let larger = Point { x: 1, y: 3 };
  assert(smaller.lt(&first));
  assert(first.lt(&larger));
  assert(smaller.cmp(&first).is_lt());
  assert(larger.cmp(&first).is_gt());
  assert(smaller.partial_cmp(&larger).unwrap().is_lt());

  assert(digest(&first) == digest(&copy));
  assert(digest(&smaller) != digest(&larger));
}

test func an_empty_struct_derives_every_trait() {
  let value = Empty {};
  let zero: Empty = Empty::default();
  let copy = value;
  let clone = value.clone();
  assert(copy.eq(&zero));
  assert(clone.eq(&zero));
  assert(zero.cmp(&clone).is_eq());
  assert(digest(&zero) == digest(&clone));
}

test func a_generic_struct_derives_every_trait() {
  let origin = Full { value: 0, count: 0 };
  let zero: Full<i32> = Full::default();
  assert(zero.eq(&origin));

  let first = Full { value: 5, count: 1 };
  let different = Full { value: 5, count: 2 };
  let copy = first;
  let clone = first.clone();
  assert(first.eq(&copy));
  assert(first.eq(&clone));
  assert(first.ne(&different));
  assert(digest(&first) == digest(&clone));

  let smaller = Full { value: 4, count: 9 };
  let larger = Full { value: 6, count: 0 };
  assert(smaller.lt(&first));
  assert(first.lt(&larger));

  let pair = Wrapper { value: 3 };
  let pair_copy = pair;
  let pair_clone = pair.clone();
  assert(pair_copy.eq(&pair_clone));
  assert(pair_copy.cmp(&pair_clone).is_eq());
  assert(digest(&pair_copy) == digest(&pair_clone));
}

test func a_written_where_clause_combines_with_the_derived_bounds() {
  let first = Constrained { value: 4 };
  let clone = first.clone();
  assert(first.eq(&clone));
  let second = Constrained { value: 5 };
  assert(first.ne(&second));
}

test func a_const_parameter_struct_derives_every_trait() {
  let origin: Fixed<4> = Fixed { value: 0 };
  let zero: Fixed<4> = Fixed::default();
  assert(zero.eq(&origin));

  let first: Fixed<4> = Fixed { value: 3 };
  let different: Fixed<4> = Fixed { value: 4 };
  let copy = first;
  let clone = first.clone();
  assert(first.eq(&copy));
  assert(first.eq(&clone));
  assert(first.ne(&different));
  assert(first.cmp(&clone).is_eq());
  assert(first.partial_cmp(&different).unwrap().is_lt());
  assert(digest(&first) == digest(&clone));
}

test func owned_fields_clone_independently() {
  let mut label = Label {
    text: String::from_str("seal").unwrap(),
  };
  let copy = label.clone();
  label.text.push_str("!");
  assert(copy.text.as_str() == "seal");
  assert(label.text.as_str() == "seal!");
  assert(copy.ne(&label));
}

test func nested_derived_values_combine() {
  let first = Container {
    point: Point { x: 1, y: 2 },
    flag: true,
  };
  let copy = first;
  let clone = first.clone();
  assert(copy.eq(&clone));
  assert(digest(&first) == digest(&clone));

  let second = Container {
    point: Point { x: 1, y: 2 },
    flag: false,
  };
  assert(first.ne(&second));
  assert(first.gt(&second));
  assert(second.lt(&first));
}

test func an_enum_compares_variant_tags_before_payloads() {
  let dot = Shape::Dot;
  let zero = Shape::Circle(0);
  let same_zero = Shape::Circle(0);
  let one = Shape::Circle(1);
  let two = Shape::Circle(2);
  let rect = Shape::Rect { width: 1, height: 100 };
  let short_rect = Shape::Rect { width: 1, height: 2 };
  let tall_rect = Shape::Rect { width: 1, height: 3 };

  assert(dot.ne(&zero));
  assert(dot.ne(&rect));
  assert(zero.ne(&rect));
  assert(zero.eq(&same_zero));
  assert(zero.ne(&one));
  assert(one.lt(&two));
  assert(dot.lt(&zero));
  assert(two.lt(&rect));
  assert(short_rect.lt(&tall_rect));
  assert(rect.gt(&short_rect));

  let copy = one;
  let clone = one.clone();
  assert(copy.eq(&clone));
  assert(one.cmp(&clone).is_eq());
  assert(zero.partial_cmp(&one).unwrap().is_lt());
  assert(digest(&one) == digest(&clone));
  assert(digest(&dot) != digest(&zero));
}

test func a_default_enum_uses_the_marked_unit_variant() {
  let auto = Mode::Auto;
  let manual = Mode::Manual;
  let fixed = Mode::Fixed(0);
  let automatic = Mode::default();
  assert(automatic.eq(&auto));
  assert(automatic.ne(&manual));
  assert(manual.lt(&automatic));
  assert(automatic.lt(&fixed));
  assert(automatic.clone().eq(&automatic));
  assert(digest(&automatic) == digest(&auto));

  let none: Maybe<i32> = Maybe::<i32>::None;
  let absent: Maybe<i32> = Maybe::default();
  assert(absent.eq(&none));
  let present = Maybe::Some(9);
  let same_present = Maybe::Some(9);
  assert(present.ne(&absent));
  assert(absent.lt(&present));
  assert(present.clone().eq(&present));
  assert(digest(&present) == digest(&same_present));
}

test func a_lifetime_struct_and_a_union_copy_derive_allow_reuse() {
  let view = View { value: &GLOBAL };
  let copy = view;
  assert(*copy.value == 7);
  assert(*view.value == 7);

  let bits = Bits { whole: 1u32 };
  let first = bits;
  let second = bits;
  let _ = first;
  let _ = second;
}
