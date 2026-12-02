// A trait may declare associated constants next to its methods. A required
// constant (`const MAX: i32;`) has no value and every implementation defines
// one; a default one (`const STEP: i32 = 1;`) supplies the value an
// implementation inherits when it does not define the name.
//
// A read spells the constant as `Type::NAME`, through a bound as `T::NAME`, or
// as `<Type as Trait>::NAME` when the spelling has to name the trait explicitly.
// A default in a trait body may name an earlier declaration as `Self::NAME`. A
// read of a concrete type is evaluated at compile time from the implementation's
// definition, exactly like a module-scope `const`, so the value never depends on
// the use site.
//
// The documented result is 42.

trait Limit {
  // Required: every implementation writes the value.
  const MAX: i32;

  // Defaulted: an implementation that omits the name inherits this value,
  // evaluated with that implementation's `Self` and arguments.
  const STEP: i32 = 1;

  // A later default may name an earlier declaration of the same trait.
  const DOUBLE: i32 = Self::MAX * 2;

  func boxed(self: *Self) -> i32;
}

// An inherent implementation may declare constants too. They belong to the type
// rather than to a trait, so `Counter::SIZE` needs no trait in scope.
struct Counter {
  value: i32,
}

impl Counter {
  const SIZE: i32 = 4;

  func value(self: *Counter) -> i32 {
    (*self).value
  }
}

impl Limit for Counter {
  // The implementation repeats the declared type; the check compares them for
  // equality, so `i64` here would be `E3140`.
  const MAX: i32 = 5;

  // `STEP` and `DOUBLE` are not defined, so `Counter::STEP` and `Counter::DOUBLE`
  // read the defaults, with `Self` standing for `Counter`.
  func boxed(self: *Counter) -> i32 {
    (*self).value / Counter::SIZE
  }
}

struct Heavy {
  value: i32,
}

impl Limit for Heavy {
  const MAX: i32 = 20;

  func boxed(self: *Heavy) -> i32 {
    (*self).value / 2
  }
}

// A generic body names the constant through its bound. The projection stays
// symbolic until the caller's type is known, so the same function reads `5` for
// `Counter` and `20` for `Heavy`.
func ceiling<T: Limit>(value: *T) -> i32 {
  value.boxed() + T::MAX
}

// The qualified spelling names the trait, which is what disambiguates when more
// than one trait declares the same constant.
func total(value: *Counter) -> i32 {
  value.value() + <Counter as Limit>::MAX + <Counter as Limit>::DOUBLE + <Counter as Limit>::STEP
}

func main() -> i32 {
  let counter = Counter { value: 4 };
  let heavy = Heavy { value: 4 };
  total(&counter) + ceiling(&heavy)
}
