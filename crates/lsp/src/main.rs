//! `seal-lsp` — the Seal language server.
//!
//! The process owns the protocol stream, the main loop, and the analysis pool.
//! Every other crate is unaware of the wire: `seal-lsp` converts editor values
//! to and from `seal-ide` values and is the only place that reads stdin or
//! writes stdout.
//!
//! # Request lifecycle and safety
//!
//! The dispatcher owns freshness stamps, cancellation tokens with soft/hard
//! deadlines, priority lanes, and exactly-once responses. Workers run analysis,
//! conversion, and serialization against a revision snapshot; a stale, cancelled,
//! or expired result never populates a cache. Untrusted input is bounded by
//! [`limits`]. The protocol contract, status schema, and benchmark lanes are
//! documented in `docs/lsp.md`.
//!
//! # Project model
//!
//! Initialization scans each workspace root for `.sl` files, registers their
//! text in the VFS, and installs one analysis package per root. A nested root
//! owns its own files, so a file never enters two packages. The model is
//! refreshed when the workspace folders change and when a saved file is not in
//! it yet; an open document's overlay still supplies the analyzed text.

#![recursion_limit = "256"]

mod args;
mod budget;
mod capabilities;
mod checker;
mod checker_supervisor;
mod completion;
mod config;
mod convert;
mod diagnostics;
mod document;
mod document_state;
mod expansion;
mod freshness;
mod inlay_hints;
mod limits;
mod loader;
mod logging;
mod prepared;
mod project;
mod semantic;
mod server;
mod signature;
mod sync;
mod transport;

use std::process::ExitCode;

/// A view database frees hundreds of megabytes when a target view is evicted.
/// The system allocator keeps those freed blocks in per-thread arenas, so RSS
/// would stay high and each new target would grow the process further.
/// MiMalloc returns freed segments to the operating system.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    let parsed = args::Args::parse(std::env::args_os().skip(1));
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(marker) if marker == args::HELP_MARKER => {
            print!("{}", args::HELP);
            return ExitCode::SUCCESS;
        }
        Err(marker) if marker == args::VERSION_MARKER => {
            println!("seal-lsp {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };

    let logger = logging::Logger::new(parsed.log_file.clone(), parsed.log_level);
    logging::install_panic_hook(logger.clone());
    server::run(parsed, logger)
}
