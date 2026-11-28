// Expression macros: captures, repetitions, nesting, and precedence.
//
// Each macro names the position it produces. A call is one delimited group, and
// a repetition in the template repeats once per captured element.

macro doubled -> expr { ($value:expr) => $value + $value }

macro sum -> expr { ($($term:expr),* $(,)?) => { 0 $(+ $term)* } }

macro array -> expr { ($($element:expr),*) => [$($element),*] }

macro int -> ty { () => i32 }

func main() -> i32 {
  // The empty repetition expands to the zero, and the trailing comma is part of
  // the matcher rather than of the values.
  let values: [int!(); 3] = array!(doubled!(1), sum!(1, 2), sum!());

  // An `expr` capture is parenthesized where it is spliced, so the nested call
  // keeps its own precedence.
  values[0] + values[1] + values[2] + doubled!(sum!(10, 10))
}
