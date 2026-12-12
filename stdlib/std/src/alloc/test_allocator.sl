module alloc;

use core::clone::Clone;
use core::result::Result;

/// A deterministic allocation backend for tests.
///
/// `TestAllocator` forwards successful allocations to the runtime system heap,
/// but can fail after a configured number of successful allocations. The
/// failure is decided before the heap is touched, so tests can exercise error
/// paths without depending on host memory pressure.
///
/// This is a testing aid, not a production allocator policy. The counters are
/// available through `attempts`, `allocations`, `deallocations`, `failures`,
/// and `live_blocks`. A test must still release every successful block with the
/// exact layout that created it.
public struct TestAllocator {
  attempts: usize,
  allocations: usize,
  deallocations: usize,
  failures: usize,
  live_blocks: usize,
  failure_enabled: bool,
  fail_after: usize,
}

impl TestAllocator {
  /// Creates a backend that never injects an allocation failure.
  public func new() -> TestAllocator {
    TestAllocator {
      attempts: 0,
      allocations: 0,
      deallocations: 0,
      failures: 0,
      live_blocks: 0,
      failure_enabled: false,
      fail_after: 0,
    }
  }

  /// Creates a backend that fails after `successes` successful allocations.
  ///
  /// `failing_after(0)` fails the first allocation; `failing_after(2)` allows
  /// two successful allocations and fails the third. Once the threshold is
  /// reached, every later allocation also fails.
  public func failing_after(successes: usize) -> TestAllocator {
    TestAllocator {
      attempts: 0,
      allocations: 0,
      deallocations: 0,
      failures: 0,
      live_blocks: 0,
      failure_enabled: true,
      fail_after: successes,
    }
  }

  /// Returns the number of `allocate` calls, successful or not.
  public func attempts(self: *TestAllocator) -> usize {
    (*self).attempts
  }

  /// Returns the number of successful allocations.
  public func allocations(self: *TestAllocator) -> usize {
    (*self).allocations
  }

  /// Returns the number of successful deallocations.
  public func deallocations(self: *TestAllocator) -> usize {
    (*self).deallocations
  }

  /// Returns the number of injected or runtime allocation failures.
  public func failures(self: *TestAllocator) -> usize {
    (*self).failures
  }

  /// Returns the number of successful allocations not yet deallocated.
  public func live_blocks(self: *TestAllocator) -> usize {
    (*self).live_blocks
  }
}

/// Copies the counters and the policy.
///
/// The copy reports its own attempts from zero, so a test that inspects one
/// backend never reads another's counts.
impl Clone for TestAllocator {
  func clone(self: *TestAllocator) -> TestAllocator {
    TestAllocator {
      attempts: (*self).attempts,
      allocations: (*self).allocations,
      deallocations: (*self).deallocations,
      failures: (*self).failures,
      live_blocks: (*self).live_blocks,
      failure_enabled: (*self).failure_enabled,
      fail_after: (*self).fail_after,
    }
  }
}

impl Allocator for TestAllocator {
  unsafe func allocate(
    self: *mut TestAllocator,
    layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    (*self).attempts += 1;

    if (*self).failure_enabled && (*self).allocations >= (*self).fail_after {
      (*self).failures += 1;
      return Result::Err(AllocError {});
    }

    match unsafe { alloc(layout) } {
      Result::Ok(pointer) => {
        (*self).allocations += 1;
        (*self).live_blocks += 1;
        Result::Ok(pointer)
      }
      Result::Err(error) => {
        (*self).failures += 1;
        Result::Err(error)
      }
    }
  }

  unsafe func deallocate(
    self: *mut TestAllocator,
    pointer: *raw mut u8,
    layout: Layout,
  ) {
    unsafe { dealloc(pointer, layout); }
    (*self).deallocations += 1;
    (*self).live_blocks -= 1;
  }
}
