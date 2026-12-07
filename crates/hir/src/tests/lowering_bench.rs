//! A lowering benchmark for the resolver.
//!
//! The benchmark is ignored by default: it prints a measurement instead of
//! asserting one, and it exists so the cost of a resolution change can be
//! compared on the same machine with the same command. Every local here is a
//! root binding, which is the path a program that uses no hygiene API takes.

use std::time::Instant;

use super::support::Fixture;

const LOCALS: usize = 400;
const ITERATIONS: usize = 20;

/// Returns a function with `LOCALS` bindings and one reference to each.
fn source() -> String {
    let mut source = String::from("public func bench() -> i32 {\n");
    for index in 0..LOCALS {
        source.push_str(&format!("  let value_{index} = {index};\n"));
    }
    source.push_str("  let mut total = 0;\n");
    for index in 0..LOCALS {
        source.push_str(&format!("  total = total + value_{index};\n"));
    }
    source.push_str("  total\n}\n");
    source
}

#[test]
#[ignore = "benchmark; run explicitly with --ignored --nocapture"]
fn lowering_many_root_bindings() {
    let source = source();
    let fixture = Fixture::new(&source);
    let start = Instant::now();
    for _ in 0..ITERATIONS {
        std::hint::black_box(fixture.lower());
    }
    let elapsed = start.elapsed();
    let per_iteration = elapsed.as_secs_f64() * 1_000_000.0 / ITERATIONS as f64;
    println!(
        "lowering {LOCALS} root bindings: {per_iteration:.1} us/iteration ({ITERATIONS} iterations)"
    );
}
