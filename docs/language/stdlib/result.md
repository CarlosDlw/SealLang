# `Result<T, E>`

`core::result` declares:

```seal
module result;

public enum Result<T, E> {
  Ok(T),
  Err(E),
}
```

`Result` is a nominal enum. It is **not** `Copy`: assigning one, passing it by
value, or returning it moves the whole value. Matching a non-`Copy` payload
moves it out of the variant, and the receiver of a by-value method is consumed.
The qualified spelling is canonical, and the prelude also publishes `Ok` and
`Err` as value constructors:

```seal
func result_or(value: Result<i32, i32>, fallback: i32) -> i32 {
  match value {
    Result::Ok(inner) => inner,
    Result::Err(code) => fallback + code,
  }
}

func result_or_unqualified(value: Result<i32, i32>, fallback: i32) -> i32 {
  match value {
    Ok(inner) => inner,
    Err(code) => fallback + code,
  }
}
```

Import `core::result::Result::{Ok, Err}` or
`std::result::Result::{Ok, Err}` when the prelude is disabled.

## Receiver and payload rules

The method surface uses three receiver forms consistently:

| Receiver | Effect |
|----------|--------|
| `self: Result<T, E>` | consumes the result and may move either payload |
| `self: *Result<T, E>` | borrows the result; both payloads are viewed through shared references |
| `self: *mut Result<T, E>` | borrows the result exclusively; both payloads may be written |

A method call auto-borrows or moves the receiver according to the declaration.
`unwrap`, `map`, `and`, and the other by-value methods consume the result.
`is_ok`, `as_ref`, and the other borrowing methods leave it usable. Only the
active variant exists at run time; the return type of a view method still names
both possible payload types.

## Queries

| Method | Result | Contract |
|--------|--------|----------|
| `is_ok(self: *Result<T, E>) -> bool` | `bool` | `true` for `Ok` |
| `is_err(self: *Result<T, E>) -> bool` | `bool` | `true` for `Err` |
| `is_ok_and<F: FnOnce(T) -> bool>(self: Result<T, E>, f: F) -> bool` | `bool` | runs `f` only for `Ok`; `Err` is `false` |
| `is_err_and<F: FnOnce(E) -> bool>(self: Result<T, E>, f: F) -> bool` | `bool` | runs `f` only for `Err`; `Ok` is `false` |

```seal
let ok = Result::<i32, i32>::Ok(41);
let err = Result::<i32, i32>::Err(7);

if !ok.is_ok() || !err.is_err() {
  return 1;
}
if !ok.is_ok_and(|value: i32| -> bool { value == 41 }) {
  return 2;
}
if !err.is_err_and(|code: i32| -> bool { code == 7 }) {
  return 3;
}
```

The `*_and` methods move the result. The payload of the other branch is dropped
when the result is consumed.

## Borrowing views

| Method | Result | Contract |
|--------|--------|----------|
| `as_ref(self: *Result<T, E>) -> Result<*T, *E>` | shared views | borrows the active payload without moving the result |
| `as_mut(self: *mut Result<T, E>) -> Result<*mut T, *mut E>` | exclusive views | borrows the active payload for mutation without moving the result |

The returned view keeps the loan on the source result for as long as the view is
used. `as_ref` is the tool for inspecting a non-`Copy` payload before deciding
whether to consume the result; `as_mut` is the tool for editing it in place.

```seal
let result = Result::<Token, Token>::Ok(Token { value: 41 });
let view = match result.as_ref() {
  Result::Ok(value) => value,
  Result::Err(_) => return 1,
};
if (*view).value != 41 || !result.is_ok() {
  return 2;
}
```

`copied` is available on the reference-shaped instantiations `Result<*T, E>`
and `Result<*mut T, E>` when `T: Copy`. It consumes the result and copies the
referenced success payload out; `Err` is preserved. The operation is safe
because a Seal reference is valid by construction, and it is not available for
`Result<*raw T, E>`, where dereferencing would require `unsafe`.

```seal
let value = 41;
let shared: Result<*i32, i32> = Result::Ok(&value);
let copied = shared.copied();
if match copied {
  Result::Ok(inner) => inner != 41,
  Result::Err(_) => true,
} {
  return 1;
}
```

## Mapping and fallbacks

| Method | Result | Contract |
|--------|--------|----------|
| `map<U, F: FnOnce(T) -> U>(self: Result<T, E>, f: F) -> Result<U, E>` | `Result<U, E>` | maps the success payload; preserves the error |
| `map_err<F, G: Fn(E) -> F>(self: Result<T, E>, f: G) -> Result<T, F>` | `Result<T, F>` | maps the error payload; preserves success |
| `map_or<U, F: FnOnce(T) -> U>(self: Result<T, E>, default: U, f: F) -> U` | `U` | maps `Ok`, returns the eagerly evaluated `default` for `Err` |
| `map_or_else<U, D: FnOnce(E) -> U, F: FnOnce(T) -> U>(self: Result<T, E>, default: D, f: F) -> U` | `U` | maps `Ok` with `f` or `Err` with `default`; only one runs |

```seal
let mapped: Result<i64, i32> = Result::<i32, i32>::Ok(41).map(
  |value: i32| -> i64 { value as i64 + 1 },
);
if match mapped {
  Result::Ok(value) => value != 42,
  Result::Err(_) => true,
} {
  return 1;
}

let converted: Result<i32, u64> = Result::<i32, i32>::Err(7).map_err(
  |code: i32| -> u64 { code as u64 },
);
if match converted {
  Result::Ok(_) => true,
  Result::Err(code) => code != 7u64,
} {
  return 2;
}
```

`default` in `map_or` is evaluated before the call. Use `map_or_else` when the
fallback is expensive and must run only for the other variant. `map_err` uses
`Fn`: the error mapper may be called once and does not consume captured state.

## Chaining and composition

| Method | Result | Contract |
|--------|--------|----------|
| `and<U>(self: Result<T, E>, other: Result<U, E>) -> Result<U, E>` | `Result<U, E>` | returns `other` for `Ok`; preserves an `Err` |
| `and_then<U, F: FnOnce(T) -> Result<U, E>>(self: Result<T, E>, f: F) -> Result<U, E>` | `Result<U, E>` | chains a fallible mapping; `Err` skips `f` |
| `or<F>(self: Result<T, E>, other: Result<T, F>) -> Result<T, F>` | `Result<T, F>` | returns this success, otherwise `other` |
| `or_else<F, G: FnOnce(E) -> Result<T, F>>(self: Result<T, E>, f: G) -> Result<T, F>` | `Result<T, F>` | returns this success, otherwise maps the error to a new result |

`or` and `or_else` may change the error type; `and` and `and_then` keep the
original error type. The unselected result is moved into the call and its
payload is dropped by ordinary ownership rules.

```seal
let chained: Result<i32, i32> = Result::<i32, i32>::Ok(41).and_then(
  |value: i32| -> Result<i32, i32> { Result::Ok(value + 1) },
);
if match chained {
  Result::Ok(value) => value != 42,
  Result::Err(_) => true,
} {
  return 1;
}

let recovered: Result<i32, u64> = Result::<i32, i32>::Err(7).or_else(
  |code: i32| -> Result<i32, u64> { Result::Ok(code as u64 as i32 + 35) },
);
if match recovered {
  Result::Ok(value) => value != 42,
  Result::Err(_) => true,
} {
  return 2;
}
```

## Conversion

| Method | Result | Contract |
|--------|--------|----------|
| `ok(self: Result<T, E>) -> Option<T>` | `Option<T>` | keeps `Ok`; drops the error for `Err` |
| `err(self: Result<T, E>) -> Option<E>` | `Option<E>` | keeps `Err`; drops the success payload for `Ok` |

Both methods consume the result. The discarded payload is dropped, so a
non-`Copy` value is released exactly once.

```seal
if match Result::<i32, i32>::Ok(41).ok() {
  Option::Some(value) => value != 41,
  Option::None => true,
} {
  return 1;
}
if match Result::<i32, i32>::Err(7).err() {
  Option::Some(code) => code != 7,
  Option::None => false,
} {
  return 2;
}
```

## Extraction and panics

| Method | Result | Contract |
|--------|--------|----------|
| `unwrap(self: Result<T, E>) -> T` | `T` | returns `Ok`; panics on `Err` |
| `expect(self: Result<T, E>, message: *str) -> T` | `T` | returns `Ok`; panics with `message` on `Err` |
| `unwrap_err(self: Result<T, E>) -> E` | `E` | returns `Err`; panics on `Ok` |
| `expect_err(self: Result<T, E>, message: *str) -> E` | `E` | returns `Err`; panics with `message` on `Ok` |
| `unwrap_or(self: Result<T, E>, default: T) -> T` | `T` | returns `Ok`; returns `default` on `Err` |
| `unwrap_or_else<F: FnOnce(E) -> T>(self: Result<T, E>, f: F) -> T` | `T` | returns `Ok`; calls `f(error)` on `Err` |

```seal
if Result::<i32, i32>::Ok(42).unwrap() != 42 {
  return 1;
}
if Result::<i32, i32>::Err(7).unwrap_err() != 7 {
  return 2;
}
if Result::<i32, i32>::Err(7).unwrap_or(42) != 42 {
  return 3;
}
if Result::<i32, i32>::Err(7).unwrap_or_else(|code: i32| -> i32 { code + 35 }) != 42 {
  return 4;
}
```

The default panic messages are:

```text
called `Result::unwrap()` on an `Err` value
called `Result::unwrap_err()` on an `Ok` value
```

`expect` and `expect_err` pass their `message` to `panic` unchanged. The four
extractors carry [`@track_caller`](../attributes.md#7-track_caller), so the
report names the call site in your code rather than the line inside the
standard library. The panic payload is not formatted: there is currently no
`Display` or `Debug` bound, so the extractors cannot append the discarded value
to the message. Panic is aborting: the process terminates with status `101`,
unwinding does not run, and destructors are not executed.

`unwrap_or` evaluates `default` eagerly; use `unwrap_or_else` for a computed
fallback. The closure receives the error payload for `Err` and does not run for
`Ok`.

## Termination

`core::result` implements the compiler-provided
[`EntryReturn`](../entry-return.md) protocol for `Result`:

| Method | Result | Contract |
|--------|--------|----------|
| `into_exit_code(self: Result<T, E>) -> i32` | `i32` | `0` for `Ok`, `1` for `Err` |

An entry point may therefore return `Result<T, E>` directly. The result is
moved into the call, so exactly one payload is dropped; the other does not
exist at run time. The error value is never printed or converted to an integer,
so `E` needs no `Display`, `Debug`, or numeric bound, and `Result::Err(7)`
exits with `1`.

```seal
func main() -> Result<(), i32> {
  let value = read_config()?;
  apply(value)
}
```

Use [`exit`](../builtins.md) when the error carries the status the
process must report:

```seal
func main() -> Result<(), i32> {
  match run() {
    Result::Ok(()) => Result::Ok(()),
    Result::Err(status) => exit(status),
  }
}
```

See [`propagation.md`](propagation.md) for `?`, residual markers, and the
`map_err`/`ok` conversion contract.
