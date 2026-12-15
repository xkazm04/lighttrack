//! The served arm: what production already answered.
//!
//! Nothing is generated here. The answers are the outputs stored on the sampled events, and the
//! verdicts on them are taken from the store where this judge already gave one under this rubric
//! — a replay of yesterday's traffic should not pay to re-judge what online scoring judged
//! yesterday.

use std::collections::{BTreeMap, HashMap};

use lighttrack_core::{ArmVerdict, BenchTarget, Score, TargetKind};

use super::select::Replayable;
use crate::cli::Cli;
use crate::dataset_import::enc;
use crate::http::get;

/// Generation calls the served arm makes. A constant, and the point of the arm: the report's
/// `served.calls` is this, so a reader can tell "read back" from "regenerated" at a glance.
pub(crate) const GENERATION_CALLS: u32 = 0;

/// The newest verdicts read when looking for ones to reuse. Beyond it an older verdict is simply
/// not found and the event is judged again — a cost, never a wrong answer.
const STORED_VERDICT_PAGE: usize = 1000;

/// The served arm as a run report names it: a target that generates nothing.
pub(crate) fn target() -> BenchTarget {
    BenchTarget {
        provider: "served".into(),
        model: "recorded".into(),
        system_prompt: None,
        label: Some("served".into()),
        prompt_ref: None,
        effort: None,
        kind: TargetKind::Served,
        limits: None,
        schema: None,
        tools: None,
    }
}

/// `provider/model` → how many sampled events it served.
pub(crate) fn targets(sampled: &[Replayable]) -> BTreeMap<String, u32> {
    let mut out = BTreeMap::new();
    for ev in sampled {
        *out.entry(ev.served_target.clone()).or_default() += 1;
    }
    out
}

/// A verdict already in the store for a served event.
#[derive(Debug, Clone)]
pub(crate) struct StoredVerdict {
    pub(crate) verdict: ArmVerdict,
    pub(crate) score_id: String,
}

/// Verdicts this judge already gave the sampled events under this rubric, by event id; the newest
/// wins. `judge_names` is every spelling of the judge a stored `scored_by` may carry. Best-effort:
/// a failed read reuses nothing.
pub(crate) fn stored_verdicts(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    rubric_id: &str,
    judge_names: &[String],
    sampled: &[Replayable],
) -> HashMap<String, StoredVerdict> {
    let path = format!(
        "/v1/scores?project={}&rubric_id={}&limit={STORED_VERDICT_PAGE}",
        enc(project),
        enc(rubric_id)
    );
    let scores: Vec<Score> = match get(cli, http, &path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("  note: could not read stored verdicts to reuse ({e:#}); judging afresh");
            return HashMap::new();
        }
    };
    index(scores, judge_names, sampled)
}

fn index(
    mut scores: Vec<Score>,
    judge_names: &[String],
    sampled: &[Replayable],
) -> HashMap<String, StoredVerdict> {
    scores.sort_by_key(|s| s.created_at);
    let mut out = HashMap::new();
    for s in scores {
        let Some(event_id) = s.event_id.clone() else {
            continue;
        };
        // A verdict with no pass/fail of its own cannot stand in for one: the transition is a
        // statement about pass/fail, and inventing a threshold here would be a second rubric.
        let (Some(pass), true) = (s.pass, s.max > 0.0) else {
            continue;
        };
        if !judge_names.contains(&s.scored_by) || !sampled.iter().any(|e| e.event_id == event_id) {
            continue;
        }
        out.insert(
            event_id,
            StoredVerdict {
                verdict: ArmVerdict {
                    score: s.value / s.max,
                    pass,
                },
                score_id: s.id,
            },
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::time::Timestamp;
    use serde_json::json;

    fn ev(id: &str, target: &str) -> Replayable {
        Replayable {
            event_id: id.into(),
            trace_id: None,
            ts: Timestamp::now(),
            system: None,
            user: "q".into(),
            served_output: "a".into(),
            served_target: target.into(),
            scrubbed: false,
        }
    }

    fn score(
        id: &str,
        event: Option<&str>,
        by: &str,
        value: f64,
        pass: Option<bool>,
        day: u32,
    ) -> Score {
        serde_json::from_value(json!({
            "id": id, "project_id": "p", "event_id": event, "rubric": "r", "rubric_id": "rub",
            "kind": "rubric", "value": value, "max": 1.0, "pass": pass, "scored_by": by,
            "created_at": Timestamp::with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap(),
        }))
        .expect("score")
    }

    #[test]
    fn the_served_arm_is_a_target_that_generates_nothing() {
        let t = target();
        assert_eq!(t.kind, TargetKind::Served);
        assert_eq!(t.http_url(), None);
        assert_eq!(
            serde_json::to_value(&t.kind).unwrap(),
            json!({ "type": "served" })
        );
        assert_eq!(GENERATION_CALLS, 0);
        let counted = targets(&[ev("a", "x/1"), ev("b", "x/1"), ev("c", "y/2")]);
        assert_eq!(counted["x/1"], 2);
        assert_eq!(counted["y/2"], 1);
    }

    /// Only this judge's verdicts on sampled events are reused, and the newest of them.
    #[test]
    fn stored_verdicts_are_reused_only_from_the_same_judge_on_sampled_events() {
        let sampled = [ev("e1", "x/1"), ev("e2", "x/1"), ev("e3", "x/1")];
        let names = vec!["openai/judge-x".to_string(), "judge-x".to_string()];
        let found = index(
            vec![
                score("new", Some("e1"), "judge-x", 0.2, Some(false), 9),
                score("old", Some("e1"), "openai/judge-x", 1.0, Some(true), 3),
                score("other-judge", Some("e2"), "claude/opus", 1.0, Some(true), 5),
                score("no-pass", Some("e3"), "judge-x", 1.0, None, 5),
                score("not-sampled", Some("e9"), "judge-x", 1.0, Some(true), 5),
                score("no-event", None, "judge-x", 1.0, Some(true), 5),
            ],
            &names,
            &sampled,
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found["e1"].score_id, "new");
        assert!(!found["e1"].verdict.pass);
        assert!((found["e1"].verdict.score - 0.2).abs() < 1e-12);
    }
}
