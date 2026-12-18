//! Deterministic benchmark harness for `seal-lsp` and the IDE stack.
//!
//! The crate exposes the scenario runner for tests and a binary that writes
//! JSONL samples and summaries to standard output.

pub mod client;
pub mod fixture;
pub mod measure;
pub mod scenarios;
