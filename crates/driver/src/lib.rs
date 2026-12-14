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
mod macro_cache;
mod macro_host;
mod macro_pool;
mod macro_unit;
mod mono_cache;
mod options;
mod output;
mod phase_cache;
mod pipeline;
mod report;
mod session_cache;
mod stdlib;
mod temp;
mod watchdog;

// The engine lives in its own crate so that the language server can drive it
// without depending on this one. These aliases keep the driver's call sites on
// the shape they already had.
use crate::phase_cache as query_cache;
use seal_expansion::EngineContext;
use seal_expansion::doc_text;
use seal_expansion::engine as expansion;
use seal_expansion::input as macro_input;
use seal_expansion::item_source as attribute_source;
use seal_expansion::policy as macro_policy;
use seal_expansion::runtime as expansion_runtime;
use seal_expansion::timings;

/// Returns the engine context a driver phase reads through.
///
/// The session owns the five facts the engine needs — the string table, the
/// source map, the diagnostic context, the target and the options — and this
/// view hands exactly those over. A phase builds it at the call site, so the
/// engine still cannot reach the rest of the build.
pub(crate) fn engine_context(session: &seal_session::Session) -> EngineContext<'_> {
    EngineContext::from_session(session)
}

#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::panic::AssertUnwindSafe;
use std::process::ExitCode;

use seal_diagnostics::IcePanic;

/// Runs `sealc` with the given argv, including the program name.
pub fn run_from<I, T>(argv: I) -> ExitCode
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
            let _ = error.print();
            return if informational {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            };
        }
    };
    match std::panic::catch_unwind(AssertUnwindSafe(|| run(&cli))) {
        Ok(Ok(code)) => code,
        Ok(Err(message)) => {
            eprintln!("error: {message}");
            ExitCode::from(1)
        }
        Err(_) => ExitCode::from(101),
    }
}

fn run(cli: &cli::Cli) -> Result<ExitCode, String> {
    match &cli.command {
        cli::CliCommand::Build(args) => pipeline::build(args),
        cli::CliCommand::Run(args) => pipeline::run(args),
        cli::CliCommand::Check(args) => pipeline::check(args),
        cli::CliCommand::Expand(args) => pipeline::expand(args),
        cli::CliCommand::Codegen(args) => pipeline::codegen(args),
        cli::CliCommand::Explain(args) => actions::explain(&args.code),
        cli::CliCommand::EmitRuntime(args) => actions::emit_runtime(&args.path),
        cli::CliCommand::Version => actions::version(),
    }
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if info.payload().is::<IcePanic>() {
            return;
        }
        previous(info);
    }));
}
