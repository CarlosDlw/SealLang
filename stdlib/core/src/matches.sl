module matches;

/// Reports whether a value matches a pattern, optionally guarded.
///
/// The expression is evaluated once, even when the pattern does not match, and
/// the pattern binds nothing in the caller's scope.
///
/// An unguarded pattern expands to an `if let`, which answers for every pattern:
/// a refutable one takes the false branch, and a pattern that always matches
/// takes the true branch. A `match` would need a wildcard arm for the refutable
/// case, and that arm is unreachable — as the compiler's own diagnostic says —
/// for a pattern that always matches. A guarded pattern keeps the `match`,
/// because the guard is what makes the wildcard arm reachable.
public macro matches -> expr {
  ($value:expr, $pattern:pat if $guard:expr $(,)?) => {
    match $value {
      $pattern if $guard => true,
      _ => false,
    }
  };
  ($value:expr, $pattern:pat $(,)?) => {
    if let $pattern = $value { true } else { false }
  }
}
