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
use crate::{bench, case_subset, gate, gate_outcome, mutate, report, runctl, spec};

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
    /// `--cases`: a targeted re-run over these selectors (`crate::case_subset`).
    pub(crate) cases: Option<&'a str>,
}

/// Run the command and return the process exit code.
pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    a: &BenchArgs,
) -> Result<i32> {
    let mut notes: Vec<String> = Vec::new();
    // Parsed before anything is upserted or fetched: a mistyped flag must cost nothing.
    let selectors = a.cases.map(case_subset::parse_selectors).transpose()?;
    // An explicitly named baseline that was not used forces the decision (see `gate::unused_baseline`).
    let mut unused: Option<String> = None;
    // Kept for the report's spec-derived blocks (`mutation`), which cost no call.
    let mut loaded: Option<spec::ResolvedSpec> = None;
    // Cases the spec names by event that this server could not supply (track residue).
    let mut unresolved: Vec<spec::Unresolved> = Vec::new();
    let (bench, project, digest) = match (a.spec, a.benchmark) {
        (Some(path), _) => {
            let mut s = spec::load(path)?;
            let judge = s.judge_or(&cli.model).to_string();
            // Before the inputs are fetched: the digest is of the file, not of what was reachable.
            let digest = spec::spec_digest(&s, &cli.model);
            unresolved = spec::resolve_sources(cli, http, &mut s);
            for u in &unresolved {
                eprintln!("spec: {} not run - event {}: {}", u.name(), u.event, u.why);
            }
            if !unresolved.is_empty() {
                notes.push(unresolved_note(&unresolved));
            }
            if s.cases.is_empty() {
                eprintln!(
                    "spec: none of the spec's cases could be resolved from this server; nothing \
                     ran and nothing was recorded (unverified)"
                );
                return Ok(if a.gate {
                    gate::EXIT_NO_BASELINE
                } else {
                    gate::EXIT_ERROR
                });
            }
            let up = spec::upsert(cli, http, &s, a.project, &judge)?;
            if let (Some(f), false) = (a.baseline, unresolved.is_empty()) {
                // The baseline measured the whole case list; this run has fewer cases at shifted
                // positions, and pairing the two would compare different cases under one number.
                unused = Some(format!(
                    "baseline {f} was not seeded because {} case(s) of the spec did not run",
                    unresolved.len()
                ));
            } else if let Some(f) = a.baseline {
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

    let mut extra = spec::unresolved_extra(unresolved.len());
    if let Some(sel) = selectors {
        // An unresolved case is absent from the list the indexes count into, so every index after
        // it would name a different case than the one the spec shows.
        if !unresolved.is_empty() {
            anyhow::bail!(
                "--cases cannot be used while {} event-sourced case(s) are unresolved: the case \
                 indexes would not match the spec",
                unresolved.len()
            );
        }
        extra = Some(case_subset::with_request(extra, sel));
        notes.push(TARGETED_NOTE.to_string());
    }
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
        extra.as_ref(),
        &runctl::RunControl::inert(),
        a.store_answers,
    )?;
    // Every mode already ends such a run `partial`; this holds it for one that names no status.
    let status = if spec::holds_partial(extra.as_ref(), &status) {
        "partial".to_string()
    } else {
        status
    };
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
    // The spec's own mutation check, which costs no call: the decision reads what it is blind to,
    // and the report prints it.
    let mutation = loaded.as_ref().and_then(mutate::beside_gate);
    let blind = match (&loaded, &mutation) {
        (Some(s), Some(o)) => mutate::gated_blind(s, o),
        _ => Vec::new(),
    };
    let decision = gate::nothing_judged(
        gate::unused_baseline(
            gate::decide_with(&status, trust.trust.as_deref(), &blind),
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
            report::mcp::attach(&mut r, s, mutation.as_ref(), &runs);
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
    if let Some(n) = gate_outcome::note(trust.trust.as_deref(), trust.label_source.as_deref()) {
        eprintln!("gate: {n}");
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

/// The caveat a targeted re-run's report carries.
const TARGETED_NOTE: &str = "targeted re-run (--cases): only the named cases ran. The run is \
     partial by construction and is never a gate verdict or a baseline; run the whole benchmark \
     for a verdict";

/// The caveat a report carries for cases that did not run, naming each one.
fn unresolved_note(unresolved: &[spec::Unresolved]) -> String {
    let named: Vec<String> = unresolved
        .iter()
        .map(|u| format!("{} (event {}: {})", u.name(), u.event, u.why))
        .collect();
    format!(
        "{} event-sourced case(s) could not be resolved from this server and did not run: {}. \
         The run is partial; a mined spec is verified only against a server that holds the events \
         it names",
        unresolved.len(),
        named.join("; ")
    )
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
