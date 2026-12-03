//! The constant evaluator's arena.
//!
//! Typed allocations are created once and live until the program is finished, so
//! this is the trivial implementation of the shared contract: `allocate` charges
//! the budget and returns the table slot, `release` is refused because nothing in
//! constant evaluation can free a typed allocation, and `restore` re-registers an
//! allocation a previous pass already charged.

use seal_interp::{Arena, ArenaError};

/// Byte accounting for the evaluator's typed allocation table.
#[derive(Debug)]
pub(crate) struct ConstArena {
    sizes: Vec<u64>,
    live: u64,
    peak: u64,
    capacity: usize,
    limit: u64,
}

impl ConstArena {
    /// Creates an arena that allows `capacity` allocations and `limit` bytes.
    pub(crate) fn new(capacity: usize, limit: u64) -> Self {
        Self {
            sizes: Vec::new(),
            live: 0,
            peak: 0,
            capacity,
            limit,
        }
    }

    /// Registers an allocation a previous pass already charged.
    ///
    /// A resumed evaluation inherits the table but not the budget: the bytes were
    /// charged when they were first allocated, and charging them twice would
    /// reject a program the first pass accepted.
    pub(crate) fn restore(&mut self, size: u64) {
        self.sizes.push(size);
    }
}

impl Arena for ConstArena {
    type Handle = u32;

    fn allocate(&mut self, size: u64, _align: u64) -> Result<u32, ArenaError> {
        if size > self.limit {
            return Err(ArenaError::TooLarge);
        }
        if self.sizes.len() >= self.capacity || self.live.saturating_add(size) > self.limit {
            return Err(ArenaError::Exhausted);
        }
        self.live = self.live.saturating_add(size);
        self.peak = self.peak.max(self.live);
        let index = u32::try_from(self.sizes.len()).map_err(|_| ArenaError::Exhausted)?;
        self.sizes.push(size);
        Ok(index)
    }

    fn release(&mut self, _handle: u32) -> Result<(), ArenaError> {
        Err(ArenaError::NotReleasable)
    }

    fn size_of(&self, handle: u32) -> Result<u64, ArenaError> {
        self.sizes
            .get(handle as usize)
            .copied()
            .ok_or(ArenaError::InvalidHandle)
    }

    fn live_bytes(&self) -> u64 {
        self.live
    }

    fn peak_bytes(&self) -> u64 {
        self.peak
    }
}
