//! Informational actions: they print and exit without compiling anything.

use std::path::Path;

use seal_target::host_triple;
use seal_version::LanguageVersion;

use crate::streams::RunStreams;

/// Prints the explanation for `code` and reports success.
pub(crate) fn explain(code: &str, streams: &RunStreams) -> Result<u8, String> {
    if let Some(explanation) = seal_error_codes::explain(code) {
        streams.out(format_args!("{explanation}"));
        return Ok(0);
    }
    // A lint is a named policy rather than a code, so it lives in the
    // diagnostics registry; one command explains both.
    match seal_diagnostics::explain_lint(code) {
        Some(explanation) => {
            streams.out(format_args!("{explanation}"));
            Ok(0)
        }
        None => Err(format!("unknown error code or lint `{code}`")),
    }
}

/// Prints the compiler version, language version, and host triple.
pub(crate) fn version(streams: &RunStreams) -> Result<u8, String> {
    streams.out_line(format_args!("sealc {}", env!("CARGO_PKG_VERSION")));
    streams.out_line(format_args!("language: {}", LanguageVersion::CURRENT));
    streams.out_line(format_args!("host: {}", host_triple()));
    Ok(0)
}

/// Writes the embedded runtime archive to `path`.
pub(crate) fn emit_runtime(path: &Path) -> Result<u8, String> {
    seal_fs::write_atomic(path, seal_codegen::runtime_archive())
        .map_err(|error| format!("cannot write runtime archive `{}`: {error}", path.display()))?;
    Ok(0)
}
