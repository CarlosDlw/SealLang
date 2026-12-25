//! Hidden `seal worker` command: runs the project compiler worker server.
//!
//! The client in `seal_driver::worker` starts this command with its standard
//! streams closed. It is hidden from help, completions, and the manual page.

use std::process::ExitCode;
use std::time::Duration;

use crate::cli::WorkerArgs;

pub(crate) fn run(args: &WorkerArgs) -> ExitCode {
    match seal_driver::worker::serve(&args.state_dir, Duration::from_secs(args.idle_seconds)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
