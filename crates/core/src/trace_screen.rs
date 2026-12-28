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

/// Most signals one screen may name, and the longest screener or signal in bytes.
pub const MAX_SCREEN_SIGNALS: usize = 50;
const MAX_SCREEN_TEXT: usize = 200;

impl TraceScreen {
    /// Check what a client chooses, returning the sentence a caller is shown.
    pub fn validate(&self) -> Result<(), String> {
        use crate::failure_modes_check::{bounded, spend, trace_ref, unit};
        trace_ref(&self.trace_id)?;
        bounded("screener", &self.screener, MAX_SCREEN_TEXT)?;
        bounded("evidence_digest", &self.evidence_digest, MAX_SCREEN_TEXT)?;
        unit("suspicion", self.suspicion)?;
        spend(self.cost_usd)?;
        if self.signals.len() > MAX_SCREEN_SIGNALS {
            return Err(format!(
                "at most {MAX_SCREEN_SIGNALS} signals, got {}",
                self.signals.len()
            ));
        }
        for s in &self.signals {
            bounded("each signal", s, MAX_SCREEN_TEXT)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suspicion_outside_zero_to_one_is_refused() {
        let with = |suspicion: f64| {
            TraceScreen {
                id: String::new(),
                project_id: "p".into(),
                trace_id: "tr".into(),
                screener: RULES_SCREENER.into(),
                suspicion,
                signals: vec!["error_span".into()],
                evidence_digest: "d".into(),
                admitted_by: None,
                cost_usd: None,
                created_at: Timestamp::now(),
            }
            .validate()
        };
        assert_eq!(with(0.0), Ok(()));
        assert_eq!(with(1.0), Ok(()));
        for bad in [-0.01, 1.01, f64::NAN, f64::INFINITY] {
            assert!(with(bad).unwrap_err().contains("suspicion"), "{bad}");
        }
    }
}
