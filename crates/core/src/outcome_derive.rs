//! Deriving a verdict from the outcomes on one answer (track residue, M32). Pure.
//!
//! The API gathers an event's outcomes and its stored output; this decides what they amount to
//! under one policy version. Four answers, and only one of them is a label: an answer whose
//! outcome is too recent is **pending**, one whose outcomes the rule does not read has **no
//! signal**, and one whose deciding outcome cannot decide is **unusable**. Each is counted by the
//! caller, never guessed into a pass or a fail.

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::label::{Label, LabelSubject};
use crate::label_source::labeler_for;
use crate::outcome::Outcome;
use crate::outcome_compare::{answer_json, canonical_json, compare};
use crate::outcome_policy::{OutcomePolicy, PolicyRule, Precedence, SignalMeaning};
use crate::score::ScoreDim;

/// What one answer's outcomes decided.
#[derive(Debug, Clone, PartialEq)]
pub struct OutcomeDecision {
    pub pass: bool,
    /// The reference the answer was compared with, when the deciding signal carried one.
    pub reference: Option<Value>,
    /// The deciding outcome: its signal, id and time.
    pub signal: String,
    pub outcome_id: String,
    pub observed_at: DateTime<Utc>,
}

/// The four things an answer's outcomes can amount to under a rule.
#[derive(Debug, Clone, PartialEq)]
pub enum Derivation {
    Decided(OutcomeDecision),
    /// The deciding outcome is younger than the rule's `settle_secs`.
    Pending,
    /// Outcomes exist, and the rule reads none of their signals.
    NoSignal,
    /// The deciding outcome cannot decide; the string says why.
    Unusable(String),
}

/// Decide one answer. `output` is the event's stored output, `outcomes` every outcome on it in any
/// order, `now` the clock the settle window is measured against.
pub fn derive(
    rule: &PolicyRule,
    output: Option<&Value>,
    outcomes: &[Outcome],
    now: DateTime<Utc>,
) -> Derivation {
    let read = outcomes
        .iter()
        .filter(|o| rule.meaning(&o.signal) != SignalMeaning::Ignore);
    let deciding = match rule.precedence {
        // Newest by when it happened; the id breaks a tie so the answer is stable.
        Precedence::Latest => {
            read.max_by(|a, b| (a.observed_at, a.id.as_str()).cmp(&(b.observed_at, b.id.as_str())))
        }
    };
    let Some(o) = deciding else {
        return Derivation::NoSignal;
    };
    let settle = Duration::seconds(rule.settle_secs.min(i64::MAX as u64) as i64);
    if now < o.observed_at + settle {
        return Derivation::Pending;
    }
    let decided = |pass: bool, reference: Option<Value>| {
        Derivation::Decided(OutcomeDecision {
            pass,
            reference,
            signal: o.signal.clone(),
            outcome_id: o.id.clone(),
            observed_at: o.observed_at,
        })
    };
    match rule.meaning(&o.signal) {
        SignalMeaning::Pass => decided(true, None),
        SignalMeaning::Fail => decided(false, None),
        SignalMeaning::Reference => {
            let Some(reference) = &o.value else {
                return Derivation::Unusable(format!(
                    "outcome '{}' ({}) is a reference signal with no value",
                    o.id, o.signal
                ));
            };
            let Some(output) = output else {
                return Derivation::Unusable("the event stored no output to compare".into());
            };
            match score_against_reference(rule, output, reference) {
                Ok(pass) => decided(pass, Some(reference.clone())),
                Err(why) => Derivation::Unusable(format!("outcome '{}': {why}", o.id)),
            }
        }
        // Filtered out above; kept exhaustive so a new meaning has to be decided here.
        SignalMeaning::Ignore => Derivation::NoSignal,
    }
}

/// Does `output` match `reference` under the rule's comparators? The one function a derived label,
/// a replay arm and a mined case's proof all score with, so they cannot disagree about "correct".
pub fn score_against_reference(
    rule: &PolicyRule,
    output: &Value,
    reference: &Value,
) -> Result<bool, String> {
    compare(&rule.reference, &answer_json(output), reference)
}

/// The id of the label one policy version derives for one event:
/// `"ol-" + hex(sha256(project | name | version | event_id))[..32]`. Deterministic, so deriving
/// twice is a replay and never a second label.
pub fn derived_label_id(project: &str, policy: &str, version: u32, event_id: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("{project}|{policy}|{version}|{event_id}").as_bytes());
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("ol-{}", &hex[..32])
}

/// The label a decision becomes. `note` holds the reference as canonical JSON, because promoting
/// a label into a dataset copies `note` into the item's `expected`: the correct answer travels
/// with the label instead of a pointer to it.
pub fn derived_label(
    policy: &OutcomePolicy,
    event_id: &str,
    d: &OutcomeDecision,
    now: DateTime<Utc>,
) -> Label {
    let value = if d.pass { 1.0 } else { 0.0 };
    let dimensions = match &policy.rule.dimension {
        Some(key) => vec![ScoreDim {
            key: key.clone(),
            value,
            weight: 1.0,
            ..Default::default()
        }],
        None => Vec::new(),
    };
    Label {
        id: derived_label_id(&policy.project_id, &policy.name, policy.version, event_id),
        project_id: policy.project_id.clone(),
        subject: LabelSubject::Event(event_id.to_string()),
        rubric_id: policy.rule.rubric_id.clone(),
        value,
        pass: Some(d.pass),
        dimensions,
        labeler: labeler_for(&policy.name, policy.version),
        note: d.reference.as_ref().map(canonical_json),
        created_at: now,
        // A derived label is written by a policy, never inside a label session.
        session_id: None,
    }
}

#[cfg(test)]
#[path = "outcome_derive_tests.rs"]
mod tests;
