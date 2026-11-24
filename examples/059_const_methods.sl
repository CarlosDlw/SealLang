// A `const func` may be declared in an inherent `impl` block. Constant
// evaluation may call it while evaluating a `const` or `static`, and the same
// declaration is an ordinary method at run time. A trait implementation cannot
// declare one, and a destructor is never constant.
//
// `fahrenheit` calls another const method, so compile-time and run-time calls
// share one implementation.
//
// The documented result is 65.

struct Temperature {
  celsius: i32,
}

impl Temperature {
  // An associated function: no receiver, callable as `Temperature::from_celsius`.
  const func from_celsius(celsius: i32) -> Temperature {
    Temperature { celsius: celsius }
  }

  // A method with a shared raw receiver.
  const func celsius(self: *Temperature) -> i32 {
    (*self).celsius
  }

  // A const method calling another const method.
  const func fahrenheit(self: *Temperature) -> i32 {
    self.celsius() * 9 / 5 + 32
  }
}

// These calls run while the constants are evaluated.
const FREEZING: Temperature = Temperature::from_celsius(0);
const BOILING: Temperature = Temperature::from_celsius(100);
const SPAN: i32 = BOILING.celsius() - FREEZING.celsius();

func main() -> i32 {
  // The same methods are ordinary methods here.
  let body = Temperature::from_celsius(SPAN - 58);
  let normal = body.celsius();
  let hot = body.fahrenheit();

  // 107 - 42 = 65.
  hot - normal
}
