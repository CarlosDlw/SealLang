//! The VM heap: bounded byte regions, generations, and pointer provenance.
//!
//! A macro can allocate: `Box`, `Vec`, and `String` reach this heap through the
//! runtime's four allocator symbols. The heap is an arena of independent
//! regions, so no write can reach another region's bytes, and every access is
//! checked against its region's bounds and its own alignment.
//!
//! A pointer is a region handle plus a byte offset, never a host address, so a
//! pointer that leaves the VM carries no address of this process. The generation
//! inside the handle distinguishes a released region from the region that reuses
//! its slot, which is what turns a use-after-free into a fault instead of a read
//! of another object's bytes.
//!
//! # Pointer provenance
//!
//! Bytes written by [`VmHeap::write_pointer`] remember which region they name.
//! Reading them back with [`VmHeap::read_pointer`] therefore yields the original
//! pointer, and copying the bytes with [`VmHeap::resize`] keeps the provenance of
//! the prefix. Bytes written as plain data carry no provenance, so reading them
//! as a pointer is [`HeapFault::NotAPointer`] rather than an invented address.

use std::collections::BTreeMap;
use std::fmt;

use seal_interp::{AllocId, Arena, ArenaError, Handle, RegionArena};

/// A pointer into the heap: a region and a byte offset inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HeapPointer {
    region: Handle,
    offset: u64,
}

impl HeapPointer {
    /// Creates a pointer from a region and an offset.
    pub const fn new(region: Handle, offset: u64) -> Self {
        Self { region, offset }
    }

    /// Returns the region the pointer names.
    pub const fn region(self) -> Handle {
        self.region
    }

    /// Returns the byte offset inside the region.
    pub const fn offset(self) -> u64 {
        self.offset
    }

    /// Returns a pointer `delta` bytes further into the same region.
    ///
    /// The offset saturates rather than wrapping: a pointer that leaves its
    /// region is out of bounds, and wrapping would turn that into a valid offset
    /// in the same region. Bounds are still checked on every access.
    pub fn offset_by(self, delta: i64) -> Self {
        let offset = if delta >= 0 {
            self.offset.saturating_add(delta as u64)
        } else {
            self.offset.saturating_sub(delta.unsigned_abs())
        };
        Self {
            region: self.region,
            offset,
        }
    }

    /// Encodes the pointer as the integer its bytes hold.
    ///
    /// The value is opaque: only [`VmHeap::read_pointer`] may interpret it, and
    /// it validates the provenance recorded when the bytes were written. Two runs
    /// of one program encode the same pointer to the same integer, because the
    /// region index and the offset are program-visible order.
    pub fn encode(self) -> u64 {
        ((self.region.index() as u64) << 32) | (self.offset & 0xffff_ffff)
    }
}

/// Why a heap operation failed.
///
/// The variants carry the language's distinction: exceeding the budget is
/// `E2322`, and any memory fault is `E2329`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeapFault {
    /// The request would exceed the chain's heap budget.
    Budget {
        /// The bytes the request asked for.
        requested: u64,
        /// The bytes live when the request arrived.
        live: u64,
        /// The chain's budget.
        limit: u64,
    },
    /// One request is larger than the whole budget, so it can never succeed.
    TooLarge {
        /// The bytes the request asked for.
        requested: u64,
        /// The chain's budget.
        limit: u64,
    },
    /// An access crossed the region boundary.
    OutOfBounds {
        /// The offset the access started at.
        offset: u64,
        /// The number of bytes the access wanted.
        length: u64,
        /// The region's size.
        size: u64,
    },
    /// The region was released before this access.
    UseAfterFree,
    /// The handle names no region this heap ever handed out.
    InvalidRegion,
    /// A release named an address that is not the start of its region.
    NotTheStart {
        /// The offset the release named.
        offset: u64,
    },
    /// A release named a different size than the allocation.
    LayoutMismatch {
        /// The size the region has.
        expected: u64,
        /// The size the caller passed.
        found: u64,
    },
    /// The access offset is not aligned for the access's own alignment.
    Misaligned {
        /// The offset the access started at.
        offset: u64,
        /// The alignment the access requires.
        align: u64,
    },
    /// The bytes do not hold a pointer this heap wrote.
    NotAPointer {
        /// The offset that was read as a pointer.
        offset: u64,
    },
    /// A run ended with regions still live.
    Leak {
        /// How many regions are still live.
        regions: usize,
        /// How many bytes they hold.
        bytes: u64,
    },
}

impl fmt::Display for HeapFault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Budget {
                requested,
                live,
                limit,
            } => write!(
                formatter,
                "allocating {requested} bytes with {live} live would exceed the {limit}-byte heap budget"
            ),
            Self::TooLarge { requested, limit } => write!(
                formatter,
                "allocating {requested} bytes exceeds the {limit}-byte heap budget"
            ),
            Self::OutOfBounds {
                offset,
                length,
                size,
            } => write!(
                formatter,
                "access of {length} bytes at offset {offset} is outside the {size}-byte region"
            ),
            Self::UseAfterFree => formatter.write_str("the region was already released"),
            Self::InvalidRegion => formatter.write_str("the pointer names no live region"),
            Self::NotTheStart { offset } => write!(
                formatter,
                "releasing offset {offset} instead of the start of the region"
            ),
            Self::LayoutMismatch { expected, found } => write!(
                formatter,
                "the allocation is {expected} bytes but the release named {found}"
            ),
            Self::Misaligned { offset, align } => {
                write!(formatter, "offset {offset} is not aligned to {align} bytes")
            }
            Self::NotAPointer { offset } => write!(
                formatter,
                "the bytes at offset {offset} were not written as a pointer"
            ),
            Self::Leak { regions, bytes } => write!(
                formatter,
                "{regions} regions ({bytes} bytes) were still live when the run ended"
            ),
        }
    }
}

impl std::error::Error for HeapFault {}

/// One pointer written into the heap's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Provenance {
    target: Pointee,
    size: u64,
}

/// What a pointer stored in heap bytes names.
///
/// Most pointers name a region with bounds and a generation. A pointer built
/// from an integer names only an address: it can be carried, compared, and
/// written back, and no access through it can succeed, because there is no
/// storage whose bounds would make the access valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointee {
    /// A heap region, at a byte offset inside it.
    Region(HeapPointer),
    /// An address with no storage behind it.
    Address {
        /// The cell that carries the address.
        cell: AllocId,
        /// The byte offset the pointer carried.
        offset: u64,
    },
}

/// What a run did with the heap, for the host's stats and the design's budget.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapStats {
    /// The bytes live when the run ended.
    pub live_bytes: u64,
    /// The largest number of bytes live at once.
    pub peak_bytes: u64,
    /// The regions live when the run ended.
    pub live_regions: usize,
}

/// The VM's heap: bounded regions with generations and pointer provenance.
#[derive(Clone, Debug)]
pub struct VmHeap {
    arena: RegionArena,
    pointer_width: u8,
    provenance: BTreeMap<(u32, u64), Provenance>,
}

impl VmHeap {
    /// Creates a heap with `capacity` regions and a `limit`-byte budget.
    pub fn new(capacity: usize, limit: u64, pointer_width: u8) -> Self {
        Self {
            arena: RegionArena::new(capacity, limit),
            pointer_width,
            provenance: BTreeMap::new(),
        }
    }

    /// Returns the byte budget.
    pub fn limit(&self) -> u64 {
        self.arena.limit()
    }

    /// Returns the number of region slots, live or reusable.
    pub fn capacity(&self) -> usize {
        self.arena.capacity()
    }

    /// Returns how many regions are live.
    pub fn live_regions(&self) -> usize {
        self.arena.len()
    }

    /// Returns the bytes currently live.
    pub fn live_bytes(&self) -> u64 {
        self.arena.live_bytes()
    }

    /// Returns the high-water mark of live bytes.
    pub fn peak_bytes(&self) -> u64 {
        self.arena.peak_bytes()
    }

    /// Reports whether no region is live.
    pub fn is_empty(&self) -> bool {
        self.arena.is_empty()
    }

    /// Returns the stats a run reports.
    pub fn stats(&self) -> HeapStats {
        HeapStats {
            live_bytes: self.live_bytes(),
            peak_bytes: self.peak_bytes(),
            live_regions: self.live_regions(),
        }
    }

    /// Returns the size of the region a pointer names.
    pub fn size_of(&self, pointer: HeapPointer) -> Result<u64, HeapFault> {
        self.arena
            .size_of(pointer.region)
            .map_err(|error| self.fault(error, pointer))
    }

    /// Allocates `size` bytes aligned to `align`.
    ///
    /// A zero-byte request still returns a distinct, live region, because a
    /// zero-sized value has an address even though it occupies no bytes.
    pub fn allocate(&mut self, size: u64, align: u64) -> Result<HeapPointer, HeapFault> {
        if !align.is_power_of_two() {
            return Err(HeapFault::Misaligned { offset: 0, align });
        }
        if size > self.limit() {
            return Err(HeapFault::TooLarge {
                requested: size,
                limit: self.limit(),
            });
        }
        let requested = size;
        match self.arena.allocate(size, align) {
            Ok(handle) => Ok(HeapPointer::new(handle, 0)),
            Err(ArenaError::Exhausted) => Err(HeapFault::Budget {
                requested,
                live: self.live_bytes(),
                limit: self.limit(),
            }),
            Err(error) => Err(self.fault(error, HeapPointer::new(Handle::new(0, 0), 0))),
        }
    }

    /// Allocates `size` bytes aligned to `align`, all zero.
    ///
    /// The arena creates every region as zeroed storage and replaces a reused
    /// slot's buffer, so zeroed bytes are a property of allocation rather than a
    /// separate pass that could be skipped for a reused slot.
    pub fn allocate_zeroed(&mut self, size: u64, align: u64) -> Result<HeapPointer, HeapFault> {
        self.allocate(size, align)
    }

    /// Releases the region `pointer` starts.
    ///
    /// The release must name the start of the region and the size it was
    /// allocated with, which is the contract the runtime's `dealloc` has.
    pub fn release(&mut self, pointer: HeapPointer, size: u64) -> Result<(), HeapFault> {
        if pointer.offset != 0 {
            return Err(HeapFault::NotTheStart {
                offset: pointer.offset,
            });
        }
        let actual = self.size_of(pointer)?;
        if actual != size {
            return Err(HeapFault::LayoutMismatch {
                expected: actual,
                found: size,
            });
        }
        self.forget_provenance(pointer.region);
        self.arena
            .release(pointer.region)
            .map_err(|error| self.fault(error, pointer))
    }

    /// Resizes the region `pointer` starts to `new_size` bytes.
    ///
    /// The prefix is preserved and the old region is released only after the new
    /// one exists, so a refused resize leaves the caller's pointer valid — the
    /// runtime's documented semantics for `realloc` on failure.
    pub fn resize(
        &mut self,
        pointer: HeapPointer,
        old_size: u64,
        new_size: u64,
        align: u64,
    ) -> Result<HeapPointer, HeapFault> {
        if pointer.offset != 0 {
            return Err(HeapFault::NotTheStart {
                offset: pointer.offset,
            });
        }
        let actual = self.size_of(pointer)?;
        if actual != old_size {
            return Err(HeapFault::LayoutMismatch {
                expected: actual,
                found: old_size,
            });
        }
        if new_size == old_size {
            return Ok(pointer);
        }
        let moved = self.allocate(new_size, align)?;
        let prefix = old_size.min(new_size);
        let span = self
            .arena
            .read(pointer.region, 0, prefix)
            .map_err(|error| self.fault(error, pointer))?
            .to_vec();
        self.arena
            .write(moved.region, 0, &span)
            .map_err(|error| self.fault(error, moved))?;
        self.move_provenance(pointer, moved, prefix);
        self.release(pointer, old_size)?;
        Ok(moved)
    }

    /// Reads `length` bytes at `pointer`.
    pub fn read(&self, pointer: HeapPointer, length: u64) -> Result<&[u8], HeapFault> {
        let size = self.size_of(pointer)?;
        let end = pointer
            .offset
            .checked_add(length)
            .ok_or(HeapFault::OutOfBounds {
                offset: pointer.offset,
                length,
                size,
            })?;
        if end > size {
            return Err(HeapFault::OutOfBounds {
                offset: pointer.offset,
                length,
                size,
            });
        }
        self.arena
            .read(pointer.region, pointer.offset, length)
            .map_err(|error| self.fault(error, pointer))
    }

    /// Reads `length` bytes at `pointer`, requiring `align`.
    pub fn read_aligned(
        &self,
        pointer: HeapPointer,
        length: u64,
        align: u64,
    ) -> Result<&[u8], HeapFault> {
        if pointer.offset % align != 0 {
            return Err(HeapFault::Misaligned {
                offset: pointer.offset,
                align,
            });
        }
        self.read(pointer, length)
    }

    /// Writes `bytes` at `pointer`.
    pub fn write(&mut self, pointer: HeapPointer, bytes: &[u8]) -> Result<(), HeapFault> {
        let size = self.size_of(pointer)?;
        let length = bytes.len() as u64;
        let end = pointer
            .offset
            .checked_add(length)
            .ok_or(HeapFault::OutOfBounds {
                offset: pointer.offset,
                length,
                size,
            })?;
        if end > size {
            return Err(HeapFault::OutOfBounds {
                offset: pointer.offset,
                length,
                size,
            });
        }
        self.release_provenance(pointer.region, pointer.offset, length);
        self.arena
            .write(pointer.region, pointer.offset, bytes)
            .map_err(|error| self.fault(error, pointer))
    }

    /// Writes `bytes` at `pointer`, requiring `align`.
    pub fn write_aligned(
        &mut self,
        pointer: HeapPointer,
        bytes: &[u8],
        align: u64,
    ) -> Result<(), HeapFault> {
        if pointer.offset % align != 0 {
            return Err(HeapFault::Misaligned {
                offset: pointer.offset,
                align,
            });
        }
        self.write(pointer, bytes)
    }

    /// Returns the width of a pointer in this heap, in bytes.
    pub fn pointer_size(&self) -> u64 {
        u64::from(self.pointer_width).div_ceil(8).max(1)
    }

    /// Writes `target` as a pointer into the bytes at `pointer`.
    pub fn write_pointer(
        &mut self,
        pointer: HeapPointer,
        target: HeapPointer,
    ) -> Result<(), HeapFault> {
        self.write_bits(pointer, target.encode(), Pointee::Region(target))
    }

    /// Writes a pointer that names an address with no storage.
    ///
    /// The bytes carry the address the program built, and the provenance records
    /// the cell that carries it, so reading the pointer back yields the same
    /// value the program wrote rather than an integer it invented.
    pub fn write_address(
        &mut self,
        pointer: HeapPointer,
        cell: AllocId,
        address: u64,
        offset: u64,
    ) -> Result<(), HeapFault> {
        self.write_bits(pointer, address, Pointee::Address { cell, offset })
    }

    fn write_bits(
        &mut self,
        pointer: HeapPointer,
        encoded: u64,
        target: Pointee,
    ) -> Result<(), HeapFault> {
        let size = self.pointer_size();
        let bytes = encoded.to_le_bytes();
        let width = usize::try_from(size).unwrap_or(8).min(8);
        self.write(pointer, &bytes[..width])?;
        self.provenance.insert(
            (pointer.region.index(), pointer.offset),
            Provenance { target, size },
        );
        Ok(())
    }

    /// Reads the pointer written at `pointer`.
    ///
    /// The bytes alone are never enough: a pointer is only valid where a pointer
    /// was written, so a program cannot fabricate one from an integer.
    pub fn read_pointer(&self, pointer: HeapPointer) -> Result<Pointee, HeapFault> {
        let recorded = self
            .provenance
            .get(&(pointer.region.index(), pointer.offset))
            .copied()
            .ok_or(HeapFault::NotAPointer {
                offset: pointer.offset,
            })?;
        if recorded.size != self.pointer_size() {
            return Err(HeapFault::NotAPointer {
                offset: pointer.offset,
            });
        }
        if let Pointee::Region(target) = recorded.target {
            self.size_of(target)?;
        }
        Ok(recorded.target)
    }

    /// Checks that every region was released and forgets the heap's contents.
    ///
    /// This is the end-of-execution check: a run that leaves a region live has
    /// leaked, which is an interpreter bug rather than a program error.
    pub fn finish(&mut self) -> Result<(), HeapFault> {
        let live = self.live_regions();
        let bytes = self.live_bytes();
        self.provenance.clear();
        if live != 0 || bytes != 0 {
            return Err(HeapFault::Leak {
                regions: live,
                bytes,
            });
        }
        Ok(())
    }

    fn fault(&self, error: ArenaError, pointer: HeapPointer) -> HeapFault {
        match error {
            ArenaError::TooLarge => HeapFault::TooLarge {
                requested: 0,
                limit: self.limit(),
            },
            ArenaError::Exhausted => HeapFault::Budget {
                requested: 0,
                live: self.live_bytes(),
                limit: self.limit(),
            },
            ArenaError::StaleHandle => HeapFault::UseAfterFree,
            ArenaError::InvalidHandle => HeapFault::InvalidRegion,
            ArenaError::Misaligned => HeapFault::Misaligned {
                offset: pointer.offset,
                align: 1,
            },
            ArenaError::OutOfBounds => HeapFault::OutOfBounds {
                offset: pointer.offset,
                length: 0,
                size: self.arena.size_of(pointer.region).unwrap_or(0),
            },
            ArenaError::NotReleasable => HeapFault::InvalidRegion,
        }
    }

    /// Drops every pointer recorded inside a region.
    fn forget_provenance(&mut self, region: Handle) {
        let index = region.index();
        self.provenance.retain(|(slot, _), _| *slot != index);
    }

    /// Drops the pointers an overlapping write invalidated.
    fn release_provenance(&mut self, region: Handle, offset: u64, length: u64) {
        let index = region.index();
        let end = offset.saturating_add(length);
        self.provenance.retain(|(slot, start), recorded| {
            if *slot != index {
                return true;
            }
            let recorded_end = start.saturating_add(recorded.size);
            recorded_end <= offset || *start >= end
        });
    }

    /// Rebases the pointers of a preserved prefix onto its new region.
    fn move_provenance(&mut self, from: HeapPointer, to: HeapPointer, prefix: u64) {
        let source = from.region.index();
        let moved: Vec<((u32, u64), Provenance)> = self
            .provenance
            .iter()
            .filter(|((slot, start), recorded)| {
                *slot == source && start.saturating_add(recorded.size) <= prefix
            })
            .map(|(key, value)| (*key, *value))
            .collect();
        for ((_, start), value) in moved {
            self.provenance.insert((to.region.index(), start), value);
        }
    }
}
