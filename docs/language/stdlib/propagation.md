# Propagation with `?`

The accepted protocol is [RFC 0002](../../rfcs/0002-postfix-propagation.md).
The canonical implementations make `?` work without a user carrier:

```seal
impl<T> Try<T, OptionResidual> for Option<T> {
  func branch(self: Option<T>) -> ControlFlow<OptionResidual, T>;
}

impl<T> FromResidual<OptionResidual> for Option<T>;

impl<T, E> Try<T, ResultResidual<E>> for Result<T, E> {
  func branch(self: Result<T, E>) -> ControlFlow<ResultResidual<E>, T>;
}

impl<T, E> FromResidual<ResultResidual<E>> for Result<T, E>;
```

The marker types live in `core::try_residual` and are re-exported as
`std::try_residual`:

```seal
public enum OptionResidual {
  Missing,
}

public enum ResultResidual<E> {
  Err(E),
}
```

`Option` propagates only into another `Option`; `Result` propagates only into
a `Result` with the same error type. There is no implicit error conversion. The
explicit bridges are inherent methods:

```seal
impl<T> Option<T> {
  public func ok_or<E>(self: Option<T>, error: E) -> Result<T, E>;
}

impl<T, E> Result<T, E> {
  public func map_err<F, G: Fn(E) -> F>(self: Result<T, E>, f: G) -> Result<T, F>;
  public func ok(self: Result<T, E>) -> Option<T>;
}
```

`ok_or` moves the option and supplies the error for `Option::None`. `map_err`
moves the result and maps only `Result::Err`; the mapping function does not run
for `Result::Ok`. `ok` discards the error and drops it when the result is
`Result::Err`. See [`option.md`](option.md#conversion) and
[`result.md`](result.md#conversion) for the ownership details.

`?` evaluates its operand once, calls `branch` by value, and either continues
with the `ControlFlow::Continue` payload or calls `from_residual` with the
`ControlFlow::Break` marker and returns early. The early return runs the same
scope drops as a written `return`, and `?` inside a closure exits that closure,
not the enclosing function. `?` propagates in `main` when the entry returns a
carrier, so a `main` returning `Result<(), E>` can use it directly; a `main`
returning `i32` or `()` cannot convert a residual (`E3112`). A test or benchmark
function must return `()`, so `?` has no destination there: put the fallible
work in a helper that returns the carrier. A constant context cannot use `?`
(`E3113`). Selection and diagnostic codes are
specified in
[`../../spec/static-semantics.md`](../../spec/static-semantics.md#s75-postfix-propagation).

```seal
func parse(value: i32) -> Result<i32, i32> {
  if value < 0 { Result::Err(value) } else { Result::Ok(value) }
}

func required(value: Option<i32>) -> Result<i32, i32> {
  let number = value.ok_or(9)?;
  Result::Ok(number)
}

func doubled(value: i32) -> Result<i32, i32> {
  let number = parse(value)?;
  Result::Ok(number * 2)
}

func optional(value: Result<i32, i32>) -> Option<i32> {
  value.ok()
}
```
