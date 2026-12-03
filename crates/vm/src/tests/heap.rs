//! The heap: regions, generations, the budget, and pointer provenance.
//!
//! The values that own a region — `Box`, `Vec`, and `String` — are tested here
//! too, because their destructor is what frees one: a test that runs them through
//! real standard-library source and then reads the counters proves both the value
//! the program saw and the region it released.

use super::stdlib::StdFixture;
use super::support::{Arg, int};
use crate::{AllocatorSymbol, FaultKind, HeapFault, Limits, Pointee, VmHeap};

/// A heap with four slots and a 64-byte budget.
fn heap() -> VmHeap {
    VmHeap::new(4, 64, 64)
}

#[test]
fn a_vec_grows_and_iterates_in_index_order() {
    let fixture = StdFixture::clean(
        "use std::vec::Vec;\n\
         func sum(values: *mut Vec<i32>) -> i32 {\n\
           let mut index: usize = 0;\n\
           let mut total = 0;\n\
           while index < values.len() {\n\
             match values.get(index) {\n\
               Option::Some(view) => { total = total + *view; },\n\
               Option::None => {}\n\
             }\n\
             index = index + 1;\n\
           }\n\
           total\n\
         }\n\
         func grow() -> i32 {\n\
           let mut values = Vec::<i32>::new();\n\
           values.push(10);\n\
           values.push(20);\n\
           values.push(30);\n\
           sum(&mut values)\n\
         }",
    );
    let outcome = fixture
        .call_with("grow", &[], Limits::default())
        .expect("grow");
    assert_eq!(int(&outcome.value), 60);
    assert_eq!(
        outcome.heap.live_regions, 0,
        "the vector released its region"
    );
    assert_eq!(outcome.heap.live_bytes, 0, "no bytes outlived the run");
}

#[test]
fn a_recursive_structure_grows_and_drops() {
    // A node owns a vector of nodes: the type is finite because the vector is a
    // pointer, and the destructor recurses as far as the data goes.
    let fixture = StdFixture::clean(
        "use std::vec::Vec;\n\
         struct Node { value: i32, children: Vec<Node> }\n\
         func sum(node: *Node) -> i32 {\n\
           let mut total = (*node).value;\n\
           let mut index: usize = 0;\n\
           while index < (*node).children.len() {\n\
             match (*node).children.get(index) {\n\
               Option::Some(view) => { total = total + sum(view); }\n\
               Option::None => {}\n\
             }\n\
             index = index + 1;\n\
           }\n\
           total\n\
         }\n\
         func total() -> i32 {\n\
           let mut root = Node { value: 1, children: Vec::<Node>::new() };\n\
           let mut index = 0;\n\
           while index < 3 {\n\
             let mut child = Node { value: index + 2, children: Vec::<Node>::new() };\n\
             child.children.push(Node { value: 10, children: Vec::<Node>::new() });\n\
             root.children.push(child);\n\
             index = index + 1;\n\
           }\n\
           sum(&root)\n\
         }",
    );
    let outcome = fixture
        .call_with("total", &[], Limits::default())
        .expect("total");
    // 1 from the root, and each of three children contributes its own value plus
    // the ten its leaf holds.
    assert_eq!(int(&outcome.value), 40);
    assert_eq!(
        outcome.heap.live_regions, 0,
        "every node released its children"
    );
    assert_eq!(outcome.heap.live_bytes, 0, "no bytes outlived the run");
}

#[test]
fn a_vec_of_i32_is_sorted_in_seal_source() {
    // A whole algorithm over owned memory: the partition reads through views,
    // swaps through the vector, and recurses on the halves, all in Seal source and
    // all through the standard library's `Vec`.
    let fixture = StdFixture::clean(
        "use std::vec::Vec;\n\
         func partition(values: *mut Vec<i32>, low: usize, high: usize) -> usize {\n\
           let pivot = match values.get(high) {\n\
             Option::Some(view) => *view,\n\
             Option::None => { return low; }\n\
           };\n\
           let mut store = low;\n\
           let mut index = low;\n\
           while index < high {\n\
             let value = match values.get(index) {\n\
               Option::Some(view) => *view,\n\
               Option::None => { 0 }\n\
             };\n\
             if value < pivot {\n\
               values.swap(store, index);\n\
               store = store + 1;\n\
             }\n\
             index = index + 1;\n\
           }\n\
           values.swap(store, high);\n\
           store\n\
         }\n\
         func quicksort(values: *mut Vec<i32>, low: usize, high: usize) {\n\
           if low < high {\n\
             let middle = partition(values, low, high);\n\
             if middle > low {\n\
               quicksort(values, low, middle - 1);\n\
             }\n\
             quicksort(values, middle + 1, high);\n\
           }\n\
         }\n\
         func sorted() -> i32 {\n\
           let mut values = Vec::<i32>::new();\n\
           values.push(5);\n\
           values.push(3);\n\
           values.push(9);\n\
           values.push(1);\n\
           values.push(4);\n\
           let last = values.len() - 1;\n\
           quicksort(&mut values, 0, last);\n\
           let mut digits = 0;\n\
           let mut index: usize = 0;\n\
           while index < values.len() {\n\
             match values.get(index) {\n\
               Option::Some(view) => { digits = digits * 10 + *view; }\n\
               Option::None => {}\n\
             }\n\
             index = index + 1;\n\
           }\n\
           digits\n\
         }",
    );
    let outcome = fixture
        .call_with("sorted", &[], Limits::default())
        .expect("sorted");
    // Five values, each one digit, in ascending order.
    assert_eq!(int(&outcome.value), 13459);
    assert_eq!(
        outcome.heap.live_regions, 0,
        "the vector released its region"
    );
    assert_eq!(outcome.heap.live_bytes, 0, "no bytes outlived the run");
}

#[test]
fn a_string_concatenation_keeps_its_bytes() {
    let fixture = StdFixture::clean(
        "use std::string::String;\n\
         func concat() -> i32 {\n\
           let mut text = match String::from_str(\"ab\") {\n\
             Result::Ok(text) => text,\n\
             Result::Err(_) => { return -1; },\n\
           };\n\
           text.push_str(\"cd\");\n\
           let bytes = text.as_bytes();\n\
           let mut index: usize = 0;\n\
           let mut total = 0;\n\
           while index < bytes.len() {\n\
             total = total + bytes[index] as i32;\n\
             index = index + 1;\n\
           }\n\
           let same = if text.as_str().eq_ignore_ascii_case(\"ABCD\") { 1 } else { 0 };\n\
           total * 1000 + text.len() as i32 * 10 + same\n\
         }",
    );
    let outcome = fixture
        .call_with("concat", &[], Limits::default())
        .expect("concat");
    // "abcd" sums to 394 as bytes, is four bytes long, and folds to "ABCD".
    assert_eq!(int(&outcome.value), 394_041);
    assert_eq!(
        outcome.heap.live_regions, 0,
        "the string released its region"
    );
    assert_eq!(outcome.heap.live_bytes, 0, "no bytes outlived the run");
}

#[test]
fn a_stdlib_program_compiles_and_runs() {
    let fixture = StdFixture::clean("func answer() -> i32 { 41 + 1 }");
    assert_eq!(int(&fixture.call("answer", &[]).expect("answer")), 42);
}

#[test]
fn a_box_round_trips_its_value() {
    let fixture = StdFixture::clean(
        "use std::boxed::Box;\n\
         func round_trip(value: i32) -> i32 {\n\
           let boxed = match Box::<i32>::new(value) {\n\
             Result::Ok(boxed) => boxed,\n\
             Result::Err(_) => { return -1; },\n\
           };\n\
           let view = boxed.as_ref();\n\
           let read = *view;\n\
           read\n\
         }",
    );
    let outcome = fixture
        .call_with("round_trip", &[Arg::Int(7)], Limits::default())
        .expect("round trip");
    assert_eq!(int(&outcome.value), 7);
    // The box allocated the value and its destructor released it. The peak also
    // counts the region a promoted local lives in, so it is a lower bound here.
    assert_eq!(outcome.heap.live_regions, 0, "the box released its region");
    assert_eq!(outcome.heap.live_bytes, 0, "no bytes outlived the run");
    assert!(
        outcome.heap.peak_bytes >= 4,
        "the value occupied four bytes: {}",
        outcome.heap.peak_bytes
    );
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
        Pointee::Region(target)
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
