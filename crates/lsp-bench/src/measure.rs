//! Metric capture, delta, and JSONL encoding for the benchmark harness.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

/// One accumulated stage timing.
#[derive(Clone, Copy, Debug, Default)]
pub struct StageData {
    /// Number of samples.
    pub count: u64,
    /// Total duration in nanoseconds.
    pub total_ns: u64,
    /// Longest sample in nanoseconds.
    pub max_ns: u64,
}

/// One sample's stage, counter, gauge, and process data.
#[derive(Clone, Debug, Default)]
pub struct MetricsData {
    /// Stage timings keyed by stable name.
    pub stages: BTreeMap<String, StageData>,
    /// Counter values keyed by stable name.
    pub counters: BTreeMap<String, u64>,
    /// Gauge values keyed by stable name.
    pub gauges: BTreeMap<String, u64>,
    /// Process resident set size in KiB.
    pub rss_kb: u64,
}

impl MetricsData {
    /// Captures the global in-process metrics.
    pub fn from_snapshot(snapshot: &seal_metrics::MetricsSnapshot, rss_kb: u64) -> Self {
        let mut stages = BTreeMap::new();
        for stage in seal_metrics::ALL_STAGES {
            let stat = snapshot.stage(stage);
            stages.insert(
                seal_metrics::stage_name(stage).to_owned(),
                StageData {
                    count: stat.count,
                    total_ns: stat.total_ns,
                    max_ns: stat.max_ns,
                },
            );
        }
        let mut counters = BTreeMap::new();
        for counter in seal_metrics::ALL_COUNTERS {
            counters.insert(
                seal_metrics::counter_name(counter).to_owned(),
                snapshot.counter(counter),
            );
        }
        let mut gauges = BTreeMap::new();
        for gauge in seal_metrics::ALL_GAUGES {
            gauges.insert(
                seal_metrics::gauge_name(gauge).to_owned(),
                snapshot.gauge(gauge),
            );
        }
        Self {
            stages,
            counters,
            gauges,
            rss_kb,
        }
    }

    /// Parses the `metrics` object of a `seal/status` result.
    pub fn from_status(status: &Value) -> Self {
        let metrics = status.get("metrics").cloned().unwrap_or(Value::Null);
        let rss_kb = metrics.get("rssKiB").and_then(Value::as_u64).unwrap_or(0);
        let mut stages = BTreeMap::new();
        if let Some(map) = metrics.get("stages").and_then(Value::as_object) {
            for (name, value) in map {
                stages.insert(
                    name.clone(),
                    StageData {
                        count: value.get("count").and_then(Value::as_u64).unwrap_or(0),
                        total_ns: value.get("totalNs").and_then(Value::as_u64).unwrap_or(0),
                        max_ns: value.get("maxNs").and_then(Value::as_u64).unwrap_or(0),
                    },
                );
            }
        }
        let mut counters = BTreeMap::new();
        if let Some(map) = metrics.get("counters").and_then(Value::as_object) {
            for (name, value) in map {
                counters.insert(name.clone(), value.as_u64().unwrap_or(0));
            }
        }
        let mut gauges = BTreeMap::new();
        if let Some(map) = metrics.get("gauges").and_then(Value::as_object) {
            for (name, value) in map {
                gauges.insert(name.clone(), value.as_u64().unwrap_or(0));
            }
        }
        Self {
            stages,
            counters,
            gauges,
            rss_kb,
        }
    }

    /// Returns what changed between `before` and `self`, keeping live gauges.
    pub fn delta_since(&self, before: &Self) -> Self {
        let mut stages = BTreeMap::new();
        for (name, now) in &self.stages {
            let old = before.stages.get(name).copied().unwrap_or_default();
            let count = now.count.saturating_sub(old.count);
            stages.insert(
                name.clone(),
                StageData {
                    count,
                    total_ns: now.total_ns.saturating_sub(old.total_ns),
                    max_ns: if count == 0 { 0 } else { now.max_ns },
                },
            );
        }
        let mut counters = BTreeMap::new();
        for (name, now) in &self.counters {
            let old = before.counters.get(name).copied().unwrap_or(0);
            counters.insert(name.clone(), now.saturating_sub(old));
        }
        Self {
            stages,
            counters,
            gauges: self.gauges.clone(),
            rss_kb: self.rss_kb,
        }
    }

    /// Adds `sample` into this aggregate.
    pub fn add(&mut self, sample: &Self) {
        for (name, stat) in &sample.stages {
            let entry = self.stages.entry(name.clone()).or_default();
            entry.count += stat.count;
            entry.total_ns += stat.total_ns;
            entry.max_ns = entry.max_ns.max(stat.max_ns);
        }
        for (name, value) in &sample.counters {
            *self.counters.entry(name.clone()).or_default() += value;
        }
        self.gauges = sample.gauges.clone();
        self.rss_kb = self.rss_kb.max(sample.rss_kb);
    }

    /// Returns the JSON object of this sample's metrics.
    pub fn to_json(&self) -> Value {
        let stages: Map<String, Value> = self
            .stages
            .iter()
            .map(|(name, stat)| {
                let mean_ns = stat.total_ns.checked_div(stat.count).unwrap_or(0);
                (
                    name.clone(),
                    json!({
                        "count": stat.count,
                        "totalUs": stat.total_ns / 1_000,
                        "maxUs": stat.max_ns / 1_000,
                        "meanUs": mean_ns / 1_000,
                    }),
                )
            })
            .collect();
        let counters: Map<String, Value> = self
            .counters
            .iter()
            .map(|(name, value)| (name.clone(), json!(value)))
            .collect();
        let gauges: Map<String, Value> = self
            .gauges
            .iter()
            .map(|(name, value)| (name.clone(), json!(value)))
            .collect();
        let cancel = self
            .stages
            .get("cancelObservation")
            .copied()
            .unwrap_or_default();
        let cancel_mean_us = cancel.total_ns.checked_div(cancel.count).unwrap_or(0) / 1_000;
        json!({
            "stages": stages,
            "counters": counters,
            "gauges": gauges,
            "queueDepths": {
                "latency": self.gauges.get("queueLatency").copied().unwrap_or(0),
                "normal": self.gauges.get("queueNormal").copied().unwrap_or(0),
                "background": self.gauges.get("queueBackground").copied().unwrap_or(0),
                "activeTasks": self.gauges.get("activeTasks").copied().unwrap_or(0),
            },
            "cancelObservation": {
                "count": cancel.count,
                "meanUs": cancel_mean_us,
                "maxUs": cancel.max_ns / 1_000,
            },
            "rssKb": self.rss_kb,
        })
    }
}

/// One measured sample line before serialization.
#[derive(Clone, Debug)]
pub struct Sample {
    /// Scenario name.
    pub scenario: &'static str,
    /// Execution mode name.
    pub mode: &'static str,
    /// Zero-based sample index.
    pub index: usize,
    /// Measured latency in microseconds.
    pub elapsed_us: u64,
    /// Response payload size in bytes, when applicable.
    pub payload_bytes: Option<u64>,
    /// Extra scenario-specific fields.
    pub details: Option<Value>,
    /// Process resident set size in KiB.
    pub rss_kb: u64,
    /// Metrics for this sample.
    pub metrics: MetricsData,
}

impl Sample {
    /// Encodes one JSONL sample line.
    pub fn to_json(&self) -> Value {
        let mut object = json!({
            "kind": "sample",
            "scenario": self.scenario,
            "mode": self.mode,
            "sample": self.index,
            "elapsedUs": self.elapsed_us,
            "rssKb": self.rss_kb,
            "metrics": self.metrics.to_json(),
        });
        if let Some(bytes) = self.payload_bytes {
            object["payloadBytes"] = json!(bytes);
        }
        if let Some(details) = &self.details {
            object["details"] = details.clone();
        }
        object
    }
}

/// Computes nearest-rank percentages and the mean of a sample list.
pub fn percentiles(mut samples: Vec<u64>) -> (u64, u64, u64, u64, u64) {
    if samples.is_empty() {
        return (0, 0, 0, 0, 0);
    }
    samples.sort_unstable();
    let at = |percent: usize| {
        let rank = (percent * samples.len()).div_ceil(100).max(1);
        samples[(rank - 1).min(samples.len() - 1)]
    };
    let max = samples[samples.len() - 1];
    let mean = samples.iter().sum::<u64>() / samples.len() as u64;
    (at(50), at(95), at(99), mean, max)
}

/// Encodes the summary line of one scenario and mode.
pub fn summary_json(scenario: &'static str, mode: &'static str, samples: &[Sample]) -> Value {
    let latencies: Vec<u64> = samples.iter().map(|sample| sample.elapsed_us).collect();
    let (p50, p95, p99, mean, max) = percentiles(latencies.clone());
    let mut aggregate = MetricsData::default();
    for sample in samples {
        aggregate.add(&sample.metrics);
    }
    json!({
        "kind": "summary",
        "scenario": scenario,
        "mode": mode,
        "samples": samples.len(),
        "latencyUs": {
            "min": latencies.iter().min().copied().unwrap_or(0),
            "p50": p50,
            "p95": p95,
            "p99": p99,
            "max": max,
            "mean": mean,
        },
        "rssKbMax": samples.iter().map(|sample| sample.rss_kb).max().unwrap_or(0),
        "metrics": aggregate.to_json(),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{MetricsData, StageData, percentiles};

    #[test]
    fn percentiles_are_nearest_rank() {
        let values: Vec<u64> = (1..=100).collect();
        let (p50, p95, p99, _, max) = percentiles(values);
        assert_eq!(p50, 50);
        assert_eq!(p95, 95);
        assert_eq!(p99, 99);
        assert_eq!(max, 100);
        assert_eq!(percentiles(Vec::new()), (0, 0, 0, 0, 0));
    }

    #[test]
    fn deltas_report_only_new_samples() {
        let mut before = MetricsData::default();
        before.stages.insert(
            "parse".to_owned(),
            StageData {
                count: 2,
                total_ns: 100,
                max_ns: 60,
            },
        );
        let mut after = before.clone();
        let parse = after.stages.get_mut("parse").expect("stage");
        parse.count = 3;
        parse.total_ns = 140;
        parse.max_ns = 60;
        let delta = after.delta_since(&before);
        let stat = delta.stages.get("parse").copied().expect("stage");
        assert_eq!(stat.count, 1);
        assert_eq!(stat.total_ns, 40);
        assert_eq!(stat.max_ns, 60);
    }

    #[test]
    fn json_encoding_keeps_fixed_required_fields() {
        let mut data = MetricsData::default();
        data.stages.insert(
            "cancelObservation".to_owned(),
            StageData {
                count: 1,
                total_ns: 2_000,
                max_ns: 2_000,
            },
        );
        data.counters = BTreeMap::from([("staleResults".to_owned(), 3)]);
        data.gauges = BTreeMap::from([("activeTasks".to_owned(), 1)]);
        let value = data.to_json();
        assert_eq!(value["counters"]["staleResults"], 3);
        assert_eq!(value["queueDepths"]["activeTasks"], 1);
        assert_eq!(value["cancelObservation"]["meanUs"], 2);
        assert_eq!(value["stages"]["cancelObservation"]["count"], 1);
    }
}
