//! `seal-lsp` — the Seal language server.
//!
//! The process owns the protocol stream, the main loop, and the analysis pool.
//! Every other crate is unaware of the wire: `seal-lsp` converts editor values
//! to and from `seal-ide` values and is the only place that reads stdin or
//! writes stdout.

mod args;
mod capabilities;
mod convert;
mod logging;
mod server;
mod sync;

use std::process::ExitCode;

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
