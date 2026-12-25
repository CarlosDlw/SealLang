//! The `sealc` compiler driver library.
//!
//! The binary is a thin wrapper over [`run_from`], which lets the project CLI
//! invoke the compiler in-process without spawning a second executable.

#![warn(missing_docs)]

mod actions;
mod api;
mod body_cache;
mod cli;
mod expand_json;
mod frontend;
mod memory;
mod mono_cache;
mod options;
mod output;
mod pipeline;
mod report;
mod session_cache;
mod stdlib;
mod streams;
mod watchdog;
pub mod worker;

// The engine and the definition compiler live in their own crates so that the
// language server can drive them without depending on this one. These aliases
// keep the driver's call sites on the shape they already had.
use seal_expansion::doc_text;
use seal_expansion::timings;
pub(crate) use seal_macro_host::{host as macro_host, query_cache, temp};

pub use cli::resources::MACRO_CACHE_DIR_ENV;
pub use streams::CapturedRun;

use streams::RunStreams;

// The engine's modules, named the way the driver's tests reach them.
#[cfg(test)]
use seal_expansion::engine as expansion;
#[cfg(test)]
use seal_expansion::input as macro_input;
#[cfg(test)]
use seal_expansion::policy as macro_policy;

#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::panic::AssertUnwindSafe;
use std::process::ExitCode;

use seal_diagnostics::IcePanic;

/// How long a compilation keeps its compiler session.
///
/// One-shot commands own an ephemeral session and drop it with the request.
/// A watch loop, the project worker, or an embedder that keeps one unit alive
/// asks for persistent reuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionPolicy {
    /// Create a fresh session for this compilation and drop it at the end.
    #[default]
    Ephemeral,
    /// Reuse one bounded, unit-keyed session across compilations.
    Persistent,
}

/// Drops every persistent compiler session from the process-wide cache.
///
/// Watch loops call this when their persistent scope ends so retained query
/// values and source maps are released before the CLI exits or starts a new
/// unrelated scope.
pub fn clear_session_cache() {
    crate::session_cache::clear();
}

/// Runs `sealc` with the given argv, including the program name.
///
/// This entry point is the one-shot form: every compilation owns an ephemeral
/// session. Use [`run_from_with_policy`] to request persistent reuse.
pub fn run_from<I, T>(argv: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    run_from_with_policy(argv, SessionPolicy::Ephemeral)
}

/// Runs `sealc` with an explicit session lifetime policy.
pub fn run_from_with_policy<I, T>(argv: I, policy: SessionPolicy) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let streams = RunStreams::process();
    let code = execute(argv, policy, &streams, false);
    ExitCode::from(code)
}

/// Runs `sealc` and captures its standard output and standard error.
///
/// This is the one-shot form of [`run_captured_with_policy`].
#[must_use]
pub fn run_captured<I, T>(argv: I) -> CapturedRun
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    run_captured_with_policy(argv, SessionPolicy::Ephemeral)
}

/// Runs `sealc` with an explicit session lifetime policy and captures its
/// standard output, standard error, and exit code.
///
/// The captured bytes are the exact bytes a direct invocation writes to the
/// corresponding stream. Diagnostics follow the requested format, color, and
/// remap options rather than the host terminal.
#[must_use]
pub fn run_captured_with_policy<I, T>(argv: I, policy: SessionPolicy) -> CapturedRun
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let streams = RunStreams::captured();
    let exit_code = execute(argv, policy, &streams, true);
    CapturedRun {
        exit_code,
        stdout: streams.stdout.bytes(),
        stderr: streams.stderr.bytes(),
    }
}

fn execute<I, T>(argv: I, policy: SessionPolicy, streams: &RunStreams, capture_clap: bool) -> u8
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    install_panic_hook();
    let cli = match cli::Cli::parse_from(argv) {
        Ok(cli) => cli,
        Err(error) => {
            let informational = matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            );
            if capture_clap {
                let rendered = error.render().to_string();
                if informational {
                    streams.out(format_args!("{rendered}"));
                } else {
                    streams.err(format_args!("{rendered}"));
                }
            } else {
                let _ = error.print();
            }
            return if informational { 0 } else { 2 };
        }
    };
    match std::panic::catch_unwind(AssertUnwindSafe(|| run(&cli, policy, streams))) {
        Ok(Ok(code)) => code,
        Ok(Err(message)) => {
            streams.err_line(format_args!("error: {message}"));
            1
        }
        Err(_) => 101,
    }
}

fn run(cli: &cli::Cli, policy: SessionPolicy, streams: &RunStreams) -> Result<u8, String> {
    match &cli.command {
        cli::CliCommand::Build(args) => pipeline::build(args, policy, streams),
        cli::CliCommand::Run(args) => pipeline::run(args, policy, streams),
        cli::CliCommand::Check(args) => pipeline::check(args, policy, streams),
        cli::CliCommand::Expand(args) => pipeline::expand(args, policy, streams),
        cli::CliCommand::Codegen(args) => pipeline::codegen(args, streams),
        cli::CliCommand::Explain(args) => actions::explain(&args.code, streams),
        cli::CliCommand::EmitRuntime(args) => actions::emit_runtime(&args.path),
        cli::CliCommand::Version => actions::version(streams),
    }
}

fn install_panic_hook() {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if info.payload().is::<IcePanic>() {
                return;
            }
            previous(info);
        }));
    });
}
