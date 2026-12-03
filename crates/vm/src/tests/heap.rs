//! The heap: regions, generations, the budget, and pointer provenance.

use crate::{AllocatorSymbol, FaultKind, HeapFault, VmHeap};

/// A heap with four slots and a 64-byte budget.
fn heap() -> VmHeap {
    VmHeap::new(4, 64, 64)
}

#[test]
fn a_zero_length_allocation_is_valid() {
    let mut heap = heap();
    let pointer = heap.allocate(0, 1).expect("a zero-byte region exists");
    assert_eq!(heap.size_of(pointer).expect("size"), 0);
    assert_eq!(heap.read(pointer, 0).expect("empty read"), &[] as &[u8]);
    heap.write(pointer, &[]).expect("empty write");
    heap.release(pointer, 0).expect("release");
    heap.finish().expect("nothing leaks");
}

#[test]
fn a_huge_length_is_refused_without_allocating() {
    let mut heap = heap();
    let error = heap.allocate(u64::MAX, 1).expect_err("refused");
    assert_eq!(
        error,
        HeapFault::TooLarge {
            requested: u64::MAX,
            limit: 64
        }
    );
    assert_eq!(heap.live_bytes(), 0, "nothing was allocated");
    assert_eq!(heap.live_regions(), 0);
}

#[test]
fn a_freed_region_cannot_be_read() {
    let mut heap = heap();
    let pointer = heap.allocate(8, 1).expect("region");
    heap.write(pointer, &[1, 2, 3, 4]).expect("write");
    heap.release(pointer, 8).expect("release");
    assert_eq!(heap.read(pointer, 4), Err(HeapFault::UseAfterFree));
}

#[test]
fn a_freed_region_cannot_be_freed_twice() {
    let mut heap = heap();
    let pointer = heap.allocate(8, 1).expect("region");
    heap.release(pointer, 8).expect("first release");
    assert_eq!(heap.release(pointer, 8), Err(HeapFault::UseAfterFree));
}

#[test]
fn realloc_preserves_the_prefix() {
    let mut heap = heap();
    let pointer = heap.allocate(4, 1).expect("region");
    heap.write(pointer, &[1, 2, 3, 4]).expect("write");
    let grown = heap.resize(pointer, 4, 8, 1).expect("resize");
    assert_eq!(
        heap.read(grown, 8).expect("read"),
        &[1, 2, 3, 4, 0, 0, 0, 0]
    );
    assert_eq!(heap.live_bytes(), 8, "the old region was released");
    heap.release(grown, 8).expect("release");
}

#[test]
fn alloc_zeroed_is_all_zero_bytes() {
    let mut heap = heap();
    let first = heap.allocate(8, 1).expect("region");
    heap.write(first, &[9; 8]).expect("write");
    heap.release(first, 8).expect("release");
    let second = heap.allocate_zeroed(8, 1).expect("a reused slot is zeroed");
    assert_eq!(
        second.region().index(),
        first.region().index(),
        "the slot is reused"
    );
    assert_ne!(
        second.region().generation(),
        first.region().generation(),
        "the reused slot carries a new generation"
    );
    assert_eq!(
        heap.read(second, 8).expect("read"),
        &[0, 0, 0, 0, 0, 0, 0, 0],
        "a reused slot cannot leak the previous contents"
    );
    heap.release(second, 8).expect("release");
}

#[test]
fn the_heap_budget_is_e2322() {
    let mut heap = VmHeap::new(4, 16, 64);
    let first = heap.allocate(8, 1).expect("first");
    let error = heap.allocate(16, 1).expect_err("over the budget");
    assert_eq!(
        error,
        HeapFault::Budget {
            requested: 16,
            live: 8,
            limit: 16
        }
    );
    assert_eq!(
        FaultKind::Heap(error).code().code(),
        "E2322",
        "the budget names its own code"
    );
    heap.release(first, 8).expect("release");
}

#[test]
fn peak_bytes_is_the_high_water_mark() {
    let mut heap = heap();
    let first = heap.allocate(8, 1).expect("first");
    let second = heap.allocate(16, 1).expect("second");
    assert_eq!(heap.live_bytes(), 24);
    heap.release(first, 8).expect("release");
    assert_eq!(heap.live_bytes(), 16);
    assert_eq!(heap.peak_bytes(), 24, "the peak keeps the high-water mark");
    heap.release(second, 16).expect("release");
    assert_eq!(heap.peak_bytes(), 24);
}

#[test]
fn every_region_is_freed_at_the_end() {
    let mut heap = heap();
    let first = heap.allocate(8, 1).expect("first");
    let second = heap.allocate(16, 1).expect("second");
    heap.release(first, 8).expect("release");
    heap.release(second, 16).expect("release");
    heap.finish().expect("no region is live");

    let mut leaking = self::heap();
    leaking.allocate(8, 1).expect("live region");
    let error = leaking.finish().expect_err("a live region leaks");
    assert_eq!(
        error,
        HeapFault::Leak {
            regions: 1,
            bytes: 8
        }
    );
    assert_eq!(FaultKind::Heap(error).code().code(), "E2329");
}

#[test]
fn an_out_of_bounds_read_is_e2329() {
    let mut heap = heap();
    let pointer = heap.allocate(4, 1).expect("region");
    let error = heap.read(pointer, 8).expect_err("past the end");
    assert_eq!(
        error,
        HeapFault::OutOfBounds {
            offset: 0,
            length: 8,
            size: 4
        }
    );
    assert_eq!(FaultKind::Heap(error).code().code(), "E2329");
}

#[test]
fn an_out_of_bounds_write_is_e2329() {
    let mut heap = heap();
    let pointer = heap.allocate(4, 1).expect("region");
    let error = heap.write(pointer, &[0; 5]).expect_err("past the end");
    assert_eq!(
        error,
        HeapFault::OutOfBounds {
            offset: 0,
            length: 5,
            size: 4
        }
    );
    assert_eq!(FaultKind::Heap(error).code().code(), "E2329");
}

#[test]
fn an_unaligned_access_is_e2329() {
    let mut heap = heap();
    let pointer = heap.allocate(8, 8).expect("region");
    let error = heap
        .read_aligned(pointer.offset_by(1), 4, 4)
        .expect_err("a four-byte read at offset one");
    assert_eq!(
        error,
        HeapFault::Misaligned {
            offset: 1,
            align: 4
        }
    );
    assert_eq!(FaultKind::Heap(error).code().code(), "E2329");
    heap.read_aligned(pointer.offset_by(4), 4, 4)
        .expect("a four-byte read at offset four is aligned");
}

#[test]
fn a_foreign_symbol_is_e2308() {
    assert_eq!(AllocatorSymbol::from_name("seal_free"), None);
    assert_eq!(AllocatorSymbol::from_name("malloc"), None);
    assert_eq!(AllocatorSymbol::from_name("seal_alloc_extra"), None);
    let fault = FaultKind::ForeignSymbol {
        symbol: "seal_free".to_owned(),
    };
    assert_eq!(fault.code().code(), "E2308");
}

#[test]
fn the_four_symbols_are_the_only_ones_accepted() {
    assert_eq!(AllocatorSymbol::ALL.len(), 4);
    let mut names: Vec<&str> = AllocatorSymbol::ALL
        .iter()
        .map(|symbol| symbol.name())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "seal_alloc",
            "seal_alloc_zeroed",
            "seal_dealloc",
            "seal_realloc"
        ]
    );
    for symbol in AllocatorSymbol::ALL {
        assert_eq!(
            AllocatorSymbol::from_name(symbol.name()),
            Some(symbol),
            "{} resolves to itself",
            symbol.name()
        );
    }
    assert_eq!(AllocatorSymbol::Alloc.arity(), 2);
    assert_eq!(AllocatorSymbol::AllocZeroed.arity(), 2);
    assert_eq!(AllocatorSymbol::Realloc.arity(), 4);
    assert_eq!(AllocatorSymbol::Dealloc.arity(), 3);
}

#[test]
fn a_pointer_survives_realloc() {
    let mut heap = heap();
    let target = heap.allocate(8, 1).expect("target");
    let holder = heap.allocate(16, 1).expect("holder");
    heap.write_pointer(holder, target)
        .expect("store the pointer");
    let moved = heap.resize(holder, 16, 32, 1).expect("resize");
    assert_eq!(
        heap.read_pointer(moved)
            .expect("the prefix keeps provenance"),
        target
    );
    heap.release(moved, 32).expect("release holder");
    heap.release(target, 8).expect("release target");
}

#[test]
fn an_integer_is_not_a_pointer() {
    let mut heap = heap();
    let region = heap.allocate(8, 1).expect("region");
    heap.write(region, &[0xff; 8]).expect("write bytes");
    let error = heap.read_pointer(region).expect_err("no provenance");
    assert_eq!(error, HeapFault::NotAPointer { offset: 0 });
    assert_eq!(FaultKind::Heap(error).code().code(), "E2329");
}

#[test]
fn a_release_must_name_the_start_and_the_size() {
    let mut heap = heap();
    let pointer = heap.allocate(8, 1).expect("region");
    assert_eq!(
        heap.release(pointer.offset_by(4), 8),
        Err(HeapFault::NotTheStart { offset: 4 })
    );
    assert_eq!(
        heap.release(pointer, 4),
        Err(HeapFault::LayoutMismatch {
            expected: 8,
            found: 4
        })
    );
    heap.release(pointer, 8).expect("the honest release");
}
