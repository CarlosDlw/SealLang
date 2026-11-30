module try_residual;

use option::Option;
use result::Result;

/// The residual carried by `Option` when `?` observes `Option::None`.
///
/// The marker is an ordinary enum, not an `Option` with a missing payload. It
/// carries no data because `None` has no value to preserve.
public enum OptionResidual {
  /// `Option::None` was observed by `?`.
  Missing,
}

/// The residual carried by `Result` when `?` observes `Result::Err`.
///
/// The marker owns the original error so `from_residual` can preserve it when
/// the destination has the same error type.
public enum ResultResidual<E> {
  /// The original `Result::Err` payload.
  Err(E),
}

/// `Option` propagates `OptionResidual` and continues with the payload.
impl<T> Try<T, OptionResidual> for Option<T> {
  func branch(self: Option<T>) -> ControlFlow<OptionResidual, T> {
    match self {
      Option::Some(value) => ControlFlow::Continue(value),
      Option::None => ControlFlow::Break(OptionResidual::Missing),
    }
  }
}

/// `Option` accepts its own residual and rebuilds `None`.
impl<T> FromResidual<OptionResidual> for Option<T> {
  func from_residual(residual: OptionResidual) -> Option<T> {
    match residual {
      OptionResidual::Missing => Option::None,
    }
  }
}

/// `Result` propagates `ResultResidual<E>` and continues with the success
/// payload.
impl<T, E> Try<T, ResultResidual<E>> for Result<T, E> {
  func branch(self: Result<T, E>) -> ControlFlow<ResultResidual<E>, T> {
    match self {
      Result::Ok(value) => ControlFlow::Continue(value),
      Result::Err(error) => ControlFlow::Break(ResultResidual::Err(error)),
    }
  }
}

/// `Result` accepts its own residual and rebuilds `Err` with the original error.
impl<T, E> FromResidual<ResultResidual<E>> for Result<T, E> {
  func from_residual(residual: ResultResidual<E>) -> Result<T, E> {
    match residual {
      ResultResidual::Err(error) => Result::Err(error),
    }
  }
}
