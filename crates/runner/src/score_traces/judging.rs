//! The paid half of a cycle: judge what was selected and post each verdict. Shared by the plain
//! cycle and the staged one, so both store the same score the same way.

use std::sync::Mutex;

use lighttrack_core::TraceEvidence;
use lighttrack_engine::{parse_judge_spec, EngineConfig};
use serde_json::json;

use super::stages::Purse;
use super::Params;
use crate::cli::Cli;
use crate::cycle::{CycleStats, RetryLedger, MAX_ATTEMPTS};
use crate::http::post;
use crate::judge_spec::{Judge, JudgeFailure, Verdict};
use crate::util::{parallel_map, short};

/// A trace ready to judge, with what the judge reads as the request and as the answer.
pub(super) struct Eligible {
    pub(super) trace_id: String,
    pub(super) input: String,
    pub(super) output: String,
}

/// Judge every eligible trace and post its verdict. `purse` is the staged cycle's: it stops new
/// calls once `--max-cost` is reached and records what each one cost.
#[allow(clippy::too_many_arguments)]
pub(super) fn judge_and_post(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: &Params,
    judge: &Judge,
    ledger: &mut RetryLedger,
    eligible: &[Eligible],
    purse: Option<&Purse>,
    stats: &mut CycleStats,
) {
    // Each verdict is posted when it arrives and not after the last one: the calls are paid for, and
    // a cycle that is stopped part-way must not have to buy them again.
    let books = Mutex::new((&mut *ledger, &mut *stats));
    parallel_map(eligible.len(), p.jobs, |i| {
        if purse.is_some_and(|b| !b.open()) {
            return;
        }
        let v = judge.judge(engine, &eligible[i].input, &eligible[i].output);
        if let Some(b) = purse {
            b.pay(v.as_ref().map_or_else(|f| &f.spend, |v| &v.spend));
        }
        let mut books = books.lock().unwrap_or_else(|e| e.into_inner());
        let (ledger, stats) = &mut *books;
        settle(cli, http, p, judge, &eligible[i], v, ledger, stats);
    });
    if stats.failed_spend.tokens() > 0 || stats.failed_spend.cost_usd.is_some() {
        let (jp, jm) = parse_judge_spec(&engine.model);
        stats.price(&crate::bench::fetch_prices(cli, http), &jp, &jm);
    }
}

/// Post one verdict, or count why there is none. A failure costs its own trace and no other.
#[allow(clippy::too_many_arguments)]
fn settle(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    p: &Params,
    judge: &Judge,
    e: &Eligible,
    verdict: std::result::Result<Verdict, JudgeFailure>,
    ledger: &mut RetryLedger,
    stats: &mut CycleStats,
) {
    let v = match verdict {
        Ok(v) => v,
        Err(f) => {
            eprintln!(
                "  ! trace {} skipped — judge failed: {:#}",
                short(&e.trace_id),
                f.error
            );
            stats.judge_failed += 1;
            stats.failed_spend.add(&f.spend);
            note_failure(ledger, &e.trace_id);
            return;
        }
    };
    let mut body = json!({
        "rubric": judge.label(), "value": v.value, "max": v.max, "pass": v.pass,
        "reasoning": v.reasoning, "scored_by": v.scored_by, "cost_usd": v.cost_usd,
        // The trace door stamps `kind: trace` itself (it knows whether the verdict anchors to
        // the root), but the rubric this ran under is only known here.
        "rubric_id": judge.rubric_id(),
        // The per-dimension breakdown (WP7): the trace door used to drop it, so a dimension
        // of a trace judge could never be calibrated. The server stamps coverage over it.
        "detail": v.detail,
    });
    // Said only when it differs from what the door assumes.
    if p.evidence == TraceEvidence::Trace {
        body["evidence"] = json!(p.evidence);
    }
    if let Err(err) = post(
        cli,
        http,
        &format!("/v1/traces/{}/score", e.trace_id),
        &body,
    ) {
        eprintln!(
            "  ! trace {} verdict not persisted — score post failed: {err:#}",
            short(&e.trace_id)
        );
        stats.post_failed += 1;
        note_failure(ledger, &e.trace_id);
        return;
    }
    ledger.succeeded(&e.trace_id);
    stats.scored += 1;
    println!(
        "  - trace {} score={:.2}/{:.0} pass={} :: {}",
        short(&e.trace_id),
        v.value,
        v.max,
        v.pass,
        v.reasoning.chars().take(80).collect::<String>()
    );
}

/// Record a failure against the ledger and say so when it is the one that sets the trace aside.
fn note_failure(ledger: &mut RetryLedger, id: &str) {
    if ledger.failed(id) {
        eprintln!(
            "  ! trace {} failed {MAX_ATTEMPTS} times — set aside until this process restarts",
            short(id)
        );
    }
}
