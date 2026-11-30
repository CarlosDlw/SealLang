//! `seal`, the project command-line interface.

mod cli;
#[cfg(test)]
mod tests;
mod ui;

use std::process::ExitCode;

fn main() -> ExitCode {
    clap_complete::CompleteEnv::with_factory(cli::command).complete();
    cli::run(std::env::args_os())
}
