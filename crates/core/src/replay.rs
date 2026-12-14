//! The `replay` report block (track residue, M32): recorded traffic re-answered by a candidate.
//!
//! A traffic replay takes the answers production already served, asks a candidate configuration
//! the same questions, and scores both arms the same way. It is stored as two [`BenchmarkRun`]
//! rows — a served arm and a candidate arm — under a benchmark whose `target` carries the reserved
//! [`REPLAY_KEY`], and each run's report carries this block. No table of its own: a replay is a
//! benchmark run, so the runs and diff pages already show it.
//!
//! Three fields belong to the outcome-scored milestone and are `None` until it lands:
//! [`ReplayBlock::policy`], [`ReplayPaired::mcnemar_p`] and [`ReplayBlock::aa_floor`]. They
//! serialize as `null`, never as an absent key and never as `0` — a self-disagreement floor nobody
//! measured is "not measured", and a zero would read as "this configuration never disagrees with
//! itself".
//!
//! [`BenchmarkRun`]: crate::BenchmarkRun

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The reserved `Benchmark.target` key marking a replay benchmark, and the report key carrying the
/// block. `POST /v1/replays` is the only writer of the former.
pub const REPLAY_KEY: &str = "replay";

/// What a replay's verdict rests on when a judge scored it.
pub const SCORED_BY_JUDGE: &str = "judge";

/// The sentence every replay report carries, so the delta is never read as more than it is.
pub const REPLAY_CLAIM: &str = "fixed-set difference over the pinned cohort of recorded requests \
     (see manifest_sha256): how these answers would have changed, not a claim about future traffic";

/// What happened to one recorded request between the served answer and the candidate's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    /// Passed served, passes with the candidate.
    StablePass,
    /// Failed served, fails with the candidate.
    StableFail,
    /// Passed served, fails with the candidate — the regression a mean can hide.
    Lost,
    /// Failed served, passes with the candidate.
    Gained,
    /// At least one arm has no verdict (the candidate errored, or the judge returned none), so
    /// nothing can be said about this request. Counted, never folded into either side.
    Void,
}

impl Transition {
    /// Classify from each arm's pass/fail; `None` is "no verdict for this arm".
    pub fn of(served: Option<bool>, candidate: Option<bool>) -> Transition {
        match (served, candidate) {
            (Some(true), Some(true)) => Transition::StablePass,
            (Some(false), Some(false)) => Transition::StableFail,
            (Some(true), Some(false)) => Transition::Lost,
            (Some(false), Some(true)) => Transition::Gained,
            _ => Transition::Void,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Transition::StablePass => "stable_pass",
            Transition::StableFail => "stable_fail",
            Transition::Lost => "lost",
            Transition::Gained => "gained",
            Transition::Void => "void",
        }
    }
}

/// Gross transition counts over the pinned cohort — one per sampled event, so they sum to
/// `window.sampled`. Gross rather than net: 5 lost and 5 gained is not "no change".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transitions {
    pub stable_pass: u32,
    pub stable_fail: u32,
    pub lost: u32,
    pub gained: u32,
    pub void: u32,
}

impl Transitions {
    pub fn count(&mut self, t: Transition) {
        match t {
            Transition::StablePass => self.stable_pass += 1,
            Transition::StableFail => self.stable_fail += 1,
            Transition::Lost => self.lost += 1,
            Transition::Gained => self.gained += 1,
            Transition::Void => self.void += 1,
        }
    }

    pub fn total(&self) -> u32 {
        self.stable_pass + self.stable_fail + self.lost + self.gained + self.void
    }
}

/// Which of a replay's two runs a report belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayArm {
    Served,
    Candidate,
}

/// The slice of traffic a replay drew from, and what it could and could not use.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReplayWindow {
    pub since: String,
    pub until: Option<String>,
    /// The use-case or gateway route the window was narrowed to.
    pub name: Option<String>,
    /// Events in the cohort — the length of the manifest.
    pub sampled: u32,
    /// Events that could be replayed.
    pub eligible: u32,
    /// Events the window held.
    pub of: u32,
    /// Why the rest could not be replayed, counted per reason. Each event is counted once, under
    /// the first reason that refused it.
    pub ineligible: BTreeMap<String, u32>,
    /// Sampled events whose stored text the ingest scrub rewrote: the candidate saw the scrubbed
    /// input, not the one production saw. Counted; it cannot be undone.
    #[serde(default)]
    pub scrubbed: u32,
    #[serde(default)]
    pub strategy: String,
}

/// The served arm: what production answered with. `calls` is generation calls made by the replay,
/// which is zero by construction — the answers are read back, not regenerated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayServed {
    /// `provider/model` → sampled events it served.
    pub targets: BTreeMap<String, u32>,
    pub calls: u32,
}

/// The candidate arm: the configuration under test.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReplayCandidate {
    pub target: String,
    /// Generation calls actually made (one per sampled input that reached the engine).
    pub calls: u32,
    /// sha256 of the overriding system prompt; `null` when each request kept its own.
    pub system_prompt_sha256: Option<String>,
    pub cost_usd: f64,
}

/// The judge behind a judge-scored replay, and how much of its work was reuse.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReplayJudge {
    pub model: String,
    pub rubric_id: String,
    /// `trusted` | `untrusted` | `unknown` | `not_applicable`, verbatim from the trust endpoint;
    /// `null` when it could not be read.
    pub trust: Option<String>,
    /// Which labels that trust was measured against. Printed, never decided on.
    pub label_source: Option<String>,
    /// Verdicts this replay scored itself, both arms: a judge call each when the rubric has a
    /// model-judged dimension, a local check when it is all deterministic.
    pub calls: u32,
    /// Served-arm verdicts already stored by this judge under this rubric and taken as they were.
    pub reused: u32,
    /// Candidate answers byte-identical to the served one, which took the served verdict.
    pub identical: u32,
}

/// The paired test over the events both arms have a verdict for. `delta` is candidate − served.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ReplayPaired {
    pub n: u32,
    pub delta: f64,
    /// `null` when the statistic is not finite: every pair moved by the same non-zero amount, so
    /// there is no spread to divide by and `p` is 0.
    pub z: Option<f64>,
    pub p: f64,
    /// Exact McNemar p on the pass/fail flips. `null` until outcome-scored replay computes it.
    pub mcnemar_p: Option<f64>,
}

/// One request whose verdict changed. Listed once per distinct input: when production served the
/// same input more than once and each copy flipped the same way, the copies are in `also`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReplayFlip {
    pub event_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    pub input_sha256: String,
    pub served_score: f64,
    pub candidate_score: f64,
    /// Both answers, capped; absent when the run was told not to store answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub served_answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_answer: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReplayFlips {
    pub lost: Vec<ReplayFlip>,
    pub gained: Vec<ReplayFlip>,
}

/// How often the served configuration disagrees with itself on this traffic, from an A/A replay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AaFloor {
    pub run_id: String,
    pub disagreement: f64,
    pub n: u32,
}

/// The `replay` block of a run report. The same block rides on both arms' runs; `arm` says which
/// this one is and `pair_run` names the other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayBlock {
    pub arm: ReplayArm,
    pub pair_run: String,
    pub window: ReplayWindow,
    /// sha256 over the sorted sampled event ids: the cohort's identity. Case `k` of either run is
    /// the `k`-th id of `manifest`.
    pub manifest_sha256: String,
    #[serde(default)]
    pub manifest: Vec<String>,
    pub served: ReplayServed,
    pub candidate: ReplayCandidate,
    pub scored_by: String,
    pub policy: Option<String>,
    pub judge: Option<ReplayJudge>,
    /// `null` when fewer than two events have a verdict on both arms — no spread, no test.
    pub paired: Option<ReplayPaired>,
    pub transitions: Transitions,
    pub flips: ReplayFlips,
    pub aa_floor: Option<AaFloor>,
    /// `passed` | `regressed` | `no_baseline` — the run-status vocabulary, unchanged.
    pub status: String,
    pub claim: String,
}

impl ReplayBlock {
    /// The same block as the other arm's run carries it.
    pub fn for_arm(&self, arm: ReplayArm, pair_run: &str) -> ReplayBlock {
        ReplayBlock {
            arm,
            pair_run: pair_run.to_string(),
            ..self.clone()
        }
    }

    /// Read the block off a run report; `None` when the run is not a replay arm.
    pub fn from_report(report: &serde_json::Value) -> Option<ReplayBlock> {
        serde_json::from_value(report.get(REPLAY_KEY)?.clone()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transitions_classify_every_pair_of_verdicts() {
        assert_eq!(
            Transition::of(Some(true), Some(true)),
            Transition::StablePass
        );
        assert_eq!(
            Transition::of(Some(false), Some(false)),
            Transition::StableFail
        );
        assert_eq!(Transition::of(Some(true), Some(false)), Transition::Lost);
        assert_eq!(Transition::of(Some(false), Some(true)), Transition::Gained);
        assert_eq!(Transition::of(None, Some(true)), Transition::Void);
        assert_eq!(Transition::of(Some(true), None), Transition::Void);
        assert_eq!(
            serde_json::to_value(Transition::StablePass).unwrap(),
            serde_json::json!("stable_pass")
        );
    }

    /// The three fields the outcome-scored milestone owns are `null` on the wire — present, and
    /// not a zero that would read as a measurement.
    #[test]
    fn unmeasured_fields_serialize_as_null_not_zero_and_not_absent() {
        let block = ReplayBlock {
            arm: ReplayArm::Candidate,
            pair_run: "served-run".into(),
            window: ReplayWindow::default(),
            manifest_sha256: "abc".into(),
            manifest: vec![],
            served: ReplayServed::default(),
            candidate: ReplayCandidate::default(),
            scored_by: SCORED_BY_JUDGE.into(),
            policy: None,
            judge: None,
            paired: Some(ReplayPaired::default()),
            transitions: Transitions::default(),
            flips: ReplayFlips::default(),
            aa_floor: None,
            status: "passed".into(),
            claim: REPLAY_CLAIM.into(),
        };
        let v = serde_json::to_value(&block).unwrap();
        for key in ["policy", "aa_floor"] {
            assert!(
                v.get(key).is_some_and(|x| x.is_null()),
                "{key} must be null"
            );
        }
        assert!(v["paired"]["mcnemar_p"].is_null());
        assert_eq!(v["arm"], "candidate");
        assert_eq!(v["served"]["calls"], 0);

        let report = serde_json::json!({ REPLAY_KEY: v });
        let back = ReplayBlock::from_report(&report).expect("the block round-trips");
        assert_eq!(back, block);
        let served = back.for_arm(ReplayArm::Served, "candidate-run");
        assert_eq!(served.arm, ReplayArm::Served);
        assert_eq!(served.pair_run, "candidate-run");
        assert!(ReplayBlock::from_report(&serde_json::json!({})).is_none());
    }

    #[test]
    fn the_replay_key_is_reserved_on_a_benchmark_target() {
        assert!(crate::RESERVED_TARGET_KEYS.contains(&REPLAY_KEY));
        let t = serde_json::json!({ "replay": { "name": "x" } });
        assert_eq!(crate::reserved_target_keys_in(&t), vec![REPLAY_KEY]);
    }
}
