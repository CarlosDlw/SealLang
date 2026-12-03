//! The arena contract: bounded byte regions with generational handles.
//!
//! Constant evaluation never frees an allocation and the VM frees constantly,
//! so the two are different implementations of one contract. The contract exists
//! so that both charge the same way: a request over the per-region budget is
//! `TooLarge`, a request over the arena's total budget is `Exhausted`, and a
//! handle that names a released region is `StaleHandle` rather than whatever
//! occupies that slot now.
//!
//! A handle carries a generation because a slot is reused after a release. The
//! index alone would make a dangling handle indistinguishable from a live one,
//! which is exactly the bug an arena exists to prevent.

use std::fmt;

/// A generational handle to one region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Handle {
    index: u32,
    generation: u32,
}

impl Handle {
    /// Creates a handle from a slot index and a generation.
    pub const fn new(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    /// Returns the slot index.
    pub const fn index(self) -> u32 {
        self.index
    }

    /// Returns the generation of the slot when the handle was made.
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

/// Why an arena operation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArenaError {
    /// One request is larger than the arena's whole budget.
    TooLarge,
    /// The total budget or the handle capacity is exhausted.
    Exhausted,
    /// The handle names a slot that was never allocated.
    InvalidHandle,
    /// The handle names a region that has been released.
    StaleHandle,
    /// The arena does not release memory.
    NotReleasable,
    /// A read or write crossed the region boundary.
    OutOfBounds,
    /// A byte request is not aligned to the region's alignment.
    Misaligned,
}

impl fmt::Display for ArenaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::TooLarge => "region is larger than the arena budget",
            Self::Exhausted => "arena budget or handle capacity is exhausted",
            Self::InvalidHandle => "handle names no region",
            Self::StaleHandle => "handle names a released region",
            Self::NotReleasable => "this arena does not release regions",
            Self::OutOfBounds => "access crosses the region boundary",
            Self::Misaligned => "access is not aligned for its region",
        };
        formatter.write_str(text)
    }
}

impl std::error::Error for ArenaError {}

/// A bounded allocation arena.
pub trait Arena {
    /// The handle type this arena hands out.
    type Handle: Copy + Eq + fmt::Debug;

    /// Reserves a region of `size` bytes with alignment `align`.
    ///
    /// A zero-byte request still returns a distinct, valid handle: a zero-sized
    /// value has an address even though it occupies no space.
    fn allocate(&mut self, size: u64, align: u64) -> Result<Self::Handle, ArenaError>;

    /// Releases a region.
    fn release(&mut self, handle: Self::Handle) -> Result<(), ArenaError>;

    /// Returns the size of a live region.
    fn size_of(&self, handle: Self::Handle) -> Result<u64, ArenaError>;

    /// Returns the number of bytes currently live.
    fn live_bytes(&self) -> u64;

    /// Returns the largest number of bytes ever live at once.
    fn peak_bytes(&self) -> u64;
}

/// One byte region.
#[derive(Clone, Debug)]
struct Region {
    generation: u32,
    align: u64,
    bytes: Vec<u8>,
    live: bool,
}

/// A byte arena of bounded regions with reusable slots.
///
/// This is the VM heap's storage and the model the constant evaluator's
/// accounting follows. Regions are independent buffers, so no write can reach
/// another region's bytes: there is no shared base pointer to offset from.
#[derive(Clone, Debug)]
pub struct RegionArena {
    regions: Vec<Region>,
    free: Vec<u32>,
    capacity: usize,
    limit: u64,
    live: u64,
    peak: u64,
}

impl RegionArena {
    /// Creates an arena with `capacity` slots and a budget of `limit` live bytes.
    pub fn new(capacity: usize, limit: u64) -> Self {
        Self {
            regions: Vec::new(),
            free: Vec::new(),
            capacity,
            limit,
            live: 0,
            peak: 0,
        }
    }

    /// Returns the number of slots, live or reusable.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the arena's byte budget.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Returns how many regions are live.
    pub fn len(&self) -> usize {
        self.regions.iter().filter(|region| region.live).count()
    }

    /// Reports whether no region is live.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the alignment a region was allocated with.
    pub fn align_of(&self, handle: Handle) -> Result<u64, ArenaError> {
        Ok(self.region(handle)?.align)
    }

    /// Reads `length` bytes at `offset` inside a live region.
    ///
    /// The region's alignment constrains where an aligned value may start, not
    /// where a read may begin: a `u8` field inside an eight-byte-aligned region
    /// lives at offset one. Callers that read an aligned value use
    /// [`read_aligned`](Self::read_aligned), which checks the access's alignment.
    pub fn read(&self, handle: Handle, offset: u64, length: u64) -> Result<&[u8], ArenaError> {
        let region = self.region(handle)?;
        let start = Self::checked_start(region, offset)?;
        let end = offset.checked_add(length).ok_or(ArenaError::OutOfBounds)?;
        let end = usize::try_from(end).map_err(|_| ArenaError::OutOfBounds)?;
        region.bytes.get(start..end).ok_or(ArenaError::OutOfBounds)
    }

    /// Reads `length` bytes at `offset`, which must be aligned to `align`.
    pub fn read_aligned(
        &self,
        handle: Handle,
        offset: u64,
        length: u64,
        align: u64,
    ) -> Result<&[u8], ArenaError> {
        Self::check_access_alignment(offset, align)?;
        self.read(handle, offset, length)
    }

    /// Writes `bytes` at `offset` inside a live region.
    ///
    /// Bounds are checked; alignment is the caller's choice, expressed by
    /// [`write_aligned`](Self::write_aligned).
    pub fn write(&mut self, handle: Handle, offset: u64, bytes: &[u8]) -> Result<(), ArenaError> {
        let region = self.region_mut(handle)?;
        let start = Self::checked_start(region, offset)?;
        let end = offset
            .checked_add(bytes.len() as u64)
            .ok_or(ArenaError::OutOfBounds)?;
        let end = usize::try_from(end).map_err(|_| ArenaError::OutOfBounds)?;
        let target = region
            .bytes
            .get_mut(start..end)
            .ok_or(ArenaError::OutOfBounds)?;
        target.copy_from_slice(bytes);
        Ok(())
    }

    /// Writes `bytes` at `offset`, which must be aligned to `align`.
    pub fn write_aligned(
        &mut self,
        handle: Handle,
        offset: u64,
        bytes: &[u8],
        align: u64,
    ) -> Result<(), ArenaError> {
        Self::check_access_alignment(offset, align)?;
        self.write(handle, offset, bytes)
    }

    fn check_access_alignment(offset: u64, align: u64) -> Result<(), ArenaError> {
        if !align.is_power_of_two() {
            return Err(ArenaError::Misaligned);
        }
        if offset % align != 0 {
            return Err(ArenaError::Misaligned);
        }
        Ok(())
    }

    fn checked_start(region: &Region, offset: u64) -> Result<usize, ArenaError> {
        if offset > region.bytes.len() as u64 {
            return Err(ArenaError::OutOfBounds);
        }
        usize::try_from(offset).map_err(|_| ArenaError::OutOfBounds)
    }

    fn region(&self, handle: Handle) -> Result<&Region, ArenaError> {
        let region = self
            .regions
            .get(handle.index() as usize)
            .ok_or(ArenaError::InvalidHandle)?;
        if region.generation != handle.generation() {
            return Err(ArenaError::StaleHandle);
        }
        if !region.live {
            return Err(ArenaError::StaleHandle);
        }
        Ok(region)
    }

    fn region_mut(&mut self, handle: Handle) -> Result<&mut Region, ArenaError> {
        let region = self
            .regions
            .get_mut(handle.index() as usize)
            .ok_or(ArenaError::InvalidHandle)?;
        if region.generation != handle.generation() {
            return Err(ArenaError::StaleHandle);
        }
        if !region.live {
            return Err(ArenaError::StaleHandle);
        }
        Ok(region)
    }
}

impl Arena for RegionArena {
    type Handle = Handle;

    fn allocate(&mut self, size: u64, align: u64) -> Result<Handle, ArenaError> {
        if !align.is_power_of_two() {
            return Err(ArenaError::Misaligned);
        }
        if size > self.limit {
            return Err(ArenaError::TooLarge);
        }
        let total = self.live.saturating_add(size);
        if total > self.limit {
            return Err(ArenaError::Exhausted);
        }
        if self.free.is_empty() && self.regions.len() >= self.capacity {
            return Err(ArenaError::Exhausted);
        }
        self.live = total;
        self.peak = self.peak.max(total);
        let region = Region {
            generation: 0,
            align,
            bytes: vec![0; usize::try_from(size).map_err(|_| ArenaError::TooLarge)?],
            live: true,
        };
        if let Some(index) = self.free.pop() {
            let slot = &mut self.regions[index as usize];
            slot.generation = slot.generation.wrapping_add(1);
            let generation = slot.generation;
            *slot = Region {
                generation,
                ..region
            };
            Ok(Handle::new(index, generation))
        } else {
            let index = u32::try_from(self.regions.len()).map_err(|_| ArenaError::Exhausted)?;
            self.regions.push(region);
            Ok(Handle::new(index, 0))
        }
    }

    fn release(&mut self, handle: Handle) -> Result<(), ArenaError> {
        let region = self
            .regions
            .get_mut(handle.index() as usize)
            .ok_or(ArenaError::InvalidHandle)?;
        if region.generation != handle.generation() || !region.live {
            return Err(ArenaError::StaleHandle);
        }
        region.live = false;
        self.live = self.live.saturating_sub(region.bytes.len() as u64);
        self.free.push(handle.index());
        Ok(())
    }

    fn size_of(&self, handle: Handle) -> Result<u64, ArenaError> {
        Ok(self.region(handle)?.bytes.len() as u64)
    }

    fn live_bytes(&self) -> u64 {
        self.live
    }

    fn peak_bytes(&self) -> u64 {
        self.peak
    }
}
