//! The two doors into `score-traces`: its command line, and the `score_traces` job payload.

use anyhow::{anyhow, Result};
use clap::{Args, ValueEnum};
use lighttrack_core::{
    check_screening, JobKind, ScoreTracesPayload, TraceEvidence, DEFAULT_RANDOM_SHARE,
};
use lighttrack_engine::EngineConfig;
use serde_json::{json, Map, Value};

use super::Params;
use crate::cli::Cli;
use crate::cycle::CycleStats;
use crate::enqueue;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum EvidenceArg {
    /// The root span's input and output.
    Root,
    /// Every step, oldest first, each message once, shortened when long.
    Trace,
}

#[derive(Debug, Args)]
pub(crate) struct ScoreTracesArgs {
    #[arg(long)]
    project: String,
    /// Freeform judge criteria (use this OR --rubric-id).
    #[arg(long)]
    rubric: Option<String>,
    /// Structured rubric id to fetch from the API and judge per-dimension (use this OR --rubric).
    #[arg(long)]
    rubric_id: Option<String>,
    /// Sample rate: judge ~1 of every N settled traces, chosen by a stable hash of the trace id
    /// (order-independent, so the same ~1/N subset is picked each cycle). 1 = every trace.
    #[arg(long, default_value_t = 1)]
    sample_every: usize,
    /// Always judge error traces, regardless of the sample rate.
    #[arg(long)]
    errors_always: bool,
    /// A trace counts as "completed" once its newest event is older than this many seconds — the
    /// settle window (traces carry no explicit completion marker).
    #[arg(long, default_value_t = 120)]
    settle_secs: i64,
    /// Max settled traces to consider per cycle (walked newest-first via keyset pages).
    #[arg(long, default_value_t = 100)]
    limit: usize,
    /// Judge spec `[provider/]model` override for this run (else the global --model).
    #[arg(long)]
    judge: Option<String>,
    /// Run continuously, scoring newly-settled traces every N seconds. 0 = one-shot.
    #[arg(long, default_value_t = 0)]
    interval: u64,
    /// Run a single cycle and exit (for an external scheduler). Overrides --interval.
    #[arg(long)]
    once: bool,
    /// Enqueue this work as a job and let a worker run it, instead of running it here.
    ///
    /// The same cycle either way — the queue adds a lease, a heartbeat, cancellation, retry
    /// accounting and a record that it ran. Recurrence belongs in a stored schedule
    /// (`POST /v1/projects/:id/schedules`); this is the one-shot equivalent.
    #[arg(long)]
    via_queue: bool,
    /// What the judge reads of each trace. `trace` needs an API with /v1/trace-screens.
    #[arg(long, value_enum, default_value_t = EvidenceArg::Root)]
    evidence: EvidenceArg,
    /// Look at every settled trace first and judge only the ones worth it: `model:<judge spec>`, one
    /// small call per trace, never repeated over the same evidence.
    /// See docs/TRACE_JUDGING.md.
    #[arg(long)]
    screen: Option<String>,
    /// Most traces the judge may read per cycle. Needs --screen.
    #[arg(long)]
    budget: Option<usize>,
    /// Share of the budget spent on a random slice, the only part a failure rate can be estimated
    /// from. Needs --screen. Default 0.2.
    #[arg(long)]
    random_share: Option<f64>,
    /// Print what one cycle would call and about what it would cost, then exit. Calls no model and
    /// stores nothing.
    #[arg(long, conflicts_with_all = ["interval", "via_queue"])]
    plan: bool,
}

pub(crate) fn command(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    a: &ScoreTracesArgs,
) -> Result<()> {
    let screen = check_screening(a.screen.as_deref(), a.budget, a.random_share)
        .map_err(|e| anyhow!("{e}"))?;
    if a.via_queue {
        return enqueue::run_via_queue(cli, http, engine, JobKind::ScoreTraces, payload(a)?);
    }
    let params = Params {
        project: &a.project,
        rubric_text: a.rubric.as_deref(),
        rubric_id: a.rubric_id.as_deref(),
        sample_every: a.sample_every,
        errors_always: a.errors_always,
        settle_secs: a.settle_secs,
        limit: a.limit,
        interval: a.interval,
        once: a.once,
        jobs: cli.jobs,
        evidence: a.evidence(),
        screen,
        budget: a.budget,
        random_share: a.random_share.unwrap_or(DEFAULT_RANDOM_SHARE),
        plan: a.plan,
    };
    super::run(cli, http, &judged_by(engine, a.judge.as_deref()), &params)
}

/// One cycle for a claimed job.
pub(crate) fn job(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: &ScoreTracesPayload,
) -> Result<CycleStats> {
    // Checked at the enqueue door too; a row written by an older API was not.
    let screen = check_screening(p.screen.as_deref(), p.budget, p.random_share)
        .map_err(|e| anyhow!("bad job payload: {e}"))?;
    let params = Params {
        project: &p.project,
        rubric_text: p.judge.rubric.as_deref(),
        rubric_id: p.judge.rubric_id.as_deref(),
        sample_every: p.sample_every,
        errors_always: p.errors_always,
        settle_secs: p.settle_secs,
        limit: p.limit,
        interval: 0,
        once: true,
        jobs: cli.jobs,
        evidence: p.evidence,
        screen,
        budget: p.budget,
        random_share: p.random_share.unwrap_or(DEFAULT_RANDOM_SHARE),
        plan: false,
    };
    let engine = judged_by(engine, p.judge_model.as_deref());
    super::run_stats(cli, http, &engine, &params)
}

/// The run's engine with this command's judge, when it names one. The sandbox is the run's.
fn judged_by(engine: &EngineConfig, judge: Option<&str>) -> EngineConfig {
    let mut e = engine.clone();
    if let Some(j) = judge {
        e.model = j.to_string();
    }
    e
}

impl ScoreTracesArgs {
    fn evidence(&self) -> TraceEvidence {
        match self.evidence {
            EvidenceArg::Root => TraceEvidence::Root,
            EvidenceArg::Trace => TraceEvidence::Trace,
        }
    }
}

/// The job payload for `--via-queue`. The screening options are written only when given, so a
/// plain command queues what it always did.
fn payload(a: &ScoreTracesArgs) -> Result<Value> {
    let mut p = Map::new();
    enqueue::judge_fields(&mut p, a.rubric.as_deref(), a.rubric_id.as_deref())?;
    p.insert("project".into(), json!(a.project));
    p.insert("sample_every".into(), json!(a.sample_every));
    p.insert("errors_always".into(), json!(a.errors_always));
    p.insert("settle_secs".into(), json!(a.settle_secs));
    p.insert("limit".into(), json!(a.limit));
    if let Some(j) = &a.judge {
        p.insert("judge_model".into(), json!(j));
    }
    if !a.evidence().is_root() {
        p.insert("evidence".into(), json!(a.evidence()));
    }
    if let Some(s) = &a.screen {
        p.insert("screen".into(), json!(s));
    }
    if let Some(b) = a.budget {
        p.insert("budget".into(), json!(b));
    }
    if let Some(r) = a.random_share {
        p.insert("random_share".into(), json!(r));
    }
    Ok(Value::Object(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::stub::serve_with;
    use clap::Parser;
    use std::sync::Arc;

    fn run(payload: Value) -> Result<Value> {
        let base = serve_with(Arc::new(|_, path, _| {
            match path.split('?').next().unwrap_or("") {
                "/v1/trace-screens" => (200, json!({ "screens": [] })),
                _ => (200, json!([])),
            }
        }));
        let cli = Cli::parse_from(["lt-runner", "--base", &base, "serve"]);
        let http = reqwest::blocking::Client::new();
        let payload = serde_json::from_value(payload)?;
        Ok(job(&cli, &http, &EngineConfig::default(), &payload)?.to_json())
    }

    #[test]
    fn a_job_takes_the_same_options_and_reports_its_stages() {
        let plain = json!({ "project": "p", "rubric": "be right" });
        let mut staged = plain.clone();
        staged["evidence"] = json!("trace");
        staged["screen"] = json!("model:openai/screen-x");
        staged["budget"] = json!(3);
        assert!(run(plain.clone()).unwrap().get("stages").is_none());
        let out = run(staged).unwrap();
        assert_eq!(out["stages"]["screen"]["budget"], 3);
        assert_eq!(
            out["stages"]["screen"]["screener"],
            "model:openai/screen-x/1"
        );
        // Rows written before the enqueue door knew the rule, and before `rules` was removed.
        let mut old = plain.clone();
        old["screen"] = json!("rules");
        assert!(run(old).unwrap_err().to_string().contains("was removed"));
        let mut bad = plain;
        bad["budget"] = json!(3);
        assert!(run(bad).unwrap_err().to_string().contains("screen"));
    }
}
