//! Resource detection and memory-aware job arithmetic.
//!
//! The compiler and project tool run on machines with very different CPU and
//! memory limits. This crate turns the machine's limits and an optional user
//! budget into one [`ResourceBudget`] value that every command shares. The
//! arithmetic is a policy, not a language rule: it changes how many actions run
//! at once, never what a compilation produces.
//!
//! Detection is Linux-first (cgroup v2 limits and `/proc/meminfo`) and falls
//! back to the CPU count on other platforms or when the files are unavailable.
//! Only parsed byte counts cross into the budget; the parsers are public so
//! tests can exercise every limit without touching the host's real limits.

#![warn(missing_docs)]

use std::fmt;

/// One MiB in bytes.
pub const MIB: u64 = 1024 * 1024;

/// One GiB in bytes.
pub const GIB: u64 = 1024 * MIB;

/// Environment variable that names the memory budget in MiB.
///
/// The command-line flag wins over this value; an invalid or zero value is a
/// usage error, never a silent fallback.
pub const MEMORY_BUDGET_ENV: &str = "SEAL_MEMORY_BUDGET";

/// Smallest automatic memory budget: 256 MiB.
pub const MIN_MEMORY_BUDGET_BYTES: u64 = 256 * MIB;

/// Largest retained-query budget: 512 MiB.
pub const MAX_QUERY_RETAINED_BYTES: u64 = 512 * MIB;

/// Largest default macro memory cap: 4 GiB.
pub const MAX_MACRO_MEMORY_BYTES: u64 = 4 * GIB;

/// Smallest default macro memory cap: 256 MiB.
pub const MIN_MACRO_MEMORY_BYTES: u64 = 256 * MIB;

/// The share of the available memory reserved for the OS and other work.
const RESERVE_DIVISOR: u64 = 4;

/// Estimated resident bytes one frontend action needs.
const FRONTEND_BYTES: u64 = 512 * MIB;

/// Estimated resident bytes one check action needs.
const CHECK_BYTES: u64 = 512 * MIB;

/// Estimated resident bytes one code generation action needs.
const CODEGEN_BYTES: u64 = 256 * MIB;

/// Estimated resident bytes one link, native probe, or generator needs.
const LINK_BYTES: u64 = 128 * MIB;

/// Estimated resident bytes one test child needs.
const TEST_CHILD_BYTES: u64 = 128 * MIB;

/// Estimated resident bytes one borrow-check worker needs.
///
/// Workers share the HIR, MIR, and summaries of one frontend and keep only the
/// per-body analyses and captured diagnostics of the body they claim, so the
/// estimate is much smaller than a whole frontend action.
const BORROWCK_BYTES: u64 = 64 * MIB;

/// Fallback memory per CPU when the platform reports no memory size.
const FALLBACK_BYTES_PER_CPU: u64 = 512 * MIB;

/// The smallest per-job estimate used for macro job arithmetic.
const MIN_MACRO_JOB_BYTES: u64 = 64 * MIB;

/// The kind of work whose concurrency a budget bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    /// One frontend compilation (lowering, checking, monomorphization).
    Frontend,
    /// One check action.
    Check,
    /// One code generation unit.
    Codegen,
    /// One link, generator, or native probe action.
    Link,
    /// One isolated test child process.
    TestChild,
    /// One borrow-check worker checking independent bodies of one program.
    Borrowck,
}

impl Role {
    /// Returns the conservative resident-byte estimate for one job.
    pub const fn estimated_bytes(self) -> u64 {
        match self {
            Self::Frontend => FRONTEND_BYTES,
            Self::Check => CHECK_BYTES,
            Self::Codegen => CODEGEN_BYTES,
            Self::Link => LINK_BYTES,
            Self::TestChild => TEST_CHILD_BYTES,
            Self::Borrowck => BORROWCK_BYTES,
        }
    }

    /// Returns the stable spelling used in reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Frontend => "frontend",
            Self::Check => "check",
            Self::Codegen => "codegen",
            Self::Link => "link",
            Self::TestChild => "test",
            Self::Borrowck => "borrowck",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Memory and CPU facts detected from the machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Detected {
    /// Logical CPUs available to this process.
    pub cpus: usize,
    /// Total physical (or cgroup-limited) memory in bytes, if known.
    pub total_bytes: Option<u64>,
    /// Memory currently available for new work in bytes, if known.
    pub available_bytes: Option<u64>,
    /// cgroup v2 hard memory limit in bytes, if finite.
    pub cgroup_limit_bytes: Option<u64>,
    /// cgroup v2 current memory usage in bytes, if known.
    pub cgroup_current_bytes: Option<u64>,
}

impl Detected {
    /// Detects the host facts.
    ///
    /// On Linux this reads `/sys/fs/cgroup/memory.max`,
    /// `/sys/fs/cgroup/memory.current`, and `/proc/meminfo`. Missing files are
    /// normal (containers, other platforms) and simply leave that fact `None`.
    ///
    /// The result is sampled once per process. `MemAvailable` and cgroup usage
    /// change continuously, and a moving automatic budget would change the
    /// derived macro cap between requests, defeating persistent session reuse
    /// and making one watch or build loop behave differently on each step.
    pub fn detect() -> Self {
        static DETECTED: std::sync::OnceLock<Detected> = std::sync::OnceLock::new();
        *DETECTED.get_or_init(Self::probe)
    }

    fn probe() -> Self {
        let cpus = std::thread::available_parallelism()
            .map(|value| value.get())
            .unwrap_or(1)
            .max(1);
        let (total_bytes, available_bytes) = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .map_or((None, None), |text| parse_meminfo(&text));
        let cgroup_limit_bytes = std::fs::read_to_string("/sys/fs/cgroup/memory.max")
            .ok()
            .and_then(|text| parse_cgroup_limit(&text));
        let cgroup_current_bytes = std::fs::read_to_string("/sys/fs/cgroup/memory.current")
            .ok()
            .and_then(|text| parse_plain_bytes(&text));
        Self {
            cpus,
            total_bytes,
            available_bytes,
            cgroup_limit_bytes,
            cgroup_current_bytes,
        }
    }

    /// Returns the usable memory the automatic budget is based on.
    ///
    /// When available memory is known it is used instead of total memory, so a
    /// busy machine yields a smaller automatic budget. A finite cgroup limit
    /// caps the result by its remaining headroom. Without any memory fact the
    /// fallback is [`FALLBACK_BYTES_PER_CPU`] for each detected CPU.
    pub fn usable_memory_bytes(&self) -> u64 {
        let base = self
            .available_bytes
            .or(self.total_bytes)
            .unwrap_or_else(|| self.cpus.max(1) as u64 * FALLBACK_BYTES_PER_CPU);
        let cgroup = match (self.cgroup_limit_bytes, self.cgroup_current_bytes) {
            (Some(limit), Some(current)) => Some(limit.saturating_sub(current)),
            (Some(limit), None) => Some(limit),
            (None, _) => None,
        };
        cgroup.map_or(base, |headroom| base.min(headroom))
    }
}

/// Where the memory budget came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetOrigin {
    /// The `--memory-budget` command-line flag.
    Flag,
    /// The `SEAL_MEMORY_BUDGET` environment variable.
    Environment,
    /// Detection from the machine limits.
    Automatic,
}

impl BudgetOrigin {
    /// Returns the stable spelling used in reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::Environment => "environment",
            Self::Automatic => "automatic",
        }
    }
}

/// A rejected budget request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BudgetError {
    /// The flag or environment value was zero.
    Zero,
    /// The environment value was not a positive MiB integer.
    InvalidEnvironment(String),
}

impl fmt::Display for BudgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zero => f.write_str("the memory budget must be at least one MiB"),
            Self::InvalidEnvironment(value) => write!(
                f,
                "{MEMORY_BUDGET_ENV} must be a positive number of MiB, but found `{value}`"
            ),
        }
    }
}

impl std::error::Error for BudgetError {}

/// One resolved memory budget and the limits behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceBudget {
    memory_bytes: u64,
    cpus: usize,
    detected: Detected,
    origin: BudgetOrigin,
    requested_bytes: Option<u64>,
}

impl ResourceBudget {
    /// Resolves a flag value, then the environment, then detection.
    ///
    /// `requested_bytes` is the already-parsed flag value; `environment` is the
    /// raw `SEAL_MEMORY_BUDGET` value in MiB. An invalid or zero value is an
    /// error, not a fallback, so a typo never silently changes a build's
    /// resource policy.
    pub fn resolve(
        requested_bytes: Option<u64>,
        environment: Option<&str>,
        detected: Detected,
    ) -> Result<Self, BudgetError> {
        if let Some(bytes) = requested_bytes {
            if bytes == 0 {
                return Err(BudgetError::Zero);
            }
            return Ok(Self::fixed(bytes, detected, BudgetOrigin::Flag));
        }
        if let Some(value) = environment.map(str::trim).filter(|value| !value.is_empty()) {
            let mib = value
                .parse::<u64>()
                .ok()
                .filter(|mib| *mib > 0)
                .ok_or_else(|| BudgetError::InvalidEnvironment(value.to_owned()))?;
            return Ok(Self::fixed(
                mib.saturating_mul(MIB),
                detected,
                BudgetOrigin::Environment,
            ));
        }
        Ok(Self::automatic(detected))
    }

    /// Resolves the budget with no flag or environment request.
    pub fn automatic(detected: Detected) -> Self {
        let usable = detected.usable_memory_bytes();
        let budget = usable.saturating_mul(RESERVE_DIVISOR - 1) / RESERVE_DIVISOR;
        Self {
            memory_bytes: budget.max(MIN_MEMORY_BUDGET_BYTES),
            cpus: detected.cpus.max(1),
            detected,
            origin: BudgetOrigin::Automatic,
            requested_bytes: None,
        }
    }

    /// Detects the host and returns its automatic budget.
    pub fn detect() -> Self {
        Self::automatic(Detected::detect())
    }

    /// Creates a budget from an already resolved byte count.
    pub fn fixed(bytes: u64, detected: Detected, origin: BudgetOrigin) -> Self {
        Self {
            memory_bytes: bytes.max(1),
            cpus: detected.cpus.max(1),
            detected,
            origin,
            requested_bytes: (origin != BudgetOrigin::Automatic).then_some(bytes),
        }
    }

    /// Returns the resolved memory budget in bytes.
    pub const fn memory_bytes(&self) -> u64 {
        self.memory_bytes
    }

    /// Returns the resolved memory budget in whole MiB.
    pub const fn memory_mib(&self) -> u64 {
        self.memory_bytes / MIB
    }

    /// Returns the detected CPU count.
    pub const fn cpus(&self) -> usize {
        self.cpus
    }

    /// Returns the detected machine facts.
    pub const fn detected(&self) -> Detected {
        self.detected
    }

    /// Returns where the budget came from.
    pub const fn origin(&self) -> BudgetOrigin {
        self.origin
    }

    /// Returns the explicitly requested budget in bytes, if any.
    pub const fn requested_bytes(&self) -> Option<u64> {
        self.requested_bytes
    }

    /// Returns the effective job count for one role.
    ///
    /// The requested count is a ceiling. The result is never above it, never
    /// above the detected CPU count, and never above what the budget can hold
    /// at the role's resident-byte estimate. It is always at least one: a
    /// budget too small for even one estimate runs one job and reports the
    /// budget honestly.
    pub fn effective_jobs(&self, requested: usize, role: Role) -> usize {
        let by_cpu = self.cpus.max(1);
        let by_memory = (self.memory_bytes / role.estimated_bytes().max(1)).max(1);
        let by_memory = usize::try_from(by_memory).unwrap_or(usize::MAX);
        requested.max(1).min(by_cpu).min(by_memory)
    }

    /// Returns the safe default macro memory cap for this budget.
    ///
    /// The default is half the budget, clamped to
    /// `[256 MiB, 4 GiB]`. It never exceeds the budget itself: on a machine or
    /// configuration with a tiny explicit budget, the cap follows the budget
    /// instead of advertising a limit the process cannot afford.
    pub fn macro_default_bytes(&self) -> u64 {
        let half = self.memory_bytes / 2;
        half.clamp(MIN_MACRO_MEMORY_BYTES, MAX_MACRO_MEMORY_BYTES)
            .min(self.memory_bytes)
    }

    /// Returns the effective macro memory cap, honoring an explicit value.
    pub fn macro_effective_bytes(&self, explicit: Option<u64>) -> u64 {
        explicit.unwrap_or_else(|| self.macro_default_bytes())
    }

    /// Returns the bytes the query database may retain for this budget.
    ///
    /// The retained table keeps frontend and body query values across requests
    /// in persistent sessions. It is half the budget, capped at
    /// [`MAX_QUERY_RETAINED_BYTES`], so lowering `--memory-budget` lowers what
    /// the session keeps without tying query retention to the macro cap.
    pub const fn query_retained_bytes(&self) -> u64 {
        let half = self.memory_bytes / 2;
        if half < MAX_QUERY_RETAINED_BYTES {
            half
        } else {
            MAX_QUERY_RETAINED_BYTES
        }
    }

    /// Returns the effective macro job count.
    ///
    /// A macro job is bounded by the CPU count and by how many full macro
    /// memory caps fit in the budget. An explicit job count is a ceiling, like
    /// `--jobs`.
    pub fn effective_macro_jobs(&self, requested: usize, macro_memory_bytes: u64) -> usize {
        let per_job = macro_memory_bytes.max(MIN_MACRO_JOB_BYTES);
        let by_memory = (self.memory_bytes / per_job).max(1);
        let by_memory = usize::try_from(by_memory).unwrap_or(usize::MAX);
        requested.max(1).min(self.cpus.max(1)).min(by_memory)
    }

    /// Returns a short report of the budget and detected limits.
    pub fn summary(&self) -> String {
        let detected = self.detected;
        let total = detected.total_bytes.map_or_else(
            || "unknown".to_owned(),
            |bytes| format!("{} MiB", bytes / MIB),
        );
        format!(
            "memory budget {} MiB ({}), detected cpus {}, detected memory {total}",
            self.memory_mib(),
            self.origin.as_str(),
            self.cpus
        )
    }
}

impl Default for ResourceBudget {
    fn default() -> Self {
        Self::detect()
    }
}

/// Parses `MemTotal` and `MemAvailable` from `/proc/meminfo`.
///
/// Values are in KiB in the file and returned as bytes.
pub fn parse_meminfo(text: &str) -> (Option<u64>, Option<u64>) {
    let mut total = None;
    let mut available = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        let Some(value) = parts.next().and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        match name.trim_end_matches(':') {
            "MemTotal" => total = Some(value.saturating_mul(1024)),
            "MemAvailable" => available = Some(value.saturating_mul(1024)),
            _ => {}
        }
    }
    (total, available)
}

/// Parses a cgroup v2 `memory.max` value.
///
/// `max` means unlimited and returns `None`.
pub fn parse_cgroup_limit(text: &str) -> Option<u64> {
    parse_plain_bytes(text)
}

fn parse_plain_bytes(text: &str) -> Option<u64> {
    let value = text.trim();
    if value.is_empty() || value == "max" {
        return None;
    }
    value.parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::{
        BudgetError, BudgetOrigin, Detected, MAX_QUERY_RETAINED_BYTES, MIB,
        MIN_MEMORY_BUDGET_BYTES, ResourceBudget, Role, parse_cgroup_limit, parse_meminfo,
    };

    fn detected(cpus: usize, total_mib: u64, available_mib: u64) -> Detected {
        Detected {
            cpus,
            total_bytes: Some(total_mib * MIB),
            available_bytes: Some(available_mib * MIB),
            cgroup_limit_bytes: None,
            cgroup_current_bytes: None,
        }
    }

    #[test]
    fn parses_meminfo_in_bytes() {
        let text = "MemTotal:        3880000 kB\nMemFree:          100000 kB\nMemAvailable:    2500000 kB\n";
        assert_eq!(
            parse_meminfo(text),
            (Some(3_880_000 * 1024), Some(2_500_000 * 1024))
        );
    }

    #[test]
    fn parses_cgroup_limits_and_unlimited() {
        assert_eq!(parse_cgroup_limit("max\n"), None);
        assert_eq!(parse_cgroup_limit(" 1073741824 \n"), Some(1_073_741_824));
        assert_eq!(parse_cgroup_limit("not-a-number"), None);
    }

    #[test]
    fn automatic_budget_reserves_a_quarter_and_has_a_floor() {
        let budget = ResourceBudget::automatic(detected(4, 4096, 2048));
        assert_eq!(budget.origin(), BudgetOrigin::Automatic);
        assert_eq!(budget.memory_bytes(), 1536 * MIB);
        assert_eq!(budget.cpus(), 4);

        let tiny = Detected {
            cpus: 2,
            available_bytes: Some(128 * MIB),
            ..Detected::default()
        };
        let budget = ResourceBudget::automatic(tiny);
        assert_eq!(budget.memory_bytes(), MIN_MEMORY_BUDGET_BYTES);
    }

    #[test]
    fn cgroup_headroom_caps_the_usable_memory() {
        let facts = Detected {
            cpus: 4,
            total_bytes: Some(8192 * MIB),
            available_bytes: Some(7000 * MIB),
            cgroup_limit_bytes: Some(1024 * MIB),
            cgroup_current_bytes: Some(512 * MIB),
        };
        assert_eq!(facts.usable_memory_bytes(), 512 * MIB);
        let budget = ResourceBudget::automatic(facts);
        assert_eq!(budget.memory_bytes(), 384 * MIB);
    }

    #[test]
    fn fallback_uses_the_cpu_count_when_memory_is_unknown() {
        let facts = Detected {
            cpus: 2,
            ..Detected::default()
        };
        assert_eq!(facts.usable_memory_bytes(), 1024 * MIB);
        let budget = ResourceBudget::automatic(facts);
        assert_eq!(budget.memory_bytes(), 768 * MIB);
    }

    #[test]
    fn flag_wins_over_environment_and_invalid_values_are_rejected() {
        let facts = detected(4, 8192, 8192);
        let budget = ResourceBudget::resolve(Some(512 * MIB), Some("not-a-number"), facts)
            .expect("the flag wins");
        assert_eq!(budget.origin(), BudgetOrigin::Flag);
        assert_eq!(budget.memory_bytes(), 512 * MIB);

        let budget = ResourceBudget::resolve(None, Some("1024"), facts).expect("valid env");
        assert_eq!(budget.origin(), BudgetOrigin::Environment);
        assert_eq!(budget.memory_bytes(), 1024 * MIB);

        assert_eq!(
            ResourceBudget::resolve(Some(0), None, facts),
            Err(BudgetError::Zero)
        );
        assert_eq!(
            ResourceBudget::resolve(None, Some("0"), facts),
            Err(BudgetError::InvalidEnvironment("0".to_owned()))
        );
        assert_eq!(
            ResourceBudget::resolve(None, Some("1G"), facts),
            Err(BudgetError::InvalidEnvironment("1G".to_owned()))
        );
    }

    #[test]
    fn effective_jobs_are_bounded_by_cpu_memory_and_request() {
        let facts = detected(4, 2048, 2048);
        let budget = ResourceBudget::resolve(Some(1024 * MIB), None, facts).expect("budget");
        assert_eq!(budget.effective_jobs(8, Role::Frontend), 2);
        assert_eq!(budget.effective_jobs(1, Role::Frontend), 1);
        assert_eq!(budget.effective_jobs(8, Role::Codegen), 4);
        assert_eq!(budget.effective_jobs(8, Role::TestChild), 4);
        assert_eq!(budget.effective_jobs(0, Role::Link), 1);
        assert_eq!(budget.effective_jobs(8, Role::Borrowck), 4);
        assert_eq!(budget.effective_jobs(0, Role::Borrowck), 1);
    }

    #[test]
    fn macro_default_and_effective_jobs_follow_the_budget() {
        let facts = detected(8, 8192, 8192);
        let budget = ResourceBudget::resolve(Some(1024 * MIB), None, facts).expect("budget");
        assert_eq!(budget.macro_default_bytes(), 512 * MIB);
        assert_eq!(budget.macro_effective_bytes(Some(128 * MIB)), 128 * MIB);
        assert_eq!(
            budget.effective_macro_jobs(8, budget.macro_default_bytes()),
            2
        );
        assert_eq!(budget.effective_macro_jobs(1, 128 * MIB), 1);

        let large = ResourceBudget::resolve(Some(64 * 1024 * MIB), None, facts).expect("budget");
        assert_eq!(large.macro_default_bytes(), 4 * 1024 * MIB);

        let tiny = ResourceBudget::resolve(Some(128 * MIB), None, facts).expect("budget");
        assert_eq!(tiny.macro_default_bytes(), 128 * MIB);
    }

    #[test]
    fn query_retention_is_half_the_budget_with_a_ceiling() {
        let facts = detected(8, 8192, 8192);
        let small = ResourceBudget::resolve(Some(256 * MIB), None, facts).expect("budget");
        assert_eq!(small.query_retained_bytes(), 128 * MIB);
        let large = ResourceBudget::resolve(Some(64 * 1024 * MIB), None, facts).expect("budget");
        assert_eq!(large.query_retained_bytes(), MAX_QUERY_RETAINED_BYTES);
    }

    #[test]
    fn summary_names_the_budget_and_origin() {
        let facts = detected(4, 4096, 2048);
        let budget = ResourceBudget::resolve(Some(256 * MIB), None, facts).expect("budget");
        let summary = budget.summary();
        assert!(summary.contains("256 MiB"));
        assert!(summary.contains("flag"));
        assert!(summary.contains("cpus 4"));
    }
}
