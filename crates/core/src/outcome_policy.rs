//! Outcome policies: the versioned rule that turns observations into labels (track residue, M32).
//!
//! An [`crate::Outcome`] says what happened; it is not a verdict. A policy is where a person with a
//! `manage` key decides what a signal *means*: "the maintainer applied labels" carries the correct
//! answer (a **reference**), "the reply was sent unedited" is a pass, "the change was reverted" is
//! a fail. Keeping the meaning out of the observation is what lets the meaning be changed — as a
//! new version, never as an edit — and re-derived without asking the application to send anything
//! again.

use std::collections::BTreeMap;

use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

pub use crate::label_source::{valid_policy_name, MAX_POLICY_NAME};
pub use crate::outcome_compare::{Comparator, CompareOp};

/// The rule document's schema id. A reader that meets another one refuses it by name.
pub const OUTCOME_POLICY_SCHEMA: &str = "lighttrack-outcome-policy/1";

/// Most signals one rule may map, and most comparators it may carry.
pub const MAX_POLICY_SIGNALS: usize = 64;
pub const MAX_POLICY_COMPARATORS: usize = 16;

/// One stored version of a policy. `(project_id, name, version)` is the key; a version is never
/// edited, so a label that names `outcome:<name>@v<n>` always means the same rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OutcomePolicy {
    #[serde(default)]
    pub project_id: String,
    pub name: String,
    pub version: u32,
    pub rule: PolicyRule,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}

/// What a signal means to a policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SignalMeaning {
    /// The answer was accepted as it was.
    Pass,
    /// The answer was rejected.
    Fail,
    /// Recorded, never read. The same as leaving the signal out, said on purpose.
    Ignore,
    /// The outcome's `value` is the correct answer; the served answer passes when it matches it
    /// under the rule's `reference` comparators.
    Reference,
}

/// Which outcome decides when an answer has several. One value today; a field rather than a
/// constant so a second rule (`first`, `any_fail`) is a new variant and not a silent change.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Precedence {
    /// The newest outcome by `observed_at` whose signal the rule reads.
    #[default]
    Latest,
}

/// The rule document, `lighttrack-outcome-policy/1`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PolicyRule {
    #[serde(default = "default_schema")]
    pub schema: String,
    /// Signal name -> meaning. A signal the rule does not name is not read.
    pub signals: BTreeMap<String, SignalMeaning>,
    /// How long after the deciding outcome an answer stays **pending**. An outcome is often
    /// followed by a correction (a label applied, then changed); settling gives it time to arrive.
    #[serde(default)]
    pub settle_secs: u64,
    #[serde(default)]
    pub precedence: Precedence,
    /// The rubric the derived labels are formed under, when the policy grades one rubric.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rubric_id: Option<String>,
    /// The rubric dimension the derived labels score (`triage_correct`). Omitted = the overall
    /// verdict only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    /// How a `reference` signal's value is compared with the served answer. Every comparator must
    /// hold. Required when any signal is a reference, refused otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference: Vec<Comparator>,
}

fn default_schema() -> String {
    OUTCOME_POLICY_SCHEMA.to_string()
}

impl PolicyRule {
    /// What this rule makes of `signal`; an unnamed signal is ignored.
    pub fn meaning(&self, signal: &str) -> SignalMeaning {
        self.signals
            .get(signal)
            .copied()
            .unwrap_or(SignalMeaning::Ignore)
    }

    /// Does any signal carry a reference? Such a policy can score an answer nobody observed an
    /// outcome for (a replay candidate), which a verdict-only policy cannot.
    pub fn has_reference(&self) -> bool {
        self.signals
            .values()
            .any(|m| *m == SignalMeaning::Reference)
    }

    /// Why this rule cannot be stored, as the sentence a caller is shown; `Ok` otherwise.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != OUTCOME_POLICY_SCHEMA {
            return Err(format!(
                "schema must be '{OUTCOME_POLICY_SCHEMA}', got '{}'",
                self.schema
            ));
        }
        if self.signals.is_empty() || self.signals.len() > MAX_POLICY_SIGNALS {
            return Err(format!(
                "signals must map between 1 and {MAX_POLICY_SIGNALS} signal names"
            ));
        }
        for name in self.signals.keys() {
            if name.is_empty()
                || name.len() > crate::MAX_OUTCOME_TEXT
                || name.chars().any(char::is_whitespace)
            {
                return Err(format!(
                    "signal '{name}' must be one non-blank token, as an outcome's signal is"
                ));
            }
        }
        if self.signals.values().all(|m| *m == SignalMeaning::Ignore) {
            return Err("every signal is ignored: the policy would never derive a label".into());
        }
        if self.reference.len() > MAX_POLICY_COMPARATORS {
            return Err(format!(
                "reference carries at most {MAX_POLICY_COMPARATORS} comparators"
            ));
        }
        match (self.has_reference(), self.reference.is_empty()) {
            (true, true) => {
                return Err(
                    "a signal is mapped to 'reference' but the rule has no `reference` \
                     comparators: say how the answer is compared with the reference"
                        .into(),
                )
            }
            (false, false) => {
                return Err(
                    "the rule carries `reference` comparators but no signal is mapped to \
                     'reference'"
                        .into(),
                )
            }
            _ => {}
        }
        for c in &self.reference {
            c.validate()?;
        }
        for (what, v) in [
            ("rubric_id", &self.rubric_id),
            ("dimension", &self.dimension),
        ] {
            if v.as_deref().is_some_and(|s| s.trim().is_empty()) {
                return Err(format!("{what} must be omitted rather than blank"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "outcome_policy_tests.rs"]
mod tests;
