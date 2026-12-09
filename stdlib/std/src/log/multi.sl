module log;

/// Fans a record out to two backends.
///
/// The pair is by type parameter rather than a slice of trait objects, so each
/// backend is still called without a vtable and `Multi` nests to reach any
/// number of backends. A record reaches every backend whose own filter accepts
/// it; one backend's failure never stops the other.
public struct Multi<L: Logger, R: Logger> {
  left: L,
  right: R,
}

impl<L: Logger, R: Logger> Multi<L, R> {
  /// Pairs two backends.
  public func new(left: L, right: R) -> Multi<L, R> {
    Multi { left: left, right: right }
  }

  /// Returns both backends, consuming the pair.
  ///
  /// A caller uses this to inspect the sinks after a run.
  public func into_parts(self: Multi<L, R>) -> (L, R) {
    (self.left, self.right)
  }
}

impl<L: Logger, R: Logger> Logger for Multi<L, R> {
  func enabled(self: *Multi<L, R>, level: Level, target: *str) -> bool {
    (*self).left.enabled(level, target) || (*self).right.enabled(level, target)
  }

  func wants_time(self: *Multi<L, R>) -> bool {
    (*self).left.wants_time() || (*self).right.wants_time()
  }

  func log(self: *mut Multi<L, R>, record: *Record) {
    let left = &mut (*self).left;
    left.log(record);
    let right = &mut (*self).right;
    right.log(record);
  }
}

/// Narrows a backend with its own filter.
///
/// The filter is checked before the wrapped backend sees the record, so a
/// debug-heavy subtree can be silenced without the backend paying for it. The
/// wrapped backend's own `enabled` still applies: both must accept.
public struct Filtered<L: Logger> {
  logger: L,
  filter: Filter,
}

impl<L: Logger> Filtered<L> {
  /// Wraps `logger` with `filter`.
  public func new(logger: L, filter: Filter) -> Filtered<L> {
    Filtered { logger: logger, filter: filter }
  }

  /// Returns the active filter.
  public func filter(self: *Filtered<L>) -> *Filter {
    &(*self).filter
  }

  /// Returns the wrapped backend, consuming the wrapper.
  public func into_logger(self: Filtered<L>) -> L {
    self.logger
  }
}

impl<L: Logger> Logger for Filtered<L> {
  func enabled(self: *Filtered<L>, level: Level, target: *str) -> bool {
    (*self).filter.enabled(level, target) && (*self).logger.enabled(level, target)
  }

  func wants_time(self: *Filtered<L>) -> bool {
    (*self).logger.wants_time()
  }

  func log(self: *mut Filtered<L>, record: *Record) {
    // `emit` already asked, but a direct caller can hand a record to `log`;
    // the filter is the wrapper's contract, so it holds here too.
    if !(*self).filter.enabled((*record).level, (*record).target) {
      return;
    }
    let logger = &mut (*self).logger;
    logger.log(record);
  }
}
