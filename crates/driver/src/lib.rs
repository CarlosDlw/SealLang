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
mod mono_cache;
mod options;
mod output;
mod pipeline;
mod report;
mod session_cache;
mod stdlib;
mod watchdog;

// The engine and the definition compiler live in their own crates so that the
// language server can drive them without depending on this one. These aliases
// keep the driver's call sites on the shape they already had.
use seal_expansion::doc_text;
use seal_expansion::timings;
pub(crate) use seal_macro_host::{host as macro_host, query_cache, temp};

pub use cli::resources::MACRO_CACHE_DIR_ENV;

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
