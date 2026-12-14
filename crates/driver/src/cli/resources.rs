//! Resource limits the compiler process may use.
//!
//! These flags describe the machine the compilation runs on, not the program:
//! they gate physical admission and never change what the language accepts.

use clap::Args;

use super::values::parse_positive;

/// The most invocations a build expands at the same time by default.
pub(crate) const MAX_MACRO_JOBS: usize = 8;

/// Physical limits of one compiler invocation.
#[derive(Clone, Debug, Args)]
pub(crate) struct ResourceArgs {
    /// Memory the compiler may use for macro expansion, in MiB.
    ///
    /// A chain that cannot fit alone is `E2335`, a tool guard: the same program
    /// compiles when this cap is higher. Zero is rejected.
    #[arg(
        long = "macro-memory",
        value_name = "MIB",
        value_parser = parse_positive,
        help_heading = "Resources"
    )]
    pub(crate) macro_memory: Option<usize>,

    /// Seconds before macro expansion is cancelled, or omitted for no guard.
    ///
    /// The watchdog only requests cooperative cancellation: a running chain
    /// reports `E2326` at its next step or host call. Zero is rejected.
    #[arg(
        long = "macro-watchdog",
        value_name = "SECONDS",
        value_parser = parse_positive,
        help_heading = "Resources"
    )]
    pub(crate) macro_watchdog: Option<usize>,

    /// Invocations that may expand at the same time, or omitted for the machine's share.
    ///
    /// Expansion is deterministic: the same call produces the same tokens with
    /// one job or with eight. The flag only says how much of the machine the
    /// build may use. Zero is rejected.
    #[arg(
        long = "macro-jobs",
        value_name = "N",
        value_parser = parse_positive,
        help_heading = "Resources"
    )]
    pub(crate) macro_jobs: Option<usize>,
}

impl ResourceArgs {
    /// Returns the physical cap in bytes, or `None` when the flag was omitted.
    ///
    /// The conversion saturates: a value large enough to overflow a byte count
    /// would mean raising the cap, not wrapping to a small one.
    pub(crate) fn macro_memory_bytes(&self) -> Option<u64> {
        self.macro_memory
            .map(|mib| (mib as u64).saturating_mul(1024 * 1024))
    }

    /// Returns the watchdog timeout in seconds, or `None` when it is disabled.
    ///
    /// The conversion saturates for the same reason the memory conversion does:
    /// a value beyond `u64` is still effectively "never time out", not a small
    /// timeout produced by wrapping.
    pub(crate) fn macro_watchdog_secs(&self) -> Option<u64> {
        self.macro_watchdog
            .map(|seconds| u64::try_from(seconds).unwrap_or(u64::MAX))
    }

    /// Returns how many invocations may expand at the same time.
    ///
    /// The default is the machine's share, capped at [`MAX_MACRO_JOBS`]: a build
    /// on a large host should not start thirty threads to expand sixteen macros.
    pub(crate) fn macro_jobs(&self) -> usize {
        self.macro_jobs.unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(1, |count| count.get().min(MAX_MACRO_JOBS))
        })
    }
}
