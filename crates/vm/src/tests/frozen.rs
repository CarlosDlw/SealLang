//! A frozen program answers exactly what the live front end answers.
//!
//! The snapshot is the worker's half of the environment contract: the same
//! tables, copied once, so a run cannot tell which view it reads. These tests
//! compare the two views on the same program: the value, the step count, and the
//! facts a run asks about a definition.

use seal_supermacro::{BudgetLimits, ChainBudget};

use crate::{Limits, Snapshot, Vm};

use super::support::{Arg, Fixture};

/// A program with arithmetic, a call, a struct and a loop.
const PROGRAM: &str = "\
struct Pair { first: i32, second: i32 }

func add(left: i32, right: i32) -> i32 { left + right }

func total(times: i32) -> i32 {
  let mut sum: i32 = 0;
  let mut index: i32 = 0;
  while index < times {
    sum = add(sum, index);
    index = index + 1;
  }
  sum
}

func make(first: i32, second: i32) -> Pair { Pair { first: first, second: second } }

func first_of(pair: Pair) -> i32 { pair.first }
";

/// Lowers the program.
fn fixture() -> Fixture {
    Fixture::clean(PROGRAM)
}

#[test]
fn a_frozen_program_runs_the_same_program() {
    let fixture = fixture();
    let def = fixture.definition("total");
    let values = fixture.values("total", &[Arg::Int(10)]);
    let live = ChainBudget::new(BudgetLimits::default()).shared();
    let frozen = ChainBudget::new(BudgetLimits::default()).shared();

    let live_outcome = fixture
        .vm()
        .run_with(def, &values, &live, Limits::default())
        .expect("the live run finishes");
    let snapshot = Snapshot::new(&fixture.hir, &fixture.mir, fixture.shared_interner());
    let frozen_outcome = Vm::over_snapshot(&snapshot, 64)
        .run_with(def, &values, &frozen, Limits::default())
        .expect("the frozen run finishes");

    assert_eq!(
        live_outcome.value, frozen_outcome.value,
        "a frozen program computes the same value"
    );
    assert_eq!(
        live_outcome.budget.used_steps(),
        frozen_outcome.budget.used_steps(),
        "a frozen program spends the same steps"
    );
}

#[test]
fn a_snapshot_answers_the_declaration_tables() {
    let fixture = fixture();
    let def = fixture.definition("make");
    let live_span = fixture.hir.definitions().get(def).span;
    let snapshot = Snapshot::new(&fixture.hir, &fixture.mir, fixture.shared_interner());

    let facts = crate::Env::definition(&snapshot, def);
    assert_eq!(facts.span, live_span, "the declaration keeps its span");
    assert_eq!(
        facts.name,
        fixture.hir.definitions().name(def),
        "the declaration keeps its name"
    );
    assert!(
        snapshot.body_count() >= 4,
        "every body of the table is frozen, found {}",
        snapshot.body_count()
    );
    assert!(
        crate::Env::body_of(&snapshot, def).is_some(),
        "a body the table holds is reachable from the snapshot"
    );
}

#[test]
fn a_frozen_program_builds_the_values_its_types_describe() {
    let fixture = fixture();
    let def = fixture.definition("first_of");
    let make = fixture.definition("make");
    let pair = {
        let values = fixture.values("make", &[Arg::Int(4), Arg::Int(9)]);
        let budget = ChainBudget::new(BudgetLimits::default()).shared();
        fixture
            .vm()
            .run_with(make, &values, &budget, Limits::default())
            .expect("the aggregate is built")
            .value
    };
    let snapshot = Snapshot::new(&fixture.hir, &fixture.mir, fixture.shared_interner());
    let budget = ChainBudget::new(BudgetLimits::default()).shared();
    let value = Vm::over_snapshot(&snapshot, 64)
        .run_with(def, &[pair], &budget, Limits::default())
        .expect("the field is read");
    assert!(
        matches!(value.value, seal_interp::ConstValue::Int { .. }),
        "the field read produces an integer"
    );
}
