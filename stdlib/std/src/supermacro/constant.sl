//! The value of a constant a macro asks the compiler about.
//!
//! A [`Const`] is a value, not an initializer tree. The current expansion phase
//! can answer a literal initializer because value bodies are lowered before
//! function bodies; an initializer that needs constant evaluation is a phase
//! error, never a guessed value.
//!
//! The accessors carry `@macro_helper`, because they dispatch into the kernel
//! and need an invocation to dispatch into.

module supermacro::constant;

use core::option::Option;
use supermacro::raw::query_const_bool;
use supermacro::raw::query_const_char;
use supermacro::raw::query_const_float_bits;
use supermacro::raw::query_const_int;
use supermacro::raw::query_const_kind;
use supermacro::raw::query_const_text;
use supermacro::raw::query_const_uint;

/// One constant value.
///
/// The handle is the query answer, not a public identity: a macro reaches the
/// value only through the accessors here.
public struct Const {
  handle: usize,
}

// A constant is a handle, so copying one copies the number.
impl Copy for Const {}

impl Const {
  /// Wraps the answer a kernel operation returned.
  ///
  /// The handle must come from this invocation. A stale or forged handle is
  /// reported at the boundary rather than read.
  public func from_handle(handle: usize) -> Const {
    Const { handle: handle }
  }

  /// Returns the stable kind tag.
  ///
  /// `0` unit, `1` boolean, `2` character, `3` signed integer, `4` unsigned
  /// integer, `5` float, `6` string.
  @macro_helper
  public func kind(self: *Const) -> usize {
    query_const_kind((*self).handle)
  }

  /// Returns the boolean, or nothing when the value is another kind.
  @macro_helper
  public func as_bool(self: *Const) -> Option<bool> {
    if (*self).kind() == 1 {
      Option::Some(query_const_bool((*self).handle))
    } else {
      Option::None
    }
  }

  /// Returns the character, or nothing when the value is another kind.
  @macro_helper
  public func as_char(self: *Const) -> Option<char> {
    if (*self).kind() == 2 {
      Option::Some(query_const_char((*self).handle))
    } else {
      Option::None
    }
  }

  /// Returns the signed integer, or nothing when the value is another kind.
  ///
  /// An unsigned constant wider than `i128` is refused at the boundary rather
  /// than truncated.
  @macro_helper
  public func as_int(self: *Const) -> Option<i128> {
    let kind = (*self).kind();
    if kind == 3 || kind == 4 {
      Option::Some(query_const_int((*self).handle))
    } else {
      Option::None
    }
  }

  /// Returns the unsigned integer, or nothing when the value is another kind.
  ///
  /// A negative constant has no unsigned value and is `None`.
  @macro_helper
  public func as_uint(self: *Const) -> Option<u128> {
    let kind = (*self).kind();
    if kind == 4 {
      Option::Some(query_const_uint((*self).handle))
    } else if kind == 3 {
      let value = query_const_int((*self).handle);
      if value >= 0 {
        Option::Some(value as u128)
      } else {
        Option::None
      }
    } else {
      Option::None
    }
  }

  /// Returns the float's IEEE bit pattern, widened to `u128`, or nothing for
  /// another kind.
  @macro_helper
  public func as_float_bits(self: *Const) -> Option<u128> {
    if (*self).kind() == 5 {
      Option::Some(query_const_float_bits((*self).handle))
    } else {
      Option::None
    }
  }

  /// Returns the string, or nothing when the value is another kind.
  @macro_helper
  public func as_str(self: *Const) -> Option<*str> {
    if (*self).kind() == 6 {
      Option::Some(query_const_text((*self).handle))
    } else {
      Option::None
    }
  }
}
