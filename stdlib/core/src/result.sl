module result;

use option::Option;

/// A success value or an error value. `Result` is not `Copy` and propagates
/// with `?` when the destination is another `Result` with the same error type.
/// Use `map_err` to change the error type and `ok` to discard it explicitly.
public enum Result<T, E> {
  /// Contains a success value of type `T`.
  Ok(T),
  /// Contains an error value of type `E`.
  Err(E),
}

impl<T, E> Result<T, E> {
  /// Maps the error value, keeping a success payload unchanged.
  ///
  /// The result and `f` are moved into the call. `f` runs only for
  /// `Result::Err`, exactly once, preserving the left-to-right evaluation of
  /// the receiver and the mapping function.
  public func map_err<F, G: Fn(E) -> F>(self: Result<T, E>, f: G) -> Result<T, F> {
    match self {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => Result::Err(map_error(error, f)),
    }
  }

  /// Discards the error value and converts the result into an `Option`.
  ///
  /// The result is moved. `Result::Ok` keeps its payload; `Result::Err` becomes
  /// `Option::None` and its error is dropped.
  public func ok(self: Result<T, E>) -> Option<T> {
    match self {
      Result::Ok(value) => Option::Some(value),
      Result::Err(_) => Option::None,
    }
  }

  /// Discards the success value and keeps the error as an `Option`.
  public func err(self: Result<T, E>) -> Option<E> {
    match self {
      Result::Ok(_) => Option::None,
      Result::Err(error) => Option::Some(error),
    }
  }

  /// Borrows both payloads as shared references.
  public func as_ref(self: *Result<T, E>) -> Result<*T, *E> {
    match self {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Borrows both payloads as exclusive references.
  public func as_mut(self: *mut Result<T, E>) -> Result<*mut T, *mut E> {
    match self {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Returns whether the result is `Result::Ok`.
  public func is_ok(self: *Result<T, E>) -> bool {
    match self {
      Result::Ok(_) => true,
      Result::Err(_) => false,
    }
  }

  /// Returns whether the result is `Result::Err`.
  public func is_err(self: *Result<T, E>) -> bool {
    match self {
      Result::Ok(_) => false,
      Result::Err(_) => true,
    }
  }

  /// Consumes the result and tests the success payload.
  public func is_ok_and<F: FnOnce(T) -> bool>(self: Result<T, E>, f: F) -> bool {
    match self {
      Result::Ok(value) => f(value),
      Result::Err(_) => false,
    }
  }

  /// Consumes the result and tests the error payload.
  public func is_err_and<F: FnOnce(E) -> bool>(self: Result<T, E>, f: F) -> bool {
    match self {
      Result::Ok(_) => false,
      Result::Err(error) => f(error),
    }
  }

  /// Maps the success payload, preserving the error.
  public func map<U, F: FnOnce(T) -> U>(self: Result<T, E>, f: F) -> Result<U, E> {
    match self {
      Result::Ok(value) => Result::Ok(f(value)),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Maps the success payload, or returns `default` on error.
  public func map_or<U, F: FnOnce(T) -> U>(
    self: Result<T, E>,
    default: U,
    f: F,
  ) -> U {
    match self {
      Result::Ok(value) => f(value),
      Result::Err(_) => default,
    }
  }

  /// Maps success or computes the fallback from the error; only one runs.
  public func map_or_else<U, D: FnOnce(E) -> U, F: FnOnce(T) -> U>(
    self: Result<T, E>,
    default: D,
    f: F,
  ) -> U {
    match self {
      Result::Ok(value) => f(value),
      Result::Err(error) => default(error),
    }
  }

  /// Returns `other` on success, preserving the error otherwise.
  public func and<U>(self: Result<T, E>, other: Result<U, E>) -> Result<U, E> {
    match self {
      Result::Ok(_) => other,
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Chains a fallible mapping over the success payload.
  public func and_then<U, F: FnOnce(T) -> Result<U, E>>(
    self: Result<T, E>,
    f: F,
  ) -> Result<U, E> {
    match self {
      Result::Ok(value) => f(value),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Returns this result on success, otherwise `other`.
  public func or<F>(self: Result<T, E>, other: Result<T, F>) -> Result<T, F> {
    match self {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(_) => other,
    }
  }

  /// Returns this result on success, otherwise computes one from the error.
  public func or_else<F, G: FnOnce(E) -> Result<T, F>>(
    self: Result<T, E>,
    f: G,
  ) -> Result<T, F> {
    match self {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => f(error),
    }
  }

  /// Returns the success payload, or panics on an error.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func unwrap(self: Result<T, E>) -> T {
    match self {
      Result::Ok(value) => value,
      Result::Err(_) => panic("called `Result::unwrap()` on an `Err` value"),
    }
  }

  /// Returns the success payload, or panics with `message`.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func expect(self: Result<T, E>, message: *str) -> T {
    match self {
      Result::Ok(value) => value,
      Result::Err(_) => panic(message),
    }
  }

  /// Returns the error payload, or panics on success.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func unwrap_err(self: Result<T, E>) -> E {
    match self {
      Result::Ok(_) => panic("called `Result::unwrap_err()` on an `Ok` value"),
      Result::Err(error) => error,
    }
  }

  /// Returns the error payload, or panics with `message`.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func expect_err(self: Result<T, E>, message: *str) -> E {
    match self {
      Result::Ok(_) => panic(message),
      Result::Err(error) => error,
    }
  }

  /// Returns the success payload, or `default` on error.
  public func unwrap_or(self: Result<T, E>, default: T) -> T {
    match self {
      Result::Ok(value) => value,
      Result::Err(_) => default,
    }
  }

  /// Returns the success payload, or computes the fallback from the error.
  public func unwrap_or_else<F: FnOnce(E) -> T>(self: Result<T, E>, f: F) -> T {
    match self {
      Result::Ok(value) => value,
      Result::Err(error) => f(error),
    }
  }
}

impl<T: Copy, E> Result<*T, E> {
  /// Copies the referenced success payload out of a shared view.
  public func copied(self: Result<*T, E>) -> Result<T, E> {
    match self {
      Result::Ok(value) => Result::Ok(*value),
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl<T: Copy, E> Result<*mut T, E> {
  /// Copies the referenced success payload out of an exclusive view.
  public func copied(self: Result<*mut T, E>) -> Result<T, E> {
    match self {
      Result::Ok(value) => Result::Ok(*value),
      Result::Err(error) => Result::Err(error),
    }
  }
}

/// Converts the result into the exit status of an entry point.
///
/// `Result::Ok` exits with `0` and `Result::Err` exits with `1`. The result is
/// moved into the call, so exactly one payload is dropped; the other payload
/// does not exist at run time. The error value is never printed, inspected, or
/// converted to an integer, so `E` needs no `Display`, `Debug`, or numeric
/// bound. A program that needs a precise status writes it with `exit`.
impl<T, E> EntryReturn for Result<T, E> {
  func into_exit_code(self: Result<T, E>) -> i32 {
    match self {
      Result::Ok(_) => 0,
      Result::Err(_) => 1,
    }
  }
}

func map_error<F, E, G: FnOnce(E) -> F>(error: E, f: G) -> F {
  f(error)
}
