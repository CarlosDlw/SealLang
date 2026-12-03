//! The heap through real MIR: the allocator symbols, typed access, and the budget.

use super::support::{Arg, Fixture, int};
use crate::{Limits, VmError};

const ALLOCATOR: &str = "\
extern \"c\" {
    func seal_alloc(size: usize, align: usize) -> *raw mut u8;
    func seal_alloc_zeroed(size: usize, align: usize) -> *raw mut u8;
    func seal_realloc(
        pointer: *raw mut u8,
        old_size: usize,
        align: usize,
        new_size: usize,
    ) -> *raw mut u8;
    func seal_dealloc(pointer: *raw mut u8, size: usize, align: usize);
}
";

/// A program that allocates a slot, writes through the raw pointer, reads it
/// back, and releases the region.
fn round_trip() -> String {
    format!(
        "{ALLOCATOR}\n\
         func round_trip(value: i32) -> i32 {{\n\
             let pointer = unsafe {{ seal_alloc(4, 4) }};\n\
             let typed = unsafe {{ pointer as *raw mut i32 }};\n\
             unsafe {{ *typed = value }};\n\
             let read = unsafe {{ *typed }};\n\
             unsafe {{ seal_dealloc(pointer, 4, 4) }};\n\
             read\n\
         }}"
    )
}

#[test]
fn a_user_allocator_is_called_through_the_four_symbols() {
    let fixture = Fixture::clean(&round_trip());
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let value = fixture
        .call("round_trip", &[Arg::Int(7)])
        .expect("the program runs");
    assert_eq!(int(&value), 7);
}

#[test]
fn the_run_reports_the_heap_it_used() {
    let fixture = Fixture::clean(&round_trip());
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("round_trip"),
            &fixture.values("round_trip", &[Arg::Int(7)]),
            Limits::default(),
        )
        .expect("the program runs");
    assert_eq!(outcome.heap.live_bytes, 0, "the program released its block");
    assert!(
        outcome.heap.peak_bytes >= 4,
        "the peak records the block: {:?}",
        outcome.heap
    );
    assert_eq!(outcome.heap.live_regions, 0);
}

#[test]
fn a_resize_preserves_the_prefix_and_the_program_sees_it() {
    let source = format!(
        "{ALLOCATOR}\n\
         func grow(value: i32) -> i32 {{\n\
             let pointer = unsafe {{ seal_alloc(4, 4) }};\n\
             let typed = unsafe {{ pointer as *raw mut i32 }};\n\
             unsafe {{ *typed = value }};\n\
             let bigger = unsafe {{ seal_realloc(pointer, 4, 4, 8) }};\n\
             let read = unsafe {{ *(bigger as *raw mut i32) }};\n\
             unsafe {{ seal_dealloc(bigger, 8, 4) }};\n\
             read\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let value = fixture
        .call("grow", &[Arg::Int(9)])
        .expect("the program runs");
    assert_eq!(int(&value), 9, "the bytes survived the move");
}

#[test]
fn a_zeroed_allocation_observes_zeros() {
    let source = format!(
        "{ALLOCATOR}\n\
         func zeroed() -> i32 {{\n\
             let pointer = unsafe {{ seal_alloc_zeroed(4, 4) }};\n\
             let typed = unsafe {{ pointer as *raw mut i32 }};\n\
             let read = unsafe {{ *typed }};\n\
             unsafe {{ seal_dealloc(pointer, 4, 4) }};\n\
             read\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    let value = fixture.call("zeroed", &[]).expect("the program runs");
    assert_eq!(int(&value), 0);
}

#[test]
fn an_aggregate_round_trips_through_its_layout() {
    let source = format!(
        "{ALLOCATOR}\n\
         func store_pair(first: i32, second: i64) -> i64 {{\n\
             let pointer = unsafe {{ seal_alloc(16, 8) }};\n\
             let typed = unsafe {{ pointer as *raw mut (i32, i64) }};\n\
             let pair: (i32, i64) = (first, second);\n\
             unsafe {{ *typed = pair }};\n\
             let read = unsafe {{ *typed }};\n\
             unsafe {{ seal_dealloc(pointer, 16, 8) }};\n\
             read.1\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let value = fixture
        .call("store_pair", &[Arg::Int(3), Arg::Int(1_000_000_000_000)])
        .expect("the program runs");
    assert_eq!(int(&value), 1_000_000_000_000);
}

#[test]
fn the_heap_budget_is_e2322() {
    let fixture = Fixture::clean(&round_trip());
    let error = fixture
        .call_with("round_trip", &[Arg::Int(1)], Limits::default().with_heap(2))
        .expect_err("the allocation exceeds the budget");
    assert_eq!(error.code().code(), "E2322");
    assert!(matches!(error, VmError::Fault { .. }));
}

#[test]
fn a_foreign_symbol_is_e2308() {
    let source = "\
extern \"c\" {
    func seal_free(pointer: *raw mut u8);
}

func call_free() -> i32 {
    let pointer = core::ptr::null();
    unsafe { seal_free(pointer) };
    0
}";
    let fixture = Fixture::compile(source);
    let error = fixture.expect_error("call_free", &[]);
    assert_eq!(error.code().code(), "E2308");
    match error {
        VmError::Fault {
            kind: crate::FaultKind::ForeignSymbol { symbol },
            ..
        } => assert_eq!(symbol, "seal_free"),
        other => panic!("the fault names the symbol: {other:?}"),
    }
}

#[test]
fn releasing_a_different_size_is_e2329() {
    let source = format!(
        "{ALLOCATOR}\n\
         func wrong_size() -> i32 {{\n\
             let pointer = unsafe {{ seal_alloc(4, 4) }};\n\
             unsafe {{ seal_dealloc(pointer, 8, 4) }};\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    let error = fixture.expect_error("wrong_size", &[]);
    assert_eq!(error.code().code(), "E2329");
}

#[test]
fn a_double_free_is_e2329() {
    let source = format!(
        "{ALLOCATOR}\n\
         func double_free() -> i32 {{\n\
             let pointer = unsafe {{ seal_alloc(4, 4) }};\n\
             unsafe {{ seal_dealloc(pointer, 4, 4) }};\n\
             unsafe {{ seal_dealloc(pointer, 4, 4) }};\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    let error = fixture.expect_error("double_free", &[]);
    assert_eq!(error.code().code(), "E2329");
}

#[test]
fn a_write_past_the_end_is_e2329() {
    let source = format!(
        "{ALLOCATOR}\n\
         func overrun(value: i64) -> i32 {{\n\
             let pointer = unsafe {{ seal_alloc(4, 4) }};\n\
             let typed = unsafe {{ pointer as *raw mut i64 }};\n\
             unsafe {{ *typed = value }};\n\
             unsafe {{ seal_dealloc(pointer, 4, 4) }};\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    let error = fixture.expect_error("overrun", &[Arg::Int(1)]);
    assert_eq!(error.code().code(), "E2329");
    assert!(
        format!("{error:?}").contains("OutOfBounds"),
        "the fault names the bound: {error:?}"
    );
}

#[test]
fn a_leaked_region_fails_the_run() {
    let source = format!(
        "{ALLOCATOR}\n\
         func leak() -> i32 {{\n\
             let pointer = unsafe {{ seal_alloc(4, 4) }};\n\
             let typed = unsafe {{ pointer as *raw mut i32 }};\n\
             unsafe {{ *typed = 1 }};\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    let error = fixture.expect_error("leak", &[]);
    assert_eq!(error.code().code(), "E2329");
    assert!(
        format!("{error:?}").contains("Leak"),
        "the fault names the leak: {error:?}"
    );
}
