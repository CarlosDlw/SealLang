# Panics and assertions

`std::panic` stops a run when the program has reached a state it cannot
continue from, and gives the caller ways to say *when* that state was reached.
The macros report at the line that called them, so the report names the
program, never the template inside the library.

```seal
func main() -> i32 {
  let entries = 3;
  assert!(entries > 0, "the table must hold an entry");
  panic!("the table has {} entries and no reader", entries);
}
```

```text
panic: the table has 3 entries and no reader at src/main.sl:4:3
```

The process stops with status `101`, which is what a failed `panic` reports to
the shell and to a test runner. Every macro in this chapter is exported by the
std prelude, so a package with the implicit prelude needs no import. They are
supermacros of `std::panic`, so they run in any build: the `cfg(test)` and
`cfg(bench)` gate that the built-in `assert`, `assert_eq`, and `assert_ne` calls
carry does not apply to them.

| Macro | Message | Stops when |
|-------|---------|------------|
| `panic!(…)` | the format and its arguments; `explicit panic` when empty | always |
| `unreachable!(…)` | `internal error: entered unreachable code` when empty | always |
| `todo!(…)` | `not yet implemented` when empty | always |
| `assert!(condition[, format, arguments…])` | `assertion failed: ` plus the condition as written, or the format | the condition is `false` |
| `assert_eq!(left, right[, format, arguments…])` | `assertion \`left == right\` failed` with both values | `left == right` is `false` |
| `assert_ne!(left, right[, format, arguments…])` | `assertion \`left != right\` failed` with both values | `left != right` is `false` |
| `debug_assert!(…)` | same as `assert!` | the condition is false **and** debug assertions are on |

## Writing a report

The message forms take a format literal and its arguments, exactly as
`format!` does, so a named or positional hole works and the report is one line
per hole:

```seal
func main() -> i32 {
  let point = Point { x: 1, y: 2 };
  assert_eq!(point.x, point.y, "point {point:?} is not on the diagonal");
}
```

```text
panic: point Point { x: 1, y: 2 } is not on the diagonal at src/main.sl:3:3
```

A message is evaluated only on the failing path: a passing assertion formats
nothing, so a hole that allocates costs nothing while the check holds. The
argument list is checked at compile time like any other format, so a hole with
no argument is reported at the call.

## Assertions

`assert!` reads the condition once. Without a message the report repeats the
condition the way the caller wrote it, which keeps the failure readable without
a second copy of the text:

```seal
func main() -> i32 {
  let limit = 5;
  let count = 9;
  assert!(count < limit);
  0
}
```

```text
panic: assertion failed: count < limit at src/main.sl:4:3
```

`assert_eq!` and `assert_ne!` read both operands once, compare them with `==`
or `!=`, and print each one with the developer presentation — the one `{:?}`
uses, which is why a derived `Developer` type reports its fields. An operand that
names a place is borrowed, so the caller's value stays usable after the
assertion; an operand that is a temporary is stored in a local, so a call with a
side effect runs once:

```seal
func main() -> i32 {
  let mut count = 1;
  assert_eq!(count, 2);
  count = 3;
  0
}
```

```text
panic: assertion `left == right` failed
  left: 1
  right: 2 at src/main.sl:3:3
```

## Debug assertions

`debug_assert!` is the `assert!` that a release build drops. The check is on in
the `dev` and `test` profiles and off in `release` and `bench`, and
`--cfg debug_assertions` forces it either way:

```text
seal build --profile release --cfg debug_assertions
```

The condition is still compiled and type-checked when the check is off, so a
build does not accept code that a forced build would reject.

## Stops that are not assertions

`panic!` is the general form: a message and a stop, with no condition.
`unreachable!` states that a branch cannot be reached and that a run reaching it
means the code is wrong, not the input. `todo!` states that the work is not done
yet; a library that leaves one behind stops a run instead of returning a value
it cannot justify.

All three take the same optional format list, and their default messages are the
ones the language uses for the same situations elsewhere.

## Where the report points

The location is the call, never the position inside the macro: a report names
the caller's file, line, and column, so a wrapper that forwards to `panic!`
still prints the line the program wrote. The expansion is one `panic` call
stamped with the span of the call, and the message travels as the caller wrote
it, so a hole that does not match an argument is reported at the caller's
literal.
