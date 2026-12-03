//! The arena contract: budgets, generations, bounds, and aliasing.

use crate::{Arena, ArenaError, Handle, RegionArena};

fn arena(capacity: usize, limit: u64) -> RegionArena {
    RegionArena::new(capacity, limit)
}

#[test]
fn allocating_zero_bytes_returns_a_dangling_handle() {
    let mut arena = arena(2, 16);
    let first = arena.allocate(0, 1).expect("a zero-byte region");
    let second = arena.allocate(0, 1).expect("another zero-byte region");
    assert_eq!(arena.live_bytes(), 0);
    assert_eq!(arena.size_of(first).expect("size"), 0);
    assert_ne!(
        first, second,
        "zero-sized values still have distinct addresses"
    );
    assert_eq!(arena.read(first, 0, 0).expect("no bytes"), &[] as &[u8]);
}

#[test]
fn freeing_twice_is_an_error_not_a_panic() {
    let mut arena = arena(1, 16);
    let handle = arena.allocate(4, 1).expect("a region");
    assert_eq!(arena.release(handle), Ok(()));
    assert_eq!(arena.release(handle), Err(ArenaError::StaleHandle));
}

#[test]
fn reading_past_the_end_is_an_error() {
    let mut arena = arena(1, 16);
    let handle = arena.allocate(4, 1).expect("a region");
    assert_eq!(arena.read(handle, 4, 1), Err(ArenaError::OutOfBounds));
    assert_eq!(arena.read(handle, 5, 0), Err(ArenaError::OutOfBounds));
    assert_eq!(
        arena.read(handle, u64::MAX, 2),
        Err(ArenaError::OutOfBounds)
    );
    assert_eq!(arena.read(handle, 2, 2).expect("in bounds").len(), 2);
}

#[test]
fn writing_past_the_end_is_an_error() {
    let mut arena = arena(1, 16);
    let handle = arena.allocate(4, 1).expect("a region");
    assert_eq!(
        arena.write(handle, 3, &[1, 2]),
        Err(ArenaError::OutOfBounds)
    );
    assert_eq!(arena.write(handle, 0, &[1, 2, 3, 4]), Ok(()));
}

#[test]
fn writing_to_a_released_region_is_an_error() {
    let mut arena = arena(1, 16);
    let handle = arena.allocate(4, 1).expect("a region");
    arena.release(handle).expect("release");
    assert_eq!(arena.write(handle, 0, &[1]), Err(ArenaError::StaleHandle));
    assert_eq!(arena.read(handle, 0, 1), Err(ArenaError::StaleHandle));
    assert_eq!(arena.size_of(handle), Err(ArenaError::StaleHandle));
}

#[test]
fn peak_bytes_tracks_the_high_water_mark() {
    let mut arena = arena(4, 64);
    let first = arena.allocate(16, 1).expect("first");
    let second = arena.allocate(16, 1).expect("second");
    assert_eq!(arena.live_bytes(), 32);
    assert_eq!(arena.peak_bytes(), 32);
    arena.release(first).expect("release");
    assert_eq!(arena.live_bytes(), 16);
    assert_eq!(
        arena.peak_bytes(),
        32,
        "the peak does not fall with the live set"
    );
    arena.release(second).expect("release");
    arena.allocate(8, 1).expect("reuse");
    assert_eq!(arena.peak_bytes(), 32);
}

#[test]
fn live_bytes_return_to_zero_after_the_program() {
    let mut arena = arena(4, 64);
    let handles: Vec<_> = (0..4)
        .map(|_| arena.allocate(8, 1).expect("region"))
        .collect();
    assert_eq!(arena.live_bytes(), 32);
    for handle in handles {
        arena.release(handle).expect("release");
    }
    assert_eq!(arena.live_bytes(), 0);
    assert!(arena.is_empty());
    assert_eq!(arena.peak_bytes(), 32);
}

#[test]
fn an_arena_refuses_more_than_its_budget() {
    let mut arena = arena(4, 16);
    assert_eq!(arena.allocate(17, 1), Err(ArenaError::TooLarge));
    arena.allocate(8, 1).expect("first");
    assert_eq!(arena.allocate(9, 1), Err(ArenaError::Exhausted));
    arena.allocate(8, 1).expect("exactly the budget");
    assert_eq!(arena.allocate(1, 1), Err(ArenaError::Exhausted));
}

#[test]
fn a_freed_slot_is_reused_with_a_new_generation() {
    let mut arena = arena(1, 16);
    let first = arena.allocate(4, 1).expect("first");
    arena.release(first).expect("release");
    let second = arena.allocate(4, 1).expect("second");
    assert_eq!(second.index(), first.index(), "the slot is reused");
    assert_ne!(second.generation(), first.generation());
    assert_eq!(arena.read(first, 0, 1), Err(ArenaError::StaleHandle));
    assert!(arena.read(second, 0, 1).is_ok());
}

#[test]
fn two_regions_do_not_alias() {
    let mut arena = arena(2, 16);
    let first = arena.allocate(4, 1).expect("first");
    let second = arena.allocate(4, 1).expect("second");
    arena.write(first, 0, &[1, 2, 3, 4]).expect("write");
    arena.write(second, 0, &[9, 9, 9, 9]).expect("write");
    assert_eq!(arena.read(first, 0, 4).expect("first"), &[1, 2, 3, 4]);
    assert_eq!(arena.read(second, 0, 4).expect("second"), &[9, 9, 9, 9]);
}

#[test]
fn an_aligned_access_is_rejected_when_its_offset_is_misaligned() {
    let mut arena = arena(2, 32);
    let handle = arena.allocate(16, 8).expect("aligned region");
    assert_eq!(arena.align_of(handle).expect("align"), 8);
    assert_eq!(
        arena.write_aligned(handle, 1, &[0], 4),
        Err(ArenaError::Misaligned)
    );
    assert_eq!(
        arena.read_aligned(handle, 4, 1, 8),
        Err(ArenaError::Misaligned)
    );
    arena
        .write_aligned(handle, 8, &[0; 8], 8)
        .expect("aligned write");
    assert_eq!(arena.allocate(8, 3), Err(ArenaError::Misaligned));
}

#[test]
fn an_unaligned_access_is_allowed_when_its_own_alignment_permits_it() {
    let mut arena = arena(1, 16);
    let handle = arena.allocate(16, 8).expect("aligned region");
    arena
        .write(handle, 0, &[1, 2, 3, 4, 5, 6, 7, 8])
        .expect("write");
    arena
        .write_aligned(handle, 1, &[9], 1)
        .expect("a byte is aligned to itself");
    assert_eq!(arena.read(handle, 0, 2).expect("read"), &[1, 9]);
    assert_eq!(
        arena.read_aligned(handle, 1, 1, 2),
        Err(ArenaError::Misaligned)
    );
}

#[test]
fn an_invalid_handle_is_rejected() {
    let arena = arena(1, 16);
    let handle = Handle::new(7, 0);
    assert_eq!(arena.size_of(handle), Err(ArenaError::InvalidHandle));
}

/// A deterministic sequence of operations, checked against a model.
///
/// The generator is a small linear congruential sequence rather than a random
/// one: a property test that fails has to fail for every run, so the "random"
/// access pattern is a fixed list of a thousand operations that covers
/// allocation, reuse, bounds, and staleness in an order no hand-written test
/// would pick.
#[test]
fn random_access_sequences_match_the_model() {
    /// One region in the model, with the bytes the test wrote into it.
    struct Model {
        handle: Handle,
        bytes: Vec<u8>,
        alive: bool,
    }

    let mut arena = arena(8, 256);
    let mut model: Vec<Model> = Vec::new();
    let mut state = 0x2545_f491_u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        state >> 33
    };

    for _ in 0..1000 {
        let roll = next() % 100;
        let live: Vec<usize> = model
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.alive)
            .map(|(index, _)| index)
            .collect();
        let chosen = live.get((next() as usize) % live.len().max(1)).copied();
        if roll < 30 && live.len() < 8 {
            let size = next() % 17;
            let handle = arena
                .allocate(size, 1)
                .expect("the model keeps the arena within its budget");
            // A fresh region holds zeros, so the model starts from them too.
            if size > 0 {
                assert_eq!(
                    arena.read(handle, 0, size).expect("fresh bytes"),
                    &vec![0u8; size as usize][..]
                );
            }
            model.push(Model {
                handle,
                bytes: vec![0; size as usize],
                alive: true,
            });
        } else if let Some(index) = chosen {
            let entry = &mut model[index];
            let size = entry.bytes.len() as u64;
            match roll {
                30..=69 => {
                    let at = next() % (size + 1);
                    let length = next() % (size - at + 1);
                    let read = arena.read(entry.handle, at, length);
                    assert_eq!(
                        read.expect("the model stays in bounds"),
                        &entry.bytes[at as usize..(at + length) as usize]
                    );
                }
                70..=89 if size > 0 => {
                    let at = next() % size;
                    let byte = (next() % 251) as u8;
                    arena
                        .write(entry.handle, at, &[byte])
                        .expect("in bounds write");
                    entry.bytes[at as usize] = byte;
                }
                _ => {
                    arena.release(entry.handle).expect("the first release");
                    entry.alive = false;
                    assert_eq!(
                        arena.release(entry.handle),
                        Err(ArenaError::StaleHandle),
                        "a second release is stale, not a panic"
                    );
                    assert_eq!(
                        arena.read(entry.handle, 0, 0),
                        Err(ArenaError::StaleHandle),
                        "a released region cannot be read"
                    );
                }
            }
        }
    }

    let live_bytes: u64 = model
        .iter()
        .filter(|entry| entry.alive)
        .map(|entry| entry.bytes.len() as u64)
        .sum();
    assert_eq!(arena.live_bytes(), live_bytes, "the accounting is exact");
    assert!(arena.peak_bytes() >= live_bytes);
}

#[test]
fn an_empty_arena_refuses_every_allocation() {
    let mut arena = arena(0, 16);
    assert_eq!(arena.allocate(0, 1), Err(ArenaError::Exhausted));
    assert_eq!(arena.capacity(), 0);
    assert_eq!(arena.limit(), 16);
}
