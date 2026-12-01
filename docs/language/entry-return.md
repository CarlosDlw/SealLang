# Entry return

An entry point is the function a native executable starts in: `main` by
default, or the function a target selects with `entry`. Whatever that function
returns becomes the process exit status. The compiler resolves that contract
once, after type checking, and never guesses: either the return form is one of
the two direct forms, or the type implements the `EntryReturn` protocol.

## The two direct forms

| Return type | Exit status |
|-------------|-------------|
| `()` | `0` |
| `i32` | the returned integer |

```seal
func main() {
  // exits with 0
}
```

```seal
func main() -> i32 {
  // exits with 7
  7
}
```

These two forms need no trait implementation and no library, so they also work
with `--no-stdlib`, `--core-only`, and freestanding targets. They are accepted
before the protocol is consulted, which is why `i32` and `()` are not
implementations of `EntryReturn`: they are the compiler's own fast paths.

## The `EntryReturn` protocol

Every other return type is accepted only when it has exactly one
implementation of the compiler-provided trait:

```seal
trait EntryReturn {
  func into_exit_code(self: Self) -> i32;
}
```

The method takes the value by move and returns the status. The compiler calls
it exactly once, after the entry point returns and before the process exits, and
uses its result as the status. The trait is available in every file without an
import, is not part of the prelude, and its name is reserved: a program may
implement it but may not redeclare it.

A local type chooses its own status:

```seal
enum Outcome {
  Failure,
  Success,
}

impl EntryReturn for Outcome {
  func into_exit_code(self: Outcome) -> i32 {
    match self {
      Outcome::Failure => 1,
      Outcome::Success => 0,
    }
  }
}

func main() -> Outcome {
  run()
}
```

A generic implementation is written once and selected at the entry point's
concrete type:

```seal
struct Exit<T> {
  value: T,
}

impl<T> EntryReturn for Exit<T> {
  func into_exit_code(self: Exit<T>) -> i32 {
    3
  }
}

func main() -> Exit<i32> {
  Exit { value: 0 }
}
```

## `Result` in `main`

`core` implements the protocol for `Result<T, E>`:

| Value | Exit status |
|-------|-------------|
| `Result::Ok(_)` | `0` |
| `Result::Err(_)` | `1` |

```seal
func main() -> Result<(), i32> {
  let value = read_config()?;
  apply(value)
}
```

The success payload is dropped, and the error payload is dropped, but the error
is never printed, inspected, or converted to a number. `E` therefore needs no
`Display`, `Debug`, or integer bound, and `Result::Err(7)` exits with `1`, not
`7`.

A program that needs the error's own number reports it explicitly:

```seal
func main() -> Result<(), i32> {
  let code = run();
  match code {
    Result::Ok(()) => Result::Ok(()),
    Result::Err(status) => exit(status),
  }
}
```

`exit` terminates the process immediately and never returns to the wrapper, so
the entry point never reaches its own return.

## Selected entries

A project target may name a different function with `entry`:

```toml
[targets.main]
kind = "bin"
entry = "app::start"
```

That function is the process entry point for that target, so it follows exactly
the same contract: no parameters, no generic parameters, and a return type from
the table above. `main` is not consulted, not called, and not validated for that
target. The diagnostics name the selected function instead of `main`, and a
selected entry that cannot be resolved keeps its own error: an unknown name is
`E2087`, a parameterized entry is `E6001`, a generic entry is `E7003`, and a
return type with no implementation is `E6001` at its definition.

## Rules and limits

- The entry point takes no parameters; a parameterized entry is `E6001`.
- The entry point is not generic; a generic entry is `E7003`.
- A return type with no implementation is `E6001` at the entry definition. Two
  applicable implementations are rejected by coherence (`E2021`), and an
  implementation that depends on itself follows the ordinary trait rules; entry
  resolution never picks one of two implementations.
- `!` is not an entry return type. A diverging entry calls `panic` or `exit`
  and declares a return type the program can name.
- `dyn EntryReturn` is not a trait object: a by-value receiver is not
  dispatchable, so forming it is `E2065`.
- The conversion is a direct call. It allocates nothing, clones nothing, and
  adds no hidden arguments, so a `@track_caller` entry still reports `<entry>`
  and the conversion adds no caller location of its own.
- Destructors run only where the conversion's own control flow says they run.
  The wrapper adds no hidden drop of the converted value.
- A `@test` or `@bench` harness keeps its own unit-return rule; the process
  entry contract does not apply to it.
- A `seal check --check-codegen` emits the wrapper like a build, so it resolves
  the same contract: it accepts exactly the returns a build accepts and rejects
  the rest with the same `E6001`.
- `?` works in the entry like in any other function: the return type is the
  propagation destination, so `main() -> Result<(), E>` accepts it and a scalar
  entry reports `E3112`.

## Statuses

| Form | Status |
|------|--------|
| `()` | `0` |
| `i32` | the integer |
| `Result::Ok` | `0` |
| `Result::Err` | `1` |
| custom `EntryReturn` | whatever the implementation returns |
| `panic` | `101` on a hosted target, a trap on a freestanding one |

## Runnable example

[`examples/077_entry_return.sl`](../../examples/077_entry_return.sl) returns a
`Result` from `main`, propagates one error with `?`, and exits `0` on the
success path. The normative rules are
[S94](../spec/static-semantics.md#entry-return) for the static contract and
[D41](../spec/dynamic-semantics.md#entry-return) for the conversion call; the
acceptance evidence is [A67](../project/acceptance.md).
