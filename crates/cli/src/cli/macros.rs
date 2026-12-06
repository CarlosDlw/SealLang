//! `seal macros`: list and audit the supermacros a build invokes.
//!
//! The command reads the same `expand.v1` document `seal expand --json` writes,
//! so the authority it reports is the authority the kernel used, not a second
//! reading of the source. A macro reaches the report once per definition; two
//! calls in the same module do not become two rows.

use std::collections::BTreeMap;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use crate::cli::build::{Job, Mode, plan_options, select_jobs};
use crate::cli::{ColorChoice, MacrosAction, MacrosArgs, MessageFormat, Selection};
use crate::ui;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Prints the report for every selected target.
pub(crate) fn run(cli: &crate::cli::Cli, root: &std::path::Path, args: &MacrosArgs) -> ExitCode {
    let project = match crate::cli::load_for_selection(cli, root, &args.selection) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let jobs = match select_jobs(&project, &args.selection, Mode::Check) {
        Ok(jobs) => jobs,
        Err(code) => return code,
    };
    let audit = matches!(args.action, Some(MacrosAction::Audit));
    let mut macros: BTreeMap<(String, String), Value> = BTreeMap::new();
    for job in &jobs {
        let records = match expand(cli, &project, job, &args.selection) {
            Ok(records) => records,
            Err(code) => return code,
        };
        let Some(records) = records.get("records").and_then(Value::as_array) else {
            continue;
        };
        for record in records {
            if record.get("kind").and_then(Value::as_str) != Some("supermacro") {
                continue;
            }
            let name = record
                .get("macro")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let definition = record
                .get("definition")
                .cloned()
                .unwrap_or(Value::Null)
                .to_string();
            let entry = json!({
                "name": name,
                "form": record.get("form").cloned().unwrap_or(Value::Null),
                "api": record.get("api").cloned().unwrap_or(Value::Null),
                "grants": record.get("grants").cloned().unwrap_or(Value::Null),
                "definition": record.get("definition").cloned().unwrap_or(Value::Null),
                "cost": record.get("cost").cloned().unwrap_or(Value::Null),
                "failed": record.get("failed").cloned().unwrap_or(Value::Bool(false)),
            });
            macros.entry((name, definition)).or_insert(entry);
        }
    }
    if args.json || cli.message_format == MessageFormat::Json {
        let document = json!({
            "version": 1,
            "audit": audit,
            "macros": macros.into_values().collect::<Vec<_>>(),
        });
        match serde_json::to_string_pretty(&document) {
            Ok(text) => println!("{text}"),
            Err(error) => return ui::error("E8091", &format!("cannot render the report: {error}")),
        }
        return ExitCode::SUCCESS;
    }
    for entry in macros.values() {
        let name = entry["name"].as_str().unwrap_or_default();
        let form = entry["form"].as_str().unwrap_or_default();
        let api = entry["api"].as_u64().unwrap_or_default();
        let grants = entry["grants"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        if audit {
            let cost = &entry["cost"];
            println!(
                "{name}\t{form}\tapi={api}\tgrants=[{grants}]\tsteps={}\thost_calls={}\tfailed={}",
                cost["steps"].as_u64().unwrap_or_default(),
                cost["host_calls"].as_u64().unwrap_or_default(),
                entry["failed"].as_bool().unwrap_or(false),
            );
        } else {
            println!("{name}\t{form}\tapi={api}\tgrants=[{grants}]");
        }
    }
    ExitCode::SUCCESS
}

/// Expands one target and returns the parsed `expand.v1` document.
fn expand(
    cli: &crate::cli::Cli,
    project: &seal_project::Project,
    job: &Job,
    selection: &Selection,
) -> Result<Value, ExitCode> {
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
        "seal-macros-{}-{sequence}.plan.json",
        std::process::id()
    ));
    let options = plan_options(selection, seal_plan::BuildMode::Check, target);
    let plan = project
        .compile_plan(job.package, &job.target, &options)
        .map_err(|error| ui::error(error.code(), error.message()))?;
    plan.write(&plan_path)
        .map_err(|error| ui::error(error.code(), error.message()))?;
    let mut arguments = vec![
        "expand".to_owned(),
        "--plan-file".to_owned(),
        plan_path.display().to_string(),
        "--json".to_owned(),
    ];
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
    let executable = std::env::current_exe()
        .map_err(|error| ui::error("E8091", &format!("cannot find the compiler: {error}")))?;
    let output = Command::new(executable)
        .args(&arguments)
        .output()
        .map_err(|error| ui::error("E8091", &format!("cannot run the compiler: {error}")))?;
    let _ = std::fs::remove_file(&plan_path);
    if !output.status.success() {
        print!("{}", String::from_utf8_lossy(&output.stderr));
        return Err(ExitCode::from(1));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| {
        ui::error(
            "E8091",
            &format!("cannot read the expansion report: {error}"),
        )
    })
}
