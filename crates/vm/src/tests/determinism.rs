//! Determinism: identical traces, no addresses, and program order.

use super::stdlib::StdFixture;
use super::support::{Arg, Fixture, budget, int};
use crate::{FaultKind, Limits, VmError};

const LOOP: &str = "func count(n: i32) -> i32 { \
         let mut i = 0; \
         let mut total = 0; \
         while i < n { total = total + i; i = i + 1; } \
         total \
     }";

#[test]
fn two_runs_produce_identical_traces() {
    let fixture = Fixture::clean(LOOP);
    let def = fixture.definition("count");
    let args = [fixture.value(fixture.parameter_ty("count", 0), Arg::Int(3))];
    let vm = fixture.vm();
    let first = vm
        .run_traced(def, &args, &mut budget(), Limits::default())
        .expect("first");
    let second = vm
        .run_traced(def, &args, &mut budget(), Limits::default())
        .expect("second");
    assert_eq!(first.value, second.value);
    assert_eq!(first.budget, second.budget);
    assert_eq!(first.trace, second.trace);
    assert!(!first.trace.is_empty());
}

#[test]
fn a_trace_contains_no_pointer_value() {
    let fixture = Fixture::clean(LOOP);
    let def = fixture.definition("count");
    let args = [fixture.value(fixture.parameter_ty("count", 0), Arg::Int(2))];
    let outcome = fixture
        .vm()
        .run_traced(def, &args, &mut budget(), Limits::default())
        .expect("traced");
    for line in outcome.trace.render() {
        assert!(
            !line.contains("0x"),
            "no address appears in a trace: {line}"
        );
        assert!(
            !line.to_lowercase().contains("ptr"),
            "no pointer appears in a trace: {line}"
        );
    }
}

#[test]
fn iteration_order_follows_the_program() {
    let fixture = Fixture::clean(LOOP);
    let def = fixture.definition("count");
    let ty = fixture.parameter_ty("count", 0);

    let trace_len = |n: u128| {
        let outcome = fixture
            .vm()
            .run_traced(
                def,
                &[fixture.value(ty, Arg::Int(n))],
                &mut budget(),
                Limits::default(),
            )
            .expect("traced");
        assert_eq!(int(&outcome.value), (0..n).sum::<u128>());
        outcome.trace
    };

    let one = trace_len(1);
    let two = trace_len(2);
    let three = trace_len(3);
    assert!(
        one.len() < two.len() && two.len() < three.len(),
        "each iteration enters more blocks"
    );
    assert_eq!(
        two.len() - one.len(),
        three.len() - two.len(),
        "one iteration costs the same every time"
    );
    assert_eq!(
        one.events().first().expect("an entry").block,
        0,
        "execution starts at the entry block"
    );
    // The loop body blocks repeat, in order, so the trace is the program's path.
    let blocks: Vec<u32> = one.events().iter().map(|event| event.block).collect();
    assert!(
        blocks.windows(2).any(|pair| pair[0] > pair[1]),
        "the loop jumps back to an earlier block: {blocks:?}"
    );
}

#[test]
fn two_runs_allocate_in_the_same_order() {
    let fixture = StdFixture::clean(
        "use std::boxed::Box;\n\
         use std::vec::Vec;\n\
         func build() -> i32 {\n\
           let mut boxes = Vec::<Box<i32>>::new();\n\
           let mut index = 0;\n\
           while index < 3 {\n\
             let boxed = match Box::<i32>::new(index + 1) {\n\
               Result::Ok(boxed) => boxed,\n\
               Result::Err(_) => { return -1; },\n\
             };\n\
             boxes.push(boxed);\n\
             index = index + 1;\n\
           }\n\
           boxes.len() as i32\n\
         }",
    );
    let first = fixture
        .call_with("build", &[], Limits::default())
        .expect("first");
    let second = fixture
        .call_with("build", &[], Limits::default())
        .expect("second");
    assert_eq!(first.value, second.value);
    assert_eq!(first.budget, second.budget, "the same steps were taken");
    assert_eq!(first.heap, second.heap, "the same regions were asked for");

    // The budget that the sequence needs is the peak it reached, so a byte fewer
    // than the same sequence uses is refused: the allocation profile is the same
    // one twice, not merely the same total.
    let peak = first.heap.peak_bytes;
    let exact = Limits {
        heap_bytes: peak,
        ..Limits::default()
    };
    fixture
        .call_with("build", &[], exact)
        .expect("the peak the first run reported is enough");

    let short = Limits {
        heap_bytes: peak - 1,
        ..Limits::default()
    };
    let error = fixture
        .call_with("build", &[], short)
        .expect_err("a byte fewer than the peak is not enough");
    assert_eq!(error.code().code(), "E2322", "unexpected error: {error:?}");
}

#[test]
fn a_vec_of_boxes_iterates_identically() {
    // The accumulator multiplies before it adds, so the value is the iteration
    // order: three runs that visit the boxes in index order build 123.
    let fixture = StdFixture::clean(
        "use std::boxed::Box;\n\
         use std::vec::Vec;\n\
         func total() -> i32 {\n\
           let mut boxes = Vec::<Box<i32>>::new();\n\
           let mut index = 0;\n\
           while index < 3 {\n\
             let boxed = match Box::<i32>::new(index + 1) {\n\
               Result::Ok(boxed) => boxed,\n\
               Result::Err(_) => { return -1; }\n\
             };\n\
             boxes.push(boxed);\n\
             index = index + 1;\n\
           }\n\
           let mut position: usize = 0;\n\
           let mut built = 0;\n\
           while position < boxes.len() {\n\
             match boxes.get(position) {\n\
               Option::Some(view) => {\n\
                 built = built * 10 + *((*view).as_ref());\n\
               }\n\
               Option::None => {}\n\
             }\n\
             position = position + 1;\n\
           }\n\
           built\n\
         }",
    );
    let first = fixture
        .call_with("total", &[], Limits::default())
        .expect("first");
    assert_eq!(int(&first.value), 123);
    let second = fixture
        .call_with("total", &[], Limits::default())
        .expect("second");
    assert_eq!(second.value, first.value);
    assert_eq!(second.heap, first.heap);
}

#[test]
fn no_address_reaches_a_diagnostic() {
    let fixture = StdFixture::clean(
        "use std::boxed::Box;\n\
         func broken() -> i32 {\n\
           let boxed = match Box::<i32>::new(7) {\n\
             Result::Ok(boxed) => boxed,\n\
             Result::Err(_) => { return -1; }\n\
           };\n\
           let target = boxed.as_ref();\n\
           let missing = 123456789usize as *raw i32;\n\
           unsafe { *missing + *target }\n\
         }",
    );
    let error = fixture
        .call_with("broken", &[], Limits::default())
        .expect_err("an address with no storage cannot be read");
    assert!(
        matches!(
            error,
            VmError::Fault {
                kind: FaultKind::AddressOnlyPointer { .. },
                ..
            }
        ),
        "unexpected error: {error:?}"
    );
    let rendered = format!("{error}");
    assert!(
        !rendered.contains("0x") && !rendered.contains("0X"),
        "no address is rendered: {rendered}"
    );
    // The frames are still there: a diagnostic tells the program where it failed.
    assert!(
        !error.backtrace().frames().is_empty(),
        "the fault names its frame"
    );
    for frame in error.backtrace().frames() {
        assert!(
            !format!("{frame:?}").contains("0x"),
            "no address appears in a frame"
        );
    }
}
