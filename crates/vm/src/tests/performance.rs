//! Throughput: one recorded measurement, not a CI gate.

use std::time::Instant;

use seal_supermacro::BudgetLimits;

use super::support::{Arg, Fixture, budget_with_steps};
use crate::Limits;

/// Measures a tight loop's step rate.
///
/// Renamed from `a_simple_loop_reaches_twenty_million_steps_per_second`: the
/// twenty-million figure is the final VM's gate, measured in the performance
/// slice, not this one's. What this test does is produce the number the slice
/// records, so a later optimization has a baseline. It is ignored by default
/// because a wall-clock threshold would fail on a loaded machine. Run it with
/// `cargo test -p seal-vm --release -- --ignored --nocapture`.
#[test]
#[ignore = "a benchmark; the measurement is recorded, not asserted in CI"]
fn a_simple_loop_reports_its_step_rate() {
    let fixture = Fixture::clean(
        "func count(n: i32) -> i32 { \
             let mut i = 0; \
             let mut total = 0; \
             while i < n { total = total + i; i = i + 1; } \
             total \
         }",
    );
    let mut budget = budget_with_steps(BudgetLimits::CEILING_STEPS);
    let start = Instant::now();
    let outcome = fixture
        .call_with_budget(
            "count",
            &[Arg::Int(1_000_000)],
            &mut budget,
            Limits::default(),
        )
        .expect("within the ceiling");
    let elapsed = start.elapsed();
    let steps = outcome.budget.used_steps();
    let rate = steps as f64 / elapsed.as_secs_f64();
    assert!(steps > 0, "the loop charged steps");
    println!("{steps} steps in {:?} = {:.0} steps/s", elapsed, rate);
}
