//! The cheap look every settled trace gets before the paid judge reads any of them.
//!
//! A screen is **not** a [`crate::Score`]. "Unscored" means "no score of any kind", so a screen
//! stored as a score would take its trace out of the judge's own work list, and it would feed the
//! score-drop detector numbers no judge produced.

use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// The rule-only screener's identity. The suffix moves when the rules do, so suspicions from two
/// rule sets are never ranked against each other.
pub const RULES_SCREENER: &str = "rules/1";

/// Why a screened trace was handed to the judge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AdmittedBy {
    /// Among the most suspicious in its cycle. Says nothing about how common a failure is.
    Suspicion,
    /// The stable-hash slice. The only admissions a share of traffic may be estimated from.
    Random,
    /// An error trace admitted by policy.
    Error,
}

impl AdmittedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            AdmittedBy::Suspicion => "suspicion",
            AdmittedBy::Random => "random",
            AdmittedBy::Error => "error",
        }
    }
}

/// One screener's look at one trace. Unique per
/// `(project_id, trace_id, screener, evidence_digest)`; writing it again replaces it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TraceScreen {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    pub trace_id: String,
    /// [`RULES_SCREENER`], or `model:<judge spec>/1`.
    pub screener: String,
    /// 0..1, higher is more suspicious. Comparable only within one `screener`.
    pub suspicion: f64,
    /// What raised it, in words a reader can check: `error_span`, `retry`, `cost_outlier`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<String>,
    pub evidence_digest: String,
    /// Absent when it was not admitted. Stored before the judge runs, so it stays set when the
    /// judge call then fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admitted_by: Option<AdmittedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}
