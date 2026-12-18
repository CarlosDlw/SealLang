//! Command line entry point of `seal-lsp-bench`.

use std::io::Write;
use std::process::ExitCode;

use seal_lsp_bench::scenarios::{HELP, Options, run};

fn main() -> ExitCode {
    let options = match Options::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) if message == HELP => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "\n{message}");
            return ExitCode::from(2);
        }
    };
    let stdout = std::io::stdout();
    let mut writer = std::io::BufWriter::new(stdout.lock());
    match run(&options, &mut writer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writer.flush();
            let _ = writeln!(std::io::stderr(), "seal-lsp-bench: {error}");
            ExitCode::FAILURE
        }
    }
}
