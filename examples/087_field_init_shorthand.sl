// A field initializer may omit its value when a binding with the same name as
// the field is in scope: `Person { name, age }` means
// `Person { name: name, age: age }`.
//
// The shorthand works in structs, enum variants, unions, generic literals,
// module-qualified literals, and `Self` construction. The documented result is
// 42.

struct Person {
  name: i32,
  age: i32,
}

struct Wrapper {
  person: Person,
}

struct Nested {
  inner: Person,
}

enum Mode {
  Idle,
  Busy { code: i32 },
}

union Word {
  integer: u32,
}

impl Copy for Word {}

struct Pair<T, U> {
  first: T,
  second: U,
}

impl Person {
  func rebuild(name: i32, age: i32) -> Self {
    Self { name, age }
  }

  func total(self: *Person) -> i32 {
    (*self).name + (*self).age
  }
}

func make_pair(first: i32, second: i32) -> Pair<i32, i32> {
  Pair { first, second }
}

func wrap(person: Person) -> Wrapper {
  Wrapper { person }
}

func main() -> i32 {
  let name = 10;
  let age = 12;
  let person = Person { name, age };
  let rebuilt = Person::rebuild(name, age);
  let mixed = Person { name, age: 15 };
  let rooted = root::Person { name, age };

  if person.total() != 22 || rebuilt.total() != 22 {
    return 1;
  }
  if mixed.total() != 25 || rooted.total() != 22 {
    return 2;
  }

  let wrapper = wrap(Person { name, age });
  if wrapper.person.total() != 22 {
    return 3;
  }
  let nested = Nested { inner: Person { name, age } };
  if nested.inner.total() != 22 {
    return 7;
  }

  let code = 40;
  let mode = Mode::Busy { code };
  let from_mode = match mode {
    Mode::Idle => 0,
    Mode::Busy { code } => code,
  };
  if from_mode != 40 {
    return 4;
  }

  let integer = 42u32;
  let word = Word { integer };
  if word.integer != 42u32 {
    return 5;
  }

  let first = 20;
  let second = 22;
  let pair = make_pair(first, second);
  if pair.first + pair.second != 42 {
    return 6;
  }

  from_mode + 2
}
