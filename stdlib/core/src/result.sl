module result;

use option::Option;

// A success value or an error value. `Result` is not `Copy` and propagates
// with `?` when the destination is another `Result` with the same error type.
// Use `map_err` to change the error type and `ok` to discard it explicitly.
public enum Result<T, E> {
  Ok(T),
  Err(E),
}

impl<T, E> Result<T, E> {
  // Maps the error value, keeping a success payload unchanged.
  //
  // The result and `f` are moved into the call. `f` runs only for
  // `Result::Err`, exactly once, preserving the left-to-right evaluation of
  // the receiver and the mapping function.
  public func map_err<F, G: Fn(E) -> F>(self: Result<T, E>, f: G) -> Result<T, F> {
    match self {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => Result::Err(map_error(error, f)),
    }
  }

  // Discards the error value and converts the result into an `Option`.
  //
  // The result is moved. `Result::Ok` keeps its payload; `Result::Err` becomes
  // `Option::None` and its error is dropped.
  public func ok(self: Result<T, E>) -> Option<T> {
    match self {
      Result::Ok(value) => Option::Some(value),
      Result::Err(_) => Option::None,
    }
  }
}

func map_error<F, E, G: FnOnce(E) -> F>(error: E, f: G) -> F {
  f(error)
}
