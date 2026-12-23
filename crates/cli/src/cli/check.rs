//! `seal check`: analyze targets without writing artifacts.

use std::process::ExitCode;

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
    let extra = if args.check_codegen {
        vec!["--check-codegen".to_owned()]
    } else {
        Vec::new()
    };
    check_jobs_with(cli, &project, &jobs, &args.selection, &extra, true)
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
    check_jobs_with(cli, project, jobs, selection, &[], true)
}

/// Checks explicit jobs with extra compiler flags.
pub(crate) fn check_jobs_with(
    cli: &Cli,
    project: &seal_project::Project,
    jobs: &[Job],
    selection: &Selection,
    extra: &[String],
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
    let budget = match crate::cli::resources::resolve_budget(cli) {
        Ok(budget) => budget,
        Err(code) => return code,
    };
    ui::verbose(cli, &budget.summary());
    for job in jobs {
        let target = project
            .package(job.package)
            .target(&job.target)
            .expect("selection returns existing targets");
        let mut options = crate::cli::build::plan_options(selection, BuildMode::Check, target);
        options.toolchain = toolchain.clone();
        match crate::cli::build::generator_files(cli, project, job.package, &job.target, selection)
        {
            Ok(files) => options.extra_files = files,
            Err(code) => return code,
        }
        let plan = match project.compile_plan(job.package, &job.target, &options) {
            Ok(plan) => plan,
            Err(error) => return ui::error(error.code(), error.message()),
        };
        if announce {
            ui::status(
                cli,
                &format!(
                    "Checking {} {}",
                    project.package(job.package).name,
                    job.target
                ),
            );
        }
        if let Err(code) =
            crate::cli::build::run_plan(cli, project, &plan, Mode::Check, "obj", &[], extra)
        {
            return code;
        }
    }
    ExitCode::SUCCESS
}
