//! The cached check action.
//!
//! One check action runs the driver in-process with captured standard streams
//! and stores the exit code and both streams in the content-addressed store.
//! The action key commits to the compile plan, every source and standard
//! library file, the compiler and toolchain identity, and every driver option
//! that can change diagnostics or acceptance.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use seal_cas::{ActionInput, ActionOutput, ActionRecord, Digest};
use seal_plan::{BuildMode, CompilePlan};

use crate::action::{compiler_environment, plan_inputs};
use crate::context::ActionContext;
use crate::error::{BuildError, BuildResult};

/// The `check` action: one compile plan to captured diagnostics and status.
#[derive(Clone, Debug)]
pub(crate) struct CheckAction {
    pub(crate) label: String,
    plan: CompilePlan,
    project_root: PathBuf,
    temp_root: PathBuf,
    pub(crate) inputs: Vec<ActionInput>,
    arguments: Vec<String>,
    timing: bool,
}

impl CheckAction {
    /// Creates the action for one compile plan.
    pub(crate) fn new(
        label: impl Into<String>,
        mut plan: CompilePlan,
        project_root: &Path,
        temp_root: &Path,
        arguments: Vec<String>,
    ) -> BuildResult<Self> {
        plan.mode = BuildMode::Check;
        plan.output = None;
        let inputs = plan_inputs(&plan, project_root)?;
        let timing = has_timing_flags(&arguments);
        Ok(Self {
            label: label.into(),
            plan,
            project_root: project_root.to_path_buf(),
            temp_root: temp_root.to_path_buf(),
            inputs: inputs.inputs,
            arguments,
            timing,
        })
    }

    pub(crate) fn environment(&self) -> BTreeMap<String, Digest> {
        compiler_environment(&self.plan)
    }

    pub(crate) fn command(&self) -> Vec<String> {
        let mut command = vec![
            "sealc".to_owned(),
            "check".to_owned(),
            "--plan-file".to_owned(),
            "<plan>".to_owned(),
        ];
        command.extend(self.arguments.iter().cloned());
        command.push(self.label.clone());
        command
    }

    /// Timing output is not deterministic, so it bypasses the cache.
    pub(crate) fn uses_cache(&self) -> bool {
        !self.timing
    }

    pub(crate) fn execute(&self, context: &ActionContext) -> BuildResult<ActionRecord> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let work = self.temp_root.join(format!(
            "check-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&work).map_err(|error| {
            BuildError::action(format!("cannot create `{}`: {error}", work.display()))
        })?;
        let plan_path = work.join("plan.json");
        if let Err(error) = self.plan.write(&plan_path) {
            let _ = fs::remove_dir_all(&work);
            return Err(BuildError::action(format!(
                "cannot write the compile plan: {error}"
            )));
        }
        let mut arguments = vec![
            "sealc".to_owned(),
            "check".to_owned(),
            "--plan-file".to_owned(),
            plan_path.display().to_string(),
        ];
        arguments.extend(self.arguments.iter().cloned());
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
        let captured =
            seal_driver::run_captured_with_policy(arguments, seal_driver::SessionPolicy::Ephemeral);
        let _ = fs::remove_dir_all(&work);
        let status_digest = context.cache.cas().put_bytes(&[captured.exit_code])?;
        let stdout_digest = context.cache.cas().put_bytes(&captured.stdout)?;
        let stderr_digest = context.cache.cas().put_bytes(&captured.stderr)?;
        Ok(ActionRecord::new(
            "check",
            self.inputs.clone(),
            vec![
                ActionOutput::data("exit-code", status_digest),
                ActionOutput::data("stdout", stdout_digest),
                ActionOutput::data("stderr", stderr_digest),
            ],
        )
        .with_command(self.command()))
    }
}

fn has_timing_flags(arguments: &[String]) -> bool {
    arguments.iter().any(|argument| {
        argument == "--time-passes" || argument == "--timings" || argument.starts_with("--timings=")
    })
}
