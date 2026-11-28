// Declarative macros: definition, calls in every value position, capture and
// repetition expansion, the prelude macros `vec!` and `matches!`, and the
// hygiene rule that keeps a template's own bindings away from the caller.
//
// A definition names the position it produces (`expr`, `ty`, `pat`, `stmt`, or
// `item`) and its rules are tried in order. A rule's matcher is one group; its
// template is the tokens written after `=>`.

macro doubled -> expr { ($value:expr) => $value + $value }

macro first -> expr { ($head:expr, $($rest:expr),*) => { $head $(+ 0 * $rest)* } }

macro array -> expr { ($($element:expr),*) => [$($element),*] }

macro int -> ty { () => i32 }

macro ignore -> pat { () => _ }

macro two_bindings -> stmt { () => { let left = 3; let right = 4; } }

macro getter -> item {
  ($name:ident, $field:ident, $ty:ty) => {
    impl `$name` {
      func `get_$field`(self: *`$name`) -> $ty { (*self).`$field` }
    }
  }
}

const MATCHES_A_LITERAL: bool = matches!(1, 1);

trait Checked {
  // The macro is expanded in the default body, where `self` is not needed.
  func checked(self: *Self) -> bool { matches!(2, 1 | 2) }
}

struct Point { x: i32 }

impl Checked for Point {}

getter!(Point, x, i32);

func generic_identity<T>(value: T) -> T { value }

func main() -> i32 {
  // A capture is lowered at the call site, so `doubled!(value)` reads `value`.
  let value = 5;

  // A statement macro splices its declarations into the block.
  two_bindings!();

  // The template's `left`/`right` are not visible here: a name written by a
  // template resolves in the definition's context, not the caller's. The
  // statements still run, so the values are computed and dropped.
  let total = doubled!(value) + first!(7, 8, 9);

  let values: [int!(); 3] = array!(1, 2, 3);
  let last = match values[2] {
    ignore!() => 0,
  };

  // `vec!`: empty, one, many, a trailing comma, and nested calls. The caller's
  // own `vector` does not collide with the template's private binding.
  let vector = 100;
  let empty: Vec<i32> = vec![];
  let one = vec![1];
  let many = vec![1, 2, 3,];
  let nested = vec![vec![1], vec![2, 3]];
  let from_repetition = vec![doubled!(1), doubled!(2),];

  // `matches!`: the plain form, a guard, a nested pattern, and an or-pattern.
  // The pattern binds nothing in this scope.
  let plain = matches!(value, 5);
  let guarded = matches!(value, candidate if candidate > 4);
  let nested_match = matches!(Some(3), Some(inner) if inner == 3);
  let alternative = matches!(value, 1 | 5);
  let some: Option<i32> = Some(2);
  let in_constant = MATCHES_A_LITERAL;

  // A macro inside a generic function keeps the caller's `T`.
  let generic = generic_identity(doubled!(3));

  // The generated getter is callable from the enclosing module.
  let point = Point { x: 4 };

  total
    + last
    + empty.len() as i32
    + one[0]
    + many[2]
    + nested[1][1]
    + from_repetition[0]
    + vector
    + plain.to_i32()
    + guarded.to_i32()
    + nested_match.to_i32()
    + alternative.to_i32()
    + some.is_some().to_i32()
    + in_constant.to_i32()
    + generic
    + point.get_x()
    + point.checked().to_i32()
}
