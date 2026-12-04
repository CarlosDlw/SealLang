//! `seal expand`: print the expansion records of the selected targets.
//!
//! The command is project-aware only for selection: it resolves the package and
//! target, writes the same compile plan the compiler consumes, and lets the
//! compiler print the records, so both command lines show identical output.

use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_plan::BuildMode;

use crate::cli::build::{Job, Mode, plan_options, select_jobs};
use crate::cli::{ColorChoice, ExpandArgs, MessageFormat};
use crate::ui;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Prints the expansion records of every selected target.
pub(crate) fn expand(cli: &crate::cli::Cli, root: &std::path::Path, args: &ExpandArgs) -> ExitCode {
    let project = match crate::cli::load_for_selection(cli, root, &args.selection) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let jobs = match select_jobs(&project, &args.selection, Mode::Check) {
        Ok(jobs) => jobs,
        Err(code) => return code,
    };
    for job in &jobs {
        if let Err(code) = expand_job(cli, &project, job, &args.selection, args.json, args.trace) {
            return code;
        }
    }
    ExitCode::SUCCESS
}

/// Expands one target through the compiler.
fn expand_job(
    cli: &crate::cli::Cli,
    project: &seal_project::Project,
    job: &Job,
    selection: &crate::cli::Selection,
    json: bool,
    trace: bool,
) -> Result<(), ExitCode> {
    let target = project
        .package(job.package)
        .target(&job.target)
        .ok_or_else(|| {
            ui::error(
                "E8091",
                &format!(
                    "the package `{}` has no target named `{}`",
                    project.package(job.package).name,
                    job.target
                ),
            )
        })?;
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let plan_path = std::env::temp_dir().join(format!(
        "seal-expand-{}-{sequence}.plan.json",
        std::process::id()
    ));
    let options = plan_options(selection, BuildMode::Check, target);
    let plan = project
        .compile_plan(job.package, &job.target, &options)
        .map_err(|error| ui::error(error.code(), error.message()))?;
    plan.write(&plan_path)
        .map_err(|error| ui::error(error.code(), error.message()))?;
    let mut arguments = vec![
        "sealc".to_owned(),
        "expand".to_owned(),
        "--plan-file".to_owned(),
        plan_path.display().to_string(),
    ];
    if json {
        arguments.push("--json".to_owned());
    }
    if trace {
        arguments.push("--trace".to_owned());
    }
    if cli.message_format == MessageFormat::Json {
        arguments.push("--error-format=json".to_owned());
    }
    arguments.push(format!(
        "--color={}",
        match cli.color {
            ColorChoice::Auto => "auto",
            ColorChoice::Always => "always",
            ColorChoice::Never => "never",
        }
    ));
    let status = seal_driver::run_from(arguments);
    let _ = std::fs::remove_file(&plan_path);
    if status == ExitCode::SUCCESS {
        Ok(())
    } else {
        Err(status)
    }
}
