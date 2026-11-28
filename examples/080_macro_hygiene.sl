// Hygiene: template names, definition-site paths, and caller-visible names.
//
// A template's own bindings belong to its expansion and never leak to the
// caller. A captured name keeps naming the caller's binding. `#name` writes a
// name the caller can use.

func helper() -> i32 { 40 }

macro with_tmp -> expr { ($value:expr) => { let tmp = 99; $value } }

macro bump -> expr {
  () => {
    let mut tmp = 1;
    tmp += 1;
    tmp
  }
}

macro with_helper -> expr { () => helper() }

macro counter -> item {
  () => {
    func #reset() -> i32 { 0 }
  }
}

counter!();

func main() -> i32 {
  // The caller's `tmp` and the template's `tmp` are different names, even though
  // the template binds its one first.
  let tmp = 2;
  let pair = (with_tmp!(tmp), tmp);

  // `bump!` reads its own private `tmp`, and its expansion cannot see the
  // caller's binding.
  pair.0 + pair.1 + bump!() + with_helper!() + reset()
}
