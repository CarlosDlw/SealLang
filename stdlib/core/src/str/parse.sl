//! Turns text into a value through the `FromStr` contract.

module str;

use from_str::FromStr;
use from_str::ParseError;
use result::Result;

impl str {
  /// Parses the text as `T`, or reports why it is not a value of `T`.
  ///
  /// The turbofish selects the type, and that type's `FromStr` implementation
  /// answers for it:
  ///
  /// ```seal
  /// let count = "42".parse::<i32>()?;
  /// let ratio = "0.5".parse::<f64>()?;
  /// ```
  ///
  /// The text is not trimmed. A caller that accepts surrounding whitespace
  /// writes `text.trim().parse::<T>()`. The error names the byte offset where
  /// the parse stopped, so a diagnostic can point at the offending character.
  public func parse<T: FromStr>(self: *str) -> Result<T, ParseError> {
    T::from_str(self)
  }
}
