module option;

use result::Result;

// A value that is either present or absent. `Option` is not `Copy`: moving it
// moves the payload. It propagates with `?` when the destination is another
// `Option`; use `ok_or` to convert the absence into an explicit error.
public enum Option<T> {
  Some(T),
  None,
}

impl<T> Option<T> {
  // Converts the value into a `Result`, using `error` for `Option::None`.
  //
  // The call always moves the option and the error. It is the explicit bridge
  // required before propagating an absent value into a `Result`.
  public func ok_or<E>(self: Option<T>, error: E) -> Result<T, E> {
    match self {
      Option::Some(value) => Result::Ok(value),
      Option::None => Result::Err(error),
    }
  }
}
