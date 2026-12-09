module log;

use core::option::Option;
use core::result::Result;

/// The maximum number of target directives one filter holds.
///
/// The bound keeps a filter a value with a fixed size: parsing never
/// allocates, so it cannot grow without a limit.
public const MAX_FILTER_DIRECTIVES: usize = 16;

/// Why a filter text could not be read.
public enum FilterErrorKind {
  /// A directive wrote `=level` without a target prefix.
  EmptyPrefix,
  /// A directive wrote `prefix=` without a level.
  EmptyLevel,
  /// The text after `=` names no level.
  UnknownLevel,
  /// The same target prefix appears twice.
  DuplicatePrefix,
  /// More than one directive sets the default level.
  DuplicateLevel,
  /// The text holds more directives than `MAX_FILTER_DIRECTIVES`.
  TooManyDirectives,
}

impl Copy for FilterErrorKind {}

/// A filter parse failure and the byte offset of the offending entry.
public struct FilterError {
  /// What is wrong with the entry.
  public kind: FilterErrorKind,
  /// The byte offset of the entry in the parsed text.
  public offset: usize,
}

impl Copy for FilterError {}

/// One target prefix and the level it enables.
struct Directive {
  prefix: *str,
  level: LevelFilter,
}

impl Copy for Directive {}

/// Which records a logger accepts.
///
/// A filter is a default level plus a bounded list of target directives. The
/// most specific matching directive wins, so `db=trace` overrides `info` for
/// everything under `db`, and `db::pool=off` overrides `db` for the pool.
///
/// Matching is a prefix on a segment boundary: the prefix must name whole
/// segments, so `app` matches `app` and `app::db` but not `apple`. Module
/// targets separate segments with `::` and file targets with `/`.
public struct Filter {
  default_level: LevelFilter,
  // The length is written out because an array length must be an integer
  // literal; `MAX_FILTER_DIRECTIVES` is the same bound as a named constant.
  directives: [Directive; 16],
  count: usize,
}

impl Copy for Filter {}

impl Filter {
  /// Creates a filter with no directives.
  public func new(default_level: LevelFilter) -> Filter {
    Filter {
      default_level: default_level,
      directives: [Directive { prefix: "", level: LevelFilter::Off }; 16],
      count: 0,
    }
  }

  /// Returns the level that applies when no directive matches.
  public func default_level(self: *Filter) -> LevelFilter {
    (*self).default_level
  }

  /// Returns how many directives the filter holds.
  public func directive_count(self: *Filter) -> usize {
    (*self).count
  }

  /// Returns the level a target is enabled at.
  ///
  /// The longest matching prefix wins; without a match the default level
  /// applies. An `Off` directive therefore silences exactly its own subtree.
  public func level_for(self: *Filter, target: *str) -> LevelFilter {
    let mut best = (*self).default_level;
    let mut best_length: usize = 0;
    let mut index: usize = 0;
    while index < (*self).count {
      let directive = (*self).directives[index];
      if covers(directive.prefix, target) && directive.prefix.len() >= best_length {
        best = directive.level;
        best_length = directive.prefix.len();
      }
      index += 1;
    }
    best
  }

  /// Reports whether the filter accepts `level` for `target`.
  public func enabled(self: *Filter, level: Level, target: *str) -> bool {
    let level_filter = self.level_for(target);
    level_filter.allows(level)
  }

  /// Reads directives from text, as in `info,app=debug,app::db=trace`.
  ///
  /// Entries are separated by commas; empty entries are ignored so a trailing
  /// comma or a joined environment string is accepted. A bare level sets the
  /// default, which is `Off` when no bare level is present: a filter that names
  /// only directives enables only what they name.
  ///
  /// Every failure carries the byte offset of the offending entry.
  public func parse(text: *str) -> Result<Filter, FilterError> {
    let bytes = text.as_bytes();
    let length = bytes.len();
    let mut filter = Filter::new(LevelFilter::Off);
    let mut has_default = false;
    let mut start: usize = 0;
    while start <= length {
      let mut end = start;
      while end < length && bytes[end] != ','.to_u32() as u8 {
        end += 1;
      }
      let entry = text.slice(start, end);
      let trimmed = entry.trim();
      if !trimmed.is_empty() {
        // The trimmed entry starts after the indentation, so an offset inside
        // the trimmed text maps back to the parsed text by this lead.
        let offset = start + (entry.len() - entry.trim_start().len());
        match trimmed.split_once("=") {
          Option::Some(parts) => {
            let prefix = parts.0.trim();
            let level_text = parts.1.trim();
            if prefix.is_empty() {
              return Result::Err(FilterError {
                kind: FilterErrorKind::EmptyPrefix,
                offset: offset,
              });
            }
            if level_text.is_empty() {
              return Result::Err(FilterError {
                kind: FilterErrorKind::EmptyLevel,
                offset: offset + parts.0.len() + 1,
              });
            }
            let level = match LevelFilter::parse(level_text) {
              Option::Some(value) => value,
              Option::None => {
                return Result::Err(FilterError {
                  kind: FilterErrorKind::UnknownLevel,
                  offset: offset + parts.0.len() + 1,
                });
              }
            };
            if filter.has_prefix(prefix) {
              return Result::Err(FilterError {
                kind: FilterErrorKind::DuplicatePrefix,
                offset: offset,
              });
            }
            if filter.directive_count() >= MAX_FILTER_DIRECTIVES {
              return Result::Err(FilterError {
                kind: FilterErrorKind::TooManyDirectives,
                offset: offset,
              });
            }
            filter.push(prefix, level);
          }
          Option::None => {
            let level = match LevelFilter::parse(trimmed) {
              Option::Some(value) => value,
              Option::None => {
                return Result::Err(FilterError {
                  kind: FilterErrorKind::UnknownLevel,
                  offset: offset,
                });
              }
            };
            if has_default {
              return Result::Err(FilterError {
                kind: FilterErrorKind::DuplicateLevel,
                offset: offset,
              });
            }
            filter.default_level = level;
            has_default = true;
          }
        }
      }
      start = end + 1;
    }
    Result::Ok(filter)
  }

  /// Reports whether a directive already names `prefix`.
  func has_prefix(self: *Filter, prefix: *str) -> bool {
    let mut index: usize = 0;
    while index < (*self).count {
      if (*self).directives[index].prefix == prefix {
        return true;
      }
      index += 1;
    }
    false
  }

  /// Appends one directive.
  ///
  /// The caller checked `MAX_FILTER_DIRECTIVES` first.
  func push(self: *mut Filter, prefix: *str, level: LevelFilter) {
    let index = (*self).count;
    (*self).directives[index] = Directive { prefix: prefix, level: level };
    (*self).count = index + 1;
  }
}

/// Reports whether `target` names `prefix` or lives under it.
func covers(prefix: *str, target: *str) -> bool {
  if !target.starts_with(prefix) {
    return false;
  }
  if target.len() == prefix.len() {
    return true;
  }
  let rest = target.slice(prefix.len(), target.len());
  rest.starts_with("::") || rest.starts_with("/")
}
