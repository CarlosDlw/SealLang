//! Tests of the host boundary.
//!
//! The modules follow the kernel's own split: the dispatch order and the tables
//! it owns, the token operations, the span operations, and the agreement between
//! the standard library's declarations and the compiler's table.

mod budget;
mod builders;
mod chain;
mod cursor;
mod cursor_equivalence;
mod diagnostic;
mod eligibility;
mod invoke;
mod kernel;
mod lifecycle;
mod lists;
mod parity;
mod parse;
mod quote;
mod scope;
mod spans;
mod streams;
mod support;
mod syntax;
mod tokens;
mod views;
