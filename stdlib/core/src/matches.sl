module matches;

/// Reports whether a value matches a pattern, optionally guarded.
///
/// The expression is evaluated once, even when the pattern does not match. The
/// expansion is an ordinary `match` whose arms produce `true` and `false`, so a
/// guard runs only for the value that selects the first arm and the pattern binds
/// nothing in the caller's scope.
public macro matches -> expr {
  ($value:expr, $pattern:pat if $guard:expr $(,)?) => {
    match $value {
      $pattern if $guard => true,
      _ => false,
    }
  };
  ($value:expr, $pattern:pat $(,)?) => {
    match $value {
      $pattern => true,
      _ => false,
    }
  }
}
