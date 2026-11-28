// Declarative macros: definition, calls in every value position, capture and
// repetition expansion, and the hygiene rule that keeps a template's own
// bindings away from the caller.
//
// A definition names the position it produces (`expr`, `ty`, `pat`, `stmt`, or
// `item`) and its rules are tried in order. A rule's matcher is one group; its
// template is the tokens written after `=>`.

macro doubled -> expr { ($value:expr) => $value + $value }

macro first -> expr { ($head:expr, $($rest:expr),*) => $head }

macro array -> expr { ($($element:expr),*) => [$($element),*] }

macro int -> ty { () => i32 }

macro ignore -> pat { () => _ }

macro two_bindings -> stmt { () => { let left = 3; let right = 4; } }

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

  total + last
}
