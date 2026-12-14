//! Baseline files (`lighttrack-baseline/1`): a finished run's per-target records, exported so a
//! fresh, ephemeral API can be given the history a paired verdict needs.
//!
//! The pairing itself is unchanged — `history::previous_case_scores` finds a seeded run exactly as
//! it finds one this API recorded, because a seeded run IS one: the stored report with its per-case
//! `cases[]`, re-pointed at this benchmark. The only gate added here is the digest: a baseline
//! recorded for a different spec is not seeded, and the verdict is then honestly unverified.

use std::path::Path;

use anyhow::{Context, Result};
use serde_json::{json, Value};

use lighttrack_core::BenchmarkRun;

use crate::cli::Cli;
use crate::http::{get, post};

pub(crate) const SCHEMA: &str = "lighttrack-baseline/1";

/// What `--baseline` did, for the printed note and the report's caveats.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SeedOutcome {
    Seeded(usize),
    Missing,
    DigestMismatch,
    /// Not JSON, not a `lighttrack-baseline/1` file, or unreadable — and why.
    Unreadable(String),
    /// The API refused a seeded run — and why.
    Refused(String),
    /// The benchmark already has a finished run, which history pairs against instead.
    HistoryExists,
}

impl SeedOutcome {
    /// A caveat the report must carry, when the baseline did not become this run's history.
    pub(crate) fn caveat(&self, file: &str) -> Option<String> {
        match self {
            SeedOutcome::Seeded(_) | SeedOutcome::HistoryExists => None,
            SeedOutcome::Missing => Some(format!(
                "baseline {file} does not exist; there was nothing to pair this run against"
            )),
            other => other.forced_reason(file),
        }
    }

    /// Why a baseline that was explicitly named was not used, when that must force the decision
    /// to unverified ([`crate::gate::unused_baseline`]). A missing file is not one: it reads as no
    /// comparable run, which is unverified already. History already present is not one either: the
    /// run pairs against that history, which is the comparison the baseline existed to supply.
    pub(crate) fn forced_reason(&self, file: &str) -> Option<String> {
        match self {
            SeedOutcome::DigestMismatch => Some(format!(
                "baseline {file} was recorded for a different spec; not used"
            )),
            SeedOutcome::Unreadable(why) => Some(format!("baseline {file} is unusable ({why})")),
            SeedOutcome::Refused(why) => {
                Some(format!("baseline {file} could not be seeded ({why})"))
            }
            _ => None,
        }
    }
}

/// The runs of the baseline at `file`, or the outcome that keeps it from being seeded.
pub(crate) fn read_file(file: &str, digest: &str) -> std::result::Result<Vec<Value>, SeedOutcome> {
    if !Path::new(file).exists() {
        return Err(SeedOutcome::Missing);
    }
    let text = std::fs::read_to_string(file).map_err(|e| SeedOutcome::Unreadable(e.to_string()))?;
    let doc: Value = serde_json::from_str(&text)
        .map_err(|e| SeedOutcome::Unreadable(format!("not JSON: {e}")))?;
    if doc["schema"].as_str() != Some(SCHEMA) {
        return Err(SeedOutcome::Unreadable(format!("not a `{SCHEMA}` file")));
    }
    if doc["spec_digest"].as_str() != Some(digest) {
        return Err(SeedOutcome::DigestMismatch);
    }
    match doc["runs"].as_array() {
        Some(runs) if !runs.is_empty() => Ok(runs.clone()),
        _ => Err(SeedOutcome::Unreadable("it holds no runs".into())),
    }
}

/// Seed `benchmark_id`'s history from the baseline at `file`, when it was recorded for `digest` and
/// the benchmark has no finished run of its own yet.
pub(crate) fn seed(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    file: &str,
    digest: &str,
    benchmark_id: &str,
    rubric_id: Option<&str>,
) -> Result<SeedOutcome> {
    let runs = match read_file(file, digest) {
        Ok(runs) => runs,
        Err(SeedOutcome::Missing) => {
            println!("baseline: {file} does not exist; running without one");
            return Ok(SeedOutcome::Missing);
        }
        Err(o) => {
            println!("baseline: {}", o.forced_reason(file).unwrap_or_default());
            return Ok(o);
        }
    };
    let history: Vec<BenchmarkRun> =
        get(cli, http, &format!("/v1/benchmarks/{benchmark_id}/runs"))?;
    // Targeted re-runs are not history to pair against (`history::previous_run` skips them too).
    let whole =
        |r: &BenchmarkRun| r.finished_at.is_some() && !lighttrack_core::is_targeted_run(&r.report);
    if history.iter().any(whole) {
        println!("baseline: benchmark {benchmark_id} already has run history; pairing against it instead of {file}");
        return Ok(SeedOutcome::HistoryExists);
    }
    for r in &runs {
        let seeded = post(
            cli,
            http,
            "/v1/benchmark-runs",
            &reseat(r, benchmark_id, rubric_id),
        );
        if let Err(e) = seeded {
            let o = SeedOutcome::Refused(format!("{e:#}"));
            println!("baseline: {}", o.forced_reason(file).unwrap_or_default());
            return Ok(o);
        }
    }
    println!(
        "baseline: seeded {} run(s) from {file} into benchmark {benchmark_id}",
        runs.len()
    );
    Ok(SeedOutcome::Seeded(runs.len()))
}

/// A baseline run re-pointed at `benchmark_id` under a fresh id. The report — per-case `cases[]`
/// included — is kept as recorded; its `rubric_id` pin is re-pointed too, because the digest has
/// already established that the rubric content is the same and the old id names a row in another
/// database. Where it came from is recorded beside it, so a seeded run never reads as a native one.
pub(crate) fn reseat(run: &Value, benchmark_id: &str, rubric_id: Option<&str>) -> Value {
    let mut r = run.clone();
    let origin = json!({ "run_id": run["id"], "benchmark_id": run["benchmark_id"] });
    r["id"] = json!(lighttrack_core::new_id());
    r["benchmark_id"] = json!(benchmark_id);
    if let Some(report) = r.get_mut("report").and_then(Value::as_object_mut) {
        if let Some(rid) = rubric_id {
            report.insert("rubric_id".into(), json!(rid));
        }
        report.insert("baseline_seed".into(), origin);
    }
    r
}

/// Write `runs` (as the API returned them) as a baseline file for `digest`.
pub(crate) fn write_file(file: &str, digest: &str, runs: &[Value]) -> Result<()> {
    let doc = json!({
        "schema": SCHEMA,
        "spec_digest": digest,
        "recorded_at": crate::util::now_ts(),
        "lighttrack_version": env!("CARGO_PKG_VERSION"),
        "runs": runs,
    });
    std::fs::write(file, serde_json::to_string_pretty(&doc)? + "\n")
        .with_context(|| format!("writing baseline {file}"))?;
    println!("baseline: wrote {} run(s) to {file}", runs.len());
    Ok(())
}
