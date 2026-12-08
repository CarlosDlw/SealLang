module option;

use result::Result;

/// A value that is either present or absent.
///
/// `Option<T>` is `Copy` when `T` is `Copy`. A non-`Copy` payload keeps the
/// option non-`Copy`, so moving the option still moves that payload. It
/// propagates with `?` when the destination is another `Option`; use `ok_or` to
/// convert the absence into an explicit error.
public enum Option<T> {
  /// Contains a value of type `T`.
  Some(T),
  /// Contains no value.
  None,
}

impl<T: Copy> Copy for Option<T> {}

impl<T> Option<T> {
  /// Converts the value into a `Result`, using `error` for `Option::None`.
  ///
  /// The call always moves the option and the error. It is the explicit bridge
  /// required before propagating an absent value into a `Result`.
  public func ok_or<E>(self: Option<T>, error: E) -> Result<T, E> {
    match self {
      Option::Some(value) => Result::Ok(value),
      Option::None => Result::Err(error),
    }
  }

  /// Borrows the payload as `*T`, or returns `Option::None`.
  ///
  /// A non-`Copy` payload binds by reference through the shared scrutinee, so
  /// the option remains owned by the caller and is not moved.
  public func as_ref(self: *Option<T>) -> Option<*T> {
    match self {
      Option::Some(value) => Option::Some(value),
      Option::None => Option::None,
    }
  }

  /// Borrows the payload as `*mut T`, or returns `Option::None`.
  ///
  /// The exclusive receiver lets the caller write through the returned
  /// reference while the loan is live.
  public func as_mut(self: *mut Option<T>) -> Option<*mut T> {
    match self {
      Option::Some(value) => Option::Some(value),
      Option::None => Option::None,
    }
  }

  /// Returns whether the value is `Option::Some`.
  public func is_some(self: *Option<T>) -> bool {
    match self {
      Option::Some(_) => true,
      Option::None => false,
    }
  }

  /// Returns whether the value is `Option::None`.
  public func is_none(self: *Option<T>) -> bool {
    match self {
      Option::Some(_) => false,
      Option::None => true,
    }
  }

  /// Consumes the option and tests the payload with `predicate`.
  public func is_some_and<F: FnOnce(T) -> bool>(self: Option<T>, predicate: F) -> bool {
    match self {
      Option::Some(value) => predicate(value),
      Option::None => false,
    }
  }

  /// Consumes the option and tests the payload, treating absence as `true`.
  public func is_none_or<F: FnOnce(T) -> bool>(self: Option<T>, predicate: F) -> bool {
    match self {
      Option::Some(value) => predicate(value),
      Option::None => true,
    }
  }

  /// Maps the payload, preserving absence.
  public func map<U, F: FnOnce(T) -> U>(self: Option<T>, f: F) -> Option<U> {
    match self {
      Option::Some(value) => Option::Some(f(value)),
      Option::None => Option::None,
    }
  }

  /// Maps the payload, or returns `default` when absent.
  public func map_or<U, F: FnOnce(T) -> U>(
    self: Option<T>,
    default: U,
    f: F,
  ) -> U {
    match self {
      Option::Some(value) => f(value),
      Option::None => default,
    }
  }

  /// Maps the payload or computes the fallback; only one closure runs.
  public func map_or_else<U, D: FnOnce() -> U, F: FnOnce(T) -> U>(
    self: Option<T>,
    default: D,
    f: F,
  ) -> U {
    match self {
      Option::Some(value) => f(value),
      Option::None => default(),
    }
  }

  /// Returns `other` when this value is `Option::Some`, otherwise absence.
  public func and<U>(self: Option<T>, other: Option<U>) -> Option<U> {
    match self {
      Option::Some(_) => other,
      Option::None => Option::None,
    }
  }

  /// Chains a fallible mapping over the payload.
  public func and_then<U, F: FnOnce(T) -> Option<U>>(
    self: Option<T>,
    f: F,
  ) -> Option<U> {
    match self {
      Option::Some(value) => f(value),
      Option::None => Option::None,
    }
  }

  /// Returns this value when present, otherwise `other`.
  public func or(self: Option<T>, other: Option<T>) -> Option<T> {
    match self {
      Option::Some(value) => Option::Some(value),
      Option::None => other,
    }
  }

  /// Returns this value when present, otherwise computes one.
  public func or_else<F: FnOnce() -> Option<T>>(
    self: Option<T>,
    f: F,
  ) -> Option<T> {
    match self {
      Option::Some(value) => Option::Some(value),
      Option::None => f(),
    }
  }

  /// Returns the payload when exactly one of the two options is present.
  public func xor(self: Option<T>, other: Option<T>) -> Option<T> {
    match self {
      Option::Some(value) => match other {
        Option::Some(_) => Option::None,
        Option::None => Option::Some(value),
      },
      Option::None => other,
    }
  }

  /// Keeps the payload only when `predicate` accepts it.
  public func filter<P: FnOnce(*T) -> bool>(
    self: Option<T>,
    predicate: P,
  ) -> Option<T> {
    match self {
      Option::Some(value) => {
        if predicate(&value) {
          Option::Some(value)
        } else {
          Option::None
        }
      }
      Option::None => Option::None,
    }
  }

  /// Pairs two present payloads, preserving either absence.
  public func zip<U>(self: Option<T>, other: Option<U>) -> Option<(T, U)> {
    match self {
      Option::Some(left) => match other {
        Option::Some(right) => Option::Some((left, right)),
        Option::None => Option::None,
      },
      Option::None => Option::None,
    }
  }

  /// Returns the payload, or panics when the value is `Option::None`.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func unwrap(self: Option<T>) -> T {
    match self {
      Option::Some(value) => value,
      Option::None => panic("called `Option::unwrap()` on a `None` value"),
    }
  }

  /// Returns the payload, or panics with `message` when absent.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func expect(self: Option<T>, message: *str) -> T {
    match self {
      Option::Some(value) => value,
      Option::None => panic(message),
    }
  }

  /// Returns the payload, or `default` when absent.
  public func unwrap_or(self: Option<T>, default: T) -> T {
    match self {
      Option::Some(value) => value,
      Option::None => default,
    }
  }

  /// Returns the payload, or computes the fallback when absent.
  public func unwrap_or_else<F: FnOnce() -> T>(self: Option<T>, f: F) -> T {
    match self {
      Option::Some(value) => value,
      Option::None => f(),
    }
  }

  /// Returns a reference to the payload, inserting `value` when absent.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func get_or_insert(self: *mut Option<T>, value: T) -> *mut T {
    match self {
      Option::Some(existing) => existing,
      Option::None => {
        *self = Option::Some(value);
        match self {
          Option::Some(existing) => existing,
          Option::None => panic("get_or_insert failed to initialize `Option`"),
        }
      }
    }
  }

  /// Returns a reference to the payload, computing and inserting it when absent.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func get_or_insert_with<F: FnOnce() -> T>(
    self: *mut Option<T>,
    f: F,
  ) -> *mut T {
    match self {
      Option::Some(existing) => existing,
      Option::None => {
        *self = Option::Some(f());
        match self {
          Option::Some(existing) => existing,
          Option::None => panic("get_or_insert_with failed to initialize `Option`"),
        }
      }
    }
  }

  /// Inserts `value` and returns a reference to the stored payload.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func insert(self: *mut Option<T>, value: T) -> *mut T {
    *self = Option::Some(value);
    match self {
      Option::Some(existing) => existing,
      Option::None => panic("insert failed to initialize `Option`"),
    }
  }
}

impl<T: Copy> Option<*T> {
  /// Copies the referenced payload out of a shared view.
  public func copied(self: Option<*T>) -> Option<T> {
    match self {
      Option::Some(value) => Option::Some(*value),
      Option::None => Option::None,
    }
  }
}

impl<T: Copy> Option<*mut T> {
  /// Copies the referenced payload out of an exclusive view.
  public func copied(self: Option<*mut T>) -> Option<T> {
    match self {
      Option::Some(value) => Option::Some(*value),
      Option::None => Option::None,
    }
  }
}
