//! The engine that runs a supermacro body at compile time.
//!
//! A macro body is ordinary Seal code compiled to MIR, so running it is
//! interpretation. Three boundaries keep that honest:
//!
//! - Values are [`seal_interp`]'s, the same ones constant evaluation uses, so a
//!   macro computes what the evaluator would compute for the same program.
//! - Steps are charged by the shared counter, through a
//!   [`seal_supermacro::ChainBudget`] that belongs to the whole invocation chain.
//! - Anything the macro can observe about the compiler is a host operation,
//!   dispatched through [`seal_supermacro::Host`]. The engine never reads a file,
//!   a clock, an address, or the environment.
//!
//! This crate sits above type checking because interpreting MIR needs the type
//! and layout context (to know an integer's width, an aggregate's fields, and
//! where a dereference points), and below nothing: it knows no macro surface.

#![warn(missing_docs)]

mod frame;
mod resolve;
mod value;

#[cfg(test)]
mod tests;

pub use frame::{Frame, FrameError};
pub use resolve::{IndexLookup, resolve};
pub use value::{Path, PathError, Place, ProjectionStep};
