//! Macro workloads, measured by the compiler's own `--timings=macros`.
//!
//! Five fixtures, each stressing one part of the macro pipeline: compiling
//! definitions, expanding a derive over 64 and 512 fields, repeating 4096
//! streams into one call, and walking a 2048-token invocation with a cursor.
//!
//! The numbers are the compiler's, not this harness's: every iteration runs
//! `sealc expand --json --timings=macros` on the fixture and reads the `timings`
//! object the compiler wrote. That is deliberate. Wall clock from the outside
//! would be dominated by lowering the standard library, which every run pays
//! once and none of these workloads changes; the reported split says what the
//! workload actually cost. The wall clock is printed too, because a change that
//! moves the total but not the report is the one a reader has to be warned about.
//!
//! Each workload runs several times and the median is reported, so one scheduler
//! hiccup cannot move a number.
//!
//! ```text
//! cargo bench -p seal-driver --bench macros
//! cargo bench -p seal-driver --bench macros -- --save-baseline ../../target/macro-baseline.json
//! cargo bench -p seal-driver --bench macros -- --compare-baseline ../../target/macro-baseline.json
//! ```
//!
//! Cargo runs a bench with the package directory as the working directory, so a
//! path in the arguments is relative to `crates/driver`, not to the workspace
//! root. The bench creates the directory a baseline lands in.
//!
//! A comparison fails when a component of a workload grows by more than
//! [`THRESHOLD`] over the baseline and the baseline is above [`FLOOR_NANOS`]. The
//! floor is what keeps a microsecond-scale workload from failing on noise: below
//! it, relative growth is not a measurement.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde_json::{Value, json};

/// How much a component may grow over its baseline before the comparison fails.
const THRESHOLD: f64 = 1.05;

/// The smallest baseline a comparison takes seriously, in nanoseconds.
const FLOOR_NANOS: u64 = 50_000;

/// One fixture and how many times it runs.
struct Workload {
    /// The name the report and the baseline use.
    name: &'static str,
    /// The file under `benches/fixtures`.
    fixture: &'static str,
    /// How many runs the median is taken over.
    iterations: usize,
}

/// The workloads, cheapest first.
const WORKLOADS: &[Workload] = &[
    Workload {
        name: "definition_compile",
        fixture: "definition_compile.sl",
        iterations: 3,
    },
    Workload {
        name: "derive_64",
        fixture: "derive_64.sl",
        iterations: 5,
    },
    Workload {
        name: "derive_512",
        fixture: "derive_512.sl",
        iterations: 3,
    },
    Workload {
        name: "quote_repeat_4096",
        fixture: "quote_repeat_4096.sl",
        iterations: 3,
    },
    Workload {
        name: "parser_2048",
        fixture: "parser_2048.sl",
        iterations: 5,
    },
];

/// What one workload measured, as the median of its runs.
#[derive(Clone, Copy, Debug, Default)]
struct Measured {
    /// Nanoseconds the compiler spent compiling definitions.
    definition_nanos: u64,
    /// Nanoseconds the compiler spent running invocations.
    invocation_nanos: u64,
    /// Nanoseconds the whole process took.
    wall_nanos: u64,
    /// Invocations that ran.
    runs: u64,
    /// Definitions that compiled.
    definitions: u64,
    /// Steps the runs charged.
    steps: u64,
    /// Tokens the runs emitted.
    tokens: u64,
    /// Host calls the runs made.
    host_calls: u64,
    /// Bytes the widest output retains.
    output_bytes: u64,
}

/// One run of one workload, before the median is taken.
#[derive(Clone, Copy)]
struct Sample {
    definition_nanos: u64,
    invocation_nanos: u64,
    wall_nanos: u64,
    runs: u64,
    definitions: u64,
    steps: u64,
    tokens: u64,
    host_calls: u64,
    output_bytes: u64,
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let save = flag_path(&arguments, "--save-baseline");
    let compare = flag_path(&arguments, "--compare-baseline");
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));

    let mut measured: Vec<(&'static str, Measured)> = Vec::with_capacity(WORKLOADS.len());
    for workload in WORKLOADS {
        let measured_workload = measure(manifest, workload);
        println!(
            "macros {:<20} macro_ms={:>9.3} definition_ms={:>9.3} invocation_ms={:>9.3} wall_ms={:>9.3} \
             definitions={} runs={} steps={} tokens={} host_calls={} peak_bytes={}",
            workload.name,
            millis(
                measured_workload
                    .definition_nanos
                    .saturating_add(measured_workload.invocation_nanos)
            ),
            millis(measured_workload.definition_nanos),
            millis(measured_workload.invocation_nanos),
            millis(measured_workload.wall_nanos),
            measured_workload.definitions,
            measured_workload.runs,
            measured_workload.steps,
            measured_workload.tokens,
            measured_workload.host_calls,
            measured_workload.output_bytes,
        );
        measured.push((workload.name, measured_workload));
    }

    if let Some(path) = save {
        save_baseline(&path, &measured);
        println!("macros baseline saved to {}", path.display());
    }
    if let Some(path) = compare {
        if regressions(&path, &measured).is_empty() {
            let percent = (THRESHOLD - 1.0) * 100.0;
            println!("macros every workload is within {percent:.0}% of its baseline");
            return;
        }
        std::process::exit(1);
    }
}

/// Runs one workload and returns the median of its runs.
fn measure(manifest: &Path, workload: &Workload) -> Measured {
    let mut samples = Vec::with_capacity(workload.iterations);
    for _ in 0..workload.iterations {
        samples.push(run(manifest, workload.fixture));
    }
    let median = |pick: fn(&Sample) -> u64| {
        let mut values: Vec<u64> = samples.iter().map(pick).collect();
        values.sort_unstable();
        values[values.len() / 2]
    };
    Measured {
        definition_nanos: median(|sample| sample.definition_nanos),
        invocation_nanos: median(|sample| sample.invocation_nanos),
        wall_nanos: median(|sample| sample.wall_nanos),
        runs: median(|sample| sample.runs),
        definitions: median(|sample| sample.definitions),
        steps: median(|sample| sample.steps),
        tokens: median(|sample| sample.tokens),
        host_calls: median(|sample| sample.host_calls),
        output_bytes: median(|sample| sample.output_bytes),
    }
}

/// Runs one fixture once and returns what the compiler reported.
fn run(manifest: &Path, fixture: &str) -> Sample {
    let source = format!("benches/fixtures/{fixture}");
    let started = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .current_dir(manifest)
        .arg("expand")
        .arg("--json")
        .arg("--timings=macros")
        .arg(&source)
        .output()
        .expect("the compiler runs");
    let wall_nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    assert!(
        output.status.success(),
        "{source} expands: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let document: Value =
        serde_json::from_slice(&output.stdout).expect("the document is one JSON value");
    let timings = document
        .get("timings")
        .expect("a measured run writes the timings object");
    let count = |value: &Value| value.as_u64().unwrap_or(0);
    Sample {
        definition_nanos: count(&timings["definitions"]["nanos"]),
        invocation_nanos: count(&timings["invocations"]["nanos"]),
        wall_nanos,
        runs: count(&timings["invocations"]["runs"]),
        definitions: count(&timings["definitions"]["compiled"]),
        steps: count(&timings["cost"]["steps"]),
        tokens: count(&timings["cost"]["tokens"]),
        host_calls: count(&timings["cost"]["host_calls"]),
        output_bytes: count(&timings["output"]["peak_bytes"]),
    }
}

/// Writes the measured numbers as the baseline a later run compares against.
fn save_baseline(path: &Path, measured: &[(&'static str, Measured)]) {
    let workloads: serde_json::Map<String, Value> = measured
        .iter()
        .map(|(name, value)| {
            (
                (*name).to_owned(),
                json!({
                    "definition_nanos": value.definition_nanos,
                    "invocation_nanos": value.invocation_nanos,
                    "steps": value.steps,
                    "tokens": value.tokens,
                    "host_calls": value.host_calls,
                }),
            )
        })
        .collect();
    let document = json!({ "version": 1, "workloads": workloads });
    let mut text = serde_json::to_string_pretty(&document).expect("the baseline serializes");
    text.push('\n');
    if let Some(directory) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        std::fs::create_dir_all(directory)
            .unwrap_or_else(|error| panic!("cannot create {}: {error}", directory.display()));
    }
    std::fs::write(path, text).expect("the baseline is writable");
}

/// Compares every workload with the baseline at `path`, printing what moved.
///
/// Returns the names that grew past the threshold.
fn regressions(path: &Path, measured: &[(&'static str, Measured)]) -> Vec<&'static str> {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read the baseline {}: {error}", path.display()));
    let document: Value = serde_json::from_str(&text).expect("the baseline is one JSON value");
    let workloads = document
        .get("workloads")
        .and_then(Value::as_object)
        .expect("the baseline names its workloads");
    let mut regressed = Vec::new();
    for (name, value) in measured {
        let Some(baseline) = workloads.get(*name) else {
            println!("macros {name:<20} no baseline entry, skipped");
            continue;
        };
        for (component, current) in [
            ("definition_nanos", value.definition_nanos),
            ("invocation_nanos", value.invocation_nanos),
        ] {
            let base = baseline
                .get(component)
                .and_then(Value::as_u64)
                .unwrap_or_default();
            if base < FLOOR_NANOS {
                continue;
            }
            let change = current as f64 / base as f64;
            if change > THRESHOLD {
                println!(
                    "macros {name:<20} {component} regressed: {} -> {} ({:+.1}%)",
                    nanos_text(base),
                    nanos_text(current),
                    (change - 1.0) * 100.0
                );
                regressed.push(*name);
            }
        }
    }
    regressed
}

/// Returns the value of `--name <path>`, if the harness was given one.
fn flag_path(arguments: &[String], name: &str) -> Option<PathBuf> {
    let position = arguments.iter().position(|argument| argument == name)?;
    let value = arguments
        .get(position + 1)
        .unwrap_or_else(|| panic!("{name} needs a path"));
    Some(PathBuf::from(value))
}

/// Returns nanoseconds as milliseconds.
fn millis(nanos: u64) -> f64 {
    nanos as f64 / 1_000_000.0
}

/// Renders nanoseconds for a comparison line.
fn nanos_text(nanos: u64) -> String {
    format!("{:.3} ms", millis(nanos))
}
