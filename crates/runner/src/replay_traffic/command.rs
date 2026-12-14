//! The two front doors of a replay: the command line and the job queue.
//!
//! Both end in [`super::run`] with the same arguments; what differs is where the arguments come
//! from and where the verdict goes — a process exit code under `--gate`, or a job result an
//! operator (or an agent) reads back.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use lighttrack_core::ReplayRunPayload;
use lighttrack_engine::EngineConfig;

use super::{run, Finished, ReplayArgs};
use crate::cli::Cli;
use crate::gate::{decide, GateDecision};
use crate::runctl::RunControl;

/// The gate's reading of a finished replay, by the contract `lt-runner bench --gate` exits on:
/// `passed` → 0, `regressed` → 3, anything else → 4, and a `regressed` from a judge that is not
/// trusted is unverified (4), not a failed build. An outcome-scored replay has no judge, so its
/// verdict stands as stated.
pub(crate) fn gate_decision(done: &Finished) -> GateDecision {
    decide(&done.status, done.trust.as_deref())
}

/// `lt-runner replay`. Returns the process exit code: `0` without `--gate`, whatever the verdict.
pub(crate) fn command(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    args: &ReplayArgs<'_>,
    gate: bool,
) -> Result<i32> {
    let done = run(cli, http, engine, args)?;
    println!(
        "replay {} recorded: {} (scored by {})",
        done.replay_id, done.status, done.scored_by
    );
    if !gate {
        return Ok(0);
    }
    let decision = gate_decision(&done);
    if let Some(r) = &decision.reason {
        eprintln!("gate: {r}");
    }
    if decision.code != 0 {
        eprintln!(
            "gate: replay verdict '{}' — failing build (exit {})",
            done.status, decision.code
        );
    }
    Ok(decision.code)
}

/// One `replay_run` job: the payload is the command line as data. The job's result carries what
/// `--gate` would have exited with, so a queued replay can be gated on by whoever reads it.
pub(crate) fn job(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: ReplayRunPayload,
    ctl: &RunControl,
) -> Result<Value> {
    p.validate()
        .map_err(|e| anyhow!("bad replay_run payload: {e}"))?;
    let name = p.name.as_deref().unwrap_or(super::ALL_TRAFFIC);
    ctl.note(&format!("replaying '{name}' traffic of {}", p.project));
    let max_cost = p.effective_max_cost(cli.max_cost);
    let done = run(
        cli,
        http,
        engine,
        &ReplayArgs {
            project: &p.project,
            since: &p.since,
            until: p.until.as_deref(),
            name: p.name.as_deref(),
            served: p.served.as_deref(),
            candidate: p.candidate.as_deref().filter(|c| !c.trim().is_empty()),
            system_prompt_file: None,
            system_prompt: p.system_prompt.as_deref(),
            n: p.n as usize,
            strategy: &p.strategy,
            score_by: &p.score_by,
            policy: p.policy.as_deref(),
            rubric: p.rubric_id.as_deref(),
            aa: p.aa,
            max_cost,
            registered: p.registration.as_ref(),
            report: None,
            report_md: None,
            store_answers: p.store_answers,
        },
    )?;
    let decision = gate_decision(&done);
    Ok(json!({
        "kind": "replay_run",
        "replay_id": done.replay_id,
        "replay_path": format!("/v1/replays/{}?project={}", done.replay_id, p.project),
        "status": done.status,
        "scored_by": done.scored_by,
        "partial": done.status == super::report::STATUS_PARTIAL,
        "gate_exit_code": decision.code,
        "gate_reason": decision.reason,
        "max_cost_usd": max_cost,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(status: &str, trust: Option<&str>) -> Finished {
        Finished {
            replay_id: "r".into(),
            status: status.into(),
            scored_by: "outcome_reference",
            trust: trust.map(str::to_string),
        }
    }

    /// The exit codes are the benchmark gate's, unchanged: 0 / 3 / 4.
    #[test]
    fn an_outcome_scored_verdict_gates_as_stated() {
        let na = Some(crate::gate::TRUST_NOT_APPLICABLE);
        assert_eq!(gate_decision(&done("passed", na)).code, 0);
        let regressed = gate_decision(&done("regressed", na));
        assert_eq!((regressed.code, regressed.reason), (3, None));
        for unverified in ["no_baseline", "partial"] {
            assert_eq!(gate_decision(&done(unverified, na)).code, 4, "{unverified}");
        }
    }

    /// A judge-scored regression is only as believable as its judge.
    #[test]
    fn a_judge_scored_regression_needs_a_trusted_judge_to_fail_the_build() {
        assert_eq!(gate_decision(&done("regressed", Some("trusted"))).code, 3);
        for trust in [Some("unknown"), Some("untrusted"), None] {
            let d = gate_decision(&done("regressed", trust));
            assert_eq!(d.code, 4, "{trust:?}");
            assert!(d.reason.is_some_and(|r| r.contains("not trusted")));
        }
    }
}
