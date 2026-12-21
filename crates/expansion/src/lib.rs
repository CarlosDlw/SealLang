//! The supermacro expansion engine.
//!
//! This crate owns one invocation end to end: it compiles a definition, binds the
//! call's parameter, runs the body in the interpreter, and reads the outcome back.
//! It is separate from the driver because two front ends drive it — the command
//! line build and the language server — and neither owns the other.
//!
//! The engine reads the program through [`seal_vm::Env`]. A live build passes
//! [`seal_vm::Program`], which borrows the front end's tables; a batch may pass a
//! frozen [`seal_vm::Snapshot`] instead, because a definition that is
//! `parallel_safe` never asks the live pass a question.
//!
//! Nothing here is a global: an [`engine::Invocation`] carries the definition,
//! the call site and the source of the tokens, so two invocations never share
//! mutable state that a caller did not hand them.

pub mod admission;
pub mod cache;
pub mod context;
pub mod doc_text;
pub mod engine;
pub mod hosts;
pub mod input;
pub mod item_source;
pub mod policy;
pub mod pool;
pub mod query_cache;
pub mod runtime;
pub mod signature;
pub mod timings;

pub use context::EngineContext;
pub use engine::{
    Authority, ContextFingerprint, Invocation, contexts_fingerprint, cost, error, form_of, mode_of,
    report_budget, report_cancelled, retained_bytes, run, tokens_fingerprint,
};
pub use policy::MacroPolicy;
pub use timings::{MacroTimings, TimingSnapshot};
