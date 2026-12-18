use std::ffi::OsString;
use std::path::PathBuf;

/// The command line of the server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Args {
    /// Where to append logs. `None` logs to stderr.
    pub log_file: Option<PathBuf>,
    /// The maximum log level to write.
    pub log_level: crate::logging::Level,
    /// The analysis pool size. `None` uses the machine default.
    pub threads: Option<usize>,
    /// Whether detailed per-request stage traces are logged.
    pub metrics_trace: bool,
}

impl Args {
    /// Parses the arguments after the program name.
    pub(crate) fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut parsed = Self {
            log_level: crate::logging::Level::Info,
            ..Self::default()
        };
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let text = argument
                .to_str()
                .ok_or_else(|| format!("argument is not valid UTF-8: {argument:?}"))?;
            match text {
                "--stdio" => {}
                "--log-file" => {
                    let value = arguments.next().ok_or("--log-file needs a path")?;
                    parsed.log_file = Some(PathBuf::from(value));
                }
                "--log-level" => {
                    let value = arguments.next().ok_or("--log-level needs a value")?;
                    let value = value.to_str().ok_or("--log-level is not valid UTF-8")?;
                    parsed.log_level = crate::logging::Level::parse(value)
                        .ok_or_else(|| format!("unknown log level `{value}`"))?;
                }
                "--metrics-trace" => parsed.metrics_trace = true,
                "--threads" => {
                    let value = arguments.next().ok_or("--threads needs a count")?;
                    let count: usize = value
                        .to_str()
                        .ok_or("--threads is not valid UTF-8")?
                        .parse()
                        .map_err(|_| "--threads needs a positive integer".to_owned())?;
                    if count == 0 {
                        return Err("--threads must be at least 1".to_owned());
                    }
                    parsed.threads = Some(count);
                }
                "--version" | "-V" => return Err(VERSION_MARKER.to_owned()),
                "--help" | "-h" => return Err(HELP_MARKER.to_owned()),
                other => return Err(format!("unknown argument `{other}`; try --help")),
            }
        }
        Ok(parsed)
    }
}

/// The marker returned when the user asks for help.
pub(crate) const HELP_MARKER: &str = "help";
/// The marker returned when the user asks for the version.
pub(crate) const VERSION_MARKER: &str = "version";

/// The help text printed by `--help`.
pub(crate) const HELP: &str = "\
seal-lsp — the Seal language server

Usage: seal-lsp [--stdio] [options]

Options:
  --stdio                 Communicate over stdin/stdout (the only transport)
  --log-file <path>       Append logs to <path> instead of stderr
  --log-level <level>     error, warn, info, debug, or off (default: info)
  --metrics-trace         Log bounded per-request stage traces at debug level
  --threads <n>           Analysis workers (default: one less than the cores, 2..=8)
  -V, --version           Print the version
  -h, --help              Print this help
";

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::{Args, HELP_MARKER, VERSION_MARKER};
    use crate::logging::Level;

    fn parse(arguments: &[&str]) -> Result<Args, String> {
        Args::parse(arguments.iter().map(OsString::from))
    }

    #[test]
    fn parses_the_supported_flags() {
        let args = parse(&[
            "--stdio",
            "--log-file",
            "/tmp/seal.log",
            "--log-level",
            "debug",
            "--threads",
            "3",
            "--metrics-trace",
        ])
        .expect("arguments are valid");
        assert_eq!(args.log_file, Some(PathBuf::from("/tmp/seal.log")));
        assert_eq!(args.log_level, Level::Debug);
        assert_eq!(args.threads, Some(3));
        assert!(args.metrics_trace);
    }

    #[test]
    fn rejects_unknown_and_incomplete_arguments() {
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["--log-file"]).is_err());
        assert!(parse(&["--threads", "0"]).is_err());
        assert!(parse(&["--log-level", "loud"]).is_err());
    }

    #[test]
    fn help_and_version_are_markers() {
        assert_eq!(parse(&["--help"]), Err(HELP_MARKER.to_owned()));
        assert_eq!(parse(&["--version"]), Err(VERSION_MARKER.to_owned()));
    }
}
