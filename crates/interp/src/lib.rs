//! The value core shared by constant evaluation and the macro VM.
//!
//! Two interpreters run Seal code at compile time: constant evaluation and the
//! macro VM. They must agree about what a value is, how an allocation is named,
//! and how steps are charged, or a macro would compute something the evaluator
//! cannot reproduce. This crate owns exactly that agreement and nothing else:
//! typed values, the allocation identifier space, the arena contract, and step
//! accounting. It does not know about MIR, layouts, diagnostics, or source.
//!
//! # Invariants
//!
//! - A value never owns a raw host pointer. Every pointer-shaped value stores an
//!   allocation identifier plus a byte offset, so the same value means the same
//!   thing in a different process and a stale pointer is detected instead of
//!   dereferenced.
//! - Every identifier is allocated from a counter in call order, and no
//!   operation iterates a hash table, so two runs over the same program produce
//!   the same values, identifiers, and counters.
//! - Step accounting saturates. A program that runs longer than the counter can
//!   represent reaches the limit instead of wrapping around to zero.

#![warn(missing_docs)]

mod arena;
pub mod numeric;
mod steps;
mod value;

#[cfg(test)]
mod tests;

pub use arena::{Arena, ArenaError, Handle, RegionArena};
pub use steps::StepCounter;
pub use value::{
    AllocId, AllocSource, Allocations, ConstAllocation, ConstPointer, ConstValue, Dependency,
    DependencyKind, StaticData, TraitObjectKey,
};
