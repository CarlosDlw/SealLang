//! Resource budget resolution for project commands.
//!
//! Every command resolves the same `--memory-budget` / `SEAL_MEMORY_BUDGET` /
//! detection precedence through this module and passes the result to the
//! builder or test runner. `--jobs` is a ceiling: the effective count may be
//! lower when the budget cannot hold that many jobs at the role's estimate.

use std::process::ExitCode;

use seal_resources::{Detected, MEMORY_BUDGET_ENV, MIB, ResourceBudget, Role};

use crate::cli::Cli;
use crate::ui;

/// Resolves the memory budget, mapping validation failures to a build-option
/// error.
pub(crate) fn resolve_budget(cli: &Cli) -> Result<ResourceBudget, ExitCode> {
    let environment = std::env::var(MEMORY_BUDGET_ENV).ok();
    let requested = cli.memory_budget.map(|mib| mib.saturating_mul(MIB));
    ResourceBudget::resolve(requested, environment.as_deref(), Detected::detect())
        .map_err(|error| ui::error("E8045", &error.to_string()))
}

/// Resolves a job ceiling and returns the budget with the effective job count.
///
/// `zero_code` is the stable code the command already uses for `--jobs 0`.
/// An explicit request below the ceiling produces one warning on stderr; a
/// default count reduced by the budget is reported only through verbose output
/// and `seal config`.
pub(crate) fn resolve_jobs(
    cli: &Cli,
    requested: Option<usize>,
    role: Role,
    zero_code: &'static str,
) -> Result<(ResourceBudget, usize), ExitCode> {
    let budget = resolve_budget(cli)?;
    let ceiling = match requested {
        Some(0) => return Err(ui::error(zero_code, "`--jobs` must be at least one")),
        Some(jobs) => jobs,
        None => budget.cpus(),
    };
    let effective = budget.effective_jobs(ceiling, role);
    if requested.is_some() && effective < ceiling {
        ui::warning(&format!(
            "requested {ceiling} job(s), but the memory budget allows {effective}; using {effective}"
        ));
    }
    Ok((budget, effective))
}

/// Returns the explicit macro memory cap or the budget-derived default.
pub(crate) fn macro_memory_bytes(cli: &Cli, budget: &ResourceBudget) -> u64 {
    budget.macro_effective_bytes(cli.macro_memory.map(|mib| mib.saturating_mul(MIB)))
}
