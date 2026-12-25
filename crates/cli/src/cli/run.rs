//! `seal run`: build one executable through the action cache and run it.

use std::ffi::OsString;
use std::process::{Command, ExitCode};

use seal_build::{BuildOptions, Builder, JobRequest};
use seal_plan::BuildMode;
use seal_project::Project;
use seal_sandbox::Sandbox;

use crate::cli::build::{
    Job, Mode, diagnostic_color, expand_generators, plan_options, prepare_lockfile, select_jobs,
    toolchain_version,
};
use crate::cli::{Cli, RunArgs};
use crate::ui;

pub(crate) fn run(cli: &Cli, root: &std::path::Path, args: &RunArgs) -> ExitCode {
    let project = match crate::cli::load_for_selection(cli, root, &args.selection) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let mut jobs = match select_run_jobs(&project, args) {
        Ok(jobs) => jobs,
        Err(code) => return code,
    };
    if jobs.len() != 1 {
        return ui::error(
            "E8103",
            "`seal run` needs exactly one executable target; select one with `--bin`",
        );
    }
    let job = jobs[0].clone();
    let target = project
        .execution_target(job.package, &job.target, job.group, None)
        .expect("selection returns existing targets");
    if !target.is_runnable() {
        return ui::error(
            "E8103",
            &format!(
                "the target `{}` is not a runnable program; select a bin, example, or generator",
                target.name
            ),
        );
    }
    let triple = args
        .selection
        .target_triple
        .clone()
        .unwrap_or_else(|| seal_target::host_triple().as_str().to_owned());
    let toolchain = match toolchain_version(&project, &triple) {
        Ok(toolchain) => toolchain,
        Err(code) => return code,
    };
    if let Err(code) = prepare_lockfile(cli, &project, &triple, &args.selection) {
        return code;
    }
    expand_generators(&project, &mut jobs);
    let (budget, parallel) = match crate::cli::resources::resolve_jobs(
        cli,
        None,
        seal_resources::Role::Frontend,
        "E8045",
    ) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let remote = match crate::cli::remote::options(cli) {
        Ok(remote) => remote,
        Err(code) => return code,
    };
    let cache_max_bytes = match crate::cli::config::cache_max_bytes(&project) {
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
        persistent_worker: session_policy == seal_driver::SessionPolicy::Ephemeral,
        use_cache: true,
        sandbox: Sandbox::detect(),
        cache_root: None,
        cache_max_bytes: Some(cache_max_bytes),
        link_args: Vec::<OsString>::new(),
        progress: None,
        remote,
        diagnostic_color: diagnostic_color(cli.color),
        macro_watchdog_secs: cli.macro_watchdog,
    };
    let requests: Vec<JobRequest> = jobs
        .iter()
        .map(|job| {
            let target = project
                .execution_target(job.package, &job.target, job.group, None)
                .expect("selection returns existing targets");
            let mut plan = plan_options(&args.selection, BuildMode::Build, &target);
            plan.toolchain = toolchain.clone();
            JobRequest {
                package: job.package,
                target: job.target.clone(),
                options: plan,
            }
        })
        .collect();
    let report = match Builder::new(&project, options).build(&requests) {
        Ok(report) => report,
        Err(error) => return ui::error(error.code(), error.message()),
    };
    crate::cli::build::replay_diagnostics(&report.diagnostics);
    let package = project.package(job.package).name.clone();
    let Some(output) = report
        .outputs
        .iter()
        .find(|output| output.package == package && output.target == job.target)
    else {
        return ui::error(
            "E8010",
            &format!(
                "the compiler succeeded without an artifact path for `{}`",
                job.target
            ),
        );
    };
    ui::verbose(
        cli,
        &format!(
            "running: {} (action {} {})",
            output.path.display(),
            output.key,
            if output.cached {
                "cache hit"
            } else {
                "rebuilt"
            }
        ),
    );
    match Command::new(&output.path).args(&args.program_args).status() {
        Ok(status) => ui::exit_code(status),
        Err(error) => ui::error(
            "E8011",
            &format!("cannot execute `{}`: {error}", output.path.display()),
        ),
    }
}

fn select_run_jobs(project: &Project, args: &RunArgs) -> Result<Vec<Job>, ExitCode> {
    if let Some(name) = &args.bin {
        if !args.selection.targets.is_empty() {
            return Err(ui::error(
                "E8103",
                "`--bin` and an explicit target name cannot be combined",
            ));
        }
        let package = if let Some(package) = &args.selection.package {
            match project.package_by_name(package) {
                Some((index, _)) => index,
                None => {
                    return Err(ui::error(
                        "E8005",
                        &format!("the project has no package named `{package}`"),
                    ));
                }
            }
        } else {
            match project.default_package() {
                Ok(package) => package,
                Err(error) => return Err(ui::error(error.code(), error.message())),
            }
        };
        if project.package(package).target(name).is_none() {
            return Err(ui::error(
                "E8003",
                &format!(
                    "package `{}` has no target `{name}`",
                    project.package(package).name
                ),
            ));
        }
        Ok(vec![Job {
            package,
            target: name.clone(),
            group: false,
        }])
    } else {
        select_jobs(project, &args.selection, Mode::Run)
    }
}
