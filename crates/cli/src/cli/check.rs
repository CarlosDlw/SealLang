//! `seal check`: analyze targets without writing artifacts.

use std::io::{self, IsTerminal, Write as _};
use std::process::ExitCode;

use seal_build::{BuildOptions, Builder, CheckRequest};
use seal_driver::SessionPolicy;
use seal_plan::BuildMode;

use crate::cli::build::{Job, Mode, select_jobs};
use crate::cli::{CheckArgs, Cli, Selection};
use crate::ui;

pub(crate) fn check(cli: &Cli, root: &std::path::Path, args: &CheckArgs) -> ExitCode {
    let project = match crate::cli::load_for_selection(cli, root, &args.selection) {
        Ok(project) => project,
        Err(code) => return code,
    };
    for warning in &project.warnings {
        if !cli.quiet {
            ui::warning(&warning.message);
        }
    }
    let jobs = match select_jobs(&project, &args.selection, Mode::Check) {
        Ok(jobs) => jobs,
        Err(code) => return code,
    };
    let mut extra = Vec::new();
    if args.check_codegen {
        extra.push("--check-codegen".to_owned());
    }
    if let Some(limit) = args.max_errors {
        extra.push("--max-errors".to_owned());
        extra.push(limit.to_string());
    }
    for prefix in &args.remap_path_prefix {
        extra.push("--remap-path-prefix".to_owned());
        extra.push(prefix.clone());
    }
    if args.time_passes {
        extra.push("--time-passes".to_owned());
    }
    check_jobs_with(
        cli,
        &project,
        &jobs,
        &args.selection,
        &extra,
        args.jobs,
        args.no_cache,
        true,
    )
}

/// Checks explicit jobs with the options of `selection`.
///
/// `affected --run` reuses this so both commands share the toolchain check,
/// lockfile preparation, and diagnostic handling.
pub(crate) fn check_jobs(
    cli: &Cli,
    project: &seal_project::Project,
    jobs: &[Job],
    selection: &Selection,
) -> ExitCode {
    check_jobs_with(cli, project, jobs, selection, &[], None, false, true)
}

/// Checks explicit jobs with extra compiler flags.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_jobs_with(
    cli: &Cli,
    project: &seal_project::Project,
    jobs: &[Job],
    selection: &Selection,
    extra: &[String],
    requested_jobs: Option<usize>,
    no_cache: bool,
    announce: bool,
) -> ExitCode {
    let target_triple = selection
        .target_triple
        .clone()
        .unwrap_or_else(|| seal_target::host_triple().as_str().to_owned());
    let toolchain = match crate::cli::build::toolchain_version(project, &target_triple) {
        Ok(toolchain) => toolchain,
        Err(code) => return code,
    };
    if let Err(code) = crate::cli::build::prepare_lockfile(cli, project, &target_triple, selection)
    {
        return code;
    }
    let (budget, parallel) = match crate::cli::resources::resolve_jobs(
        cli,
        requested_jobs,
        seal_resources::Role::Check,
        "E8045",
    ) {
        Ok(value) => value,
        Err(code) => return code,
    };
    ui::verbose(cli, &budget.summary());
    ui::verbose(
        cli,
        &format!(
            "effective jobs: {} (requested {})",
            parallel,
            requested_jobs.unwrap_or_else(|| budget.cpus())
        ),
    );
    let arguments = check_compiler_arguments(cli, extra);
    let mut requests = Vec::with_capacity(jobs.len());
    for job in jobs {
        let target = project
            .execution_target(job.package, &job.target, job.group, None)
            .expect("selection returns existing targets");
        let mut options = crate::cli::build::plan_options(selection, BuildMode::Check, &target);
        options.toolchain = toolchain.clone();
        match crate::cli::build::generator_files(cli, project, job.package, &target, selection) {
            Ok(files) => options.extra_files = files,
            Err(code) => return code,
        }
        requests.push(CheckRequest {
            package: job.package,
            target: job.target.clone(),
            options,
            arguments: arguments.clone(),
        });
    }
    let cache_max_bytes = match crate::cli::config::cache_max_bytes(project) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let session_policy = crate::cli::session::session_policy();
    let options = BuildOptions {
        jobs: parallel,
        memory_budget_bytes: budget.requested_bytes(),
        macro_memory_bytes: cli
            .macro_memory
            .map(|mib| mib.saturating_mul(seal_resources::MIB)),
        session_policy,
        persistent_worker: !no_cache && session_policy == SessionPolicy::Ephemeral,
        use_cache: !no_cache,
        sandbox: seal_sandbox::Sandbox::detect(),
        cache_root: None,
        cache_max_bytes: Some(cache_max_bytes),
        link_args: Vec::new(),
        progress: None,
        remote: None,
        diagnostic_color: crate::cli::build::diagnostic_color(cli.color),
        macro_watchdog_secs: cli.macro_watchdog,
    };
    let report = match Builder::new(project, options).check(&requests) {
        Ok(report) => report,
        Err(error) => return ui::error(error.code(), error.message()),
    };
    let mut failure: Option<u8> = None;
    for target in &report.targets {
        if announce {
            ui::status(
                cli,
                &format!("Checking {} {}", target.package, target.target),
            );
        }
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(&target.stdout);
        let _ = stdout.flush();
        drop(stdout);
        let mut stderr = io::stderr().lock();
        let _ = stderr.write_all(&target.stderr);
        let _ = stderr.flush();
        drop(stderr);
        if target.exit_code != 0 && failure.is_none() {
            failure = Some(target.exit_code);
        }
    }
    failure.map_or(ExitCode::SUCCESS, ExitCode::from)
}

/// Builds the driver options for one check invocation.
fn check_compiler_arguments(cli: &Cli, extra: &[String]) -> Vec<String> {
    let format = match cli.message_format {
        crate::cli::MessageFormat::Human => "human",
        crate::cli::MessageFormat::Json => "json",
    };
    let colored = seal_diagnostics::should_use_color(
        crate::cli::build::diagnostic_color(cli.color),
        io::stderr().is_terminal(),
        |key| std::env::var(key).ok(),
    );
    let mut arguments = vec![
        format!("--error-format={format}"),
        format!("--color={}", if colored { "always" } else { "never" }),
    ];
    arguments.extend(extra.iter().cloned());
    arguments
}
