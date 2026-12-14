//! In-process tests for the driver's expansion accounting.
//!
//! These tests lower a program through the package pipeline and then read what
//! the compiler recorded: the HIR expansion records, the query database's
//! counters, and the `expand.v1` document. A fact that only the command line can
//! observe belongs in `crates/driver/tests` instead.

mod definitions;
mod determinism;
mod eligibility;
mod errors;
mod frozen_run;
mod order;
mod retention;
mod reuse;
mod stats;
pub(crate) mod support;
mod watchdog;
