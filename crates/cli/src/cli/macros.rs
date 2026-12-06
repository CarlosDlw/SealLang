//! `seal macros`: list and audit the supermacros a build invokes.
//!
//! The command reads the same `expand.v1` document `seal expand --json` writes,
//! so the authority it reports is the authority the kernel used, not a second
//! reading of the source. A macro reaches the report once per definition; two
//! calls in the same module do not become two rows.

use std::collections::BTreeMap;
use std::process::{Command, ExitCode};

use serde_json::{Value, json};

use crate::cli::build::{Job, Mode, select_jobs};
use crate::cli::{ColorChoice, MacrosAction, MacrosArgs, MessageFormat};
use crate::ui;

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
        let records = match expand(cli, &project, job) {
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
                "budget": record.get("budget").cloned().unwrap_or(Value::Null),
                "reads": record.get("reads").cloned().unwrap_or(Value::Null),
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
        let grants = names(&entry["grants"]);
        let reads = names(&entry["reads"]);
        if audit {
            let cost = &entry["cost"];
            let budget = &entry["budget"];
            println!(
                "{name}\t{form}\tapi={api}\tgrants=[{grants}]\tsteps={}\theap_bytes={}\tspent_steps={}\tspent_host_calls={}\treads=[{reads}]\tfailed={}",
                budget["steps"].as_u64().unwrap_or_default(),
                budget["heap_bytes"].as_u64().unwrap_or_default(),
                cost["steps"].as_u64().unwrap_or_default(),
                cost["host_calls"].as_u64().unwrap_or_default(),
                entry["failed"].as_bool().unwrap_or(false),
            );
        } else {
            println!("{name}\t{form}\tapi={api}\tgrants=[{grants}]\treads=[{reads}]");
        }
    }
    ExitCode::SUCCESS
}

/// Joins a JSON array of names with commas.
fn names(value: &Value) -> String {
    value
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// Expands one target through the compiler and returns the parsed document.
fn expand(
    cli: &crate::cli::Cli,
    project: &seal_project::Project,
    job: &Job,
) -> Result<Value, ExitCode> {
    let executable = std::env::current_exe()
        .map_err(|error| ui::error("E8091", &format!("cannot find the compiler: {error}")))?;
    let mut arguments = vec![
        "expand".to_owned(),
        "--json".to_owned(),
        "--project".to_owned(),
        project.root.display().to_string(),
        "--package".to_owned(),
        project.package(job.package).name.clone(),
    ];
    if !job.target.is_empty() {
        arguments.push(job.target.clone());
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
    let output = Command::new(executable)
        .args(&arguments)
        .output()
        .map_err(|error| ui::error("E8091", &format!("cannot run the compiler: {error}")))?;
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
