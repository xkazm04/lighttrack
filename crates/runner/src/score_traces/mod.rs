//! `score-traces`: an auto-scoring policy loop that judges *whole traces* so they score themselves
//! without anyone at the keyboard.
//!
//! Each cycle walks the project's recently-*completed* traces newest-first (via the `/v1/traces`
//! keyset window from the trace-list filters), takes a stable 1/N sample (plus every error trace
//! when `--errors-always`), judges each sampled trace's **root exchange** (the root span's
//! input/output — the whole-request in/out), and posts a whole-trace score anchored to the root.
//!
//! "Completed" is approximated: traces carry no explicit end marker, so a trace counts as done once
//! its newest event is older than a settle window (`--settle-secs`, default 120s) — long enough that
//! a still-streaming request won't be judged mid-flight. The pass is **idempotent**: a trace that
//! already has a whole-trace score for this rubric is skipped, so a daemon or a cron `--once` run
//! never double-scores. The judge is unbudgeted and uses only existing endpoints.
//!
//! The settle window is a heuristic, not a guarantee, so a second line of defence sits behind it:
//! every whole-trace verdict records what it judged (`ScoreDetail::coverage`), and the trace read
//! reports a verdict whose judged content has since moved as `stale`. Such a trace is **not**
//! treated as already scored and gets a corrected verdict on the next cycle — see
//! [`trace_already_scored`] for exactly how narrow "moved" is, and why.
//!
//! `--evidence trace`, `--screen` and `--budget` run the [`staged`] cycle instead: whole traces,
//! looked at cheaply first, and a fixed number of verdicts (docs/TRACE_JUDGING.md).

mod admission;
mod args;
mod estimate;
mod judging;
mod read;
mod rules;
mod screening;
mod screens;
mod staged;
mod stages;
mod window;

#[cfg(test)]
mod tests;

use std::time::Duration;

use anyhow::{bail, Result};
use serde_json::Value;

use lighttrack_core::{Screener, TraceEvidence};
use lighttrack_engine::EngineConfig;

pub(crate) use args::{command, job, ScoreTracesArgs};
pub(crate) use stages::StageReport;

use crate::cli::Cli;
use crate::cycle::{CycleStats, RetryLedger};
use crate::http::get;
use crate::judge_spec::Judge;
use crate::util::short;
use judging::{judge_and_post, Eligible};
use screens::ScreensUnavailable;
use window::{collect_sampled, should_score, text_field, trace_already_scored};

/// Everything one `score-traces` invocation needs (borrows the parsed CLI strings).
struct Params<'a> {
    pub project: &'a str,
    pub rubric_text: Option<&'a str>,
    pub rubric_id: Option<&'a str>,
    pub sample_every: usize,
    pub errors_always: bool,
    pub settle_secs: i64,
    pub limit: usize,
    pub interval: u64,
    pub once: bool,
    pub jobs: usize,
    // Whole-trace judging (M34).
    pub evidence: TraceEvidence,
    pub screen: Option<Screener>,
    /// Most traces one cycle may judge.
    pub budget: Option<usize>,
    pub random_share: f64,
    /// Print what a cycle would do and spend; call no model and store nothing.
    pub plan: bool,
}

impl Params<'_> {
    /// Whether anything asks for more than the root exchange of a plain sample. When nothing does,
    /// the original cycle runs, request for request.
    fn staged(&self) -> bool {
        self.evidence == TraceEvidence::Trace || self.screen.is_some() || self.plan
    }
}

fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: &Params,
) -> Result<()> {
    run_stats(cli, http, engine, p).map(|_| ())
}

/// [`run`] returning the last cycle's counts (the only one, for `--once`), so a queue job can
/// report them. A one-shot cycle that had work and scored none of it is an error; the daemon logs
/// the same condition loudly and carries on.
fn run_stats(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: &Params,
) -> Result<CycleStats> {
    let judge = Judge::resolve(cli, http, p.rubric_text, p.rubric_id)?;
    let daemon = p.interval > 0 && !p.once;
    if daemon {
        println!(
            "auto-scoring traces for '{}' every {}s (settle={}s, sample_every={}, errors_always={}, judge={})",
            p.project, p.interval, p.settle_secs, p.sample_every, p.errors_always, engine.model
        );
        if p.staged() {
            println!(
                "each cycle: evidence={}, screen={}, budget={}, random_share={}",
                if p.evidence.is_root() {
                    "root"
                } else {
                    "trace"
                },
                p.screen.as_ref().map_or("none".into(), Screener::id),
                p.budget.map_or("none".into(), |b| b.to_string()),
                p.random_share
            );
        }
    }
    let mut ledger = RetryLedger::default();
    let mut last = CycleStats::default();
    loop {
        let done = if p.staged() {
            staged::cycle(cli, http, engine, p, &judge, &mut ledger)
        } else {
            run_cycle(cli, http, engine, p, &judge, &mut ledger)
        };
        match done {
            // A plan has said everything it has to say.
            Ok(st) if p.plan => return Ok(st),
            Ok(st) => {
                println!("{}", st.summary());
                if st.scored_nothing_with_work() {
                    if !daemon {
                        return Err(st.failure_error());
                    }
                    eprintln!("ERROR: {}", st.failure_error());
                }
                last = st;
            }
            // As permanent as the case below, and it names its own remedy.
            Err(e) if e.is::<ScreensUnavailable>() => return Err(e),
            // A backend that doesn't serve traces (HTTP 501 `unsupported`) is not transient: every
            // future cycle fails identically. Say so once and stop, instead of logging the same
            // error every interval forever.
            Err(e) if is_unsupported(&e) => {
                bail!(
                    "this backend does not serve traces: the API answered 501 `unsupported` \
                     ({e}). score-traces needs a store with the trace surface (SQLite or \
                     Postgres); it cannot run against this one."
                )
            }
            // A daemon must survive a transient failure (API briefly down); a one-shot run propagates
            // it so a cron/scheduler step fails loudly.
            Err(e) if daemon => eprintln!("cycle error (continuing): {e}"),
            Err(e) => return Err(e),
        }
        if !daemon {
            break;
        }
        std::thread::sleep(Duration::from_secs(p.interval));
    }
    Ok(last)
}

/// Whether a cycle failed because the store has no trace surface at all — the API's 501
/// `unsupported`, which the HTTP helpers surface as `HTTP 501` in the error chain. Permanent by
/// definition, so it ends the loop rather than being retried every interval.
fn is_unsupported(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.to_string().contains("HTTP 501"))
}

/// One plain policy pass: sample settled traces, judge each eligible root exchange, post the scores.
fn run_cycle(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: &Params,
    judge: &Judge,
    ledger: &mut RetryLedger,
) -> Result<CycleStats> {
    let label = judge.label();
    let mut stats = CycleStats::default();
    let cutoff = window::settle_cutoff(p.settle_secs);

    // Fetch each sampled trace's detail; keep those that still need a judge (not already scored for
    // this rubric, and whose root span carries an output to judge).
    let mut eligible: Vec<Eligible> = Vec::new();
    for ts in collect_sampled(cli, http, p, &cutoff)? {
        if !ledger.allows(&ts.trace_id) {
            stats.capped += 1;
            continue;
        }
        // One unreadable trace is that trace's problem, not the cycle's: skip it, count it, go on.
        let detail: Value = match get(cli, http, &format!("/v1/traces/{}", ts.trace_id)) {
            Ok(d) => d,
            Err(e) => {
                eprintln!(
                    "  ! trace {} skipped — detail fetch failed: {e:#}",
                    short(&ts.trace_id)
                );
                stats.fetch_failed += 1;
                continue;
            }
        };
        let root = detail.pointer("/spans/0/event");
        let root_id = root
            .and_then(|e| e.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let already = trace_already_scored(&detail, label, judge.rubric_id(), root_id);
        // Final gate through the same pure decision, now with the real already-scored flag.
        if !should_score(
            &ts.trace_id,
            ts.status == "error",
            p.sample_every,
            p.errors_always,
            already,
        ) {
            continue;
        }
        // The root exchange: judge the whole request's in/out. Skip a trace whose root has no output.
        let output = match root.and_then(|e| text_field(e, "output")) {
            Some(o) => o,
            None => continue,
        };
        let input = root
            .and_then(|e| text_field(e, "input"))
            .unwrap_or_default();
        eligible.push(Eligible {
            trace_id: ts.trace_id,
            input,
            output,
        });
    }

    judge_and_post(
        cli, http, engine, p, judge, ledger, &eligible, None, &mut stats,
    );
    Ok(stats)
}
