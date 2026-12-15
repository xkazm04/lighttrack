//! A judge trial: one candidate way of reading the judge, scored against human labels on one half
//! of a [`crate::label_split::LabelSplit`].
//!
//! A threshold candidate costs nothing: the judge's stored scores are binarized at another pass
//! line and compared with the same human classes. A judge-model candidate re-judges the stored
//! answers. Either way a trial is a row of evidence, never a calibration: nothing here can make a
//! gate trust a judge.

use crate::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kappa_interval::{bootstrap_interval, kappa, table, IntervalPair, Table};
use crate::label_split::SplitHalf;

/// Pass lines tried when the caller names none: 0.50 to 0.95 in steps of 0.05.
pub fn default_thresholds() -> Vec<f64> {
    (10..=19).map(|i| f64::from(i) * 0.05).collect()
}

/// Most candidates one request may try.
pub const MAX_TRIAL_CANDIDATES: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JudgeTrialKind {
    /// The same judge, read at another pass line. `candidate` is `{ "threshold": 0.9 }`.
    Threshold,
    /// Another judge model or effort. `candidate` is `{ "judge": "provider/model@effort" }`.
    JudgeModel,
}

impl JudgeTrialKind {
    pub fn as_str(self) -> &'static str {
        match self {
            JudgeTrialKind::Threshold => "threshold",
            JudgeTrialKind::JudgeModel => "judge_model",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "threshold" => Some(JudgeTrialKind::Threshold),
            "judge_model" => Some(JudgeTrialKind::JudgeModel),
            _ => None,
        }
    }
}

/// One labelled verdict as a trial reads it: both sides still as values, so a pass line can move.
#[derive(Debug, Clone, PartialEq)]
pub struct ForgePair {
    /// The labelled subject (`score:<id>`).
    pub subject: String,
    /// The case the verdict was given on ([`crate::case_key::case_key`]).
    pub case_key: String,
    /// The human value, 0..1.
    pub human: f64,
    /// The judge's overall value, 0..1.
    pub judge: f64,
}

/// Agreement between one reading of the judge and the human labels, on one set of pairs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HalfKappa {
    /// The pass line the judge's value was read at.
    pub threshold: f64,
    pub n: u32,
    /// `None` when undefined: one class on a side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kappa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kappa_lo: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kappa_hi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<Table>,
}

/// κ with the judge read at `judge_line` and the human at `human_line`. The interval resamples
/// whole cases.
pub fn kappa_at(pairs: &[ForgePair], human_line: f64, judge_line: f64) -> HalfKappa {
    let binary: Vec<IntervalPair> = pairs
        .iter()
        .map(|p| IntervalPair {
            subject: p.subject.clone(),
            cluster: p.case_key.clone(),
            human_pass: p.human >= human_line,
            judge_pass: p.judge >= judge_line,
        })
        .collect();
    let interval = bootstrap_interval(&binary, None);
    HalfKappa {
        threshold: judge_line,
        n: binary.len() as u32,
        kappa: kappa(&binary, None),
        kappa_lo: interval.map(|i| i.0),
        kappa_hi: interval.map(|i| i.1),
        table: table(&binary, None),
    }
}

/// Which pairs a split is of: sha256 over the sorted subjects, each with its human class at
/// `human_line`. Two reads that pair the same verdicts with the same human answers agree.
pub fn pairs_digest(pairs: &[ForgePair], human_line: f64) -> String {
    use sha2::{Digest, Sha256};
    let mut lines: Vec<String> = pairs
        .iter()
        .map(|p| format!("{}|{}", p.subject, u8::from(p.human >= human_line)))
        .collect();
    lines.sort_unstable();
    let mut h = Sha256::new();
    for line in &lines {
        h.update(line.as_bytes());
        h.update(b"\n");
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgeTrial {
    #[serde(default = "crate::new_id")]
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    pub split_id: String,
    pub kind: JudgeTrialKind,
    pub candidate: Value,
    pub half: SplitHalf,
    pub kappa: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kappa_lo: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kappa_hi: Option<f64>,
    pub n: u32,
    /// What the κ was computed from (the 2×2 table).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Value>,
    /// What trying this candidate cost. Zero for a threshold: no judge was called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeVerdict {
    /// The candidate's κ on the sealed half exceeds the stock judge's.
    Better,
    /// It does not, or one of the two could not be measured there.
    NotBetter,
}

/// Stock and one candidate on the sealed half: the one look a split allows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgeForgeResult {
    pub trial_id: String,
    pub kind: JudgeTrialKind,
    pub candidate: Value,
    pub stock: HalfKappa,
    pub tuned: HalfKappa,
    /// `tuned.kappa - stock.kappa`, when both are defined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difference: Option<f64>,
    pub verdict: ForgeVerdict,
    /// Earlier splits of the same rubric and judge that were already unsealed. The cut is a rule,
    /// so they opened these same cases: every look after the first is weaker evidence.
    #[serde(default)]
    pub prior_unseals: u32,
}

impl JudgeForgeResult {
    pub fn new(
        trial: &JudgeTrial,
        stock: HalfKappa,
        tuned: HalfKappa,
        prior_unseals: u32,
    ) -> JudgeForgeResult {
        let difference = match (tuned.kappa, stock.kappa) {
            (Some(t), Some(s)) => Some(t - s),
            _ => None,
        };
        JudgeForgeResult {
            trial_id: trial.id.clone(),
            kind: trial.kind,
            candidate: trial.candidate.clone(),
            verdict: match difference {
                Some(d) if d > 0.0 => ForgeVerdict::Better,
                _ => ForgeVerdict::NotBetter,
            },
            stock,
            tuned,
            difference,
            prior_unseals,
        }
    }
}

#[cfg(test)]
#[path = "judge_trial_tests.rs"]
mod tests;
