//! Determinism: identical traces, no addresses, and program order.

use super::support::{Arg, Fixture, int};
use crate::Limits;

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
    let first = vm.run_traced(def, &args, Limits::default()).expect("first");
    let second = vm
        .run_traced(def, &args, Limits::default())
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
        .run_traced(def, &args, Limits::default())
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
            .run_traced(def, &[fixture.value(ty, Arg::Int(n))], Limits::default())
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
