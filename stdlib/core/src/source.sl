module source;

// Source positions reported by compiler-backed queries.

/// A source position captured at the call site.
public struct Location {
  /// The displayed path of the source file.
  public file: *str,
  /// The one-based line number.
  public line: u32,
  /// The one-based column number.
  public column: u32,
}

/// Returns the source position of the invocation.
///
/// The compiler lowers a direct call to this function to the invocation's
/// file, line, and column, including when a macro expands the call.
public func location() -> Location {
  let parts = __location();
  Location {
    file: parts.0,
    line: parts.1,
    column: parts.2,
  }
}

/// Returns the package and module path of the invocation, joined with `::`.
///
/// A package-root item reports the package name alone, as in `my_app`; an item
/// in module `db` reports `my_app::db`.
public func module_path() -> *str {
  __module_path()
}
