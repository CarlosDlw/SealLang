//! `seal build` and the shared plan runner.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_build::{BuildOptions, Builder, JobRequest, ProgressEvent};
use seal_manifest::TargetKind;
use seal_plan::{BuildMode, CompilePlan};
use seal_project::{LockNative, Lockfile, PlanOptions, Project};
use seal_sandbox::Sandbox;
use seal_target::host_triple;

use crate::cli::{BuildArgs, Cli, MessageFormat, Selection};
use crate::ui;

/// One package target selected by a command.
#[derive(Clone, Debug)]
pub(crate) struct Job {
    /// The package index.
    pub(crate) package: usize,
    /// The target name.
    pub(crate) target: String,
    /// Whether the target is the synthetic grouped harness execution target.
    pub(crate) group: bool,
}

pub(crate) fn build(cli: &Cli, root: &std::path::Path, args: &BuildArgs) -> ExitCode {
    let startup = std::time::Instant::now();
    let project = match crate::cli::load_for_selection(cli, root, &args.selection) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let load_elapsed = startup.elapsed();
    report_warnings(cli, &project);
    let resolve_started = std::time::Instant::now();
    let mut jobs = match select_jobs(&project, &args.selection, Mode::Build) {
        Ok(jobs) => jobs,
        Err(code) => return code,
    };
    expand_generators(&project, &mut jobs);
    let target = args
        .selection
        .target_triple
        .clone()
        .unwrap_or_else(|| host_triple().as_str().to_owned());
    let toolchain = match toolchain_version(&project, &target) {
        Ok(toolchain) => toolchain,
        Err(code) => return code,
    };
    let resolve_elapsed = resolve_started.elapsed();
    let lock_started = std::time::Instant::now();
    if let Err(code) = prepare_lockfile(cli, &project, &target, &args.selection) {
        return code;
    }
    let lock_elapsed = lock_started.elapsed();
    let (budget, jobs_parallel) = match crate::cli::resources::resolve_jobs(
        cli,
        args.jobs,
        seal_resources::Role::Frontend,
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
            jobs_parallel,
            args.jobs.unwrap_or_else(|| budget.cpus())
        ),
    );
    let progress = build_progress(cli, args.timings);
    let remote = match crate::cli::remote::options(cli) {
        Ok(remote) => remote,
        Err(code) => return code,
    };
    let cache_max_bytes = match crate::cli::config::cache_max_bytes(&project) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let options = BuildOptions {
        jobs: jobs_parallel,
        memory_budget_bytes: budget.requested_bytes(),
        macro_memory_bytes: cli
            .macro_memory
            .map(|mib| mib.saturating_mul(seal_resources::MIB)),
        session_policy: crate::cli::session::session_policy(),
        use_cache: !args.no_cache,
        sandbox: Sandbox::detect(),
        cache_root: None,
        cache_max_bytes: Some(cache_max_bytes),
        link_args: args.link_args.iter().map(OsString::from).collect(),
        progress,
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
            let mut options = plan_options(&args.selection, BuildMode::Build, &target);
            options.toolchain = toolchain.clone();
            JobRequest {
                package: job.package,
                target: job.target.clone(),
                options,
            }
        })
        .collect();
    ui::verbose(
        cli,
        &format!(
            "startup: load {} ms, resolve {} ms, lockfile {} ms, total {} ms",
            load_elapsed.as_millis(),
            resolve_elapsed.as_millis(),
            lock_elapsed.as_millis(),
            startup.elapsed().as_millis()
        ),
    );
    ui::verbose(
        cli,
        &format!(
            "building {} target(s) with {} job(s){}",
            requests.len(),
            jobs_parallel,
            if args.no_cache {
                ", cache disabled"
            } else {
                ""
            }
        ),
    );
    let builder = Builder::new(&project, options);
    let report = match builder.build(&requests) {
        Ok(report) => report,
        Err(error) => return ui::error(error.code(), error.message()),
    };
    replay_diagnostics(&report.diagnostics);
    for output in &report.outputs {
        ui::status(cli, &format!("{} {}", output.package, output.target));
        ui::detail(cli, &output.path.display().to_string());
        ui::verbose(
            cli,
            &format!(
                "  action {} ({})",
                output.key,
                if output.cached {
                    "cache hit"
                } else {
                    "rebuilt"
                }
            ),
        );
    }
    if args.timings {
        for timing in &report.timings {
            println!(
                "{} {:<16} {:>6} ms{}{}",
                timing.key,
                timing.kind,
                timing.millis,
                if timing.cached && timing.remote {
                    "  remote cached"
                } else if timing.cached {
                    "  cached"
                } else if timing.remote {
                    "  remote"
                } else {
                    ""
                },
                if timing.label.is_empty() {
                    String::new()
                } else {
                    format!("  {}", timing.label)
                }
            );
        }
    }
    ui::verbose(
        cli,
        &format!(
            "{} cache hit(s), {} action(s) run in {} ms",
            report.hits(),
            report.misses(),
            report.duration.as_millis()
        ),
    );
    if let Err(code) =
        update_native_lockfile(cli, &project, &target, &args.selection, &report.native)
    {
        return code;
    }
    ExitCode::SUCCESS
}

/// Replays frontend diagnostics in the builder's deterministic order.
///
/// The bytes were captured with their output format and color already
/// resolved, so a cached action prints exactly the same text as a fresh one.
pub(crate) fn replay_diagnostics(diagnostics: &[seal_build::DiagnosticOutput]) {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    for output in diagnostics {
        let _ = stdout.write_all(&output.stdout);
        let _ = stderr.write_all(&output.stderr);
    }
    let _ = stdout.flush();
    let _ = stderr.flush();
}

fn build_progress(cli: &Cli, timings: bool) -> Option<Arc<seal_build::ProgressFn>> {
    if cli.quiet || cli.message_format != MessageFormat::Human {
        return None;
    }
    let verbose = cli.verbose;
    Some(Arc::new(move |event: ProgressEvent| match event {
        ProgressEvent::Started {
            kind,
            label,
            command,
            ..
        } => {
            println!("Running {kind} {label}");
            if verbose && !command.is_empty() {
                eprintln!("  command: {}", command.join(" "));
            }
        }
        ProgressEvent::Cached {
            kind,
            label,
            key,
            command,
        } => {
            println!("Cached {kind} {label} (inputs unchanged, {})", &key[..12]);
            if verbose && !command.is_empty() {
                eprintln!("  command: {}", command.join(" "));
            }
        }
        ProgressEvent::RemoteHit { kind, label, key } => {
            println!("Remote cached {kind} {label} ({})", &key[..12]);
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
            if timings {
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

fn update_native_lockfile(
    cli: &Cli,
    project: &Project,
    target: &str,
    selection: &Selection,
    resolved: &[seal_build::NativeResult],
) -> Result<(), ExitCode> {
    if resolved.is_empty() {
        return Ok(());
    }
    let path = project.root.join("seal.lock");
    let existing = Lockfile::load(&path).unwrap_or_else(|_| {
        project.resolve_lockfile_with(target, &lock_options(project, target, selection))
    });
    let mut native = existing.native.clone();
    for result in resolved {
        native.retain(|entry| !(entry.package == result.package && entry.alias == result.alias));
        native.push(LockNative {
            package: result.package.clone(),
            alias: result.alias.clone(),
            pkg_config: result.pkg_config.clone(),
            static_link: result.static_link,
            libs: result.libs.clone(),
            search_paths: result
                .search_paths
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            link_args: result.link_args.clone(),
        });
    }
    let updated = existing.clone().with_native(native);
    if (selection.locked || selection.frozen) && updated.native != existing.native {
        return Err(ui::error(
            "E8008",
            "the resolved native dependencies differ from the lockfile; run `seal build` without `--locked`",
        ));
    }
    updated
        .write_if_changed(&path)
        .map(|_| ())
        .map_err(|error| ui::error(error.code(), error.message()))?;
    ui::verbose(
        cli,
        &format!(
            "recorded {} native dependenc(ies) in seal.lock",
            resolved.len()
        ),
    );
    Ok(())
}

fn report_warnings(cli: &Cli, project: &Project) {
    if cli.quiet {
        return;
    }
    for warning in &project.warnings {
        let location = warning
            .location
            .map(|location| format!("{}:{}: ", location.line, location.column))
            .unwrap_or_default();
        ui::warning(&format!("{location}{}", warning.message));
        if let Some(suggestion) = &warning.suggestion {
            eprintln!("  help: did you mean `{suggestion}`?");
        }
    }
}

/// Whether selection includes every target or only build defaults.
#[derive(Clone, Copy)]
pub(crate) enum Mode {
    /// Library and binary targets.
    Build,
    /// Analyze library and binary targets.
    Check,
    /// Only executable targets.
    Run,
    /// Only test targets.
    Test,
    /// Only benchmark targets.
    Bench,
}

/// Adds every generator a selected target declares to the job list.
///
/// A generator is an executable target that must run before the target that
/// consumes its files. Selection includes the generators transitively so a
/// plain `seal build` materializes them before the consumer is planned.
pub(crate) fn expand_generators(project: &Project, jobs: &mut Vec<Job>) {
    let mut index = 0;
    while index < jobs.len() {
        let package = jobs[index].package;
        let target = jobs[index].target.clone();
        let generators = if jobs[index].group {
            Vec::new()
        } else {
            project
                .package(package)
                .target(&target)
                .map(|target| target.generated.clone())
                .unwrap_or_default()
        };
        for name in generators {
            if project.package(package).target(&name).is_some()
                && !jobs
                    .iter()
                    .any(|job| job.package == package && job.target == name)
            {
                jobs.push(Job {
                    package,
                    target: name,
                    group: false,
                });
            }
        }
        index += 1;
    }
}

/// Builds the generators a target declares and returns their output files.
///
/// `run` and `check` invoke the compiler directly instead of going through the
/// project builder, so they materialize generators first and add the files to
/// the compile plan.
pub(crate) fn generator_files(
    cli: &Cli,
    project: &Project,
    package: usize,
    target: &seal_project::Target,
    selection: &Selection,
) -> Result<Vec<PathBuf>, ExitCode> {
    if target.generated.is_empty() {
        return Ok(Vec::new());
    }
    let mut requests = Vec::new();
    for name in &target.generated {
        let Some(generator) = project.package(package).target(name) else {
            return Err(ui::error(
                "E8005",
                &format!(
                    "the target `{}` declares the missing generator `{name}`",
                    target.name
                ),
            ));
        };
        if generator.kind != TargetKind::Generator {
            return Err(ui::error(
                "E8005",
                &format!("`{name}` is declared as a generated dependency but is not a generator"),
            ));
        }
        let mut options = plan_options(selection, BuildMode::Build, generator);
        options.toolchain = seal_toolchain::EMBEDDED_VERSION.to_owned();
        requests.push(JobRequest {
            package,
            target: name.clone(),
            options,
        });
    }
    let (budget, generator_jobs) =
        crate::cli::resources::resolve_jobs(cli, None, seal_resources::Role::Frontend, "E8045")?;
    let cache_max_bytes = crate::cli::config::cache_max_bytes(project)?;
    let options = BuildOptions {
        jobs: generator_jobs,
        memory_budget_bytes: budget.requested_bytes(),
        macro_memory_bytes: cli
            .macro_memory
            .map(|mib| mib.saturating_mul(seal_resources::MIB)),
        session_policy: crate::cli::session::session_policy(),
        use_cache: true,
        sandbox: Sandbox::detect(),
        cache_root: None,
        cache_max_bytes: Some(cache_max_bytes),
        link_args: Vec::new(),
        progress: build_progress(cli, false),
        remote: None,
        diagnostic_color: diagnostic_color(cli.color),
        macro_watchdog_secs: cli.macro_watchdog,
    };
    let report = Builder::new(project, options)
        .build(&requests)
        .map_err(|error| ui::error(error.code(), error.message()))?;
    let mut files: Vec<PathBuf> = report
        .generated
        .into_iter()
        .filter(|output| target.generated.iter().any(|name| name == &output.target))
        .flat_map(|output| output.files)
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

pub(crate) fn select_jobs(
    project: &Project,
    selection: &Selection,
    mode: Mode,
) -> Result<Vec<Job>, ExitCode> {
    let packages = select_packages_for_mode(project, selection, mode)?;
    let mut jobs = Vec::new();
    let triple = selection
        .target_triple
        .clone()
        .unwrap_or_else(|| host_triple().as_str().to_owned());
    if !selection.targets.is_empty() {
        for name in &selection.targets {
            let mut found = false;
            for package in &packages {
                let package_ref = project.package(*package);
                let selected = if matches!(mode, Mode::Test | Mode::Bench) {
                    let kind = match mode {
                        Mode::Test => TargetKind::Test,
                        Mode::Bench => TargetKind::Bench,
                        _ => unreachable!("mode is a harness mode"),
                    };
                    if seal_project::group_name(kind) == Some(name.as_str()) {
                        package_ref
                            .group_target(kind, Some(&triple))
                            .or_else(|| package_ref.target(name).cloned())
                    } else {
                        package_ref.target(name).cloned()
                    }
                } else {
                    project.execution_target(*package, name, false, Some(&triple))
                };
                if let Some(target) = selected {
                    jobs.push(Job {
                        package: *package,
                        target: name.clone(),
                        group: target.group,
                    });
                    found = true;
                }
            }
            if !found {
                return Err(ui::error(
                    "E8003",
                    &format!("no selected package has a target named `{name}`"),
                ));
            }
        }
        return Ok(jobs);
    }
    let grouped_kind = |kind: TargetKind| -> bool {
        match mode {
            Mode::Test => kind == TargetKind::Test,
            Mode::Bench => kind == TargetKind::Bench,
            Mode::Build | Mode::Check if selection.all_targets => {
                matches!(kind, TargetKind::Test | TargetKind::Bench)
            }
            _ => false,
        }
    };
    for package in packages {
        let package_ref = project.package(package);
        let mut emitted_test_group = false;
        let mut emitted_bench_group = false;
        for target in &package_ref.targets {
            if !target.is_active_for(&triple) {
                continue;
            }
            let auto_integration = target.auto
                && !target.group
                && target.reuse.is_none()
                && matches!(target.kind, TargetKind::Test | TargetKind::Bench);
            if auto_integration && grouped_kind(target.kind) {
                let emitted = if target.kind == TargetKind::Test {
                    &mut emitted_test_group
                } else {
                    &mut emitted_bench_group
                };
                if !*emitted {
                    let Some(group) = package_ref.group_target(target.kind, Some(&triple)) else {
                        continue;
                    };
                    jobs.push(Job {
                        package,
                        target: group.name,
                        group: true,
                    });
                    *emitted = true;
                }
                continue;
            }
            let include = if selection.all_targets && !matches!(mode, Mode::Test | Mode::Bench) {
                true
            } else {
                match mode {
                    Mode::Build | Mode::Check => matches!(
                        target.kind,
                        TargetKind::Lib
                            | TargetKind::Bin
                            | TargetKind::Staticlib
                            | TargetKind::Cdylib
                    ),
                    Mode::Run => target.kind == TargetKind::Bin,
                    Mode::Test => target.kind == TargetKind::Test,
                    Mode::Bench => target.kind == TargetKind::Bench,
                }
            };
            if include {
                jobs.push(Job {
                    package,
                    target: target.name.clone(),
                    group: false,
                });
            }
        }
    }
    if jobs.is_empty() {
        return Err(ui::error(
            match mode {
                Mode::Test => "E8100",
                Mode::Bench => "E8100",
                Mode::Build | Mode::Check | Mode::Run => "E8003",
            },
            if matches!(mode, Mode::Test) {
                "the selected packages have no test targets"
            } else if matches!(mode, Mode::Bench) {
                "the selected packages have no benchmark targets"
            } else {
                "the selected packages have no targets for this command"
            },
        ));
    }
    Ok(jobs)
}

fn select_packages_for_mode(
    project: &Project,
    selection: &Selection,
    mode: Mode,
) -> Result<Vec<usize>, ExitCode> {
    let mut selected = if selection.workspace {
        (0..project.packages.len()).collect()
    } else if let Some(name) = &selection.package {
        let Some((index, _)) = project.package_by_name(name) else {
            return Err(ui::error(
                "E8005",
                &format!("the project has no package named `{name}`"),
            ));
        };
        vec![index]
    } else {
        match default_members(project) {
            Ok(selected) => selected,
            Err(code) if matches!(mode, Mode::Run | Mode::Test | Mode::Bench) => {
                match unique_package_with_mode(project, selection, mode) {
                    Some(index) => vec![index],
                    None => return Err(code),
                }
            }
            Err(code) => return Err(code),
        }
    };
    for excluded in &selection.exclude {
        let index = match_package(project, excluded).ok_or_else(|| {
            ui::error(
                "E8005",
                &format!("the project has no package named `{excluded}`"),
            )
        })?;
        selected.retain(|candidate| *candidate != index);
    }
    selected.sort_unstable();
    selected.dedup();
    if selected.is_empty() {
        return Err(ui::error(
            "E8003",
            "the selection excludes every package in the project",
        ));
    }
    Ok(selected)
}

/// Returns the only package in the workspace that has a target for `mode`.
///
/// This removes the most common workspace ceremony: a `run` or `test` at the
/// root with no default package should work when exactly one package can
/// satisfy the command.
fn unique_package_with_mode(project: &Project, selection: &Selection, mode: Mode) -> Option<usize> {
    let triple = selection
        .target_triple
        .clone()
        .unwrap_or_else(|| host_triple().as_str().to_owned());
    let mut candidates = project.packages.iter().enumerate().filter(|(_, package)| {
        package.targets.iter().any(|target| {
            target.is_active_for(&triple)
                && match mode {
                    Mode::Run => target.kind == TargetKind::Bin,
                    Mode::Test => target.kind == TargetKind::Test,
                    Mode::Bench => target.kind == TargetKind::Bench,
                    Mode::Build | Mode::Check => matches!(
                        target.kind,
                        TargetKind::Lib
                            | TargetKind::Bin
                            | TargetKind::Staticlib
                            | TargetKind::Cdylib
                    ),
                }
        })
    });
    let (index, _) = candidates.next()?;
    candidates.next().is_none().then_some(index)
}

/// Returns the packages selected by `default-members`, or the root/default
/// package when the manifest declares none.
fn default_members(project: &Project) -> Result<Vec<usize>, ExitCode> {
    if project.default_members.is_empty() {
        return project
            .default_package()
            .map(|index| vec![index])
            .map_err(|error| ui::error(error.code(), error.message()));
    }
    let mut selected = Vec::new();
    for member in &project.default_members {
        let index = match_package(project, member).ok_or_else(|| {
            ui::error(
                "E8005",
                &format!("the default member `{member}` names no package"),
            )
        })?;
        selected.push(index);
    }
    selected.sort_unstable();
    selected.dedup();
    Ok(selected)
}

/// Resolves a package by exact name or by a member path relative to the root.
fn match_package(project: &Project, spec: &str) -> Option<usize> {
    if let Some((index, _)) = project.package_by_name(spec) {
        return Some(index);
    }
    let path = project.root.join(spec);
    project
        .packages
        .iter()
        .position(|package| package.root == path)
        .or_else(|| {
            project
                .packages
                .iter()
                .position(|package| package.root.ends_with(spec))
        })
}

pub(crate) fn plan_options(
    selection: &Selection,
    mode: BuildMode,
    target: &seal_project::Target,
) -> PlanOptions {
    let (profile, profile_explicit) = if let Some(profile) = &selection.profile {
        (profile.clone(), true)
    } else if selection.release {
        ("release".to_owned(), true)
    } else {
        (
            target.profile.clone().unwrap_or_else(|| "dev".to_owned()),
            false,
        )
    };
    PlanOptions {
        target: selection
            .target_triple
            .clone()
            .unwrap_or_else(|| host_triple().as_str().to_owned()),
        profile,
        profile_explicit,
        debug_info: selection.debug.then_some(true),
        mode,
        output: None,
        features: selection.features.clone(),
        no_default_features: selection.no_default_features,
        all_features: selection.all_features,
        cfgs: selection.cfgs.clone(),
        no_prelude: selection.no_prelude,
        extra_files: Vec::new(),
        reproducible: true,
        source_date_epoch: None,
        toolchain: seal_toolchain::EMBEDDED_VERSION.to_owned(),
        group: target.group,
    }
}

/// Returns the pinned toolchain version after checking it can build `target`.
pub(crate) fn toolchain_version(project: &Project, target: &str) -> Result<String, ExitCode> {
    let pin = seal_toolchain::read_pin(&project.root)
        .map_err(|error| ui::error(error.code(), &error.to_string()))?;
    match pin {
        Some(_) => {
            let store = seal_toolchain::ToolchainStore::for_project(&project.root);
            let installed = store
                .which(&project.root)
                .map_err(|error| ui::error(error.code(), &error.to_string()))?
                .ok_or_else(|| {
                    ui::error(
                        "E8061",
                        "`seal-toolchain.toml` pins a toolchain that is not installed",
                    )
                })?;
            seal_toolchain::ensure_compatible(
                &installed.manifest,
                seal_toolchain::EMBEDDED_VERSION,
                target,
            )
            .map_err(|error| ui::error(error.code(), &error.to_string()))?;
            Ok(installed.manifest.version)
        }
        None => Ok(seal_toolchain::EMBEDDED_VERSION.to_owned()),
    }
}

pub(crate) fn prepare_lockfile(
    _cli: &Cli,
    project: &Project,
    target: &str,
    selection: &Selection,
) -> Result<(), ExitCode> {
    let mut expected =
        project.resolve_lockfile_with(target, &lock_options(project, target, selection));
    let path = project.root.join("seal.lock");
    if let Ok(existing) = Lockfile::load(&path) {
        let declared = declared_native(project);
        let preserved: Vec<LockNative> = existing
            .native
            .into_iter()
            .filter(|native| declared.contains(&(native.package.clone(), native.alias.clone())))
            .collect();
        expected = expected.with_native(preserved);
    }
    if selection.locked || selection.frozen {
        let existing = Lockfile::load(&path).map_err(|error| {
            ui::error(
                "E8008",
                &format!("{}; run `seal build` without `--locked`", error.message()),
            )
        })?;
        if existing != expected {
            return Err(ui::error(
                "E8008",
                "the lockfile is out of date; run `seal build` without `--locked`",
            ));
        }
        return Ok(());
    }
    expected
        .write_if_changed(&path)
        .map(|_| ())
        .map_err(|error| ui::error(error.code(), error.message()))
}

fn lock_options(project: &Project, target: &str, selection: &Selection) -> PlanOptions {
    let profile = if let Some(profile) = &selection.profile {
        profile.clone()
    } else if selection.release {
        "release".to_owned()
    } else {
        project
            .default_package()
            .ok()
            .and_then(|package| project.package(package).targets.first())
            .and_then(|target| target.profile.clone())
            .unwrap_or_else(|| "dev".to_owned())
    };
    PlanOptions {
        target: target.to_owned(),
        profile,
        profile_explicit: selection.profile.is_some() || selection.release,
        debug_info: selection.debug.then_some(true),
        mode: BuildMode::Check,
        output: None,
        features: selection.features.clone(),
        no_default_features: selection.no_default_features,
        all_features: selection.all_features,
        cfgs: selection.cfgs.clone(),
        no_prelude: selection.no_prelude,
        extra_files: Vec::new(),
        reproducible: true,
        source_date_epoch: None,
        toolchain: seal_toolchain::EMBEDDED_VERSION.to_owned(),
        group: false,
    }
}

fn declared_native(project: &Project) -> BTreeSet<(String, String)> {
    project
        .packages
        .iter()
        .flat_map(|package| {
            package
                .manifest
                .native
                .keys()
                .map(move |alias| (package.name.clone(), alias.clone()))
        })
        .collect()
}

static NEXT_PLAN: AtomicU64 = AtomicU64::new(0);

/// Invokes the compiler for one plan and removes the temporary plan file.
pub(crate) fn run_plan(
    cli: &Cli,
    project: &Project,
    plan: &CompilePlan,
    mode: Mode,
    emit: &str,
    link_args: &[String],
    extra: &[String],
) -> Result<PathBuf, ExitCode> {
    let sequence = NEXT_PLAN.fetch_add(1, Ordering::Relaxed);
    let path =
        std::env::temp_dir().join(format!("seal-plan-{}-{sequence}.json", std::process::id()));
    plan.write(&path)
        .map_err(|error| ui::error(error.code(), error.message()))?;
    let mut arguments: Vec<String> = vec!["sealc".to_owned()];
    arguments.push(match mode {
        Mode::Build | Mode::Run | Mode::Test | Mode::Bench => "build".to_owned(),
        Mode::Check => "check".to_owned(),
    });
    arguments.push("--plan-file".to_owned());
    arguments.push(path.display().to_string());
    if matches!(mode, Mode::Build | Mode::Run | Mode::Test | Mode::Bench) {
        arguments.push(format!("--emit={emit}"));
    }
    arguments.extend(compiler_arguments(cli));
    arguments.extend(macro_cache_arguments(project, true));
    for argument in link_args {
        arguments.push("--link-arg".to_owned());
        arguments.push(argument.clone());
    }
    arguments.extend(extra.iter().cloned());
    ui::verbose(cli, &format!("running: {}", arguments.join(" ")));
    let status =
        seal_driver::run_from_with_policy(arguments, crate::cli::session::session_policy());
    let _ = std::fs::remove_file(&path);
    if status != ExitCode::SUCCESS {
        return Err(status);
    }
    if matches!(mode, Mode::Check) {
        return Ok(plan.output.clone().unwrap_or_default());
    }
    plan.output
        .clone()
        .ok_or_else(|| ui::error("E8010", "the compiler succeeded without an artifact path"))
}

/// Returns the compiler flags that select the project's expansion cache.
///
/// The project directory is the default. When `SEAL_MACRO_CACHE_DIR` is set,
/// the driver reads it directly, so no flag is passed and the environment can
/// still override the directory or disable the cache with `off`. A command
/// that opted out of reusable work passes `--no-macro-cache`, which wins over
/// the environment.
pub(crate) fn macro_cache_arguments(project: &Project, use_cache: bool) -> Vec<String> {
    if !use_cache {
        return vec!["--no-macro-cache".to_owned()];
    }
    if std::env::var_os(seal_driver::MACRO_CACHE_DIR_ENV).is_some() {
        return Vec::new();
    }
    vec![
        "--macro-cache-dir".to_owned(),
        project.expansion_cache_dir().display().to_string(),
    ]
}

/// Returns the compiler arguments every invocation forwards.
///
/// Diagnostic presentation and the physical macro memory are properties of the
/// tool invocation, so every path that runs `sealc` in-process passes them the
/// same way.
pub(crate) fn compiler_arguments(cli: &Cli) -> Vec<String> {
    let mut arguments = Vec::new();
    if cli.message_format == MessageFormat::Json {
        arguments.push("--error-format=json".to_owned());
    }
    arguments.push(format!("--color={}", color_name(cli.color)));
    if let Some(mib) = cli.macro_memory {
        arguments.push(format!("--macro-memory={mib}"));
    }
    if let Some(mib) = cli.memory_budget {
        arguments.push(format!("--memory-budget={mib}"));
    }
    if let Some(seconds) = cli.macro_watchdog {
        arguments.push(format!("--macro-watchdog={seconds}"));
    }
    arguments
}

fn color_name(color: crate::cli::ColorChoice) -> &'static str {
    match color {
        crate::cli::ColorChoice::Auto => "auto",
        crate::cli::ColorChoice::Always => "always",
        crate::cli::ColorChoice::Never => "never",
    }
}

pub(crate) fn diagnostic_color(color: crate::cli::ColorChoice) -> seal_diagnostics::ColorChoice {
    match color {
        crate::cli::ColorChoice::Auto => seal_diagnostics::ColorChoice::Auto,
        crate::cli::ColorChoice::Always => seal_diagnostics::ColorChoice::Always,
        crate::cli::ColorChoice::Never => seal_diagnostics::ColorChoice::Never,
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::compiler_arguments;
    use crate::cli::Cli;

    #[test]
    fn the_resource_flags_are_forwarded_to_sealc() {
        let cli = Cli::try_parse_from(["seal", "--macro-memory=64", "--macro-watchdog=9", "check"])
            .expect("the flags parse");
        let arguments = compiler_arguments(&cli);
        assert!(arguments.iter().any(|value| value == "--macro-memory=64"));
        assert!(arguments.iter().any(|value| value == "--macro-watchdog=9"));
    }

    #[test]
    fn a_zero_second_watchdog_is_rejected() {
        let error = Cli::try_parse_from(["seal", "--macro-watchdog=0", "check"])
            .expect_err("zero seconds is not a timeout");
        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
    }
}
