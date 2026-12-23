//! The concrete actions of a project build.
//!
//! Every action has a content key computed from its input digests, hashed
//! environment, and display command. Execution returns an [`ActionRecord`]
//! whose outputs are already stored in the content-addressed store, so storing
//! the record is the commit point of the action.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_cas::{ActionInput, ActionOutput, ActionRecord, Digest};
use seal_codegen::ObjectLink;
use seal_manifest::NativeManifest;
use seal_plan::{BuildMode, CompilePlan};
use seal_query::{DiskCache, QueryKey, QueryKind};
use seal_sandbox::{SandboxPolicy, SandboxRequest};
use seal_target::{PanicStrategy, RuntimePolicy};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::check::CheckAction;
use crate::context::ActionContext;
use crate::error::{BuildError, BuildResult};

/// Format version of build actions whose cached outputs carry link metadata
/// and captured diagnostics.
const ACTION_FORMAT_VERSION: &str = "3";

pub(crate) fn action_environment() -> BTreeMap<String, Digest> {
    BTreeMap::from([
        (
            "seal.build.format".to_owned(),
            Digest::of_bytes(ACTION_FORMAT_VERSION.as_bytes()),
        ),
        (
            "seal.compiler".to_owned(),
            Digest::of_bytes(env!("CARGO_PKG_VERSION").as_bytes()),
        ),
    ])
}

pub(crate) fn compiler_environment(plan: &CompilePlan) -> BTreeMap<String, Digest> {
    let mut environment = action_environment();
    environment.insert(
        "seal.toolchain".to_owned(),
        Digest::of_bytes(plan.metadata.toolchain.as_bytes()),
    );
    environment
}

/// One node of the action graph.
#[derive(Clone, Debug)]
pub(crate) enum Action {
    /// Analyze one target without writing an artifact or link.
    Check(Arc<CheckAction>),
    /// Analyze one target and write its `.sealmono` artifact.
    Frontend(Arc<FrontendAction>),
    /// Turn one `.sealmono` unit into one native object.
    Codegen(Arc<CodegenAction>),
    /// Link one object into an executable.
    Link(Arc<LinkAction>),
    /// Run a generator executable and collect its declared outputs.
    Generate(Arc<GenerateAction>),
    /// Resolve one native dependency.
    Native(Arc<NativeAction>),
}

impl Action {
    /// Returns the record kind.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Check(_) => "check",
            Self::Frontend(_) => "frontend",
            Self::Codegen(_) => "codegen-cgu",
            Self::Link(_) => "link",
            Self::Generate(_) => "generate",
            Self::Native(_) => "native-probe",
        }
    }

    /// Returns the human-readable label.
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Check(action) => &action.label,
            Self::Frontend(action) => &action.label,
            Self::Codegen(action) => &action.label,
            Self::Link(action) => &action.label,
            Self::Generate(action) => &action.label,
            Self::Native(action) => &action.label,
        }
    }

    /// Returns the input files of this action.
    pub(crate) fn inputs(&self) -> &[ActionInput] {
        match self {
            Self::Check(action) => &action.inputs,
            Self::Frontend(action) => &action.inputs,
            Self::Codegen(action) => &action.inputs,
            Self::Link(action) => &action.inputs,
            Self::Generate(action) => &action.inputs,
            Self::Native(action) => &action.inputs,
        }
    }

    /// Returns the hashed environment of this action.
    pub(crate) fn environment(&self) -> BTreeMap<String, Digest> {
        match self {
            Self::Check(action) => action.environment(),
            Self::Frontend(action) => action.environment(),
            Self::Codegen(action) => action.environment(),
            Self::Link(action) => action.environment(),
            Self::Generate(action) => action.environment(),
            Self::Native(action) => action.environment.clone(),
        }
    }

    /// Returns the display command used for cache explanation.
    pub(crate) fn command(&self) -> Vec<String> {
        match self {
            Self::Check(action) => action.command(),
            Self::Frontend(action) => action.command(),
            Self::Codegen(action) => action.command(),
            Self::Link(action) => action.command(),
            Self::Generate(action) => action.command(),
            Self::Native(action) => action.command(),
        }
    }

    pub(crate) fn execute(&self, context: &ActionContext) -> BuildResult<ActionRecord> {
        match self {
            Self::Check(action) => action.execute(context),
            Self::Frontend(action) => action.execute(context),
            Self::Codegen(action) => action.execute(context),
            Self::Link(action) => action.execute(context),
            Self::Generate(action) => action.execute(context),
            Self::Native(action) => action.execute(context),
        }
    }

    /// Returns the output names this action must produce, or an empty list for
    /// actions whose outputs are discovered at execution time.
    pub(crate) fn output_names(&self) -> Vec<String> {
        match self {
            Self::Check(_) => vec![
                "exit-code".to_owned(),
                "stdout".to_owned(),
                "stderr".to_owned(),
            ],
            Self::Frontend(_) => vec![
                "mono".to_owned(),
                "link-metadata".to_owned(),
                "stdout".to_owned(),
                "stderr".to_owned(),
            ],
            Self::Codegen(_) => vec!["object".to_owned()],
            Self::Link(action) => vec![action.kind.output_name().to_owned()],
            Self::Generate(_) | Self::Native(_) => Vec::new(),
        }
    }

    /// Returns whether this action participates in the action cache.
    pub(crate) fn uses_cache(&self) -> bool {
        match self {
            Self::Check(action) => action.uses_cache(),
            _ => true,
        }
    }

    /// Returns whether `record` is valid for this action.
    pub(crate) fn validate_record(&self, record: &ActionRecord) -> Result<(), String> {
        if record.kind != self.kind() {
            return Err(format!(
                "expected a `{}` record, found `{}`",
                self.kind(),
                record.kind
            ));
        }
        for name in self.output_names() {
            if record.output(&name).is_none() {
                return Err(format!("missing output `{name}`"));
            }
        }
        Ok(())
    }

    /// Returns whether a freshly executed record is deterministic and usable by
    /// later invocations.
    pub(crate) fn cacheable(
        &self,
        context: &ActionContext,
        record: &ActionRecord,
    ) -> BuildResult<bool> {
        match self {
            Self::Check(_) => {
                let Some(output) = record.output("exit-code") else {
                    return Ok(false);
                };
                let bytes = context.cache.cas().get(output.digest)?;
                if !matches!(bytes.as_slice(), [0] | [1]) {
                    return Ok(false);
                }
                Ok(!record_contains_resource_guard(context, record)?)
            }
            Self::Frontend(_) => Ok(!record_contains_resource_guard(context, record)?),
            _ => Ok(true),
        }
    }

    /// Returns whether this action can run on a remote worker.
    pub(crate) fn supports_remote_execution(&self) -> bool {
        matches!(self, Self::Frontend(_) | Self::Codegen(_))
    }

    /// Builds the remote command for an action that supports remote execution.
    pub(crate) fn remote_spec(
        &self,
        context: &ActionContext,
    ) -> BuildResult<Option<seal_remote::RemoteExecutionRequest>> {
        crate::remote_action::spec(self, context)
    }
}

/// Returns whether a record carries the environment-dependent macro resource
/// guard (`E2335`). Such outcomes must never enter the cache because a later
/// invocation with more memory accepts the same program.
fn record_contains_resource_guard(
    context: &ActionContext,
    record: &ActionRecord,
) -> BuildResult<bool> {
    for name in ["stdout", "stderr"] {
        let Some(output) = record.output(name) else {
            continue;
        };
        let bytes = context.cache.cas().get(output.digest)?;
        if mentions_resource_guard(&bytes) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn mentions_resource_guard(bytes: &[u8]) -> bool {
    bytes.windows(5).any(|window| window == b"E2335")
}

/// Diagnostic and resource options that belong to the frontend action key.
///
/// The memory budget is included only when it was explicitly requested. An
/// automatically detected budget changes with machine load and is a scheduling
/// policy, so it cannot be part of a stable cache identity.
#[derive(Clone, Debug)]
pub(crate) struct FrontendSettings {
    pub(crate) color: &'static str,
    pub(crate) memory_budget_mib: Option<u64>,
    pub(crate) macro_memory_mib: Option<u64>,
    pub(crate) macro_watchdog_secs: Option<u64>,
}

/// The `frontend` action: one compile plan to one object and link metadata.
#[derive(Clone, Debug)]
pub(crate) struct FrontendAction {
    pub(crate) label: String,
    pub(crate) plan: CompilePlan,
    cgu_count: u32,
    pub(crate) project_root: PathBuf,
    content_digest: Digest,
    inputs: Vec<ActionInput>,
    stdlib_root: Option<PathBuf>,
    temp_root: PathBuf,
    pub(crate) settings: FrontendSettings,
}

/// Inputs and identity shared by frontend and check actions.
pub(crate) struct PlanInputs {
    pub(crate) content_digest: Digest,
    pub(crate) inputs: Vec<ActionInput>,
    pub(crate) stdlib_root: Option<PathBuf>,
}

/// Hashes a compile plan without its volatile output path.
pub(crate) fn normalized_plan_digest(plan: &CompilePlan) -> BuildResult<Digest> {
    let mut key_plan = plan.clone();
    key_plan.output = None;
    let plan_bytes = serde_json::to_vec(&key_plan)
        .map_err(|error| BuildError::action(format!("cannot encode the compile plan: {error}")))?;
    Ok(Digest::of_bytes(&plan_bytes))
}

/// Hashes a plan without its output path, every source file, and the standard
/// library files.
pub(crate) fn plan_inputs(plan: &CompilePlan, project_root: &Path) -> BuildResult<PlanInputs> {
    let plan_digest = normalized_plan_digest(plan)?;
    let mut inputs = vec![ActionInput {
        path: "plan".to_owned(),
        digest: plan_digest,
    }];
    for package in &plan.packages {
        for file in &package.files {
            let name = relative_name(&file.path, project_root);
            inputs.push(ActionInput::from_file(name, &file.path)?);
        }
    }
    let stdlib_root = standard_library_inputs(plan, &mut inputs)?;
    let mut identity = plan_digest.to_hex();
    for input in inputs.iter().skip(1) {
        identity.push(':');
        identity.push_str(&input.path);
        identity.push(':');
        identity.push_str(&input.digest.to_hex());
    }
    let content_digest = Digest::of_bytes(identity.as_bytes());
    Ok(PlanInputs {
        content_digest,
        inputs,
        stdlib_root,
    })
}

impl FrontendAction {
    /// Creates the action for one build plan.
    pub(crate) fn new(
        label: impl Into<String>,
        mut plan: CompilePlan,
        cgu_count: u32,
        project_root: &Path,
        temp_root: &Path,
        settings: FrontendSettings,
    ) -> BuildResult<Self> {
        plan.mode = BuildMode::Build;
        plan.profile.codegen_units = cgu_count.max(1);
        let PlanInputs {
            content_digest,
            inputs,
            stdlib_root,
        } = plan_inputs(&plan, project_root)?;
        Ok(Self {
            label: label.into(),
            plan,
            cgu_count: cgu_count.max(1),
            project_root: project_root.to_path_buf(),
            content_digest,
            inputs,
            stdlib_root,
            temp_root: temp_root.to_path_buf(),
            settings,
        })
    }

    fn environment(&self) -> BTreeMap<String, Digest> {
        compiler_environment(&self.plan)
    }

    fn command(&self) -> Vec<String> {
        let mut command = vec![
            "sealc".to_owned(),
            "build".to_owned(),
            "--emit=mono".to_owned(),
            format!("--target={}", self.plan.target),
            format!("--cgu={}", self.cgu_count),
            format!("--color={}", self.settings.color),
        ];
        if let Some(mib) = self.settings.memory_budget_mib {
            command.push(format!("--memory-budget={}", mib.max(1)));
        }
        if let Some(mib) = self.settings.macro_memory_mib {
            command.push(format!("--macro-memory={}", mib.max(1)));
        }
        if let Some(seconds) = self.settings.macro_watchdog_secs {
            command.push(format!("--macro-watchdog={seconds}"));
        }
        command.push(self.label.clone());
        command
    }

    fn payload_identity(&self) -> String {
        format!(
            "frontend:{}:{}:{}:{}:{}:{}:{}",
            self.content_digest.to_hex(),
            self.plan.metadata.toolchain,
            self.settings.color,
            self.settings.memory_budget_mib.unwrap_or(0),
            self.settings.macro_memory_mib.unwrap_or(0),
            self.settings.macro_watchdog_secs.unwrap_or(0),
            env!("CARGO_PKG_VERSION"),
        )
    }

    fn execute(&self, context: &ActionContext) -> BuildResult<ActionRecord> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let work = self.temp_root.join(format!(
            "frontend-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&work).map_err(|error| {
            BuildError::action(format!("cannot create `{}`: {error}", work.display()))
        })?;
        let mono = work.join("artifact.sealmono");
        let metadata = work.join("link.json");
        let plan_path = work.join("plan.json");
        // Source contents are inputs, not part of the plan JSON. Keying only by
        // the plan would serve a stale artifact after a source edit. Diagnostics
        // depend on the presentation options too, so they share the same key.
        let query_key = QueryKey::new(QueryKind::CodegenCgu, self.payload_identity());
        if context.use_cache
            && let Some(payload) = load_frontend_payload(&context.query_cache, &query_key)
        {
            fs::write(&mono, &payload.mono).map_err(|error| {
                BuildError::action(format!("cannot write `{}`: {error}", mono.display()))
            })?;
            fs::write(&metadata, &payload.metadata).map_err(|error| {
                BuildError::action(format!("cannot write `{}`: {error}", metadata.display()))
            })?;
            let mono_digest = context.cache.cas().put_file(&mono)?;
            let metadata_digest = context.cache.cas().put_bytes(&payload.metadata)?;
            let stdout_digest = context.cache.cas().put_bytes(&payload.stdout)?;
            let stderr_digest = context.cache.cas().put_bytes(&payload.stderr)?;
            let _ = fs::remove_dir_all(&work);
            return Ok(ActionRecord::new(
                "frontend",
                self.inputs.clone(),
                vec![
                    ActionOutput::data("mono", mono_digest),
                    ActionOutput::data("link-metadata", metadata_digest),
                    ActionOutput::data("stdout", stdout_digest),
                    ActionOutput::data("stderr", stderr_digest),
                ],
            )
            .with_command(self.command()));
        }
        let mut plan = self.plan.clone();
        plan.output = Some(mono.clone());
        plan.write(&plan_path).map_err(|error| {
            BuildError::action(format!("cannot write the compile plan: {error}"))
        })?;

        let mut arguments = vec![
            "sealc".to_owned(),
            "build".to_owned(),
            "--plan-file".to_owned(),
            plan_path.display().to_string(),
            "--emit=mono".to_owned(),
            "--remap-path-prefix".to_owned(),
            format!("{}=.", self.project_root.display()),
            "--link-metadata".to_owned(),
            metadata.display().to_string(),
            format!("--color={}", self.settings.color),
        ];
        if let Some(mib) = self.settings.memory_budget_mib {
            arguments.push(format!("--memory-budget={}", mib.max(1)));
        }
        if let Some(mib) = self.settings.macro_memory_mib {
            arguments.push(format!("--macro-memory={}", mib.max(1)));
        }
        if let Some(seconds) = self.settings.macro_watchdog_secs {
            arguments.push(format!("--macro-watchdog={seconds}"));
        }
        if let Some(root) = &self.stdlib_root {
            arguments.push("--remap-path-prefix".to_owned());
            arguments.push(format!("{}=<stdlib>", root.display()));
        }
        // The expansion cache belongs to the project, so the build names its
        // directory: the front end is invoked from wherever the build runs and
        // cannot guess the project root. `--no-cache` turns it off with every
        // other reuse of earlier work. When the environment names the cache,
        // the driver reads it directly and can also disable it with `off`.
        if !context.use_cache {
            arguments.push("--no-macro-cache".to_owned());
        } else if std::env::var_os(seal_driver::MACRO_CACHE_DIR_ENV).is_none() {
            arguments.push("--macro-cache-dir".to_owned());
            arguments.push(
                seal_project::expansion_cache_dir(&self.project_root)
                    .display()
                    .to_string(),
            );
        }
        // The driver still shares process-wide LLVM state. Serializing the
        // frontend keeps concurrent links, generators, and probes meaningful
        // while codegen stays single-threaded until the split pipeline lands.
        let captured = {
            let _guard = FRONTEND_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            seal_driver::run_captured_with_policy(arguments, context.session_policy)
        };
        if !captured.success() {
            let _ = io::stdout().write_all(&captured.stdout);
            let _ = io::stderr().write_all(&captured.stderr);
            let _ = io::stdout().flush();
            let _ = io::stderr().flush();
            let _ = fs::remove_dir_all(&work);
            return Err(BuildError::action(format!(
                "the frontend action `{}` failed",
                self.label
            )));
        }
        let mono_digest = context.cache.cas().put_file(&mono)?;
        let metadata_bytes = read_link_metadata(&metadata, &self.label)?;
        if context.use_cache
            && let Ok(mono_bytes) = fs::read(&mono)
            && !mono_bytes.is_empty()
        {
            store_frontend_payload(
                &context.query_cache,
                &query_key,
                &mono_bytes,
                &metadata_bytes,
                &captured.stdout,
                &captured.stderr,
            );
        }
        let metadata_digest = context.cache.cas().put_bytes(&metadata_bytes)?;
        let stdout_digest = context.cache.cas().put_bytes(&captured.stdout)?;
        let stderr_digest = context.cache.cas().put_bytes(&captured.stderr)?;
        let _ = fs::remove_dir_all(&work);
        Ok(ActionRecord::new(
            "frontend",
            self.inputs.clone(),
            vec![
                ActionOutput::data("mono", mono_digest),
                ActionOutput::data("link-metadata", metadata_digest),
                ActionOutput::data("stdout", stdout_digest),
                ActionOutput::data("stderr", stderr_digest),
            ],
        )
        .with_command(self.command()))
    }
}

static FRONTEND_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const FRONTEND_PAYLOAD_MAGIC: &[u8; 8] = b"sealfp03";

/// Payload reused when the action cache lost a record but the query cache kept
/// the frontend bytes. The format is magic-tagged and length-prefixed for each
/// chunk so a corrupt, truncated, or older record is a miss, never a partial
/// artifact.
struct FrontendPayload {
    mono: Vec<u8>,
    metadata: Vec<u8>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn read_payload_chunk(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (length, rest) = bytes.split_first_chunk::<8>()?;
    let length = u64::from_le_bytes(*length);
    let length = usize::try_from(length).ok()?;
    let (chunk, rest) = rest.split_at_checked(length)?;
    Some((chunk, rest))
}

fn load_frontend_payload(cache: &DiskCache, key: &QueryKey) -> Option<FrontendPayload> {
    let bytes = cache.load(key).ok()??;
    let rest = bytes.strip_prefix(FRONTEND_PAYLOAD_MAGIC)?;
    let (mono, rest) = read_payload_chunk(rest)?;
    let (metadata, rest) = read_payload_chunk(rest)?;
    let (stdout, rest) = read_payload_chunk(rest)?;
    let (stderr, rest) = read_payload_chunk(rest)?;
    if mono.is_empty() || !rest.is_empty() {
        return None;
    }
    Some(FrontendPayload {
        mono: mono.to_vec(),
        metadata: metadata.to_vec(),
        stdout: stdout.to_vec(),
        stderr: stderr.to_vec(),
    })
}

fn store_frontend_payload(
    cache: &DiskCache,
    key: &QueryKey,
    mono: &[u8],
    metadata: &[u8],
    stdout: &[u8],
    stderr: &[u8],
) {
    let mut payload = Vec::new();
    payload.extend_from_slice(FRONTEND_PAYLOAD_MAGIC);
    for chunk in [mono, metadata, stdout, stderr] {
        payload.extend_from_slice(&(chunk.len() as u64).to_le_bytes());
        payload.extend_from_slice(chunk);
    }
    // The action cache is authoritative. A query-cache write failure only gives
    // up a future fast path, so it must not fail a successful build.
    let _ = cache.store(key, &payload);
}

fn read_link_metadata(metadata: &Path, label: &str) -> BuildResult<Vec<u8>> {
    match fs::read(metadata) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(b"{\"version\":1,\"libraries\":[]}".to_vec())
        }
        Err(error) => Err(BuildError::action(format!(
            "cannot read link metadata for `{label}`: {error}"
        ))),
    }
}

/// The `codegen-cgu` action: one `.sealmono` unit to one object.
#[derive(Clone, Debug)]
pub(crate) struct CodegenAction {
    pub(crate) label: String,
    pub(crate) mono: Digest,
    pub(crate) cgu: u32,
    inputs: Vec<ActionInput>,
    temp_root: PathBuf,
}

impl CodegenAction {
    /// Creates an action for one code generation unit.
    ///
    /// `profile` hashes the target, entry, optimization level, debug flag, and
    /// unit count. The unit digest alone is not enough: the same bitcode can be
    /// passed to code generation at different optimization levels, and those
    /// requests must not share a cache entry.
    pub(crate) fn new(
        label: impl Into<String>,
        mono: Digest,
        profile: Digest,
        unit: Digest,
        cgu: u32,
        temp_root: &Path,
    ) -> Self {
        let label = format!("{}.cgu{cgu}", label.into());
        Self {
            label,
            mono,
            cgu,
            inputs: vec![
                ActionInput {
                    path: "mono-profile".to_owned(),
                    digest: profile,
                },
                ActionInput {
                    path: format!("mono:cgu{cgu}"),
                    digest: unit,
                },
            ],
            temp_root: temp_root.to_path_buf(),
        }
    }

    fn environment(&self) -> BTreeMap<String, Digest> {
        BTreeMap::new()
    }

    fn command(&self) -> Vec<String> {
        vec![
            "sealc".to_owned(),
            "codegen".to_owned(),
            format!("--cgu={}", self.cgu),
            self.label.clone(),
        ]
    }

    fn execute(&self, context: &ActionContext) -> BuildResult<ActionRecord> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let work = self.temp_root.join(format!(
            "codegen-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&work).map_err(|error| {
            BuildError::action(format!("cannot create `{}`: {error}", work.display()))
        })?;
        let mono = context.cache.cas().object_path(self.mono);
        let object = work.join("artifact.o");
        let arguments = vec![
            "sealc".to_owned(),
            "codegen".to_owned(),
            "--mono".to_owned(),
            mono.display().to_string(),
            "--cgu".to_owned(),
            self.cgu.to_string(),
            "-o".to_owned(),
            object.display().to_string(),
        ];
        let status = seal_driver::run_from(arguments);
        if status != std::process::ExitCode::SUCCESS {
            let _ = fs::remove_dir_all(&work);
            return Err(BuildError::action(format!(
                "the codegen action `{}` failed",
                self.label
            )));
        }
        let digest = context.cache.cas().put_file(&object)?;
        let _ = fs::remove_dir_all(&work);
        Ok(ActionRecord::new(
            "codegen-cgu",
            self.inputs.clone(),
            vec![ActionOutput::data("object", digest)],
        )
        .with_command(self.command()))
    }
}

/// The artifact a link action produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkKind {
    /// A native executable with the C `main` wrapper.
    Executable,
    /// A static C library containing the objects and runtime.
    StaticLib,
    /// A shared C library containing the objects and runtime.
    Cdylib,
}

impl LinkKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Executable => "exe",
            Self::StaticLib => "staticlib",
            Self::Cdylib => "cdylib",
        }
    }

    pub(crate) const fn output_name(self) -> &'static str {
        match self {
            Self::Executable => "executable",
            Self::StaticLib | Self::Cdylib => "library",
        }
    }
}

/// Target, runtime, and reproducibility settings shared by every link.
#[derive(Clone, Debug)]
pub(crate) struct LinkSettings {
    pub(crate) runtime: RuntimePolicy,
    pub(crate) panic: PanicStrategy,
    pub(crate) target: String,
    pub(crate) linker: Option<String>,
    pub(crate) linker_script: Option<PathBuf>,
    pub(crate) sysroot: Option<PathBuf>,
    pub(crate) source_date_epoch: u64,
    pub(crate) reproducible: bool,
    pub(crate) toolchain: String,
    pub(crate) link_args: Vec<OsString>,
}

impl LinkSettings {
    pub(crate) fn from_plan(plan: &CompilePlan) -> Self {
        let target = plan.target_spec.as_ref();
        Self {
            runtime: target
                .and_then(|target| RuntimePolicy::parse(&target.runtime))
                .unwrap_or_default(),
            panic: target
                .and_then(|target| PanicStrategy::parse(&target.panic))
                .unwrap_or_default(),
            target: plan.target.clone(),
            linker: target.and_then(|target| target.linker.clone()),
            linker_script: target.and_then(|target| target.linker_script.clone()),
            sysroot: target.and_then(|target| target.sysroot.clone()),
            source_date_epoch: target.map_or(0, |target| target.source_date_epoch),
            reproducible: target.is_none_or(|target| target.reproducible),
            toolchain: plan.metadata.toolchain.clone(),
            link_args: target
                .map(|target| target.link_args.iter().map(OsString::from).collect())
                .unwrap_or_default(),
        }
    }
}

/// Inputs collected before a [`LinkAction`] is created.
#[derive(Clone, Debug)]
pub(crate) struct LinkActionSpec<'a> {
    /// The artifact kind.
    pub(crate) kind: LinkKind,
    /// The object digests, in order.
    pub(crate) objects: Vec<Digest>,
    /// The frontend link metadata digest.
    pub(crate) metadata: Digest,
    /// Resolved native dependencies.
    pub(crate) native: Vec<NativeResult>,
    /// Extra linker arguments from the command line.
    pub(crate) link_args: Vec<OsString>,
    /// An explicit linker program.
    pub(crate) linker: Option<OsString>,
    /// Target, runtime, and reproducibility settings.
    pub(crate) settings: LinkSettings,
    /// The directory for temporary link files.
    pub(crate) temp_root: &'a Path,
}

/// The `link` action: one or more objects plus runtime and native libraries.
#[derive(Clone, Debug)]
pub(crate) struct LinkAction {
    label: String,
    kind: LinkKind,
    objects: Vec<Digest>,
    metadata: Digest,
    native: Vec<NativeResult>,
    link_args: Vec<OsString>,
    linker: Option<OsString>,
    runtime: RuntimePolicy,
    panic: PanicStrategy,
    target: String,
    linker_script: Option<PathBuf>,
    sysroot: Option<PathBuf>,
    source_date_epoch: u64,
    reproducible: bool,
    toolchain: String,
    inputs: Vec<ActionInput>,
    temp_root: PathBuf,
}

impl LinkAction {
    /// Creates a link action from a frontend record and resolved native inputs.
    pub(crate) fn new(label: impl Into<String>, spec: LinkActionSpec<'_>) -> Self {
        let LinkActionSpec {
            kind,
            objects,
            metadata,
            native,
            mut link_args,
            linker,
            mut settings,
            temp_root,
        } = spec;
        let linker = linker.or_else(|| settings.linker.take().map(OsString::from));
        link_args.extend(settings.link_args.iter().cloned());
        for entry in &native {
            link_args.extend(entry.link_args.iter().map(OsString::from));
        }
        let mut inputs = vec![ActionInput {
            path: "link-metadata".to_owned(),
            digest: metadata,
        }];
        for (index, object) in objects.iter().enumerate() {
            inputs.push(ActionInput {
                path: format!("object:{index}"),
                digest: *object,
            });
        }
        for entry in &native {
            inputs.push(ActionInput {
                path: format!("native:{}", entry.alias),
                digest: Digest::of_bytes(
                    serde_json::to_string(entry).unwrap_or_default().as_bytes(),
                ),
            });
        }
        Self {
            label: label.into(),
            kind,
            objects,
            metadata,
            native,
            link_args,
            linker,
            runtime: settings.runtime,
            panic: settings.panic,
            target: settings.target,
            linker_script: settings.linker_script,
            sysroot: settings.sysroot,
            source_date_epoch: settings.source_date_epoch,
            reproducible: settings.reproducible,
            toolchain: settings.toolchain,
            inputs,
            temp_root: temp_root.to_path_buf(),
        }
    }

    fn environment(&self) -> BTreeMap<String, Digest> {
        action_environment()
    }

    fn command(&self) -> Vec<String> {
        let mut command = vec![
            "link".to_owned(),
            self.kind.as_str().to_owned(),
            self.label.clone(),
            format!("--target={}", self.target),
            format!("--runtime={}", self.runtime),
            format!("--panic={}", self.panic),
            format!("--toolchain={}", self.toolchain),
            format!("--epoch={}", self.source_date_epoch),
            format!("--reproducible={}", self.reproducible),
        ];
        if let Some(linker) = &self.linker {
            command.push(format!("--linker={}", linker.to_string_lossy()));
        }
        if let Some(script) = &self.linker_script {
            command.push(format!("--linker-script={}", script.display()));
        }
        if let Some(sysroot) = &self.sysroot {
            command.push(format!("--sysroot={}", sysroot.display()));
        }
        for argument in &self.link_args {
            command.push(format!("--link-arg={}", argument.to_string_lossy()));
        }
        for native in &self.native {
            command.push(format!("native:{}", native.alias));
        }
        command
    }

    fn execute(&self, context: &ActionContext) -> BuildResult<ActionRecord> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let work = self.temp_root.join(format!(
            "link-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&work).map_err(|error| {
            BuildError::action(format!("cannot create `{}`: {error}", work.display()))
        })?;
        let output = work.join("artifact");
        let metadata_bytes = context.cache.cas().get(self.metadata)?;
        let LinkMetadata {
            mut libraries,
            harness,
            ..
        } = parse_link_metadata(&metadata_bytes)?;
        let mut search_paths = Vec::new();
        let mut link_args = Vec::new();
        for native in &self.native {
            libraries.extend(native.libs.iter().cloned());
            search_paths.extend(native.search_paths.iter().cloned());
            link_args.extend(native.link_args.iter().map(OsString::from));
        }
        link_args.extend(self.link_args.iter().cloned());
        let objects: Vec<PathBuf> = self
            .objects
            .iter()
            .map(|digest| context.cache.cas().object_path(*digest))
            .collect();
        let runtime_bytes = (self.runtime == RuntimePolicy::Default
            && self.kind != LinkKind::StaticLib)
            .then(seal_codegen::runtime_archive);
        let runtime = runtime_bytes;
        let linker = self.linker.as_deref();
        let result = match self.kind {
            LinkKind::StaticLib => {
                let request = seal_codegen::ObjectArchive {
                    objects: &objects,
                    output: &output,
                    runtime: (self.runtime == RuntimePolicy::Default)
                        .then(seal_codegen::runtime_archive),
                };
                seal_codegen::archive_objects(&request)
            }
            LinkKind::Executable | LinkKind::Cdylib => {
                let request = ObjectLink {
                    objects: &objects,
                    output: &output,
                    runtime,
                    libraries: &libraries,
                    search_paths: &search_paths,
                    link_args: &link_args,
                    linker,
                    shared: self.kind == LinkKind::Cdylib,
                    freestanding: self.runtime == RuntimePolicy::None,
                    target: &self.target,
                    linker_script: self.linker_script.as_deref(),
                    sysroot: self.sysroot.as_deref(),
                    source_date_epoch: self.source_date_epoch,
                    reproducible: self.reproducible,
                };
                seal_codegen::link_objects(&request)
            }
        };
        if let Err(error) = result {
            let _ = fs::remove_dir_all(&work);
            return Err(BuildError::action(format!(
                "the link action `{}` failed: {error}",
                self.label
            )));
        }
        let digest = context.cache.cas().put_file(&output)?;
        let _ = fs::remove_dir_all(&work);
        let mut outputs = Vec::new();
        let artifact = if self.kind == LinkKind::Executable {
            ActionOutput::executable(self.kind.output_name(), digest)
        } else {
            ActionOutput::data(self.kind.output_name(), digest)
        };
        outputs.push(artifact);
        if self.kind == LinkKind::Executable
            && let Some(harness) = harness
        {
            if !matches!(harness.kind.as_str(), "test" | "bench") {
                return Err(BuildError::action(format!(
                    "invalid harness kind `{}` in link metadata",
                    harness.kind
                )));
            }
            let index = TestIndexMetadata {
                version: 1,
                artifact: digest.to_hex(),
                kind: harness.kind,
                entries: harness.entries,
            };
            let bytes = serde_json::to_vec(&index).map_err(|error| {
                BuildError::action(format!("cannot encode test index: {error}"))
            })?;
            let index_digest = context.cache.cas().put_bytes(&bytes)?;
            outputs.push(ActionOutput::data("test-index", index_digest));
        }
        Ok(ActionRecord::new("link", self.inputs.clone(), outputs).with_command(self.command()))
    }
}

#[derive(Deserialize)]
struct LinkMetadata {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    libraries: Vec<String>,
    #[serde(default)]
    harness: Option<LinkHarness>,
}

#[derive(Deserialize)]
struct LinkHarness {
    kind: String,
    #[serde(default)]
    entries: Vec<String>,
}

#[derive(Serialize)]
struct TestIndexMetadata {
    version: u32,
    artifact: String,
    kind: String,
    entries: Vec<String>,
}

fn parse_link_metadata(bytes: &[u8]) -> BuildResult<LinkMetadata> {
    if bytes.is_empty() {
        return Ok(LinkMetadata {
            version: 1,
            libraries: Vec::new(),
            harness: None,
        });
    }
    let metadata: LinkMetadata = serde_json::from_slice(bytes)
        .map_err(|error| BuildError::action(format!("invalid link metadata: {error}")))?;
    if !(1..=2).contains(&metadata.version) {
        return Err(BuildError::action(format!(
            "unsupported link metadata version {}; expected 1 or 2",
            metadata.version
        )));
    }
    Ok(metadata)
}

/// The `generate` action: one generator executable and its declared outputs.
#[derive(Clone, Debug)]
pub(crate) struct GenerateAction {
    label: String,
    package_root: PathBuf,
    target: String,
    tool: Digest,
    inputs: Vec<ActionInput>,
    output_globs: Vec<String>,
    output_dirs: Vec<PathBuf>,
    temp_root: PathBuf,
}

impl GenerateAction {
    /// Creates a generator action.
    pub(crate) fn new(
        package_root: &Path,
        target: &str,
        tool: Digest,
        inputs: Vec<ActionInput>,
        output_globs: Vec<String>,
        output_dirs: Vec<PathBuf>,
        temp_root: &Path,
    ) -> BuildResult<Self> {
        if output_globs.is_empty() || output_dirs.is_empty() {
            return Err(BuildError::generator(format!(
                "the generator `{target}` declares no output directory"
            )));
        }
        Ok(Self {
            label: target.to_owned(),
            package_root: package_root.to_path_buf(),
            target: target.to_owned(),
            tool,
            inputs,
            output_globs,
            output_dirs,
            temp_root: temp_root.to_path_buf(),
        })
    }

    fn environment(&self) -> BTreeMap<String, Digest> {
        let mut env = BTreeMap::new();
        env.insert("PATH".to_owned(), Digest::of_bytes(b"/usr/bin:/bin"));
        env
    }

    fn command(&self) -> Vec<String> {
        vec![
            "generate".to_owned(),
            self.target.clone(),
            self.output_globs.join(","),
        ]
    }

    fn execute(&self, context: &ActionContext) -> BuildResult<ActionRecord> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let work = self.temp_root.join(format!(
            "generate-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&work).map_err(|error| {
            BuildError::generator(format!("cannot create `{}`: {error}", work.display()))
        })?;
        let tool = work.join(&self.target);
        materialize_executable(context, self.tool, &tool)?;
        let mut builder = globset::GlobSetBuilder::new();
        for glob in &self.output_globs {
            builder.add(globset::Glob::new(glob).map_err(|error| {
                BuildError::generator(format!("invalid output glob `{glob}`: {error}"))
            })?);
        }
        let matcher = builder
            .build()
            .map_err(|error| BuildError::generator(format!("invalid output globs: {error}")))?;

        // Generators write into a staged tree with the package layout, never
        // directly into the package. A failed or undeclared output therefore
        // cannot damage a source file, and the sandbox exposes exactly the
        // declared inputs instead of the whole package root.
        let stage = work.join("stage");
        let mut staged_outputs = Vec::new();
        for directory in &self.output_dirs {
            let relative = directory.strip_prefix(&self.package_root).map_err(|_| {
                BuildError::generator(format!(
                    "the output directory `{}` leaves the package",
                    directory.display()
                ))
            })?;
            let staged = stage.join(relative);
            fs::create_dir_all(&staged).map_err(|error| {
                BuildError::generator(format!("cannot create `{}`: {error}", staged.display()))
            })?;
            staged_outputs.push(staged);
        }
        let inputs: Vec<PathBuf> = self
            .inputs
            .iter()
            .map(|input| self.package_root.join(&input.path))
            .collect();
        let output_paths: Vec<String> = staged_outputs
            .iter()
            .map(|directory| directory.display().to_string())
            .collect();
        let mut policy = SandboxPolicy::new()
            .read(&tool)
            .write(&stage)
            .working_dir(&stage)
            .allow_portable(true)
            .env("PATH", "/usr/bin:/bin")
            .env(
                "SEAL_GENERATOR_INPUTS",
                inputs
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(" "),
            )
            .env("SEAL_GENERATOR_OUTPUTS", output_paths.join(" "))
            .env("SEAL_GENERATOR_TARGET", &self.target);
        for input in &inputs {
            policy = policy.read(input);
        }
        let request = SandboxRequest::new(&tool)
            .policy(policy)
            .args(Vec::<OsString>::new());
        context.sandbox.run_checked(&request)?;

        let mut produced = Vec::new();
        for entry in WalkDir::new(&stage).follow_links(false) {
            let entry = entry.map_err(|error| {
                BuildError::generator(format!("cannot inspect `{}`: {error}", stage.display()))
            })?;
            if !entry.file_type().is_file() {
                continue;
            }
            let relative = entry.path().strip_prefix(&stage).map_err(|_| {
                BuildError::generator(format!(
                    "the generator wrote outside the staging directory: `{}`",
                    entry.path().display()
                ))
            })?;
            let name = slash_path(relative);
            if !matcher.is_match(&name) {
                let _ = fs::remove_dir_all(&work);
                return Err(BuildError::generator(format!(
                    "the generator `{}` wrote the undeclared output `{name}`",
                    self.target
                )));
            }
            produced.push((name, entry.path().to_path_buf()));
        }
        produced.sort_by(|left, right| left.0.cmp(&right.0));
        if produced.is_empty() {
            let _ = fs::remove_dir_all(&work);
            return Err(BuildError::generator(format!(
                "the generator `{}` produced none of its declared outputs: {}",
                self.target,
                self.output_globs.join(", ")
            )));
        }
        remove_existing_outputs(&self.package_root, &self.output_dirs, &matcher)?;
        let mut outputs = Vec::with_capacity(produced.len());
        for (name, path) in &produced {
            let digest = context.cache.cas().put_file(path)?;
            outputs.push(ActionOutput::data(name.clone(), digest));
        }
        let _ = fs::remove_dir_all(&work);
        Ok(
            ActionRecord::new("generate", self.inputs.clone(), outputs)
                .with_command(self.command()),
        )
    }
}

fn remove_existing_outputs(
    package_root: &Path,
    directories: &[PathBuf],
    matcher: &globset::GlobSet,
) -> BuildResult<()> {
    for directory in directories {
        if !directory.exists() {
            fs::create_dir_all(directory).map_err(|error| {
                BuildError::generator(format!(
                    "cannot create the output directory `{}`: {error}",
                    directory.display()
                ))
            })?;
            continue;
        }
        for entry in WalkDir::new(directory).follow_links(false) {
            let entry = entry.map_err(|error| {
                BuildError::generator(format!("cannot inspect `{}`: {error}", directory.display()))
            })?;
            if !entry.file_type().is_file() {
                continue;
            }
            let relative = entry
                .path()
                .strip_prefix(package_root)
                .map(slash_path)
                .unwrap_or_default();
            if matcher.is_match(&relative) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

/// One resolved native dependency.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeResult {
    /// The package that declares the alias.
    pub package: String,
    /// The alias from `[native.<alias>]`.
    pub alias: String,
    /// The pkg-config package, when one was declared.
    pub pkg_config: Option<String>,
    /// Whether static libraries were requested.
    pub static_link: bool,
    /// Library names, in link order.
    pub libs: Vec<String>,
    /// Directories searched by the linker.
    pub search_paths: Vec<PathBuf>,
    /// Extra linker flags.
    pub link_args: Vec<String>,
    /// The command that produced this result, for diagnostics.
    pub command: Vec<String>,
}

/// The `native-probe` action.
#[derive(Clone, Debug)]
pub(crate) struct NativeAction {
    label: String,
    package: String,
    alias: String,
    package_root: PathBuf,
    declaration: NativeManifest,
    pkg_config: Option<PathBuf>,
    inputs: Vec<ActionInput>,
    environment: BTreeMap<String, Digest>,
}

impl NativeAction {
    /// Creates a native probe action and hashes the pkg-config executable.
    pub(crate) fn new(
        package: &str,
        alias: &str,
        package_root: &Path,
        declaration: &NativeManifest,
        pkg_config: Option<&Path>,
        pkg_config_path: Option<&str>,
    ) -> BuildResult<Self> {
        let declaration_bytes = serde_json::to_vec(declaration).map_err(|error| {
            BuildError::native(format!("cannot encode the native declaration: {error}"))
        })?;
        let mut inputs = vec![ActionInput {
            path: "declaration".to_owned(),
            digest: Digest::of_bytes(&declaration_bytes),
        }];
        if let Some(path) = pkg_config {
            inputs.push(ActionInput::from_file("pkg-config", path)?);
        }
        let mut environment = BTreeMap::new();
        if let Some(value) = pkg_config_path {
            environment.insert(
                "PKG_CONFIG_PATH".to_owned(),
                Digest::of_bytes(value.as_bytes()),
            );
        }
        Ok(Self {
            label: format!("native.{alias}"),
            package: package.to_owned(),
            alias: alias.to_owned(),
            package_root: package_root.to_path_buf(),
            declaration: declaration.clone(),
            pkg_config: pkg_config.map(Path::to_path_buf),
            inputs,
            environment,
        })
    }

    fn command(&self) -> Vec<String> {
        let mut command = vec!["pkg-config".to_owned()];
        if self.declaration.static_link {
            command.push("--static".to_owned());
        }
        command.push("--libs".to_owned());
        if let Some(name) = &self.declaration.pkg_config {
            command.push(name.clone());
        }
        command
    }

    fn execute(&self, context: &ActionContext) -> BuildResult<ActionRecord> {
        let mut result = NativeResult {
            package: self.package.clone(),
            alias: self.alias.clone(),
            pkg_config: self.declaration.pkg_config.clone(),
            static_link: self.declaration.static_link,
            libs: self.declaration.libs.clone(),
            search_paths: self
                .declaration
                .search_paths
                .iter()
                .map(|path| self.package_root.join(path))
                .collect(),
            link_args: Vec::new(),
            command: self.command(),
        };
        if let Some(name) = &self.declaration.pkg_config {
            let program = self.pkg_config.as_ref().ok_or_else(|| {
                BuildError::native(format!(
                    "the native dependency `{}` needs pkg-config, but it was not found on PATH",
                    self.alias
                ))
            })?;
            let mut arguments = vec![OsString::from("--libs")];
            if self.declaration.static_link {
                arguments.push(OsString::from("--static"));
            }
            arguments.push(OsString::from(name));
            let mut policy = SandboxPolicy::new()
                .read(&self.package_root)
                .working_dir(&self.package_root)
                .allow_portable(true)
                .env("PATH", "/usr/bin:/bin");
            if let Some(value) = std::env::var_os("PKG_CONFIG_PATH") {
                policy = policy.env("PKG_CONFIG_PATH", value.to_string_lossy().into_owned());
            }
            let request = SandboxRequest::new(program).policy(policy).args(arguments);
            let output = context.sandbox.run_checked(&request).map_err(|error| {
                BuildError::native(format!(
                    "pkg-config failed for `{name}` (native `{}`): {error}",
                    self.alias
                ))
            })?;
            let (libs, paths, flags) = parse_pkg_config(&output.stdout_text())?;
            result.libs.extend(libs);
            result.search_paths.extend(paths);
            result.link_args.extend(flags);
            result.command.push(name.clone());
        }
        let bytes = serde_json::to_vec(&result).map_err(|error| {
            BuildError::native(format!("cannot encode the native result: {error}"))
        })?;
        let digest = context.cache.cas().put_bytes(&bytes)?;
        Ok(ActionRecord::new(
            "native-probe",
            self.inputs.clone(),
            vec![ActionOutput::data("result", digest)],
        )
        .with_command(self.command()))
    }
}

fn parse_pkg_config(text: &str) -> BuildResult<(Vec<String>, Vec<PathBuf>, Vec<String>)> {
    let mut libs = Vec::new();
    let mut paths = Vec::new();
    let mut flags = Vec::new();
    for token in text.split_whitespace() {
        if let Some(rest) = token.strip_prefix("-l") {
            if rest.is_empty() {
                return Err(BuildError::native("pkg-config returned an empty `-l` flag"));
            }
            libs.push(rest.to_owned());
        } else if let Some(rest) = token.strip_prefix("-L") {
            if rest.is_empty() {
                return Err(BuildError::native("pkg-config returned an empty `-L` flag"));
            }
            paths.push(PathBuf::from(rest));
        } else if token.starts_with("-Wl,") || token.starts_with("-pthread") {
            flags.push(token.to_owned());
        } else {
            return Err(BuildError::native(format!(
                "pkg-config returned the unsupported flag `{token}`"
            )));
        }
    }
    Ok((libs, paths, flags))
}

fn materialize_executable(
    context: &ActionContext,
    digest: Digest,
    destination: &Path,
) -> BuildResult<()> {
    context.cache.cas().materialize(digest, destination)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(destination, fs::Permissions::from_mode(0o755)).map_err(|error| {
            BuildError::action(format!(
                "cannot make `{}` executable: {error}",
                destination.display()
            ))
        })?;
    }
    Ok(())
}

/// Adds the standard-library sources to a frontend action.
///
/// The plan names the standard library by digest, so this function is also the
/// boundary that proves the installed tree still matches the plan. Source
/// contents are explicit inputs: a changed file invalidates the action even if
/// the plan bytes are unchanged.
fn standard_library_inputs(
    plan: &CompilePlan,
    inputs: &mut Vec<ActionInput>,
) -> BuildResult<Option<PathBuf>> {
    let Some(info) = &plan.stdlib else {
        return Ok(None);
    };
    if plan
        .packages
        .iter()
        .all(|package| package.stdlib == seal_plan::PlanStdlibMode::None)
    {
        return Ok(None);
    }
    let stdlib =
        seal_stdlib::Stdlib::load().map_err(|error| BuildError::action(error.to_string()))?;
    if stdlib.language() != info.language
        || stdlib.version() != info.version
        || stdlib.digest() != info.digest
    {
        return Err(BuildError::action(format!(
            "the compile plan requires standard library {} {}, digest {}, but the installed standard library is {} {}, digest {}",
            info.language,
            info.version,
            info.digest,
            stdlib.language(),
            stdlib.version(),
            stdlib.digest()
        )));
    }
    for package in stdlib.packages() {
        for file in &package.files {
            let relative = file.strip_prefix(stdlib.root()).map_err(|_| {
                BuildError::action(format!(
                    "the standard-library source `{}` leaves the standard-library root",
                    file.display()
                ))
            })?;
            inputs.push(ActionInput::from_file(
                format!("<stdlib>/{}", slash_path(relative)),
                file,
            )?);
        }
    }
    Ok(Some(stdlib.root().to_path_buf()))
}

pub(crate) fn relative_name(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .map(slash_path)
        .unwrap_or_else(|_| path.display().to_string())
}

/// Renders a path with forward slashes for deterministic cache names.
pub(crate) fn slash_path(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use seal_project::{PlanOptions, Project};

    use super::{
        compiler_environment, mentions_resource_guard, normalized_plan_digest, parse_pkg_config,
        plan_inputs,
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempProject(std::path::PathBuf);

    impl TempProject {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "seal-action-key-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("src")).expect("fixture root");
            std::fs::write(
                root.join("seal.toml"),
                "[package]\nname = \"keydemo\"\nversion = \"0.1.0\"\n",
            )
            .expect("manifest");
            std::fs::write(root.join("src/main.sl"), "func main() -> i32 {\n  0\n}\n")
                .expect("source");
            Self(root)
        }
    }

    impl Drop for TempProject {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn pkg_config_flags_are_partitioned() {
        let (libs, paths, flags) =
            parse_pkg_config("-L/usr/lib -lz -pthread -Wl,-rpath,/x").expect("valid output");
        assert_eq!(libs, vec!["z"]);
        assert_eq!(paths, vec![std::path::PathBuf::from("/usr/lib")]);
        assert_eq!(flags, vec!["-pthread", "-Wl,-rpath,/x"]);
    }

    #[test]
    fn an_unsupported_pkg_config_flag_is_rejected() {
        assert!(parse_pkg_config("-DFOO").is_err());
    }

    #[test]
    fn resource_guard_diagnostics_are_recognized() {
        assert!(mentions_resource_guard(
            b"error[E2335]: the macro chain needs more memory\n"
        ));
        assert!(!mentions_resource_guard(b"warning[deprecated]: old\n"));
    }

    #[test]
    fn plan_inputs_track_plan_identity_stdlib_files_and_source_content() {
        let fixture = TempProject::new();
        let project = Project::load(&fixture.0).expect("project loads");
        let plan = project
            .compile_plan(0, "keydemo", &PlanOptions::default())
            .expect("plan builds");
        let base = plan_inputs(&plan, &fixture.0).expect("plan inputs");
        assert!(
            base.inputs
                .iter()
                .any(|input| input.path.starts_with("<stdlib>/")),
            "the standard library files are inputs"
        );
        assert!(
            base.inputs.iter().any(|input| input.path == "src/main.sl"),
            "source files are inputs"
        );

        let mut stdlib = plan.clone();
        stdlib
            .stdlib
            .as_mut()
            .expect("stdlib identity")
            .digest
            .push_str("-changed");
        assert_ne!(
            normalized_plan_digest(&plan).expect("base digest"),
            normalized_plan_digest(&stdlib).expect("stdlib digest"),
            "the stdlib identity is part of the plan digest"
        );

        let mut toolchain = plan.clone();
        toolchain.metadata.toolchain = "9.9.9".to_owned();
        assert_ne!(
            compiler_environment(&plan),
            compiler_environment(&toolchain),
            "the toolchain version is part of the action environment"
        );
        assert!(compiler_environment(&plan).contains_key("seal.compiler"));

        std::fs::write(
            fixture.0.join("src/main.sl"),
            "func main() -> i32 {\n  1\n}\n",
        )
        .expect("source edit");
        let edited = plan_inputs(&plan, &fixture.0).expect("edited plan inputs");
        assert_ne!(
            base.content_digest, edited.content_digest,
            "source content is part of the content digest"
        );
    }
}
