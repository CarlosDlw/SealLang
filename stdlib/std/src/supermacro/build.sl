//! The configuration this build was planned with.
//!
//! These facts are fixed by the invocation, not by the machine that runs the
//! build: the configuration selects which files the front end reads, so a macro
//! that branches on a flag here produces the expansion that build needs. They
//! travel under the target grant, because a macro that may read where it is
//! building may also read what it is building.
//!
//! The answers never change inside one invocation: a macro compares them to
//! decide which tokens to emit, and two calls in one build see the same flags.

module supermacro::build;

use supermacro::raw::build_bench;
use supermacro::raw::build_debug_assertions;
use supermacro::raw::build_test;

/// Returns whether debug assertions are active.
///
/// A build enables them through `debug-assertions` in its profile or through
/// `--cfg debug_assertions`. A macro that emits an assertion only when they are
/// on asks this and quotes the assertion tokens or nothing.
@macro_helper
public func debug_assertions() -> bool {
  build_debug_assertions()
}

/// Returns whether this instance is a test build.
///
/// A test instance also has `debug-assertions` on, because a test that cannot
/// report a failed expectation is not a test.
@macro_helper
public func test() -> bool {
  build_test()
}

/// Returns whether this instance is a benchmark build.
@macro_helper
public func bench() -> bool {
  build_bench()
}
