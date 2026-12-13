//! A counting global allocator for tests and benchmarks.
//!
//! A run that reuses its arenas stops asking the allocator for memory, and the
//! only way to see that from outside a run is to count what it asks for.
//! Depending on this crate installs the counter as the program's global
//! allocator: every allocation still goes to the system allocator, nothing about
//! the allocation itself changes, and the count is per thread, so tests that run
//! in parallel stay independent.
//!
//! ```
//! let before = seal_alloc_count::count();
//! let counted = seal_alloc_count::count_with(|| {
//!     let _boxed = Box::new(7_u64);
//! });
//! assert_eq!(counted, 1, "one box is one allocation");
//! assert!(seal_alloc_count::count() > before);
//! ```

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    /// The allocations the current thread made.
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

/// Counts what the current thread asks the allocator for.
struct Counting;

impl Counting {
    /// Adds one to the current thread's count.
    fn record() {
        // A thread whose thread-local storage is already gone is leaving; a
        // count nobody reads is worth less than a panic inside the allocator.
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::record();
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        Self::record();
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        Self::record();
        unsafe { System.alloc_zeroed(layout) }
    }
}

#[global_allocator]
static COUNTER: Counting = Counting;

/// Returns how many allocations the current thread made.
pub fn count() -> usize {
    ALLOCATIONS.with(Cell::get)
}

/// Runs `work` and returns how many allocations it made on this thread.
pub fn count_with(work: impl FnOnce()) -> usize {
    let before = count();
    work();
    count() - before
}
