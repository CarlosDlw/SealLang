//! Benchmark scenarios and their JSONL output.

mod inproc;
mod process;
mod stdio;

use std::io::Write;
use std::path::PathBuf;

use serde_json::Value;

use crate::measure::{Sample, summary_json};

/// One benchmark scenario.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// Cold server start, initialization, and first project load.
    ColdInitialize,
    /// Warm hover latency.
    WarmHover,
    /// Warm completion latency.
    WarmCompletion,
    /// Warm signature-help latency.
    WarmSignature,
    /// Warm inlay-hint latency.
    WarmInlay,
    /// Warm semantic-token latency.
    WarmSemanticTokens,
    /// Warm pull-diagnostics latency.
    WarmPullDiagnostics,
    /// One keystroke edit followed by a request.
    SingleKeystrokeEdit,
    /// A 100-file save/watch batch.
    SaveBatch100,
    /// Macro-heavy 5k-line file.
    MacroHeavy5k,
    /// Macro-heavy 20k-line file.
    MacroHeavy20k,
    /// Huge hover payload.
    HugeHover,
    /// Huge diagnostics payload.
    HugeDiagnostics,
    /// Huge completion payload.
    HugeCompletion,
    /// Huge code-action payload.
    HugeCodeActions,
    /// Invalid document synchronization followed by a valid request.
    InvalidSync,
    /// Edit while a request is running.
    RapidEditDuringRequest,
    /// Client stops reading server output.
    StalledClient,
    /// Many requests cancelled immediately.
    CancellationStorm,
    /// Checker timeout with a grandchild process.
    CheckerTimeoutGrandchild,
    /// Process resident memory and thread count.
    ThreadProcessRss,
}

impl Scenario {
    /// Every scenario in stable order.
    pub const ALL: [Self; 21] = [
        Self::ColdInitialize,
        Self::WarmHover,
        Self::WarmCompletion,
        Self::WarmSignature,
        Self::WarmInlay,
        Self::WarmSemanticTokens,
        Self::WarmPullDiagnostics,
        Self::SingleKeystrokeEdit,
        Self::SaveBatch100,
        Self::MacroHeavy5k,
        Self::MacroHeavy20k,
        Self::HugeHover,
        Self::HugeDiagnostics,
        Self::HugeCompletion,
        Self::HugeCodeActions,
        Self::InvalidSync,
        Self::RapidEditDuringRequest,
        Self::StalledClient,
        Self::CancellationStorm,
        Self::CheckerTimeoutGrandchild,
        Self::ThreadProcessRss,
    ];

    /// Returns the kebab-case scenario name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::ColdInitialize => "cold-initialize",
            Self::WarmHover => "warm-hover",
            Self::WarmCompletion => "warm-completion",
            Self::WarmSignature => "warm-signature",
            Self::WarmInlay => "warm-inlay",
            Self::WarmSemanticTokens => "warm-semantic-tokens",
            Self::WarmPullDiagnostics => "warm-pull-diagnostics",
            Self::SingleKeystrokeEdit => "single-keystroke-edit",
            Self::SaveBatch100 => "save-batch-100",
            Self::MacroHeavy5k => "macro-heavy-5k",
            Self::MacroHeavy20k => "macro-heavy-20k",
            Self::HugeHover => "huge-hover",
            Self::HugeDiagnostics => "huge-diagnostics",
            Self::HugeCompletion => "huge-completion",
            Self::HugeCodeActions => "huge-code-actions",
            Self::InvalidSync => "invalid-sync",
            Self::RapidEditDuringRequest => "rapid-edit-during-request",
            Self::StalledClient => "stalled-client",
            Self::CancellationStorm => "cancellation-storm",
            Self::CheckerTimeoutGrandchild => "checker-timeout-grandchild",
            Self::ThreadProcessRss => "thread-process-rss",
        }
    }

    /// Parses a scenario name.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|scenario| scenario.name() == name)
    }

    /// Returns whether the in-process IDE mode implements this scenario.
    pub const fn supports_inproc(self) -> bool {
        matches!(
            self,
            Self::ColdInitialize
                | Self::WarmHover
                | Self::WarmCompletion
                | Self::WarmSignature
                | Self::WarmInlay
                | Self::WarmSemanticTokens
                | Self::WarmPullDiagnostics
                | Self::SingleKeystrokeEdit
                | Self::MacroHeavy5k
                | Self::MacroHeavy20k
                | Self::HugeHover
                | Self::HugeDiagnostics
                | Self::HugeCompletion
                | Self::ThreadProcessRss
        )
    }
}

/// The execution mode of the harness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Run the analysis host directly in this process.
    Inproc,
    /// Spawn the `seal-lsp` binary and speak JSON-RPC over stdio.
    Stdio,
    /// Run both modes where supported.
    Both,
}

/// Harness options.
#[derive(Clone, Debug)]
pub struct Options {
    /// One scenario name, or `none` for all scenarios.
    pub scenario: Option<String>,
    /// Execution mode.
    pub mode: Mode,
    /// Samples per scenario and mode.
    pub samples: usize,
    /// Deterministic single-sample mode.
    pub deterministic: bool,
    /// Explicit `seal-lsp` binary for stdio mode.
    pub server: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            scenario: None,
            mode: Mode::Both,
            samples: 3,
            deterministic: false,
            server: None,
        }
    }
}

impl Options {
    /// Parses command line arguments after the program name.
    pub fn parse(arguments: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let text = argument
                .to_str()
                .ok_or_else(|| format!("argument is not valid UTF-8: {argument:?}"))?;
            match text {
                "--scenario" => {
                    let value = arguments.next().ok_or("--scenario needs a value")?;
                    let value = value.to_str().ok_or("--scenario is not valid UTF-8")?;
                    if value != "all" {
                        if Scenario::parse(value).is_none() {
                            return Err(format!("unknown scenario `{value}`"));
                        }
                        options.scenario = Some(value.to_owned());
                    }
                }
                "--mode" => {
                    let value = arguments.next().ok_or("--mode needs a value")?;
                    options.mode = match value.to_str() {
                        Some("inproc") => Mode::Inproc,
                        Some("stdio") => Mode::Stdio,
                        Some("both") => Mode::Both,
                        _ => return Err("--mode must be inproc, stdio, or both".to_owned()),
                    };
                }
                "--samples" => {
                    let value = arguments.next().ok_or("--samples needs a value")?;
                    let count: usize = value
                        .to_str()
                        .ok_or("--samples is not valid UTF-8")?
                        .parse()
                        .map_err(|_| "--samples needs a positive integer".to_owned())?;
                    if count == 0 {
                        return Err("--samples must be at least 1".to_owned());
                    }
                    options.samples = count;
                }
                "--deterministic" => options.deterministic = true,
                "--server" => {
                    let value = arguments.next().ok_or("--server needs a path")?;
                    options.server = Some(PathBuf::from(value));
                }
                "--help" | "-h" => return Err(HELP.to_owned()),
                other => return Err(format!("unknown argument `{other}`; try --help")),
            }
        }
        if options.deterministic {
            options.samples = 1;
        }
        Ok(options)
    }

    /// Returns the selected scenarios in stable order.
    pub fn scenarios(&self) -> Result<Vec<Scenario>, String> {
        match &self.scenario {
            Some(name) => Scenario::parse(name)
                .map(|scenario| vec![scenario])
                .ok_or_else(|| format!("unknown scenario `{name}`")),
            None => Ok(Scenario::ALL.to_vec()),
        }
    }
}

/// Help text printed by `--help`.
pub const HELP: &str = "\
seal-lsp-bench — JSONL benchmarks for seal-lsp

Usage: seal-lsp-bench [--scenario <name|all>] [--mode inproc|stdio|both]
                      [--samples <n>] [--deterministic] [--server <path>]

Output is JSONL: one sample object per run and one summary object per
scenario and mode. Timing budgets are not enforced here.
";

/// Runs the selected scenarios and writes JSONL lines to `writer`.
pub fn run(options: &Options, writer: &mut dyn Write) -> Result<(), String> {
    let scenarios = options.scenarios()?;
    for scenario in scenarios {
        let modes: Vec<Mode> = match options.mode {
            Mode::Inproc => vec![Mode::Inproc],
            Mode::Stdio => vec![Mode::Stdio],
            Mode::Both => vec![Mode::Inproc, Mode::Stdio],
        };
        for mode in modes {
            if mode == Mode::Inproc && !scenario.supports_inproc() {
                if options.mode == Mode::Inproc && options.scenario.is_some() {
                    return Err(format!(
                        "scenario `{}` has no in-process mode",
                        scenario.name()
                    ));
                }
                continue;
            }
            let samples = if options.deterministic {
                1
            } else {
                options.samples
            };
            let mut collected: Vec<Sample> = Vec::with_capacity(samples);
            for index in 0..samples {
                let sample = match mode {
                    Mode::Inproc => inproc::run_sample(scenario, index, options)?,
                    Mode::Stdio => stdio::run_sample(scenario, index, options)?,
                    Mode::Both => unreachable!("both never reaches one sample"),
                };
                write_line(writer, &sample.to_json())?;
                collected.push(sample);
            }
            let mode_name = match mode {
                Mode::Inproc => "inproc",
                Mode::Stdio => "stdio",
                Mode::Both => "both",
            };
            write_line(
                writer,
                &summary_json(scenario.name(), mode_name, &collected),
            )?;
        }
    }
    writer.flush().map_err(|error| error.to_string())
}

/// Writes one compact JSON line.
pub fn write_line(writer: &mut dyn Write, value: &Value) -> Result<(), String> {
    serde_json::to_writer(&mut *writer, value).map_err(|error| error.to_string())?;
    writer.write_all(b"\n").map_err(|error| error.to_string())
}

/// Returns a sample with no details.
pub fn sample(
    scenario: Scenario,
    mode: &'static str,
    index: usize,
    elapsed_us: u64,
    metrics: crate::measure::MetricsData,
    payload_bytes: Option<u64>,
    details: Option<Value>,
) -> Sample {
    Sample {
        scenario: scenario.name(),
        mode,
        index,
        elapsed_us,
        payload_bytes,
        details,
        rss_kb: metrics.rss_kb,
        metrics,
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, Options, Scenario, run};

    #[test]
    fn every_scenario_round_trips_its_name() {
        for scenario in Scenario::ALL {
            assert_eq!(Scenario::parse(scenario.name()), Some(scenario));
            assert!(!scenario.name().is_empty());
        }
        assert_eq!(Scenario::parse("missing"), None);
    }

    #[test]
    fn deterministic_mode_forces_one_sample() {
        let options = Options::parse(
            [
                "--scenario",
                "warm-hover",
                "--mode",
                "inproc",
                "--deterministic",
                "--samples",
                "9",
            ]
            .into_iter()
            .map(std::ffi::OsString::from),
        )
        .expect("valid options");
        assert_eq!(options.samples, 1);
        assert_eq!(options.mode, Mode::Inproc);
        assert_eq!(options.scenario.as_deref(), Some("warm-hover"));
    }

    #[test]
    fn a_single_inproc_scenario_emits_sample_and_summary_jsonl() {
        let options = Options {
            scenario: Some("warm-hover".to_owned()),
            mode: Mode::Inproc,
            samples: 1,
            deterministic: true,
            server: None,
        };
        let mut output = Vec::new();
        run(&options, &mut output).expect("the deterministic sample runs");
        let text = String::from_utf8(output).expect("UTF-8 JSONL");
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("each line is JSON"))
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["kind"], "sample");
        assert_eq!(lines[0]["scenario"], "warm-hover");
        assert!(lines[0]["elapsedUs"].is_u64());
        for stage in [
            "sync",
            "snapshot",
            "parse",
            "header",
            "body",
            "lowering",
            "feature",
            "conversion",
            "serialization",
            "queueWait",
            "lockWait",
            "checker",
            "cancelObservation",
        ] {
            assert!(
                lines[0]["metrics"]["stages"][stage].is_object(),
                "stage `{stage}` is reported"
            );
        }
        for counter in [
            "cacheHits",
            "cacheMisses",
            "duplicateBuilds",
            "staleResults",
            "droppedResults",
            "busyResponses",
            "cancelledRequests",
            "syncFailures",
            "diagnosticsPublished",
            "checkerRuns",
        ] {
            assert!(
                lines[0]["metrics"]["counters"][counter].is_u64(),
                "counter `{counter}` is reported"
            );
        }
        assert!(lines[0]["metrics"]["queueDepths"]["latency"].is_u64());
        assert!(lines[0]["metrics"]["cancelObservation"]["meanUs"].is_u64());
        assert!(lines[0]["rssKb"].is_u64());
        assert_eq!(lines[1]["kind"], "summary");
        assert_eq!(lines[1]["samples"], 1);
        assert!(lines[1]["latencyUs"]["p50"].is_u64());
        assert!(lines[1]["latencyUs"]["p95"].is_u64());
        assert!(lines[1]["latencyUs"]["p99"].is_u64());
    }

    #[test]
    fn deterministic_single_threaded_run_is_repeatable_in_shape() {
        let options = Options {
            scenario: Some("warm-semantic-tokens".to_owned()),
            mode: Mode::Inproc,
            samples: 1,
            deterministic: true,
            server: None,
        };
        let run_once = || {
            let mut output = Vec::new();
            run(&options, &mut output).expect("the deterministic run succeeds");
            String::from_utf8(output).expect("UTF-8 JSONL")
        };
        let first = run_once();
        let second = run_once();
        let parse = |text: &str| -> Vec<serde_json::Value> {
            text.lines()
                .map(|line| serde_json::from_str(line).expect("valid JSONL"))
                .collect()
        };
        let first_lines = parse(&first);
        let second_lines = parse(&second);
        assert_eq!(first_lines.len(), 2);
        assert_eq!(second_lines.len(), 2);
        assert_eq!(first_lines[0]["scenario"], second_lines[0]["scenario"]);
        assert_eq!(first_lines[0]["sample"], second_lines[0]["sample"]);
        assert_eq!(first_lines[1]["samples"], 1);
        assert_eq!(second_lines[1]["samples"], 1);
    }
}
