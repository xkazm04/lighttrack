//! Outcome-sourced judge trust (track residue, M32): the same question as
//! [`JudgeTrustVerdict`] — may this judge be believed? — answered from labels an outcome policy
//! derived instead of labels a person entered.
//!
//! It is carried **beside** the human-sourced verdict and never merged into it. The trust rule and
//! the [`JudgeTrust`] enum are the calibration module's and are not changed here; this file only
//! decides where an outcome-sourced record is reported.

use serde::{Deserialize, Serialize};

use crate::calibration_record::{CalibrationRecord, JudgeTrust, JudgeTrustVerdict};

/// A trust verdict measured against one outcome policy's derived labels (track residue, M32).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutcomeTrust {
    pub trust: JudgeTrust,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calibration: Option<CalibrationRecord>,
    /// `outcome:<policy>@v<n>`: the policy version whose labels were paired.
    pub label_source: String,
}

impl JudgeTrustVerdict {
    /// Attach the outcome-sourced answer beside this (human-sourced) one. `record` is the newest
    /// outcome-sourced calibration for the same key, or `None`.
    ///
    /// With `gates` false — the default — it is reported and changes nothing else. With `gates`
    /// true it stands in for `trust` **only when no human-sourced calibration exists**: a human
    /// measurement, trusted or not, is never overruled by an outcome-sourced one.
    pub fn with_outcome(mut self, record: Option<CalibrationRecord>, gates: bool) -> Self {
        let Some(source) = record.as_ref().and_then(|r| r.label_source.clone()) else {
            return self;
        };
        let v = Self::from_record(record);
        if gates && self.calibration.is_none() {
            self.trust = v.trust;
            self.reasons = v.reasons.clone();
            self.calibration = v.calibration.clone();
            self.interval = v.interval.clone();
            self.label_source = Some(source.clone());
        }
        self.outcome_trust = Some(Box::new(OutcomeTrust {
            trust: v.trust,
            reasons: v.reasons,
            calibration: v.calibration,
            label_source: source,
        }));
        self
    }
}
