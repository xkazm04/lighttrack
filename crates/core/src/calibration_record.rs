//! A calibration **result** as a stored row, and the trust question gates ask of it (M11).
//!
//! [`super::calibration::Agreement`] is the pure computation; it reached stdout and an exit code
//! and then evaporated. The κ *history* was recovered by scanning the newest 500 scores for a
//! reserved rubric name and parsing a metrics blob out of `Score.reasoning` — which meant the one
//! fact that says "this judge can be believed" was a string in a free-text column, invisible to
//! every gate that should have been asking about it.
//!
//! A [`CalibrationRecord`] is that fact as a row keyed by `(rubric, judge)`, and [`JudgeTrust`] is
//! the three-valued answer a gate gets back. Three-valued on purpose: **unknown** is not
//! **untrusted**. A judge nobody has ever calibrated has not failed a check — it has taken none —
//! and a policy that wants to block on that (`Project::require_trusted_judge`) must be able to say
//! so explicitly rather than have the absence of evidence silently read as either verdict.

use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::calibration::Agreement;
use crate::kappa_interval::TrustInterval;
pub use crate::outcome_trust::OutcomeTrust;

/// One completed judge↔human calibration, stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CalibrationRecord {
    #[serde(default = "crate::new_id")]
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    /// The judge that was measured, as a canonical `[provider/]model` string. Half of the key: the
    /// same rubric calibrated against two judges is two independent facts, and trusting one because
    /// the other passed is exactly the uncalibrated-gate failure.
    pub judge: String,
    /// The rubric the judging was done under. `None` = a freeform (rubric-less) calibration, which
    /// answers only for freeform judging — a rubric's own trust is never inherited from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rubric_id: Option<String>,
    /// The labeled set this was measured on, when it came from one rather than from a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_id: Option<String>,
    /// The dataset generation measured, so a record does not silently claim to describe a set that
    /// has since been added to. Written by whoever knows the generation; `None` on a file import.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_version: Option<u32>,
    pub kappa: f64,
    pub pearson: f64,
    pub mae: f64,
    pub rmse: f64,
    /// Pairs measured. A record with a small `n` is still a record — the honest thing is to store
    /// it with its `n` rather than to refuse it, so a reader can see that the trust rests on 12
    /// cases (D15's own caveat) instead of guessing.
    pub n: u32,
    /// The bar `kappa` was compared against, stored beside it: raising the bar later must not
    /// silently re-verdict history.
    pub kappa_bar: f64,
    /// The full trust rule ([`trust_blockers`] empty) at the time of measurement, computed by the
    /// server. Reads re-apply the evidence half of the rule, so a pre-WP7 row cannot keep a badge
    /// it would not earn today (see [`CalibrationRecord::earned`]).
    pub trusted: bool,
    /// Who computed the metrics. A client can never send `server_computed`: the API overwrites it.
    #[serde(default)]
    pub provenance: CalibrationProvenance,
    /// The rubric dimension measured (`containment`), or `None` for the overall verdict. Part of the
    /// lookup key: a dimension's trust never answers for the overall verdict, nor the reverse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    /// The class balance and secondary metrics κ rests on. `None` = never reported (every pre-WP7
    /// row whose client sent no counts) — such a record cannot be trusted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<CalibrationEvidence>,
    /// The 95% interval on `kappa`, resampled by case ([`crate::kappa_interval`]). Present on a
    /// server-computed record whose pairs could be resampled; a client-claimed record cannot carry
    /// one the server believes, so the API clears it. It qualifies the verdict and never decides
    /// it: `trusted` is still the point rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kappa_lo: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kappa_hi: Option<f64>,
    /// The label session this record certifies, when a sprint produced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Which labels the judge was measured against (track residue, M32). `None` = human labels,
    /// which is every record written before outcomes existed; otherwise
    /// `outcome:<policy>@v<n>`. The trust lookup a gate makes reads `None` rows only, so an
    /// outcome-sourced measurement can never stand in for a human-sourced one by being newer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_source: Option<String>,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}

pub use crate::calibration_trust::{
    certifies, effective_bar, trust_blockers, CalibrationEvidence, CalibrationProvenance,
    Repeatability, KAPPA_BAR_FLOOR, LOW_N_ADVISORY, MIN_CALIBRATION_N, MIN_CLASS_N, MIN_TRUST_N,
};

impl CalibrationRecord {
    /// Why this record cannot be stored, or `None`. Refuses a measurement of nothing, non-finite
    /// metrics (a NaN κ would compare false against every bar) and a κ outside [-1, 1].
    pub fn refusal(&self) -> Option<String> {
        if self.n < MIN_CALIBRATION_N {
            return Some(format!(
                "n must be at least {MIN_CALIBRATION_N}: a calibration that measured no pairs is not a result"
            ));
        }
        if ![
            self.kappa,
            self.pearson,
            self.mae,
            self.rmse,
            self.kappa_bar,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return Some("kappa, pearson, mae, rmse and kappa_bar must be finite numbers".into());
        }
        if !(-1.0..=1.0).contains(&self.kappa) {
            return Some(format!("kappa must be within -1..=1 (got {})", self.kappa));
        }
        None
    }

    /// Overwrite `trusted` with what the record's own numbers say under the full rule
    /// ([`trust_blockers`]). The server calls this on every inbound record: a caller-declared
    /// verdict is never believed.
    pub fn recompute_trusted(&mut self) {
        self.trusted = self.trust_reasons().is_empty();
    }

    /// Why this record does not earn trust under today's rule — empty when it does.
    pub fn trust_reasons(&self) -> Vec<String> {
        trust_blockers(
            self.n,
            Some(self.kappa),
            self.kappa_bar,
            self.evidence.as_ref(),
        )
    }

    /// The record as a reader should see it: `trusted` only if it was trusted when measured AND it
    /// still earns trust under the current evidence rule. The stored bar is not re-applied (raising
    /// the bar must not re-verdict history), but a record that never showed its class balance or
    /// rests on too few pairs never wore an earned badge in the first place.
    pub fn earned(mut self) -> Self {
        self.trusted = self.trusted && self.trust_reasons().is_empty();
        self
    }

    /// Whether the verdict rests on fewer than [`MIN_TRUST_N`] pairs (binding since WP7).
    pub fn low_n(&self) -> bool {
        self.n < LOW_N_ADVISORY
    }

    /// Build a record from a computed [`Agreement`]. The single conversion point, so the stored row
    /// and the printed table can never disagree about what κ was. `None` when κ is undefined: a
    /// record has no way to say "no kappa", so there is nothing honest to store.
    pub fn from_agreement(
        project_id: &str,
        judge: &str,
        rubric_id: Option<&str>,
        a: &Agreement,
    ) -> Option<Self> {
        let kappa = a.cohen_kappa?;
        Some(Self {
            id: crate::new_id(),
            project_id: project_id.to_string(),
            judge: judge.to_string(),
            rubric_id: rubric_id.map(str::to_string),
            dataset_id: None,
            dataset_version: None,
            kappa,
            pearson: a.pearson,
            mae: a.mae,
            rmse: a.rmse,
            n: a.n as u32,
            kappa_bar: a.kappa_bar,
            trusted: a.trusted,
            provenance: CalibrationProvenance::ClientClaimed,
            dimension: None,
            evidence: Some(CalibrationEvidence {
                threshold: Some(a.threshold),
                agreement: Some(a.agreement_rate),
                bias: Some(a.bias),
                ..CalibrationEvidence::from_counts(a.n as u32, a.human_pass, a.judge_pass)
            }),
            kappa_lo: None,
            kappa_hi: None,
            session_id: None,
            label_source: None,
            created_at: Timestamp::now(),
        })
    }

    /// The interval this record carries, read against its own bar. `None` when it has none.
    pub fn interval(&self) -> Option<TrustInterval> {
        let (lo, hi) = (self.kappa_lo?, self.kappa_hi?);
        (lo.is_finite() && hi.is_finite() && lo <= hi)
            .then(|| TrustInterval::new(self.kappa, lo, hi, self.n, self.kappa_bar))
    }

    /// The trust this record asserts.
    pub fn trust(&self) -> JudgeTrust {
        if self.trusted {
            JudgeTrust::Trusted
        } else {
            JudgeTrust::Untrusted
        }
    }
}

/// Whether a judge may be believed for a rubric.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JudgeTrust {
    /// A calibration exists and cleared its κ bar.
    Trusted,
    /// A calibration exists and did **not** clear its bar.
    Untrusted,
    /// Nobody has measured this `(rubric, judge)` pair. The default, and never conflated with
    /// `Untrusted`: one is a failed check, the other is no check.
    #[default]
    Unknown,
}

impl JudgeTrust {
    pub fn as_str(self) -> &'static str {
        match self {
            JudgeTrust::Trusted => "trusted",
            JudgeTrust::Untrusted => "untrusted",
            JudgeTrust::Unknown => "unknown",
        }
    }

    /// Whether a `require_trusted_judge` project must block on this. Both non-trusted answers
    /// block: a gate that promotes on an unmeasured judge is the failure M11 exists to close.
    pub fn blocks_under_policy(self) -> bool {
        self != JudgeTrust::Trusted
    }
}

/// The answer `GET /v1/judges/trust` gives, and the block gates embed in their own response.
///
/// The deciding record travels with the verdict rather than being fetched separately, because
/// "untrusted" is not actionable on its own — an operator needs the κ, the `n` and the date to know
/// whether to recalibrate or to change judges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgeTrustVerdict {
    pub trust: JudgeTrust,
    /// Why the verdict is not `trusted`, as `code: sentence` strings (see [`trust_blockers`]).
    /// Omitted when trusted or unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calibration: Option<CalibrationRecord>,
    /// The 95% interval on the deciding record's κ, and which side of the bar it is on. Absent
    /// when the record has none. Informational: `trust` above is the point rule, and an
    /// `undecided` interval beside a `trusted` verdict says the next sprint could reverse it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<TrustInterval>,
    /// Which labels `trust` rests on: `human`, or `outcome:<policy>@v<n>` when the deployment lets
    /// outcome-sourced trust stand in (`LIGHTTRACK_OUTCOME_TRUST=gate`). Omitted when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_source: Option<String>,
    /// The same question answered from outcome-derived labels, reported beside `trust` and never
    /// merged into it. Omitted when no outcome-sourced calibration exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_trust: Option<Box<OutcomeTrust>>,
}

impl JudgeTrustVerdict {
    /// The verdict a `latest_calibration` lookup implies. `None` ⇒ [`JudgeTrust::Unknown`].
    /// The record is passed through [`CalibrationRecord::earned`] first, so a stored badge the
    /// current evidence rule does not support reads as `untrusted` with its reasons.
    pub fn from_record(record: Option<CalibrationRecord>) -> Self {
        let record = record.map(CalibrationRecord::earned);
        let reasons = match &record {
            Some(r) if !r.trusted => {
                let why = r.trust_reasons();
                if why.is_empty() {
                    // Trusted by today's rule but not when measured: the stored verdict stands.
                    vec![
                        "kappa_below_bar: the measurement did not clear its bar when it was taken"
                            .into(),
                    ]
                } else {
                    why
                }
            }
            _ => Vec::new(),
        };
        // The source the deciding record was measured against; `human` for every record that
        // predates the column. No record, no source.
        let label_source = record.as_ref().map(|r| {
            r.label_source
                .clone()
                .unwrap_or_else(|| "human".to_string())
        });
        Self {
            trust: record
                .as_ref()
                .map(CalibrationRecord::trust)
                .unwrap_or_default(),
            reasons,
            interval: record.as_ref().and_then(CalibrationRecord::interval),
            calibration: record,
            label_source,
            outcome_trust: None,
        }
    }

    pub fn unknown() -> Self {
        Self {
            trust: JudgeTrust::Unknown,
            reasons: Vec::new(),
            calibration: None,
            interval: None,
            label_source: None,
            outcome_trust: None,
        }
    }
}

#[cfg(test)]
#[path = "calibration_record_tests.rs"]
mod tests;
