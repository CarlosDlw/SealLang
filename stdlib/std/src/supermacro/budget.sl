//! What the expansion chain has left.
//!
//! A macro can see how much of its allowance remains and stop early instead of
//! running until the compiler refuses the call. Reading the allowance is not a
//! way to raise it: the numbers only decrease as the chain runs.

module supermacro::budget;

use supermacro::raw::budget_remaining_heap;
use supermacro::raw::budget_remaining_host_calls;
use supermacro::raw::budget_remaining_steps;

/// Returns the steps the chain has left.
@macro_helper
public func remaining_steps() -> u128 {
  budget_remaining_steps()
}

/// Returns the heap bytes the chain has left.
@macro_helper
public func remaining_heap() -> u128 {
  budget_remaining_heap()
}

/// Returns the host calls the chain has left.
@macro_helper
public func remaining_host_calls() -> u128 {
  budget_remaining_host_calls()
}
