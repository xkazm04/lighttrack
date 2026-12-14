//! The `replay_run` job payload (track residue, M32): a traffic replay handed to `lt-runner serve`.
//!
//! It is `lt-runner replay`'s flags as data, plus the registration `POST /v1/replays` made when it
//! enqueued the job — so the id the caller was given is the id the worker records under. A payload
//! without a registration (a schedule, a bare `POST /v1/jobs`) is still runnable: the worker
//! registers the replay itself, exactly as the command line does.

use serde::{Deserialize, Serialize};

/// Hard ceiling on `n` in a queued replay. Not a default: the bound that holds when the candidate
/// has no price to budget against (an `http` target, an unpriced model).
pub const MAX_REPLAY_N: u32 = 1000;

/// The registration `POST /v1/replays` made for a queued replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayRegistration {
    pub replay_id: String,
    pub served_run_id: String,
    pub benchmark_id: String,
}

/// Replay recorded traffic against a candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayRunPayload {
    /// The project whose traffic is replayed.
    pub project: String,
    /// Start of the window: `7d`, `36h`, `90m` back from when the worker runs it, or RFC3339.
    pub since: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// Only events with this name; also the replay's name. Absent ⇒ all traffic, filed as `all`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Only events served by this `provider/model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub served: Option<String>,
    /// `provider/model[@effort]` or an http(s) target URL. Required unless `aa`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<String>,
    /// Text that replaces every request's own system prompt. Text, not a path: the worker's
    /// filesystem is not the enqueuer's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(default = "hundred")]
    pub n: u32,
    #[serde(default = "recent")]
    pub strategy: String,
    #[serde(default = "auto")]
    pub score_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rubric_id: Option<String>,
    /// Replay the served configuration against itself and record the disagreement floor.
    #[serde(default)]
    pub aa: bool,
    #[serde(default = "yes")]
    pub store_answers: bool,
    /// Ceiling on what the candidate arm may spend generating, in US dollars. Like a benchmark
    /// run's, it only ever lowers the worker's own `--max-cost`. Required of a project key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_usd: Option<f64>,
    #[serde(flatten, default, skip_serializing_if = "Option::is_none")]
    pub registration: Option<ReplayRegistration>,
}

impl ReplayRunPayload {
    /// Everything that can be refused without reading a single event.
    pub fn validate(&self) -> Result<(), String> {
        if self.project.trim().is_empty() {
            return Err("'project' is required: the project whose traffic is replayed".into());
        }
        if self.since.trim().is_empty() {
            return Err("'since' is required: the start of the window (`7d`, or RFC3339)".into());
        }
        if self.n == 0 || self.n > MAX_REPLAY_N {
            return Err(format!("'n' must be between 1 and {MAX_REPLAY_N}"));
        }
        if !matches!(self.strategy.as_str(), "recent" | "random" | "stratified") {
            return Err(format!(
                "'strategy' {:?} is not one of recent | random | stratified",
                self.strategy
            ));
        }
        if !matches!(self.score_by.as_str(), "auto" | "outcome" | "judge") {
            return Err(format!(
                "'score_by' {:?} is not one of auto | outcome | judge",
                self.score_by
            ));
        }
        let candidate = self.candidate.as_deref().map(str::trim).unwrap_or("");
        if candidate.is_empty() && !self.aa {
            return Err("'candidate' is required unless 'aa' is true".into());
        }
        if self.score_by == "judge" && self.rubric_id.is_none() {
            return Err("a judge-scored replay needs 'rubric_id'".into());
        }
        if self
            .max_cost_usd
            .is_some_and(|c| !c.is_finite() || c <= 0.0)
        {
            return Err("'max_cost_usd' must be a positive number".into());
        }
        Ok(())
    }

    /// The ceiling the candidate arm generates under, given the worker's own — the same rule a
    /// benchmark run follows: a job may lower the operator's ceiling and never raise it.
    pub fn effective_max_cost(&self, worker_max_cost: f64) -> f64 {
        match self.max_cost_usd {
            Some(c) if c > 0.0 && (worker_max_cost <= 0.0 || c < worker_max_cost) => c,
            _ => worker_max_cost,
        }
    }
}

fn hundred() -> u32 {
    100
}
fn recent() -> String {
    "recent".to_string()
}
fn auto() -> String {
    "auto".to_string()
}
fn yes() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{validate_payload, JobKind};
    use serde_json::json;

    #[test]
    fn a_minimal_payload_takes_the_command_lines_defaults() {
        let p: ReplayRunPayload = serde_json::from_value(json!({
            "project": "p1", "since": "7d", "candidate": "claude/sonnet@low",
        }))
        .expect("parses");
        assert_eq!(
            (p.n, p.strategy.as_str(), p.score_by.as_str()),
            (100, "recent", "auto")
        );
        assert!(p.store_answers && !p.aa && p.registration.is_none());
        assert!(p.validate().is_ok());
        // The registration rides flat, beside the flags.
        let q: ReplayRunPayload = serde_json::from_value(json!({
            "project": "p1", "since": "7d", "candidate": "c", "replay_id": "r",
            "served_run_id": "s", "benchmark_id": "b",
        }))
        .expect("parses");
        assert_eq!(q.registration.expect("registered").replay_id, "r");
    }

    #[test]
    fn the_door_refuses_what_could_only_fail_later() {
        let refused = |v: serde_json::Value| {
            validate_payload(JobKind::ReplayRun, &v).expect_err("must be refused")
        };
        let base = json!({ "project": "p1", "since": "7d", "candidate": "c" });
        assert!(validate_payload(JobKind::ReplayRun, &base).is_ok());
        let with = |k: &str, v: serde_json::Value| {
            let mut b = base.clone();
            b[k] = v;
            b
        };
        assert!(refused(with("n", json!(0))).contains("'n' must be between"));
        assert!(refused(with("n", json!(MAX_REPLAY_N + 1))).contains("'n' must be between"));
        assert!(refused(with("strategy", json!("newest"))).contains("'strategy'"));
        assert!(refused(with("score_by", json!("vibes"))).contains("'score_by'"));
        assert!(refused(with("score_by", json!("judge"))).contains("'rubric_id'"));
        assert!(refused(with("max_cost_usd", json!(0.0))).contains("'max_cost_usd'"));
        assert!(refused(with("candidate", json!("  "))).contains("'candidate' is required"));
        assert!(refused(json!({ "since": "7d", "candidate": "c" })).contains("project"));
        // An A/A replay names no candidate: it is the served configuration.
        let aa = json!({ "project": "p1", "since": "7d", "aa": true });
        assert!(validate_payload(JobKind::ReplayRun, &aa).is_ok());
    }

    #[test]
    fn a_jobs_ceiling_only_lowers_the_workers() {
        let p = |c: Option<f64>| ReplayRunPayload {
            max_cost_usd: c,
            ..serde_json::from_value(json!({ "project": "p", "since": "1d", "candidate": "c" }))
                .expect("parses")
        };
        assert_eq!(p(Some(2.0)).effective_max_cost(25.0), 2.0);
        assert_eq!(p(Some(50.0)).effective_max_cost(25.0), 25.0);
        assert_eq!(p(None).effective_max_cost(25.0), 25.0);
        // `0` on the worker is "no ceiling": the job's own then stands alone.
        assert_eq!(p(Some(2.0)).effective_max_cost(0.0), 2.0);
    }
}
