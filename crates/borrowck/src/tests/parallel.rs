//! Shared inputs used by parallel body checking and deterministic parity.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use seal_const_eval::ConstProgram;
use seal_diagnostics::Diagnostic;
use seal_hir::Hir;
use seal_mir::Mir;
use seal_symbol::Interner;

use super::support::Fixture;

fn assert_sync<T: Sync>() {}

#[test]
fn borrowck_shared_inputs_are_sync() {
    assert_sync::<Hir>();
    assert_sync::<Mir>();
    assert_sync::<ConstProgram>();
    assert_sync::<Interner>();
}

const CORPUS: &str = "\
static mut COUNTER: i32 = 0;

struct Circle { radius: i32 }
trait Shape {
    func area(self: *Self) -> i32;
    func set(self: *mut Self, value: i32);
}
impl Shape for Circle {
    func area(self: *Circle) -> i32 { (*self).radius }
    func set(self: *mut Circle, value: i32) { (*self).radius = value; }
}

func write_counter() {
    unsafe { COUNTER = 1; }
}

func local_conflict() -> i32 {
    let mut x = 1;
    let r = &mut x;
    x = 2;
    *r
}

func static_conflict() -> i32 {
    unsafe {
        let value = &mut COUNTER;
        write_counter();
        *value
    }
}

func recursive_echo(p: *i32, again: bool) -> *i32 {
    if again { recursive_echo(p, false) } else { p }
}

func dynamic_area(object: *dyn Shape) -> i32 { object.area() }

func dynamic_conflict(source: *mut Circle) -> i32 {
    let object: *mut dyn Shape = source;
    let shared: *dyn Shape = &*object;
    object.set(1);
    dynamic_area(shared)
}

func exclusive_ok(p: *mut i32) -> i32 { *p }

func caller_of_exclusive() -> i32 {
    let mut value = 4;
    exclusive_ok(&mut value)
}
";

fn debug_diagnostics(diagnostics: &[Diagnostic]) -> Vec<String> {
    diagnostics
        .iter()
        .map(|diagnostic| format!("{diagnostic:?}"))
        .collect()
}

fn run(workers: usize, source: &str) -> (Vec<String>, String, bool) {
    let fixture = Fixture::new(source);
    let outcome = fixture.check_with(&crate::CheckOptions {
        workers,
        cancel: None,
    });
    (
        debug_diagnostics(&fixture.diagnostics()),
        format!("{:?}", outcome.facts()),
        outcome.was_cancelled(),
    )
}

#[test]
fn serial_and_parallel_paths_report_identical_diagnostics_and_facts() {
    let baseline = run(1, CORPUS);
    assert!(!baseline.0.is_empty(), "the corpus exercises diagnostics");
    assert!(!baseline.2, "no cancel request");
    for workers in [2, 3, 4, 8] {
        let parallel = run(workers, CORPUS);
        assert_eq!(
            parallel.0, baseline.0,
            "diagnostics differ with {workers} workers"
        );
        assert_eq!(
            parallel.1, baseline.1,
            "alias facts differ with {workers} workers"
        );
        assert!(!parallel.2);
    }
}

#[test]
fn recursive_trait_and_dynamic_call_graphs_agree_across_workers() {
    let source = "\
static mut COUNTER: i32 = 0;
struct Circle { radius: i32 }
trait Shape {
    func area(self: *Self) -> i32;
    func set(self: *mut Self, value: i32);
}
impl Shape for Circle {
    func area(self: *Circle) -> i32 { (*self).radius }
    func set(self: *mut Circle, value: i32) { (*self).radius = value; }
}
func countdown(value: i32) {
    unsafe {
        if value > 0 {
            COUNTER = value;
            countdown(value - 1);
        }
    }
}
func area(object: *dyn Shape) -> i32 { object.area() }
func conflict(object: *mut dyn Shape) -> i32 {
    let shared: *dyn Shape = &*object;
    object.set(1);
    area(shared)
}
";
    let baseline = run(1, source);
    let parallel = run(4, source);
    assert_eq!(parallel.0, baseline.0);
    assert_eq!(parallel.1, baseline.1);
}

#[test]
fn many_loans_spill_loan_set_words_and_stay_deterministic() {
    let mut source = String::from("func many() -> i32 {\n");
    for index in 0..70 {
        source.push_str(&format!("  let mut x{index} = {index};\n"));
    }
    for index in 0..70 {
        source.push_str(&format!("  let r{index} = &x{index};\n"));
    }
    for index in 0..70 {
        source.push_str(&format!("  x{index} = 100 + {index};\n"));
    }
    let mut sum = String::from("*r0");
    for index in 1..70 {
        sum.push_str(&format!(" + *r{index}"));
    }
    source.push_str(&format!("  {sum}\n}}\n"));
    let baseline = run(1, &source);
    assert!(
        baseline.0.len() > 64,
        "every spilled loan must conflict with its write: {}",
        baseline.0.len()
    );
    for workers in [2, 4, 8] {
        let parallel = run(workers, &source);
        assert_eq!(parallel.0, baseline.0, "workers={workers}");
        assert_eq!(parallel.1, baseline.1, "workers={workers}");
    }
}

#[test]
fn cancellation_stops_serial_and_parallel_paths_and_joins_workers() {
    for workers in [1, 4] {
        let fixture = Fixture::new(CORPUS);
        let cancel = Arc::new(AtomicBool::new(true));
        let outcome = fixture.check_with(&crate::CheckOptions {
            workers,
            cancel: Some(Arc::clone(&cancel)),
        });
        assert!(
            outcome.was_cancelled(),
            "workers={workers} must observe the cancel flag"
        );
        assert!(
            fixture.diagnostics().is_empty(),
            "no body runs after cancellation"
        );
        assert!(
            outcome.facts().noalias_functions().is_empty(),
            "no body contributes facts after cancellation"
        );
    }
}
