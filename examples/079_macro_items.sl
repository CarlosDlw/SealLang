// Item macros: generated declarations, a generated macro, and a generated
// test.
//
// A call in item position appends its declarations to the invoking module. The
// module can use them in any order, because item expansion finishes before any
// body is lowered.

macro point -> item {
  ($name:ident) => {
    struct `$name` { x: i32, y: i32 }

    impl `$name` {
      func `zero_$name`() -> `$name` { `$name` { x: 0, y: 0 } }
      func `get_x`(self: *`$name`) -> i32 { (*self).x }
    }
  }
}

macro declare_tools -> item {
  () => {
    // The generated test is an ordinary declaration: the test runner gates it
    // on `@test` and the normal build never calls it.
    @test func generated_test() { assert(1 == 1); }

    // A generated macro joins this module and is callable from the next round.
    macro #answer -> item {
      () => {
        func #answer() -> i32 { 42 }
      }
    }
  }
}

point!(Pair);
declare_tools!();
answer!();

func main() -> i32 {
  let pair = Pair { x: answer(), y: Pair::zero_Pair().get_x() };
  pair.get_x()
}
