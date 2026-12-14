//! The `bench` command end to end: resolve the benchmark (a stored id, or a spec upserted through
//! the API), seed a baseline, run it through the one bench path, then decide, report and exit.
//!
//! Ordering is the contract a CI step relies on: reports are written on every gate outcome and
//! *before* the process exits, `--write-baseline` refuses a run that is not a finished whole, and
//! the exit code is `gate::decide`'s — so the file the workflow uploads and the code it branches on
//! are the same decision.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use serde_json::Value;

use lighttrack_core::{Benchmark, BenchmarkRun};
use lighttrack_engine::EngineConfig;

use crate::cli::Cli;
use crate::http::get;
use crate::{bench, gate, report, runctl, spec};

/// The `bench` subcommand's arguments, borrowed from the parsed CLI.
pub(crate) struct BenchArgs<'a> {
    pub(crate) benchmark: Option<&'a str>,
    pub(crate) spec: Option<&'a str>,
    pub(crate) samples: u32,
    pub(crate) gen_samples: u32,
    pub(crate) batch: usize,
    pub(crate) heal: bool,
    pub(crate) gate: bool,
    pub(crate) pairwise: bool,
    pub(crate) baseline: Option<&'a str>,
    pub(crate) write_baseline: Option<&'a str>,
    pub(crate) report: Option<&'a str>,
    pub(crate) report_md: Option<&'a str>,
    pub(crate) project: Option<&'a str>,
    /// Keep each generated answer on its score (`detail.candidate`); `--no-store-answers` clears it.
    pub(crate) store_answers: bool,
}

/// Run the command and return the process exit code.
pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    a: &BenchArgs,
) -> Result<i32> {
    let mut notes: Vec<String> = Vec::new();
    // An explicitly named baseline that was not used forces the decision (see `gate::unused_baseline`).
    let mut unused: Option<String> = None;
    // Kept for the report's spec-derived blocks (`mutation`), which cost no call.
    let mut loaded: Option<spec::ResolvedSpec> = None;
    let (bench, project, digest) = match (a.spec, a.benchmark) {
        (Some(path), _) => {
            let s = spec::load(path)?;
            let judge = s.judge_or(&cli.model).to_string();
            let digest = spec::spec_digest(&s, &cli.model);
            let up = spec::upsert(cli, http, &s, a.project, &judge)?;
            if let Some(f) = a.baseline {
                let out = spec::seed(
                    cli,
                    http,
                    f,
                    &digest,
                    &up.benchmark.id,
                    up.benchmark.rubric_id.as_deref(),
                )?;
                unused = out.forced_reason(f);
                notes.extend(out.caveat(f));
            }
            loaded = Some(s);
            (up.benchmark, up.project, Some(digest))
        }
        (None, Some(id)) => {
            let b: Benchmark = get(cli, http, &format!("/v1/benchmarks/{id}"))?;
            let p = b.project_id.clone();
            (b, p, None)
        }
        (None, None) => anyhow::bail!("bench needs --benchmark <id> or --spec <file>"),
    };
    let before: BTreeSet<String> = run_values(cli, http, &bench.id)?
        .iter()
        .filter_map(|r| r["id"].as_str().map(str::to_string))
        .collect();

    let status = bench::run_benchmark(
        cli,
        http,
        engine,
        &bench.id,
        a.samples,
        a.gen_samples,
        a.batch,
        a.heal,
        a.pairwise,
        cli.jobs,
        None,
        &runctl::RunControl::inert(),
        a.store_answers,
    )?;
    let wants_outputs = a.gate || a.report.is_some() || a.report_md.is_some();
    if !wants_outputs && a.write_baseline.is_none() {
        return Ok(0);
    }

    let (mine, others) = split_runs(run_values(cli, http, &bench.id)?, &before);
    let trust = gate::fetch_judge_trust(cli, http, &bench.id);
    let judged: Vec<u64> = mine
        .iter()
        .filter_map(|r| r["report"]["n"].as_u64())
        .collect();
    let decision = gate::nothing_judged(
        gate::unused_baseline(
            gate::decide(&status, trust.trust.as_deref()),
            unused.as_deref(),
        ),
        &judged,
    );
    if a.report.is_some() || a.report_md.is_some() {
        let runs = typed(&mine)?;
        let history = typed(&others)?;
        let mut r = report::build(&report::ReportInput {
            bench: &bench,
            project: &project,
            spec_digest: digest.as_deref(),
            status: &status,
            decision: &decision,
            trust: &trust,
            runs: &runs,
            history: &history,
            notes: &notes,
        });
        if let Some(s) = &loaded {
            report::mcp::attach(&mut r, s, &runs);
        }
        if let Some(f) = a.report {
            std::fs::write(f, serde_json::to_string_pretty(&r)? + "\n")
                .with_context(|| format!("writing report {f}"))?;
        }
        if let Some(f) = a.report_md {
            std::fs::write(f, report::render_md(&r))
                .with_context(|| format!("writing markdown report {f}"))?;
        }
    }
    if let (Some(f), Some(d)) = (a.write_baseline, digest.as_deref()) {
        if let Some(why) = unbaselinable(&status, &mine) {
            eprintln!("baseline: refusing to write {f} — {why}");
            return Ok(1);
        }
        spec::write_baseline(f, d, &mine)?;
    }
    if !a.gate {
        return Ok(0);
    }
    if let Some(r) = &decision.reason {
        eprintln!("gate: {r}");
    }
    if decision.code != 0 {
        eprintln!(
            "gate: benchmark verdict '{status}' — failing build (exit {})",
            decision.code
        );
    } else {
        println!("gate: benchmark verdict '{status}' — ok");
    }
    Ok(decision.code)
}

/// Why this run may not become a baseline, or `None` when it may: it must have finished whole.
pub(crate) fn unbaselinable(status: &str, runs: &[Value]) -> Option<String> {
    if matches!(status, "partial" | "cancelled" | "aborted") {
        return Some(format!("the run ended '{status}', not finished"));
    }
    if runs.is_empty() {
        return Some("the run recorded no per-target runs".into());
    }
    if runs
        .iter()
        .any(|r| r["finished_at"].is_null() || r["report"]["partial"] == Value::Bool(true))
    {
        return Some("a target's run is unfinished or partial".into());
    }
    None
}

/// The benchmark's runs exactly as the API returns them — the shape a baseline file stores.
fn run_values(cli: &Cli, http: &reqwest::blocking::Client, id: &str) -> Result<Vec<Value>> {
    get(cli, http, &format!("/v1/benchmarks/{id}/runs"))
}

/// This invocation's runs (ids not seen before it started), oldest first, and everything else.
pub(crate) fn split_runs(all: Vec<Value>, before: &BTreeSet<String>) -> (Vec<Value>, Vec<Value>) {
    let (mut mine, others): (Vec<Value>, Vec<Value>) = all
        .into_iter()
        .partition(|r| r["id"].as_str().is_some_and(|id| !before.contains(id)));
    // Targets in the order they ran, which is the spec's order.
    mine.sort_by(|a, b| a["started_at"].as_str().cmp(&b["started_at"].as_str()));
    (mine, others)
}

fn typed(v: &[Value]) -> Result<Vec<BenchmarkRun>> {
    v.iter()
        .map(|r| serde_json::from_value(r.clone()).context("decoding a benchmark run"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_finished_whole_run_becomes_a_baseline() {
        let done = json!({ "id": "a", "finished_at": "t", "report": { "partial": false } });
        assert_eq!(
            unbaselinable("no_baseline", std::slice::from_ref(&done)),
            None
        );
        assert!(unbaselinable("partial", std::slice::from_ref(&done)).is_some());
        assert!(unbaselinable("passed", &[]).is_some());
        let half = json!({ "id": "a", "finished_at": "t", "report": { "partial": true } });
        assert!(unbaselinable("passed", &[half]).is_some());
    }

    #[test]
    fn this_invocations_runs_are_the_ones_it_did_not_start_with() {
        let before: BTreeSet<String> = ["old".to_string()].into();
        let all = vec![
            json!({ "id": "new2", "started_at": "2026-12-02T00:00:02Z" }),
            json!({ "id": "old", "started_at": "2026-12-01T00:00:00Z" }),
            json!({ "id": "new1", "started_at": "2026-12-02T00:00:01Z" }),
        ];
        let (mine, others) = split_runs(all, &before);
        let ids: Vec<&str> = mine.iter().filter_map(|r| r["id"].as_str()).collect();
        assert_eq!(ids, ["new1", "new2"], "in the order the targets ran");
        assert_eq!(others.len(), 1);
    }
}
