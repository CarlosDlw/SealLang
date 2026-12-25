//! Content-addressed, cache-first project builds.
//!
//! A build is a small graph of actions: `frontend` turns one compile plan into
//! an object and link metadata, `link` turns that object into an executable,
//! `generate` runs a generator executable and validates its outputs, and
//! `native-probe` resolves a declared native dependency. Every action key is a
//! digest of its inputs, hashed environment, and display command, so a repeated
//! build becomes a cache hit without hashing project-wide state.
//!
//! Generation and native probing run before planning the consumers they feed:
//! their output digests are inputs of the downstream frontend and link keys.
//! That is a dynamic-dependency build, not a shortcut: no consumer is keyed
//! before the bytes it consumes exist.
//!
//! # Example
//!
//! ```ignore
//! let builder = seal_build::Builder::new(&project, seal_build::BuildOptions::default());
//! let report = builder.build(&[seal_build::JobRequest {
//!     package: 0,
//!     target: "app".to_owned(),
//!     options: seal_project::PlanOptions::default(),
//! }])?;
//! ```

#![warn(missing_docs)]

mod action;
pub mod cache;
mod check;
mod context;
mod error;
mod graph;
mod remote;
mod remote_action;
mod tasks;
mod temp;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use seal_cas::{ActionCache, ActionInput, ActionRecord, DEFAULT_CACHE_DIR, Digest};
use seal_driver::SessionPolicy;
use seal_manifest::TargetKind;
use seal_project::{PlanOptions, Project, Target};
use seal_resources::ResourceBudget;
use seal_sandbox::Sandbox;

pub use action::NativeResult;
pub use error::{BuildError, BuildResult};
pub use tasks::{TaskOutcome, TaskReport, TaskRequest, TaskRunner};

use action::{
    Action, CodegenAction, FrontendAction, FrontendSettings, GenerateAction, LinkAction,
    LinkActionSpec, LinkKind, LinkSettings, NativeAction, slash_path,
};
use check::CheckAction;
use context::ActionContext;
use graph::ActionGraph;

/// One target selected for a build.
#[derive(Clone, Debug)]
pub struct JobRequest {
    /// The package index.
    pub package: usize,
    /// The target name.
    pub target: String,
    /// Feature, profile, and target selection.
    pub options: PlanOptions,
}

/// One target selected for a cached check.
#[derive(Clone, Debug)]
pub struct CheckRequest {
    /// The package index.
    pub package: usize,
    /// The target name.
    pub target: String,
    /// Feature, profile, and target selection.
    pub options: PlanOptions,
    /// Driver options after the compile plan that affect diagnostics or
    /// acceptance. Resource and macro-cache options are managed by the builder.
    pub arguments: Vec<String>,
}

/// One progress event emitted while actions run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgressEvent {
    /// An action is about to run.
    Started {
        /// The action kind.
        kind: String,
        /// The human-readable label.
        label: String,
        /// The content key.
        key: String,
        /// The display command.
        command: Vec<String>,
    },
    /// An action was served from the cache.
    Cached {
        /// The action kind.
        kind: String,
        /// The human-readable label.
        label: String,
        /// The content key.
        key: String,
        /// The display command.
        command: Vec<String>,
    },
    /// An action finished successfully.
    Finished {
        /// The action kind.
        kind: String,
        /// The human-readable label.
        label: String,
        /// The content key.
        key: String,
        /// Elapsed milliseconds.
        millis: u64,
    },
    /// A cache record was corrupt and will be rebuilt.
    CacheCorrupt {
        /// The action kind.
        kind: String,
        /// The human-readable label.
        label: String,
        /// The content key.
        key: String,
        /// Why the record was discarded.
        reason: String,
    },
    /// A remote result was served without running the action locally.
    RemoteHit {
        /// The action kind.
        kind: String,
        /// The human-readable label.
        label: String,
        /// The content key.
        key: String,
    },
    /// Remote access failed or was disabled and the build continues locally.
    RemoteUnavailable {
        /// The redacted reason.
        reason: String,
    },
}

/// A progress callback shared by all workers.
pub type ProgressFn = dyn Fn(ProgressEvent) + Send + Sync;

/// One action's timing and cache result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionTiming {
    /// The action kind.
    pub kind: String,
    /// The human-readable label.
    pub label: String,
    /// The content key.
    pub key: String,
    /// Elapsed milliseconds; zero for a cache hit.
    pub millis: u64,
    /// Whether the action was served from the cache.
    pub cached: bool,
    /// Whether the result came from the remote endpoint.
    pub remote: bool,
}

/// Options for one builder.
#[derive(Clone)]
pub struct BuildOptions {
    /// Maximum actions running at once.
    pub jobs: usize,
    /// Memory budget in bytes, or `None` to use the environment and detection.
    pub memory_budget_bytes: Option<u64>,
    /// Explicit macro memory cap in bytes, or `None` for the budget default.
    pub macro_memory_bytes: Option<u64>,
    /// Session lifetime policy for frontend actions.
    pub session_policy: SessionPolicy,
    /// Whether cacheable actions may reuse compiler sessions through the
    /// project worker process.
    ///
    /// The executable that runs the builder must be the `seal` CLI binary,
    /// which implements the hidden `worker` command; other embedders leave
    /// this `false` and keep their own session policy.
    pub persistent_worker: bool,
    /// Whether to read and write the action cache.
    pub use_cache: bool,
    /// The sandbox backend.
    pub sandbox: Sandbox,
    /// The cache root; defaults to `<project>/seal/cache`.
    pub cache_root: Option<PathBuf>,
    /// Maximum total cache bytes; `None` uses the project manifest value or
    /// [`cache::DEFAULT_CACHE_MAX_BYTES`].
    pub cache_max_bytes: Option<u64>,
    /// Extra linker arguments applied to every link action.
    pub link_args: Vec<OsString>,
    /// An optional progress callback.
    pub progress: Option<Arc<ProgressFn>>,
    /// Optional remote cache and execution endpoint.
    pub remote: Option<seal_remote::RemoteConfig>,
    /// Diagnostic color policy for captured frontend output.
    pub diagnostic_color: seal_diagnostics::ColorChoice,
    /// Explicit macro watchdog timeout in seconds, or `None` to use the driver default.
    pub macro_watchdog_secs: Option<u64>,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            jobs: std::thread::available_parallelism()
                .map(|value| value.get())
                .unwrap_or(1),
            memory_budget_bytes: None,
            macro_memory_bytes: None,
            session_policy: SessionPolicy::Ephemeral,
            persistent_worker: false,
            use_cache: true,
            sandbox: Sandbox::detect(),
            cache_root: None,
            cache_max_bytes: None,
            link_args: Vec::new(),
            progress: None,
            remote: None,
            diagnostic_color: seal_diagnostics::ColorChoice::Auto,
            macro_watchdog_secs: None,
        }
    }
}

impl std::fmt::Debug for BuildOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuildOptions")
            .field("jobs", &self.jobs)
            .field("memory_budget_bytes", &self.memory_budget_bytes)
            .field("macro_memory_bytes", &self.macro_memory_bytes)
            .field("session_policy", &self.session_policy)
            .field("persistent_worker", &self.persistent_worker)
            .field("use_cache", &self.use_cache)
            .field("cache_root", &self.cache_root)
            .field("cache_max_bytes", &self.cache_max_bytes)
            .field("link_args", &self.link_args)
            .field("remote", &self.remote)
            .field("diagnostic_color", &self.diagnostic_color)
            .field("macro_watchdog_secs", &self.macro_watchdog_secs)
            .finish_non_exhaustive()
    }
}

/// One artifact produced by a build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltTarget {
    /// The package name.
    pub package: String,
    /// The target name.
    pub target: String,
    /// The artifact path.
    pub path: PathBuf,
    /// The final action key.
    pub key: String,
    /// Whether the final action was a cache hit.
    pub cached: bool,
    /// The test or benchmark index JSON bound to this artifact, when the
    /// target is a harness. Consumers validate it against the artifact digest
    /// and fall back to the harness protocol when it is absent or stale.
    pub test_index: Option<Vec<u8>>,
}

/// The files one generator target materialized during a build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedOutput {
    /// The package that owns the generator.
    pub package: String,
    /// The generator target name.
    pub target: String,
    /// Every declared output file, sorted.
    pub files: Vec<PathBuf>,
}

/// Diagnostics captured by one frontend action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticOutput {
    /// The package name.
    pub package: String,
    /// The target name.
    pub target: String,
    /// Standard output bytes produced by the frontend.
    pub stdout: Vec<u8>,
    /// Standard error bytes produced by the frontend.
    pub stderr: Vec<u8>,
}

/// The result of one cached check target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedTarget {
    /// The package name.
    pub package: String,
    /// The target name.
    pub target: String,
    /// Driver exit code.
    pub exit_code: u8,
    /// Captured standard output bytes.
    pub stdout: Vec<u8>,
    /// Captured standard error bytes.
    pub stderr: Vec<u8>,
    /// Whether the action was served from the cache.
    pub cached: bool,
    /// The action content key.
    pub key: String,
}

/// The complete result of a check request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckReport {
    /// One entry per selected target, in request order.
    pub targets: Vec<CheckedTarget>,
    /// Every action timing, sorted by kind and label.
    pub timings: Vec<ActionTiming>,
    /// Wall-clock duration.
    pub duration: Duration,
}

impl CheckReport {
    /// Returns the number of cache hits.
    pub fn hits(&self) -> usize {
        self.timings.iter().filter(|timing| timing.cached).count()
    }

    /// Returns the number of actions that ran.
    pub fn misses(&self) -> usize {
        self.timings.iter().filter(|timing| !timing.cached).count()
    }
}

/// The complete result of a build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildReport {
    /// One entry per selected target, in request order.
    pub outputs: Vec<BuiltTarget>,
    /// The files every executed generator materialized, sorted by package and
    /// target. Consumers add these to the compile plan of the target that
    /// declares `generated`.
    pub generated: Vec<GeneratedOutput>,
    /// Captured frontend diagnostics in deterministic target order.
    pub diagnostics: Vec<DiagnosticOutput>,
    /// Every action timing, sorted by kind and label.
    pub timings: Vec<ActionTiming>,
    /// Native dependencies resolved during the build.
    pub native: Vec<NativeResult>,
    /// Wall-clock duration.
    pub duration: Duration,
}

impl BuildReport {
    /// Returns the number of cache hits.
    pub fn hits(&self) -> usize {
        self.timings.iter().filter(|timing| timing.cached).count()
    }

    /// Returns the number of actions that ran.
    pub fn misses(&self) -> usize {
        self.timings.iter().filter(|timing| !timing.cached).count()
    }
}

/// A cache-first project builder.
pub struct Builder<'a> {
    project: &'a Project,
    options: BuildOptions,
}

impl<'a> Builder<'a> {
    /// Creates a builder for `project`.
    pub fn new(project: &'a Project, options: BuildOptions) -> Self {
        Self { project, options }
    }

    /// Builds every requested target.
    pub fn build(&self, jobs: &[JobRequest]) -> BuildResult<BuildReport> {
        let start = Instant::now();
        let context = self.action_context(true)?;

        let (generators, regular): (Vec<&JobRequest>, Vec<&JobRequest>) = jobs
            .iter()
            .partition(|job| self.target(job).kind == TargetKind::Generator);
        let mut diagnostics = Vec::new();
        let generated = self.build_generators(&context, &generators, &mut diagnostics)?;
        let native = self.resolve_native(&context, &regular)?;
        let generated_by_job: BTreeMap<(usize, String), Vec<PathBuf>> = generated
            .iter()
            .map(|entry| {
                (
                    (entry.job.package, entry.job.target.clone()),
                    entry.artifacts.clone(),
                )
            })
            .collect();
        let mut generated_outputs: Vec<GeneratedOutput> = generated
            .iter()
            .map(|entry| GeneratedOutput {
                package: self.project.package(entry.job.package).name.clone(),
                target: entry.job.target.clone(),
                files: entry.artifacts.clone(),
            })
            .collect();
        generated_outputs.sort_by(|left, right| {
            left.package
                .cmp(&right.package)
                .then_with(|| left.target.cmp(&right.target))
        });
        let mut outputs: Vec<BuiltTarget> =
            generated.into_iter().map(|entry| entry.built).collect();
        outputs.extend(self.build_regular(
            &context,
            &regular,
            &generated_by_job,
            &native,
            &mut diagnostics,
        )?);
        let timings = context.timings();
        let duration = start.elapsed();
        drop(context);
        self.prune_cache_best_effort();
        Ok(BuildReport {
            outputs,
            generated: generated_outputs,
            diagnostics,
            timings,
            native,
            duration,
        })
    }

    /// Checks every requested target, replaying captured driver output.
    pub fn check(&self, requests: &[CheckRequest]) -> BuildResult<CheckReport> {
        let start = Instant::now();
        let context = self.action_context(false)?;
        let mut graph = ActionGraph::new();
        let mut entries = Vec::with_capacity(requests.len());
        for request in requests {
            let package = self.project.package(request.package);
            let target = self
                .project
                .execution_target(
                    request.package,
                    &request.target,
                    request.options.group,
                    Some(&request.options.target),
                )
                .ok_or_else(|| {
                    BuildError::action(format!(
                        "the check target `{}` does not exist in package `{}`",
                        request.target, package.name
                    ))
                })?;
            let mut options = request.options.clone();
            options.mode = seal_plan::BuildMode::Check;
            options.output = None;
            let plan = self
                .project
                .compile_plan(request.package, &request.target, &options)?;
            let arguments = self.check_arguments(&context, &request.arguments);
            let action = Arc::new(CheckAction::new(
                format!("{}.{}", package.name, target.name),
                plan,
                &self.project.root,
                &context.temp_root,
                arguments,
            )?);
            let key = graph.add(Action::Check(action), Vec::new())?;
            entries.push((request, package.name.clone(), key));
        }
        let records = graph.execute(&context, self.options.jobs)?;
        let mut targets = Vec::with_capacity(entries.len());
        for (request, package, key) in entries {
            let record = records.get(&key).ok_or_else(|| {
                BuildError::action(format!("the check `{}` produced no record", request.target))
            })?;
            let status = output_bytes(&context, record, "exit-code")?;
            let exit_code = status.first().copied().ok_or_else(|| {
                BuildError::action(format!(
                    "the check `{}` produced no exit code",
                    request.target
                ))
            })?;
            targets.push(CheckedTarget {
                package,
                target: request.target.clone(),
                exit_code,
                stdout: output_bytes(&context, record, "stdout")?,
                stderr: output_bytes(&context, record, "stderr")?,
                cached: context.was_cached(key),
                key: key.to_hex(),
            });
        }
        let timings = context.timings();
        let duration = start.elapsed();
        let successful = targets.iter().all(|target| target.exit_code == 0);
        drop(context);
        if successful {
            self.prune_cache_best_effort();
        }
        Ok(CheckReport {
            targets,
            timings,
            duration,
        })
    }

    fn cache_root(&self) -> PathBuf {
        self.options
            .cache_root
            .clone()
            .unwrap_or_else(|| self.project.root.join(DEFAULT_CACHE_DIR))
    }

    fn cache_max_bytes(&self) -> u64 {
        self.options
            .cache_max_bytes
            .or_else(|| self.project.cache_max_bytes())
            .unwrap_or(cache::DEFAULT_CACHE_MAX_BYTES)
    }

    fn prune_cache_best_effort(&self) {
        let options = cache::PruneOptions {
            max_size: Some(self.cache_max_bytes()),
            older_than: None,
        };
        let _ = cache::prune(&self.cache_root(), &options);
    }

    fn action_context(&self, include_remote: bool) -> BuildResult<Arc<ActionContext>> {
        let environment = std::env::var(seal_resources::MEMORY_BUDGET_ENV).ok();
        let budget = ResourceBudget::resolve(
            self.options.memory_budget_bytes,
            environment.as_deref(),
            seal_resources::Detected::detect(),
        )
        .map_err(|error| BuildError::new("E8045", format!("resource budget: {error}")))?;
        let cache_root = self.cache_root();
        let _ = cache::cleanup_stale(&cache_root, cache::DEFAULT_STALE_TMP_AGE);
        let cache = ActionCache::open(&cache_root)?;
        let temp_root = cache_root.join("tmp");
        fs::create_dir_all(&temp_root).map_err(|error| {
            BuildError::cache(format!("cannot create `{}`: {error}", temp_root.display()))
        })?;
        let remote = if include_remote {
            match self.options.remote.clone() {
                Some(config) => {
                    let require_remote = config.require_remote;
                    let token = config.token.clone();
                    match remote::RemoteSession::open(config, cache.cas().clone()) {
                        Ok(session) => Some(session),
                        Err(error) if require_remote => {
                            return Err(BuildError::new(
                                error.code(),
                                redacted_remote_message(token.as_ref(), &error),
                            ));
                        }
                        Err(error) => {
                            emit_remote_unavailable(
                                &self.options.progress,
                                &redacted_remote_message(token.as_ref(), &error),
                            );
                            None
                        }
                    }
                }
                None => None,
            }
        } else {
            None
        };
        Ok(Arc::new(ActionContext::new(
            cache,
            self.options.sandbox.clone(),
            temp_root,
            self.options.use_cache,
            crate::context::ExecutionResources {
                budget,
                macro_memory_bytes: self.options.macro_memory_bytes,
                session_policy: self.options.session_policy,
                worker_root: (self.options.persistent_worker
                    && self.options.use_cache
                    && self.options.session_policy == SessionPolicy::Ephemeral)
                    .then(|| self.project.root.join("seal/worker")),
            },
            self.options.progress.clone(),
            remote,
        )?))
    }

    fn frontend_settings(&self, context: &ActionContext) -> FrontendSettings {
        let color = seal_diagnostics::should_use_color(
            self.options.diagnostic_color,
            std::io::stderr().is_terminal(),
            |key| std::env::var(key).ok(),
        );
        FrontendSettings {
            color: if color { "always" } else { "never" },
            memory_budget_mib: context
                .budget
                .requested_bytes()
                .map(|bytes| (bytes / seal_resources::MIB).max(1)),
            macro_memory_mib: context
                .macro_memory_bytes
                .map(|bytes| (bytes / seal_resources::MIB).max(1)),
            macro_watchdog_secs: self.options.macro_watchdog_secs,
        }
    }

    fn check_arguments(&self, context: &ActionContext, base: &[String]) -> Vec<String> {
        let mut arguments = base.to_vec();
        if !arguments
            .iter()
            .any(|value| value.starts_with("--memory-budget"))
            && let Some(bytes) = context.budget.requested_bytes()
        {
            arguments.push(format!(
                "--memory-budget={}",
                (bytes / seal_resources::MIB).max(1)
            ));
        }
        if !arguments
            .iter()
            .any(|value| value.starts_with("--macro-memory"))
            && let Some(bytes) = context.macro_memory_bytes
        {
            arguments.push(format!(
                "--macro-memory={}",
                (bytes / seal_resources::MIB).max(1)
            ));
        }
        if !arguments
            .iter()
            .any(|value| value.starts_with("--macro-watchdog"))
            && let Some(seconds) = self.options.macro_watchdog_secs
        {
            arguments.push(format!("--macro-watchdog={seconds}"));
        }
        arguments
    }

    fn target(&self, job: &JobRequest) -> Target {
        self.project
            .execution_target(
                job.package,
                &job.target,
                job.options.group,
                Some(&job.options.target),
            )
            .expect("the CLI selects existing targets")
    }

    fn label(&self, job: &JobRequest) -> String {
        format!("{}.{}", self.project.package(job.package).name, job.target)
    }

    fn diagnostic_output(
        &self,
        job: &JobRequest,
        context: &ActionContext,
        record: &ActionRecord,
    ) -> BuildResult<DiagnosticOutput> {
        Ok(DiagnosticOutput {
            package: self.project.package(job.package).name.clone(),
            target: job.target.clone(),
            stdout: output_bytes(context, record, "stdout")?,
            stderr: output_bytes(context, record, "stderr")?,
        })
    }

    fn plan_options(&self, job: &JobRequest) -> PlanOptions {
        let mut options = job.options.clone();
        options.mode = seal_plan::BuildMode::Build;
        options
    }

    fn build_generators(
        &self,
        context: &Arc<ActionContext>,
        generators: &[&JobRequest],
        diagnostics: &mut Vec<DiagnosticOutput>,
    ) -> BuildResult<Vec<GeneratorOutput>> {
        if generators.is_empty() {
            return Ok(Vec::new());
        }
        let mut graph = ActionGraph::new();
        let mut frontends = Vec::new();
        for job in generators {
            let options = self.plan_options(job);
            let plan = self
                .project
                .compile_plan(job.package, &job.target, &options)?;
            let count = plan.profile.codegen_units.max(1);
            let settings = LinkSettings::from_plan(&plan);
            let frontend = Arc::new(FrontendAction::new(
                self.label(job),
                plan,
                count,
                &self.project.root,
                &context.temp_root,
                self.frontend_settings(context),
            )?);
            let key = graph.add(Action::Frontend(frontend), Vec::new())?;
            frontends.push((*job, key, count, settings));
        }
        let records = graph.execute(context, self.options.jobs)?;
        for (job, key, _, _) in &frontends {
            let record = records.get(key).ok_or_else(|| {
                BuildError::action(format!("the frontend `{}` produced no record", job.target))
            })?;
            diagnostics.push(self.diagnostic_output(job, context, record)?);
        }
        let mut result = Vec::new();
        for (job, frontend_key, count, settings) in frontends {
            let target = self.target(job);
            let path = target_output(self.project, &target);
            let link_key = {
                let frontend = records.get(&frontend_key).ok_or_else(|| {
                    BuildError::action(format!("the frontend `{}` produced no record", job.target))
                })?;
                let mono = frontend
                    .output("mono")
                    .ok_or_else(|| BuildError::action("the frontend produced no mono artifact"))?;
                let metadata = frontend
                    .output("link-metadata")
                    .ok_or_else(|| BuildError::action("the frontend produced no link metadata"))?;
                let objects =
                    self.codegen_objects(context, &self.label(job), mono.digest, count)?;
                let mut link_graph = ActionGraph::new();
                let link = Arc::new(LinkAction::new(
                    self.label(job),
                    LinkActionSpec {
                        kind: LinkKind::Executable,
                        objects,
                        metadata: metadata.digest,
                        native: Vec::new(),
                        link_args: self.options.link_args.clone(),
                        linker: target.linker.as_ref().map(OsString::from),
                        settings,
                        temp_root: &context.temp_root,
                    },
                ));
                let key = link_graph.add(Action::Link(link), Vec::new())?;
                let link_records = link_graph.execute(context, self.options.jobs)?;
                let record = link_records
                    .get(&key)
                    .ok_or_else(|| BuildError::action("the generator link produced no record"))?;
                materialize_record(
                    context,
                    record,
                    "executable",
                    &path,
                    &format!("generator `{}`", job.target),
                )?;
                key
            };
            let link_record = context
                .cache
                .lookup(link_key)?
                .ok_or_else(|| BuildError::action("the generator executable disappeared"))?;
            let tool = link_record
                .output("executable")
                .map(|output| output.digest)
                .ok_or_else(|| BuildError::action("the generator executable disappeared"))?;
            let output_globs = target.generator_outputs.clone();
            self.reject_output_glob_collisions(job, &output_globs)?;
            let output_dirs =
                output_directories(&self.project.package(job.package).root, &output_globs)?;
            let inputs: Vec<ActionInput> = target
                .generator_inputs
                .iter()
                .map(|input| {
                    ActionInput::from_file(
                        input
                            .strip_prefix(&self.project.package(job.package).root)
                            .map(slash_path)
                            .unwrap_or_else(|_| input.display().to_string()),
                        input,
                    )
                })
                .collect::<Result<_, _>>()?;
            let generate = Arc::new(GenerateAction::new(
                &self.project.package(job.package).root,
                &job.target,
                tool,
                inputs,
                output_globs,
                output_dirs,
                &context.temp_root,
            )?);
            let mut generate_graph = ActionGraph::new();
            let generate_key = generate_graph.add(Action::Generate(generate), Vec::new())?;
            let generated = generate_graph.execute(context, self.options.jobs)?;
            let record = generated
                .get(&generate_key)
                .ok_or_else(|| BuildError::action("the generator produced no record"))?;
            let mut artifacts = Vec::new();
            for output in &record.outputs {
                let artifact = self.project.package(job.package).root.join(&output.name);
                materialize_record(
                    context,
                    record,
                    &output.name,
                    &artifact,
                    &format!("generator `{}`", job.target),
                )?;
                artifacts.push(artifact);
            }
            self.reject_generated_collisions(job, &artifacts)?;
            artifacts.sort();
            result.push(GeneratorOutput {
                job: job.clone(),
                artifacts,
                built: BuiltTarget {
                    package: self.project.package(job.package).name.clone(),
                    target: job.target.clone(),
                    path,
                    key: link_key.to_hex(),
                    cached: context.was_cached(link_key),
                    test_index: None,
                },
            });
        }
        Ok(result)
    }

    fn build_regular(
        &self,
        context: &Arc<ActionContext>,
        jobs: &[&JobRequest],
        generated: &BTreeMap<(usize, String), Vec<PathBuf>>,
        native: &[NativeResult],
        diagnostics: &mut Vec<DiagnosticOutput>,
    ) -> BuildResult<Vec<BuiltTarget>> {
        if jobs.is_empty() {
            return Ok(Vec::new());
        }
        let mut graph = ActionGraph::new();
        let mut frontends = Vec::new();
        for job in jobs {
            let target = self.target(job);
            let mut options = self.plan_options(job);
            let mut extras = Vec::new();
            for generator in &target.generated {
                if let Some(files) = generated.get(&(job.package, generator.clone())) {
                    extras.extend(files.iter().cloned());
                }
            }
            extras.sort();
            extras.dedup();
            options.extra_files = extras;
            let plan = self
                .project
                .compile_plan(job.package, &job.target, &options)?;
            let path = plan
                .output
                .clone()
                .unwrap_or_else(|| target_output(self.project, &target));
            let count = if target.is_executable() {
                plan.profile.codegen_units.max(1)
            } else {
                1
            };
            let settings = LinkSettings::from_plan(&plan);
            let frontend = Arc::new(FrontendAction::new(
                self.label(job),
                plan,
                count,
                &self.project.root,
                &context.temp_root,
                self.frontend_settings(context),
            )?);
            let key = graph.add(Action::Frontend(frontend), Vec::new())?;
            frontends.push((*job, key, path, count, settings));
        }
        let records = graph.execute(context, self.options.jobs)?;
        for (job, key, _, _, _) in &frontends {
            let record = records.get(key).ok_or_else(|| {
                BuildError::action(format!("the frontend `{}` produced no record", job.target))
            })?;
            diagnostics.push(self.diagnostic_output(job, context, record)?);
        }

        let mut codegen_graph = ActionGraph::new();
        let mut codegen_keys = Vec::new();
        for (job, frontend_key, path, count, _settings) in &frontends {
            let frontend = records.get(frontend_key).ok_or_else(|| {
                BuildError::action(format!("the frontend `{}` produced no record", job.target))
            })?;
            let mono = frontend
                .output("mono")
                .ok_or_else(|| BuildError::action("the frontend produced no mono artifact"))?;
            let units = mono_units(context, mono.digest)?;
            if units.units.len() != *count as usize {
                return Err(BuildError::action(format!(
                    "the frontend for `{}` wrote {} units but the build expected {count}",
                    job.target,
                    units.units.len()
                )));
            }
            let mut keys = Vec::new();
            for (cgu, unit) in units.units.into_iter().enumerate() {
                let action = Arc::new(CodegenAction::new(
                    self.label(job),
                    mono.digest,
                    units.profile,
                    unit,
                    cgu as u32,
                    &context.temp_root,
                ));
                keys.push(codegen_graph.add(Action::Codegen(action), Vec::new())?);
            }
            codegen_keys.push((*job, *frontend_key, path.clone(), keys, _settings.clone()));
        }
        let codegen_records = codegen_graph.execute(context, self.options.jobs)?;

        let mut link_graph = ActionGraph::new();
        let mut links = Vec::new();
        let mut outputs = Vec::new();
        for (job, frontend_key, path, keys, settings) in &codegen_keys {
            let target = self.target(job);
            let frontend = records.get(frontend_key).ok_or_else(|| {
                BuildError::action(format!("the frontend `{}` produced no record", job.target))
            })?;
            if target.kind == TargetKind::Lib {
                let first = keys
                    .first()
                    .ok_or_else(|| BuildError::action("the codegen graph produced no unit"))?;
                let record = codegen_records
                    .get(first)
                    .ok_or_else(|| BuildError::action("the codegen produced no record"))?;
                materialize_record(
                    context,
                    record,
                    "object",
                    path,
                    &format!("target `{}`", job.target),
                )?;
                outputs.push(built_target(self.project, job, path, *first, context, None));
                continue;
            }
            let objects = keys
                .iter()
                .map(|key| {
                    codegen_records
                        .get(key)
                        .and_then(|record| record.output("object"))
                        .map(|output| output.digest)
                        .ok_or_else(|| {
                            BuildError::action(format!(
                                "the codegen for `{}` produced no object",
                                job.target
                            ))
                        })
                })
                .collect::<BuildResult<Vec<_>>>()?;
            let metadata = frontend
                .output("link-metadata")
                .ok_or_else(|| BuildError::action("the frontend produced no link metadata"))?;
            let kind = match target.kind {
                TargetKind::Staticlib => LinkKind::StaticLib,
                TargetKind::Cdylib => LinkKind::Cdylib,
                _ => LinkKind::Executable,
            };
            let link = Arc::new(LinkAction::new(
                self.label(job),
                LinkActionSpec {
                    kind,
                    objects,
                    metadata: metadata.digest,
                    native: self.native_for(job, native),
                    link_args: self.options.link_args.clone(),
                    linker: target.linker.as_ref().map(OsString::from),
                    settings: settings.clone(),
                    temp_root: &context.temp_root,
                },
            ));
            let key = link_graph.add(Action::Link(link), Vec::new())?;
            links.push((*job, key, path.clone()));
        }
        let link_records = link_graph.execute(context, self.options.jobs)?;
        for (job, key, path) in links {
            let record = link_records
                .get(&key)
                .ok_or_else(|| BuildError::action("the link produced no record"))?;
            let output_name = match self.target(job).kind {
                TargetKind::Staticlib | TargetKind::Cdylib => "library",
                _ => "executable",
            };
            materialize_record(
                context,
                record,
                output_name,
                &path,
                &format!("target `{}`", job.target),
            )?;
            let test_index = record
                .output("test-index")
                .map(|output| context.cache.cas().get(output.digest))
                .transpose()?;
            outputs.push(built_target(
                self.project,
                job,
                &path,
                key,
                context,
                test_index,
            ));
        }
        Ok(outputs)
    }

    /// Runs every code generation unit and returns the object digests in order.
    fn codegen_objects(
        &self,
        context: &Arc<ActionContext>,
        label: &str,
        mono: Digest,
        count: u32,
    ) -> BuildResult<Vec<Digest>> {
        let units = mono_units(context, mono)?;
        if units.units.len() != count as usize {
            return Err(BuildError::action(format!(
                "the frontend for `{label}` wrote {} units but the build expected {count}",
                units.units.len()
            )));
        }
        let mut graph = ActionGraph::new();
        let mut keys = Vec::with_capacity(count as usize);
        for (cgu, unit) in units.units.into_iter().enumerate() {
            let action = Arc::new(CodegenAction::new(
                label,
                mono,
                units.profile,
                unit,
                cgu as u32,
                &context.temp_root,
            ));
            keys.push(graph.add(Action::Codegen(action), Vec::new())?);
        }
        let records = graph.execute(context, self.options.jobs)?;
        keys.iter()
            .map(|key| {
                records
                    .get(key)
                    .and_then(|record| record.output("object"))
                    .map(|output| output.digest)
                    .ok_or_else(|| {
                        BuildError::action(format!("the codegen for `{label}` produced no object"))
                    })
            })
            .collect()
    }

    fn native_for(&self, job: &JobRequest, native: &[NativeResult]) -> Vec<NativeResult> {
        let target = self.target(job);
        let package = &self.project.package(job.package).name;
        native
            .iter()
            .filter(|entry| &entry.package == package && target.native.contains(&entry.alias))
            .cloned()
            .collect()
    }

    fn resolve_native(
        &self,
        context: &Arc<ActionContext>,
        jobs: &[&JobRequest],
    ) -> BuildResult<Vec<NativeResult>> {
        let mut wanted: BTreeSet<(usize, String)> = BTreeSet::new();
        for job in jobs {
            for alias in &self.target(job).native {
                wanted.insert((job.package, alias.clone()));
            }
        }
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let pkg_config = which("pkg-config");
        let pkg_config_path = std::env::var("PKG_CONFIG_PATH").ok();
        let mut graph = ActionGraph::new();
        let mut keys = Vec::new();
        for (package_index, alias) in &wanted {
            let package = self.project.package(*package_index);
            let declaration = package.manifest.native.get(alias).ok_or_else(|| {
                BuildError::native(format!(
                    "the package `{}` has no native dependency `{alias}`",
                    package.name
                ))
            })?;
            let action = Arc::new(NativeAction::new(
                &package.name,
                alias,
                &package.root,
                declaration,
                pkg_config.as_deref(),
                pkg_config_path.as_deref(),
            )?);
            keys.push(graph.add(Action::Native(action), Vec::new())?);
        }
        let records = graph.execute(context, self.options.jobs)?;
        let mut results = Vec::new();
        for key in keys {
            let record = records
                .get(&key)
                .ok_or_else(|| BuildError::native("the native probe produced no record"))?;
            let output = record
                .output("result")
                .ok_or_else(|| BuildError::native("the native probe produced no result"))?;
            let bytes = context.cache.cas().get(output.digest)?;
            let result: NativeResult = serde_json::from_slice(&bytes).map_err(|error| {
                BuildError::native(format!("invalid native probe result: {error}"))
            })?;
            results.push(result);
        }
        results.sort_by(|left, right| {
            left.package
                .cmp(&right.package)
                .then_with(|| left.alias.cmp(&right.alias))
        });
        Ok(results)
    }

    fn reject_output_glob_collisions(&self, job: &JobRequest, globs: &[String]) -> BuildResult<()> {
        let package = self.project.package(job.package);
        let mut builder = globset::GlobSetBuilder::new();
        for glob in globs {
            builder.add(globset::Glob::new(glob).map_err(|error| {
                BuildError::generator(format!("invalid output glob `{glob}`: {error}"))
            })?);
        }
        let matcher = builder
            .build()
            .map_err(|error| BuildError::generator(format!("invalid output globs: {error}")))?;
        for file in &package.files {
            let relative = file
                .strip_prefix(&package.root)
                .map(slash_path)
                .unwrap_or_else(|_| file.display().to_string());
            if matcher.is_match(&relative) {
                return Err(BuildError::generator(format!(
                    "the generator `{}` output glob matches the source file `{relative}`; generated files cannot overwrite sources",
                    job.target
                )));
            }
        }
        Ok(())
    }

    fn reject_generated_collisions(
        &self,
        job: &JobRequest,
        artifacts: &[PathBuf],
    ) -> BuildResult<()> {
        let package = self.project.package(job.package);
        let mut seen = BTreeSet::new();
        for artifact in artifacts {
            if package.files.contains(artifact) {
                return Err(BuildError::generator(format!(
                    "the generator `{}` output `{}` collides with a source file of `{}`",
                    job.target,
                    artifact.display(),
                    package.name
                )));
            }
            if !seen.insert(artifact.clone()) {
                return Err(BuildError::conflict(format!(
                    "the generator `{}` produced `{}` twice",
                    job.target,
                    artifact.display()
                )));
            }
        }
        Ok(())
    }
}

struct GeneratorOutput {
    job: JobRequest,
    artifacts: Vec<PathBuf>,
    built: BuiltTarget,
}

fn target_output(project: &Project, target: &Target) -> PathBuf {
    if let Some(path) = &target.output {
        return project.root.join(path);
    }
    let directory = project
        .root
        .join("seal")
        .join("target")
        .join(target.profile.clone().unwrap_or_else(|| "dev".to_owned()));
    let name = match target.kind {
        TargetKind::Lib => format!("lib{}.o", target.name),
        TargetKind::Staticlib => seal_plan::static_library_name(&target.name),
        TargetKind::Cdylib => seal_plan::shared_library_name(&target.name),
        _ => target.name.clone(),
    };
    directory.join(name)
}

/// Returns one digest per `.sealmono` unit, in CGU order.
struct MonoUnits {
    profile: Digest,
    units: Vec<Digest>,
}

fn mono_units(context: &ActionContext, mono: Digest) -> BuildResult<MonoUnits> {
    let path = context.cache.cas().object_path(mono);
    let archive = seal_metadata::read_archive_file(&path)
        .map_err(|error| BuildError::action(format!("cannot read the mono artifact: {error}")))?;
    let manifest = archive.manifest();
    let profile =
        serde_json::to_vec(&(manifest.target.as_str(), &manifest.profile, &manifest.entry))
            .map_err(|error| {
                BuildError::action(format!("cannot hash the mono profile: {error}"))
            })?;
    Ok(MonoUnits {
        profile: Digest::of_bytes(&profile),
        units: archive
            .modules()
            .iter()
            .map(|bytes| Digest::of_bytes(bytes))
            .collect(),
    })
}

fn output_bytes(
    context: &ActionContext,
    record: &ActionRecord,
    name: &str,
) -> BuildResult<Vec<u8>> {
    match record.output(name) {
        Some(output) => Ok(context.cache.cas().get(output.digest)?),
        None => Ok(Vec::new()),
    }
}

fn built_target(
    project: &Project,
    job: &JobRequest,
    path: &Path,
    key: Digest,
    context: &ActionContext,
    test_index: Option<Vec<u8>>,
) -> BuiltTarget {
    BuiltTarget {
        package: project.package(job.package).name.clone(),
        target: job.target.clone(),
        path: path.to_path_buf(),
        key: key.to_hex(),
        cached: context.was_cached(key),
        test_index,
    }
}

fn output_directories(package_root: &Path, globs: &[String]) -> BuildResult<Vec<PathBuf>> {
    let mut directories = BTreeSet::new();
    for glob in globs {
        let first = glob.find(['*', '?', '[']).unwrap_or(glob.len());
        let prefix = &glob[..first];
        let directory = prefix.rsplit_once('/').map(|(directory, _)| directory);
        let Some(directory) = directory.filter(|directory| !directory.is_empty()) else {
            return Err(BuildError::generator(format!(
                "the output glob `{glob}` must name a directory"
            )));
        };
        directories.insert(package_root.join(directory));
    }
    Ok(directories.into_iter().collect())
}

fn materialize_record(
    context: &ActionContext,
    record: &ActionRecord,
    name: &str,
    destination: &Path,
    label: &str,
) -> BuildResult<()> {
    let output = record.output(name).ok_or_else(|| {
        BuildError::action(format!("the action `{label}` produced no `{name}` output"))
    })?;
    context
        .cache
        .cas()
        .materialize(output.digest, destination)?;
    set_mode(destination, output.mode)?;
    Ok(())
}

fn set_mode(path: &Path, mode: u32) -> BuildResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| {
            BuildError::action(format!(
                "cannot set the mode of `{}`: {error}",
                path.display()
            ))
        })?;
    }
    let _ = mode;
    Ok(())
}

fn redacted_remote_message(
    token: Option<&seal_remote::RemoteToken>,
    error: &seal_remote::RemoteError,
) -> String {
    token.map_or_else(
        || error.message().to_owned(),
        |token| token.redact(error.message()),
    )
}

fn emit_remote_unavailable(progress: &Option<Arc<ProgressFn>>, reason: &str) {
    if let Some(progress) = progress {
        progress(ProgressEvent::RemoteUnavailable {
            reason: reason.to_owned(),
        });
    }
}

fn which(program: &str) -> Option<PathBuf> {
    if program.contains(['/', '\\']) {
        let path = PathBuf::from(program);
        return path.is_file().then_some(path);
    }
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Removes build outputs and the local cache.
pub fn clean(root: &Path) -> BuildResult<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for relative in ["seal/cache", "seal/target", "seal/worker"] {
        let path = root.join(relative);
        if path.exists() {
            fs::remove_dir_all(&path).map_err(|error| {
                BuildError::cache(format!("cannot remove `{}`: {error}", path.display()))
            })?;
            removed.push(path);
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::output_directories;

    #[test]
    fn output_directories_come_from_the_literal_prefix() {
        let root = Path::new("/project");
        let directories = output_directories(
            root,
            &[
                "generated/**/*.sl".to_owned(),
                "src/generated/*.sl".to_owned(),
            ],
        )
        .expect("valid globs");
        assert_eq!(
            directories,
            vec![root.join("generated"), root.join("src/generated")]
        );
    }

    #[test]
    fn an_output_glob_without_a_directory_is_rejected() {
        assert!(output_directories(Path::new("/project"), &["*.sl".to_owned()]).is_err());
    }
}
