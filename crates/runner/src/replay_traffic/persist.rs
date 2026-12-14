//! Recording a replay: registration, the verdicts, and the two runs.
//!
//! The write set is deliberately narrow — `POST /v1/replays`, `POST /v1/scores`,
//! `POST /v1/benchmark-runs` — and **no event is ever written**. A candidate's answer lives only
//! on its score (`detail.candidate`), which carries no `event_id`: it is not traffic, and nothing
//! that counts, limits or pairs traffic can see it.

use anyhow::{Context, Result};
use serde_json::{json, Value};

use lighttrack_core::{ReplayArm, ReplayBlock, ScoreKind, REPLAY_KEY};

use super::candidate_arm::Generated;
use super::reading::ArmSummary;
use super::report::Built;
use super::score::{CaseScores, Scored, Source};
use super::select::Replayable;
use super::served_arm;
use crate::cli::Cli;
use crate::http::post;
use crate::util::now_ts;

/// What `POST /v1/replays` hands back: in `caller` mode to this runner, in `queue` mode to
/// whoever enqueued the job (and then to the worker, on the payload).
#[derive(Debug, Clone)]
pub(crate) struct Registered {
    pub(crate) replay_id: String,
    pub(crate) served_run_id: String,
    pub(crate) benchmark_id: String,
}

impl From<&lighttrack_core::ReplayRegistration> for Registered {
    fn from(r: &lighttrack_core::ReplayRegistration) -> Self {
        Registered {
            replay_id: r.replay_id.clone(),
            served_run_id: r.served_run_id.clone(),
            benchmark_id: r.benchmark_id.clone(),
        }
    }
}

/// Register the replay: find or create the project's replay benchmark for `name` and take the two
/// run ids. `mode` is stated so a server that grows a second mode cannot change what this means.
pub(crate) fn register(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    name: &str,
    candidate: &str,
    rubric_id: Option<&str>,
) -> Result<Registered> {
    let body = json!({
        "project_id": project, "name": name, "candidate": candidate,
        "rubric_id": rubric_id, "judge_model": cli.model, "mode": "caller",
    });
    let v = post(cli, http, "/v1/replays", &body).context("registering the replay")?;
    let field = |k: &str| -> Result<String> {
        v[k].as_str()
            .map(str::to_string)
            .with_context(|| format!("POST /v1/replays answered without `{k}`"))
    };
    Ok(Registered {
        replay_id: field("replay_id")?,
        served_run_id: field("served_run_id")?,
        benchmark_id: field("benchmark_id")?,
    })
}

/// Who and what the verdicts are recorded under. For an outcome-scored replay `scored_by` is the
/// policy version's labeler (`outcome:<name>@v<n>`) and the rubric is whichever one the policy
/// names, if any.
pub(crate) struct ScoreCtx<'a> {
    pub(crate) project: &'a str,
    pub(crate) rubric_label: &'a str,
    pub(crate) rubric_id: Option<&'a str>,
    pub(crate) scored_by: &'a str,
    pub(crate) store_answers: bool,
}

fn score_body(ctx: &ScoreCtx<'_>, s: &Scored, run_id: &str, case: u32) -> Value {
    json!({
        "project_id": ctx.project, "rubric": ctx.rubric_label, "rubric_id": ctx.rubric_id,
        "value": s.verdict.score, "max": 1.0, "pass": s.verdict.pass,
        "reasoning": s.reasoning, "detail": s.detail, "scored_by": ctx.scored_by,
        "cost_usd": s.cost_usd, "run_id": run_id, "case_index": case,
    })
}

/// Post the verdicts this replay produced. Returns how many could not be recorded.
///
/// A served verdict the judge gave *here* is a verdict on a real event, so it is recorded against
/// that event — the next replay of this traffic finds it and does not pay again. A reused one is
/// already there and is not written twice. A served verdict that came from an **outcome** is not
/// written at all: what someone did with an answer is ground truth, and it enters the ledger as a
/// label through the derive door, never as a score from a replay. A candidate verdict never names
/// an event.
pub(crate) fn post_scores(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    ctx: &ScoreCtx<'_>,
    reg: &Registered,
    sampled: &[Replayable],
    candidates: &[std::result::Result<Generated, String>],
    scores: &[CaseScores],
) -> u32 {
    let mut failed = 0;
    for (i, (ev, s)) in sampled.iter().zip(scores).enumerate() {
        let case = i as u32 + 1;
        let mut bodies = Vec::new();
        if let Some(served) = s.served.as_ref().filter(|x| x.source == Source::Judged) {
            let mut b = score_body(ctx, served, &reg.served_run_id, case);
            b["event_id"] = json!(ev.event_id);
            b["kind"] = json!(ScoreKind::Rubric.as_str());
            bodies.push(b);
        }
        if let Some(cand) = &s.candidate {
            let mut detail = cand.detail.clone();
            let text = candidates[i].as_ref().ok().map(|g| g.answer.as_str());
            crate::answers::attach(&mut detail, text, ctx.store_answers);
            let mut b = score_body(ctx, cand, &reg.replay_id, case);
            b["detail"] = json!(detail);
            b["kind"] = json!(ScoreKind::CompareCell.as_str());
            bodies.push(b);
        }
        for b in bodies {
            if let Err(e) = post(cli, http, "/v1/scores", &b) {
                eprintln!("  ! a verdict for case {case} was not recorded: {e:#}");
                failed += 1;
            }
        }
    }
    failed
}

fn cases(sampled: &[Replayable], scores: &[CaseScores], arm: ReplayArm) -> Vec<Value> {
    sampled
        .iter()
        .zip(scores)
        .enumerate()
        .filter_map(|(i, (ev, s))| {
            let x = match arm {
                ReplayArm::Served => s.served.as_ref(),
                ReplayArm::Candidate => s.candidate.as_ref(),
            }?;
            Some(json!({
                "case": i + 1, "score": x.verdict.score, "pass": x.verdict.pass,
                "source_event_id": ev.event_id, "verdict": x.source.as_str(),
            }))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn run_body(
    id: &str,
    benchmark_id: &str,
    started_at: &str,
    status: &str,
    summary: &ArmSummary,
    cost_usd: f64,
    target: &lighttrack_core::BenchTarget,
    cases: Vec<Value>,
    block: &ReplayBlock,
    judge_model: &str,
) -> Value {
    json!({
        "id": id, "benchmark_id": benchmark_id, "started_at": started_at,
        "finished_at": now_ts(), "n_cases": block.window.sampled,
        "mean_score": summary.mean, "pass_rate": summary.pass_rate, "cost_usd": cost_usd,
        "status": status,
        "report": {
            "mode": "replay", "target": target.display_label(),
            "target_kind": target.kind,
            // No judge scored an outcome-scored replay: naming one would claim a verdict it
            // never gave.
            "judge_model": block.judge.as_ref().map(|_| judge_model),
            "rubric_id": block.judge.as_ref().map(|j| j.rubric_id.clone()),
            "scored_by": block.scored_by, "policy": block.policy,
            "cases": cases, REPLAY_KEY: block,
        },
    })
}

/// Record the two arms. The served arm goes first and is `completed` — it is the reference, not a
/// thing under test — so the benchmark's newest verdict is always the candidate's.
#[allow(clippy::too_many_arguments)]
pub(crate) fn post_runs(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    reg: &Registered,
    built: &Built,
    candidate_target: &lighttrack_core::BenchTarget,
    sampled: &[Replayable],
    candidates: &[std::result::Result<Generated, String>],
    scores: &[CaseScores],
    started_at: &str,
) -> Result<()> {
    let spent = |arm: fn(&CaseScores) -> Option<&Scored>| -> f64 {
        scores
            .iter()
            .filter_map(arm)
            .filter_map(|s| s.cost_usd)
            .sum()
    };
    let served_block = built.block.for_arm(ReplayArm::Served, &reg.replay_id);
    let served = run_body(
        &reg.served_run_id,
        &reg.benchmark_id,
        started_at,
        "completed",
        &built.served,
        spent(|c| c.served.as_ref()),
        &served_arm::target(),
        cases(sampled, scores, ReplayArm::Served),
        &served_block,
        &cli.model,
    );
    post(cli, http, "/v1/benchmark-runs", &served).context("recording the served arm")?;
    let mut candidate = run_body(
        &reg.replay_id,
        &reg.benchmark_id,
        started_at,
        &built.block.status,
        &built.candidate,
        built.block.candidate.cost_usd + spent(|c| c.candidate.as_ref()),
        candidate_target,
        cases(sampled, scores, ReplayArm::Candidate),
        &built.block,
        &cli.model,
    );
    // Only the candidate arm generated anything, so only it has a latency or a token count.
    let answered: Vec<&Generated> = candidates.iter().filter_map(|c| c.as_ref().ok()).collect();
    let mut latencies: Vec<u64> = answered.iter().filter_map(|g| g.latency_ms).collect();
    let (p50, p95) = crate::util::percentiles(&mut latencies);
    candidate["p50_latency_ms"] = json!(p50);
    candidate["p95_latency_ms"] = json!(p95);
    candidate["total_tokens"] = json!(answered.iter().map(|g| g.tokens).sum::<u64>());
    post(cli, http, "/v1/benchmark-runs", &candidate).context("recording the candidate arm")?;
    Ok(())
}
