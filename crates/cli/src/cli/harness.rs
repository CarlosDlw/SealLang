//! Shared build and selection helpers for `seal test` and `seal bench`.

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::Arc;

use seal_build::{BuildOptions, Builder, JobRequest, ProgressEvent};
use seal_manifest::TargetKind;
use seal_plan::BuildMode;
use seal_project::{Project, Target};
use seal_sandbox::Sandbox;
use seal_test::{Executable, Kind, Partition, TestError};

use crate::cli::build::{Job, Mode, plan_options, prepare_lockfile, toolchain_version};
use crate::cli::{Cli, MessageFormat, Selection};
use crate::ui;

/// The target kind a harness is built from.
#[derive(Clone, Copy)]
pub(crate) enum Harness {
    /// `test func` targets.
    Test,
    /// `bench func` targets.
    Bench,
}

impl Harness {
    const fn target_kind(self) -> TargetKind {
        match self {
            Self::Test => TargetKind::Test,
            Self::Bench => TargetKind::Bench,
        }
    }

    const fn mode(self) -> Mode {
        match self {
            Self::Test => Mode::Test,
            Self::Bench => Mode::Bench,
        }
    }

    pub(crate) const fn kind(self) -> Kind {
        match self {
            Self::Test => Kind::Test,
            Self::Bench => Kind::Bench,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Bench => "bench",
        }
    }
}

/// One materialized harness and its optional build index.
struct BuiltHarness {
    path: std::path::PathBuf,
    test_index: Option<Vec<u8>>,
}

/// Builds every selected harness, reusing the action cache unless `no_cache`.
pub(crate) fn build(
    cli: &Cli,
    project: &Project,
    jobs: &[Job],
    selection: &Selection,
    harness: Harness,
    no_cache: bool,
    human: bool,
) -> Result<Vec<Executable>, ExitCode> {
    for job in jobs {
        let target = target(project, job);
        if target.kind != harness.target_kind() {
            return Err(ui::error(
                "E8102",
                &format!("`{}` is not a {} target", target.name, harness.name()),
            ));
        }
    }
    let triple = selection
        .target_triple
        .clone()
        .unwrap_or_else(|| seal_target::host_triple().as_str().to_owned());
    let toolchain = toolchain_version(project, &triple)?;
    prepare_lockfile(cli, project, &triple, selection)?;
    let (budget, parallel) =
        crate::cli::resources::resolve_jobs(cli, None, seal_resources::Role::Frontend, "E8102")?;
    if cli.verbose {
        ui::verbose(cli, &budget.summary());
    }
    let progress = build_progress(cli, human);
    let remote = crate::cli::remote::options(cli)?;
    let macro_memory = if cli.macro_memory.is_some() {
        Some(crate::cli::resources::macro_memory_bytes(cli, &budget))
    } else {
        None
    };
    let cache_max_bytes = crate::cli::config::cache_max_bytes(project)?;
    let session_policy = crate::cli::session::session_policy();
    let options = BuildOptions {
        jobs: parallel,
        memory_budget_bytes: budget.requested_bytes(),
        macro_memory_bytes: macro_memory,
        session_policy,
        persistent_worker: !no_cache && session_policy == seal_driver::SessionPolicy::Ephemeral,
        use_cache: !no_cache,
        sandbox: Sandbox::detect(),
        cache_root: None,
        cache_max_bytes: Some(cache_max_bytes),
        link_args: Vec::new(),
        progress,
        remote,
        diagnostic_color: crate::cli::build::diagnostic_color(cli.color),
        macro_watchdog_secs: cli.macro_watchdog,
    };
    let mut requests = Vec::with_capacity(jobs.len());
    for job in jobs {
        let target = target(project, job);
        let mut options = plan_options(selection, BuildMode::Build, &target);
        options.toolchain = toolchain.clone();
        options.extra_files =
            crate::cli::build::generator_files(cli, project, job.package, &target, selection)?;
        requests.push(JobRequest {
            package: job.package,
            target: job.target.clone(),
            options,
        });
    }
    let report = Builder::new(project, options)
        .build(&requests)
        .map_err(|error| ui::error(error.code(), error.message()))?;
    crate::cli::build::replay_diagnostics(&report.diagnostics);
    let mut outputs: BTreeMap<(String, String), BuiltHarness> = BTreeMap::new();
    for output in &report.outputs {
        outputs.insert(
            (output.package.clone(), output.target.clone()),
            BuiltHarness {
                path: output.path.clone(),
                test_index: output.test_index.clone(),
            },
        );
    }
    let mut executables = Vec::with_capacity(jobs.len());
    for job in jobs {
        let package = &project.package(job.package).name;
        let BuiltHarness { path, test_index } = outputs
            .remove(&(package.clone(), job.target.clone()))
            .ok_or_else(|| {
                ui::error(
                    "E8101",
                    &format!(
                        "the build did not produce a harness for `{package}` target `{}`",
                        job.target
                    ),
                )
            })?;
        if !path.is_file() {
            return Err(ui::error(
                "E8101",
                &format!(
                    "the harness `{}` is missing after the build",
                    path.display()
                ),
            ));
        }
        executables.push(Executable {
            package: package.clone(),
            target: job.target.clone(),
            path,
            kind: harness.kind(),
            test_index,
        });
    }
    Ok(executables)
}

/// Selects the explicit targets for a harness mode.
pub(crate) fn select(
    project: &Project,
    selection: &Selection,
    harness: Harness,
) -> Result<Vec<Job>, ExitCode> {
    crate::cli::build::select_jobs(project, selection, harness.mode())
}

/// Parses a `--partition` value into the runner's stable partition.
pub(crate) fn parse_partition(value: &str) -> Result<Partition, ExitCode> {
    let normalized = if value.contains(':') {
        value.to_owned()
    } else {
        format!("slice:{value}")
    };
    Partition::parse(&normalized).map_err(test_error)
}

/// Converts a runner failure into the CLI diagnostic with its stable code.
pub(crate) fn test_error(error: TestError) -> ExitCode {
    ui::error(error.code(), &error.to_string())
}

fn target(project: &Project, job: &Job) -> Target {
    project
        .execution_target(job.package, &job.target, job.group, None)
        .expect("selection returns existing targets")
}

fn build_progress(cli: &Cli, human: bool) -> Option<Arc<seal_build::ProgressFn>> {
    if !human || cli.quiet || cli.message_format != MessageFormat::Human {
        return None;
    }
    let verbose = cli.verbose;
    Some(Arc::new(move |event: ProgressEvent| match event {
        ProgressEvent::Started { kind, label, .. } => {
            println!("Running {kind} {label}");
        }
        ProgressEvent::Cached { kind, label, .. } => {
            println!("Cached {kind} {label}");
        }
        ProgressEvent::RemoteHit { kind, label, .. } => {
            println!("Remote cached {kind} {label}");
        }
        ProgressEvent::RemoteUnavailable { reason } => {
            eprintln!("warning: remote access disabled: {reason}");
        }
        ProgressEvent::Finished {
            kind,
            label,
            millis,
            ..
        } => {
            if verbose {
                println!("Finished {kind} {label} in {millis} ms");
            }
        }
        ProgressEvent::CacheCorrupt {
            kind,
            label,
            reason,
            key,
        } => {
            eprintln!(
                "warning: discarded the corrupt {kind} cache entry for {label} ({key}): {reason}"
            );
        }
    }))
}
