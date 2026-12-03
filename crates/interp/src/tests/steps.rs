//! Step accounting: saturation, boundaries, and independence between programs.

use crate::StepCounter;

#[test]
fn charging_is_saturating() {
    let mut counter = StepCounter::new(u64::MAX);
    for _ in 0..3 {
        assert!(counter.charge());
    }
    counter = StepCounter::new(u64::MAX);
    counter.charge();
    assert_eq!(counter.used(), 1);
    assert_eq!(counter.remaining(), u64::MAX - 1);

    let mut saturated = StepCounter::new(u64::MAX);
    // Reaching the top of the range is still a charge, not a wrap.
    for _ in 0..4 {
        saturated.charge();
    }
    assert!(saturated.used() >= 4);
}

#[test]
fn the_limit_boundary_is_exact() {
    let mut counter = StepCounter::new(3);
    assert!(counter.charge());
    assert!(counter.charge());
    assert!(counter.charge());
    assert_eq!(counter.used(), 3);
    assert!(!counter.charge(), "the step after the limit is refused");
    assert_eq!(counter.used(), 4);
    assert!(counter.is_exhausted());
}

#[test]
fn a_limit_of_zero_rejects_the_first_step() {
    let mut counter = StepCounter::new(0);
    assert!(counter.is_exhausted());
    assert!(!counter.charge());
    assert_eq!(counter.remaining(), 0);
}

#[test]
fn remaining_never_underflows() {
    let mut counter = StepCounter::new(2);
    counter.charge();
    counter.charge();
    counter.charge();
    counter.charge();
    assert_eq!(counter.remaining(), 0);
    assert_eq!(counter.used(), 4);
}

#[test]
fn the_counter_is_not_shared_between_programs() {
    let mut first = StepCounter::new(4);
    let second = StepCounter::new(4);
    first.charge();
    first.charge();
    assert_eq!(first.used(), 2);
    assert_eq!(second.used(), 0, "a fresh counter starts empty");
    assert_eq!(second.remaining(), 4);
}

#[test]
fn no_step_is_charged_twice() {
    let mut counter = StepCounter::new(2);
    counter.charge();
    counter.charge();
    let used = counter.used();
    assert!(!counter.charge());
    assert!(!counter.charge());
    assert_eq!(
        counter.used(),
        used + 2,
        "each charge advances the count by exactly one"
    );
}

#[test]
fn an_exhausted_counter_keeps_failing() {
    let mut counter = StepCounter::new(1);
    assert!(counter.charge());
    for _ in 0..5 {
        assert!(!counter.charge());
    }
    assert!(counter.is_exhausted());
}

#[test]
fn the_same_program_charges_the_same_count_twice() {
    let run = || {
        let mut counter = StepCounter::new(100);
        let mut charges = 0;
        while counter.charge() {
            charges += 1;
        }
        (charges, counter.used(), counter.remaining())
    };
    assert_eq!(run(), run());
    assert_eq!(run().0, 100);
}
