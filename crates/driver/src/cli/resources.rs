//! Resource limits the compiler process may use.
//!
//! These flags describe the machine the compilation runs on, not the program:
//! they gate physical admission and never change what the language accepts.

use std::path::PathBuf;

use clap::Args;

use super::values::parse_positive;

/// The most invocations a build expands at the same time by default.
pub(crate) const MAX_MACRO_JOBS: usize = 8;

/// The environment variable that overrides the expansion cache directory.
///
/// A build system that invokes the driver without flags needs one way to place
/// the cache; `off` disables it.
pub const MACRO_CACHE_DIR_ENV: &str = "SEAL_MACRO_CACHE_DIR";

/// Physical limits of one compiler invocation.
#[derive(Clone, Debug, Args)]
pub(crate) struct ResourceArgs {
    /// Memory budget for the compiler process, in MiB.
    ///
    /// The budget bounds memory-heavy concurrency and the default macro memory
    /// cap. The environment variable `SEAL_MEMORY_BUDGET` is used when the
    /// flag is omitted; the flag wins over the environment. Zero is rejected.
    #[arg(
        long = "memory-budget",
        value_name = "MIB",
        value_parser = parse_positive,
        help_heading = "Resources"
    )]
    pub(crate) memory_budget: Option<usize>,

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

    /// Do not read or write the persistent expansion cache.
    ///
    /// The cache only saves work: a build with it and a build without it produce
    /// the same artifacts and the same diagnostics.
    #[arg(long = "no-macro-cache", help_heading = "Resources")]
    pub(crate) no_macro_cache: bool,

    /// MiB the persistent expansion cache may keep, or omitted for 512 MiB.
    ///
    /// A directory larger than this is pruned, oldest entry first. Zero is
    /// rejected.
    #[arg(
        long = "macro-cache-size",
        value_name = "MIB",
        value_parser = parse_positive,
        help_heading = "Resources"
    )]
    pub(crate) macro_cache_size: Option<usize>,

    /// Directory of the persistent expansion cache.
    ///
    /// A bare compiler invocation has no default directory; the project tool
    /// passes the project's `seal/cache/expand` unless `SEAL_MACRO_CACHE_DIR`
    /// names another directory or disables the cache with `off`.
    #[arg(
        long = "macro-cache-dir",
        value_name = "PATH",
        help_heading = "Resources"
    )]
    pub(crate) macro_cache_dir: Option<PathBuf>,
}

impl ResourceArgs {
    /// Returns the memory budget in bytes, or `None` when the flag was omitted.
    pub(crate) fn memory_budget_bytes(&self) -> Option<u64> {
        self.memory_budget
            .map(|mib| (mib as u64).saturating_mul(seal_resources::MIB))
    }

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

    /// Returns the directory of the persistent expansion cache, or `None`.
    ///
    /// `--no-macro-cache` wins over everything else, because a build that asked
    /// not to touch the disk must not touch it. Otherwise the explicit flag, then
    /// the environment. There is no default directory: the cache belongs to a
    /// project, and only the build system knows where that project is, so it is
    /// the caller that names the directory. The environment value `off` disables
    /// the cache, which is how a build system that does not pass flags turns it
    /// off.
    pub(crate) fn macro_cache(&self) -> Option<PathBuf> {
        if self.no_macro_cache {
            return None;
        }
        if let Some(directory) = &self.macro_cache_dir {
            return Some(directory.clone());
        }
        let value = std::env::var_os(MACRO_CACHE_DIR_ENV)?;
        let text = value.to_string_lossy();
        if text == "off" || text == "0" {
            return None;
        }
        Some(PathBuf::from(value))
    }

    /// Returns the bytes of stored expansions the cache may keep.
    ///
    /// The conversion saturates: a value beyond a byte count means "as much as
    /// the disk holds", never a small cap produced by wrapping.
    pub(crate) fn macro_cache_bytes(&self) -> Option<u64> {
        self.macro_cache_size
            .map(|mib| (mib as u64).saturating_mul(1024 * 1024))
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
