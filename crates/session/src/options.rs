//! Compiler options.
//!
//! Every option is either **tracked** (it can change the compiler's output and
//! therefore participates in cache and reproducibility fingerprints) or
//! **untracked** (presentation or bookkeeping only). The split is documented per
//! field and enforced by [`Options::tracked_fingerprint`].

use std::path::PathBuf;

use seal_diagnostics::{ColorChoice, DEFAULT_ERROR_LIMIT};
use seal_hash::{Fingerprint, StableHash, StableHasher};
use seal_target::{TargetSpec, TargetTriple};
use seal_version::{Edition, LanguageVersion};

/// Optimization level.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub enum OptLevel {
    /// No optimization.
    #[default]
    O0,
    /// Basic optimization.
    O1,
    /// Standard optimization.
    O2,
    /// Aggressive optimization.
    O3,
}

impl OptLevel {
    /// Returns `0..=3`.
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::O0 => 0,
            Self::O1 => 1,
            Self::O2 => 2,
            Self::O3 => 3,
        }
    }
}

/// Hashes a lint list as a set, so command-line order cannot change a cache key.
fn hash_lint_names(names: &[String], hasher: &mut StableHasher) {
    let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
    names.sort_unstable();
    names.dedup();
    hasher.write_usize(names.len());
    for name in names {
        name.stable_hash(hasher);
    }
}

/// The macro memory a compiler may use when no flag lowers it.
///
/// Four GiB is the process-wide physical cap (`M_phys`): a chain's declared heap
/// is a language budget, and this is the machine-side admission limit used when
/// a build lowers it deliberately.
pub const DEFAULT_MACRO_MEMORY_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// How many bytes of stored expansions the persistent cache keeps by default.
///
/// The cache holds the result of a run that a second build would otherwise
/// repeat, so it is bounded by the disk, not by the language. A directory over
/// this total is pruned oldest first; the number can never change what an
/// invocation produces.
pub const DEFAULT_MACRO_CACHE_BYTES: u64 = 512 * 1024 * 1024;

/// The share of the physical macro memory the retained table may use.
///
/// Retained records hold an expansion's tokens and provenance, which are a
/// fraction of the memory a run can allocate. Losing one costs a recomputation,
/// never a result, so the table takes an eighth and leaves the rest to the
/// chain that is running.
const RETAINED_HEAP_FRACTION: u64 = 8;

/// The retained-table bound a compiler starts with.
///
/// This is an eighth of [`DEFAULT_MACRO_MEMORY_BYTES`]: 512 MiB. It is a
/// compiler policy, not a language rule, which is why it is not part of a
/// cache key.
pub const DEFAULT_MACRO_RETAINED_BYTES: u64 = DEFAULT_MACRO_MEMORY_BYTES / RETAINED_HEAP_FRACTION;

/// How diagnostics are written.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum ErrorFormat {
    /// Human-readable snippets.
    #[default]
    Human,
    /// Newline-delimited JSON.
    Json,
}

/// Options for one compilation session.
#[derive(Clone, Debug)]
pub struct Options {
    /// Crate name. Tracked: embedded in metadata.
    pub crate_name: Option<String>,
    /// Target triple. Tracked: changes layout and code generation.
    pub target: TargetTriple,
    /// Full target specification for custom, cross, and freestanding targets.
    ///
    /// `None` derives it from `target`. Tracked: every property changes layout,
    /// ABI, or linking.
    pub target_spec: Option<TargetSpec>,
    /// Optimization level. Tracked.
    pub opt_level: OptLevel,
    /// Emit debug information. Tracked.
    pub debug_info: bool,
    /// Language version. Tracked: changes accepted syntax.
    pub language_version: LanguageVersion,
    /// Compatibility edition. Tracked: changes edition-gated semantics.
    pub edition: Edition,
    /// Allow unstable features. Tracked.
    pub allow_unstable: bool,
    /// Lints downgraded to allow. Tracked: changes the diagnostic set.
    pub allow_lints: Vec<String>,
    /// Lints upgraded to deny. Tracked: changes the diagnostic set.
    pub deny_lints: Vec<String>,
    /// `--remap-path-prefix` specifications. Tracked: affects emitted paths.
    pub remap_prefixes: Vec<String>,
    /// Maximum number of errors before emission stops. Tracked only in the sense
    /// that it truncates diagnostics; it does not affect compiled output, but is
    /// included for reproducible diagnostic sets.
    pub max_errors: usize,
    /// Diagnostic format. Untracked: presentation only.
    pub error_format: ErrorFormat,
    /// Color policy. Untracked: presentation only.
    pub color: ColorChoice,
    /// Collect phase timings. Untracked: measurement only.
    pub time_passes: bool,
    /// Collect macro definition and expansion timings. Untracked: measurement
    /// only, and it adds a field to the expansion report without changing what
    /// any phase computes.
    pub macro_timings: bool,
    /// Memory the compiler may use for macro expansion, in bytes.
    ///
    /// This is the physical admission cap (`M_phys`), not a language budget: a
    /// chain that cannot fit alone is `E2335`, a tool guard. Untracked, because
    /// the same program must produce the same artifacts on every machine; the
    /// value can change a diagnostic but cannot change a compiled artifact or a
    /// cache key.
    pub macro_memory_bytes: u64,
    /// Seconds before a watchdog cancels macro expansion, or `None` for no
    /// watchdog.
    ///
    /// The watchdog is a tool guard, not a language rule: it only requests
    /// cooperative cancellation, and the chain reports the same `E2326` it would
    /// report for an explicit cancellation. Untracked, because the same program
    /// must produce the same artifacts whether or not a watchdog is running.
    pub macro_watchdog_secs: Option<u64>,
    /// How many invocations may expand at the same time. Untracked: it changes
    /// the schedule, never the result.
    ///
    /// Expansion is deterministic by construction — each run reads its input, a
    /// frozen program and its own facts — so the count is not part of the build
    /// identity. One means every invocation runs inline.
    pub macro_jobs: usize,
    /// How many workers may check independent bodies at the same time.
    ///
    /// Untracked: each body's diagnostics and alias facts are independent of
    /// the schedule, and results are merged in body order, so the count changes
    /// only how fast borrow checking runs. One means every body is checked
    /// inline on the calling thread.
    pub borrowck_jobs: usize,
    /// The directory of the persistent expansion cache, or `None` for no cache.
    ///
    /// A cache is a tool, not a language rule: every entry is keyed by the
    /// identity of the invocation that produced it, and a hit is a pure
    /// function of that identity, so the directory can never change what a
    /// program means. Untracked for the same reason: two builds that differ
    /// only in whether the cache is on must produce identical artifacts.
    pub macro_cache: Option<PathBuf>,
    /// Bytes of stored expansions the cache keeps before it prunes.
    ///
    /// Untracked: an evicted entry is recomputed to the same value.
    pub macro_cache_bytes: u64,
    /// How the tokens a macro produced report their source position.
    ///
    /// Untracked: it only changes which range a produced token names, never
    /// what a run produces or what the compiler accepts, so two builds that
    /// differ in it emit the same artifact. An editor sets [`MacroSpans::Expansion`]
    /// so generated code occupies a document of its own.
    pub macro_spans: MacroSpans,
    /// Bytes the query database may retain, or `None` to follow the macro cap.
    ///
    /// Untracked: an evicted value is recomputed to the same fingerprint. The
    /// driver sets this from the resolved resource budget so frontend and body
    /// values are bounded by the same policy as the rest of the tool.
    pub query_retained_bytes: Option<u64>,
}

/// Where the tokens a macro produced say they were written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MacroSpans {
    /// The position in the macro body that produced the token.
    ///
    /// This is the build's answer: a diagnostic on generated code points at
    /// the template line that wrote it, and nothing in the output needs a
    /// document that does not exist on disk.
    #[default]
    Template,
    /// A range in a generated file the expansion owns.
    ///
    /// The language server sets this so generated code is an ordinary document:
    /// every span-based feature answers on it without a translation step. The
    /// text of that file is the printed expansion, and each token's range is
    /// where it sits in that text.
    Expansion,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            crate_name: None,
            target: seal_target::host_triple(),
            target_spec: None,
            opt_level: OptLevel::default(),
            debug_info: false,
            language_version: LanguageVersion::CURRENT,
            edition: Edition::CURRENT,
            allow_unstable: false,
            allow_lints: Vec::new(),
            deny_lints: Vec::new(),
            remap_prefixes: Vec::new(),
            max_errors: DEFAULT_ERROR_LIMIT,
            error_format: ErrorFormat::default(),
            color: ColorChoice::default(),
            time_passes: false,
            macro_timings: false,
            macro_memory_bytes: DEFAULT_MACRO_MEMORY_BYTES,
            macro_watchdog_secs: None,
            macro_jobs: 1,
            borrowck_jobs: 1,
            macro_cache: None,
            macro_cache_bytes: DEFAULT_MACRO_CACHE_BYTES,
            macro_spans: MacroSpans::default(),
            query_retained_bytes: None,
        }
    }
}

impl Options {
    /// Returns the bytes of expansion results the memo table may retain.
    ///
    /// The bound follows the physical macro memory so a build that lowers
    /// `--macro-memory` also lowers what the table keeps. It is a policy, not a
    /// language budget: an evicted expansion is recomputed to the same value,
    /// so the number can never change a program's meaning.
    pub const fn macro_retained_bytes(&self) -> u64 {
        self.macro_memory_bytes / RETAINED_HEAP_FRACTION
    }

    /// Returns the bytes the query database may retain for this session.
    pub const fn query_retained_bytes(&self) -> u64 {
        match self.query_retained_bytes {
            Some(bytes) => bytes,
            None => self.macro_retained_bytes(),
        }
    }

    /// Returns a fingerprint of every tracked option.
    ///
    /// Untracked options (format, color, timing) are deliberately excluded: two
    /// runs that differ only in those must produce identical artifacts and cache
    /// keys.
    pub fn tracked_fingerprint(&self) -> Fingerprint {
        let mut hasher = StableHasher::new();
        self.crate_name.stable_hash(&mut hasher);
        self.target_fingerprint().stable_hash(&mut hasher);
        hasher.write_u8(self.opt_level.as_u8());
        self.debug_info.stable_hash(&mut hasher);
        self.language_version.major().stable_hash(&mut hasher);
        self.language_version.minor().stable_hash(&mut hasher);
        self.edition.year().stable_hash(&mut hasher);
        self.allow_unstable.stable_hash(&mut hasher);
        hash_lint_names(&self.allow_lints, &mut hasher);
        hash_lint_names(&self.deny_lints, &mut hasher);
        hasher.write_usize(self.remap_prefixes.len());
        for spec in &self.remap_prefixes {
            spec.stable_hash(&mut hasher);
        }
        self.max_errors.stable_hash(&mut hasher);
        hasher.finish()
    }

    /// Returns a fingerprint of the target triple and every tracked target
    /// property that can change compilation.
    ///
    /// The value is shared by the in-memory query keys and the persistent caches,
    /// so two targets that share a triple but differ in pointer width, data layout,
    /// or C ABI never reuse each other's results.
    pub fn target_fingerprint(&self) -> Fingerprint {
        let mut hasher = StableHasher::new();
        self.target.as_str().stable_hash(&mut hasher);
        if let Some(spec) = &self.target_spec {
            spec.triple().as_str().stable_hash(&mut hasher);
            hasher.write_u8(spec.pointer_width());
            spec.data_layout()
                .unwrap_or_default()
                .stable_hash(&mut hasher);
            hasher.write_u8(match spec.endianness() {
                seal_target::Endianness::Little => 0,
                seal_target::Endianness::Big => 1,
            });
            let abi = spec.c_abi();
            abi.char_signed().stable_hash(&mut hasher);
            abi.long_width().stable_hash(&mut hasher);
            abi.wchar_width().stable_hash(&mut hasher);
            abi.wchar_signed().stable_hash(&mut hasher);
            spec.runtime().as_str().stable_hash(&mut hasher);
            spec.panic().as_str().stable_hash(&mut hasher);
            spec.linker().unwrap_or_default().stable_hash(&mut hasher);
            spec.sysroot()
                .map(|path| path.to_string_lossy())
                .unwrap_or_default()
                .stable_hash(&mut hasher);
            spec.linker_script()
                .map(|path| path.to_string_lossy())
                .unwrap_or_default()
                .stable_hash(&mut hasher);
        } else {
            // A session without an explicit specification still resolves the
            // built-in target from the triple. Include the resolved pointer
            // width so the key matches an equivalent explicit specification.
            let spec = self.target.spec();
            hasher.write_u8(spec.pointer_width());
            spec.data_layout()
                .unwrap_or_default()
                .stable_hash(&mut hasher);
            hasher.write_u8(match spec.endianness() {
                seal_target::Endianness::Little => 0,
                seal_target::Endianness::Big => 1,
            });
            let abi = spec.c_abi();
            abi.char_signed().stable_hash(&mut hasher);
            abi.long_width().stable_hash(&mut hasher);
            abi.wchar_width().stable_hash(&mut hasher);
            abi.wchar_signed().stable_hash(&mut hasher);
        }
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use seal_diagnostics::ColorChoice;
    use seal_hash::StableHash;
    use seal_target::TargetTriple;
    use seal_version::{Edition, LanguageVersion};

    use super::{DEFAULT_MACRO_RETAINED_BYTES, ErrorFormat, OptLevel, Options};

    #[test]
    fn defaults_are_sane() {
        let options = Options::default();
        assert_eq!(options.opt_level, OptLevel::O0);
        assert_eq!(options.error_format, ErrorFormat::Human);
        assert_eq!(options.color, ColorChoice::Auto);
        assert_eq!(options.language_version, LanguageVersion::CURRENT);
        assert_eq!(options.edition, Edition::CURRENT);
        assert!(!options.allow_unstable);
    }

    #[test]
    fn presentation_options_do_not_change_the_tracked_fingerprint() {
        let base = Options::default();
        let mut presentation = base.clone();
        presentation.color = ColorChoice::Never;
        presentation.error_format = ErrorFormat::Json;
        presentation.time_passes = true;
        presentation.macro_timings = true;
        presentation.macro_memory_bytes = 64 * 1024 * 1024;
        presentation.macro_watchdog_secs = Some(30);
        presentation.macro_cache = Some(PathBuf::from("cache"));
        presentation.macro_cache_bytes = 1024;
        assert_eq!(
            base.tracked_fingerprint(),
            presentation.tracked_fingerprint()
        );
    }

    #[test]
    fn the_retained_budget_follows_the_physical_cap() {
        assert_eq!(
            DEFAULT_MACRO_RETAINED_BYTES,
            512 * 1024 * 1024,
            "the default retained table holds an eighth of four GiB"
        );
        let options = Options {
            macro_memory_bytes: 2 * 1024 * 1024 * 1024,
            ..Options::default()
        };
        assert_eq!(options.macro_retained_bytes(), 256 * 1024 * 1024);
    }

    #[test]
    fn tracked_options_change_the_fingerprint() {
        let base = Options::default();

        let mut target = base.clone();
        target.target = TargetTriple::parse("aarch64-unknown-linux-gnu").expect("valid target");
        assert_ne!(base.tracked_fingerprint(), target.tracked_fingerprint());

        let mut opt = base.clone();
        opt.opt_level = OptLevel::O2;
        assert_ne!(base.tracked_fingerprint(), opt.tracked_fingerprint());

        let mut version = base.clone();
        version.language_version = LanguageVersion::new(0, 2);
        assert_ne!(base.tracked_fingerprint(), version.tracked_fingerprint());

        let mut edition = base.clone();
        edition.edition = Edition::new(2029);
        assert_ne!(base.tracked_fingerprint(), edition.tracked_fingerprint());

        let mut remap = base.clone();
        remap.remap_prefixes = vec!["/a=/b".to_owned()];
        assert_ne!(base.tracked_fingerprint(), remap.tracked_fingerprint());

        let mut lints = base.clone();
        lints.deny_lints = vec!["deprecated".to_owned()];
        assert_ne!(base.tracked_fingerprint(), lints.tracked_fingerprint());
    }

    #[test]
    fn target_fingerprint_tracks_pointer_width_and_backend_properties() {
        let wide = Options::default();
        let narrow = Options {
            target: TargetTriple::parse("wasm32-unknown-unknown").expect("valid target"),
            ..Options::default()
        };
        assert_ne!(
            wide.target_fingerprint(),
            narrow.target_fingerprint(),
            "a 32-bit target cannot share a cache identity with a 64-bit target"
        );

        let explicit = Options {
            target_spec: Some(
                seal_target::TargetDefinition {
                    triple: wide.target.as_str().to_owned(),
                    pointer_width: Some(32),
                    ..seal_target::TargetDefinition::default()
                }
                .resolve()
                .expect("the override spec resolves"),
            ),
            ..Options::default()
        };
        assert_ne!(
            wide.target_fingerprint(),
            explicit.target_fingerprint(),
            "a pointer-width override for the same triple is a different target"
        );
    }

    #[test]
    fn lint_order_does_not_change_the_fingerprint() {
        let first = Options {
            allow_lints: vec!["deprecated".to_owned(), "unused_import".to_owned()],
            deny_lints: vec!["unused_import".to_owned(), "deprecated".to_owned()],
            ..Options::default()
        };
        let mut second = first.clone();
        second.allow_lints.reverse();
        second.deny_lints.reverse();
        assert_eq!(first.tracked_fingerprint(), second.tracked_fingerprint());
    }

    #[test]
    fn remap_order_matters() {
        let first = Options {
            remap_prefixes: vec!["/a=/b".to_owned(), "/c=/d".to_owned()],
            ..Options::default()
        };
        let mut second = first.clone();
        second.remap_prefixes.reverse();
        assert_ne!(first.tracked_fingerprint(), second.tracked_fingerprint());
    }

    #[test]
    fn stable_hash_is_reachable_for_options_fields() {
        let mut hasher = seal_hash::StableHasher::new();
        "x".stable_hash(&mut hasher);
        assert_ne!(hasher.finish(), seal_hash::Fingerprint::ZERO);
    }
}
