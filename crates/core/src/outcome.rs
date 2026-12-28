//! Outcomes: what somebody did with a served answer (track residue, M32).
//!
//! An outcome is an **observation**, not a verdict. "The maintainer applied these labels", "the
//! agent's reply was sent after an edit", "the change was reverted", "thumbs down" — each is a fact
//! about what happened to one answer, recorded by the application that saw it happen. It says
//! nothing about quality on its own: a manage-scoped *outcome policy* decides which signals mean
//! pass or fail, and only then does anything become a [`crate::Label`].
//!
//! That split is why this is neither a [`crate::Label`] nor a [`crate::Score`]. A label is ground
//! truth and is written with a `manage` key; an outcome is posted with the same `ingest` key the
//! application already ships, because the application is the only thing that sees what its user
//! did. Keeping the raw observation apart from its interpretation is what lets a policy be changed
//! and re-derived without asking anyone to send the data again.

use crate::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::outcome_subject::{OutcomeSubject, RESERVED_SUBJECT_KIND};

/// One recorded fact about what happened to a served answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Outcome {
    #[serde(default = "crate::new_id")]
    pub id: String,
    /// Defaulted so a keyed poster can omit it (the API derives it from the API key).
    #[serde(default)]
    pub project_id: String,
    pub subject: OutcomeSubject,
    /// What happened, in the application's own vocabulary: `labels_applied`, `sent_edited`,
    /// `merged`, `reverted`, `thumb`. Free on purpose — the policy names the signals it reads.
    pub signal: String,
    /// The detail of the signal. For a signal a policy treats as a *reference* this is the correct
    /// answer as the world recorded it (the labels a maintainer applied, the text that was sent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// Who did it, when the application knows. Provenance only; never used to decide anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Which door it came through: `sdk`, `cli` or `connector:<name>`.
    #[serde(default = "default_source")]
    pub source: String,
    /// When it happened, as the application saw it. A policy settles on this, not on arrival.
    #[serde(default = "Timestamp::now")]
    pub observed_at: Timestamp,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}

fn default_source() -> String {
    SOURCE_SDK.to_string()
}

pub const SOURCE_SDK: &str = "sdk";
pub const SOURCE_CLI: &str = "cli";
/// Prefix of a connector's source: `connector:<name>`.
pub const SOURCE_CONNECTOR_PREFIX: &str = "connector:";

/// Max bytes kept of `signal`, `actor`, a subject id and a connector name.
pub const MAX_OUTCOME_TEXT: usize = 200;
/// Max bytes of `value` as compact JSON. A reference is a few labels or one sent message; anything
/// larger is a payload, and the answer it refers to is already stored on the event.
pub const MAX_OUTCOME_VALUE_BYTES: usize = 16 * 1024;

impl Outcome {
    /// Check the fields a client chooses, returning the sentence a caller is shown. Refuses rather
    /// than truncates: a clipped signal name would silently stop matching the policy that reads it.
    pub fn validate(&self) -> Result<(), String> {
        let token = |what: &str, s: &str| -> Result<(), String> {
            if s.is_empty() || s.len() > MAX_OUTCOME_TEXT || s.chars().any(char::is_whitespace) {
                Err(format!(
                    "{what} must be one non-blank token of at most {MAX_OUTCOME_TEXT} bytes"
                ))
            } else {
                Ok(())
            }
        };
        token("signal", &self.signal)?;
        if let Some(a) = &self.actor {
            if a.trim().is_empty() || a.len() > MAX_OUTCOME_TEXT {
                return Err(format!(
                    "actor must be non-blank and at most {MAX_OUTCOME_TEXT} bytes"
                ));
            }
        }
        if !valid_source(&self.source) {
            return Err(format!(
                "source must be '{SOURCE_SDK}', '{SOURCE_CLI}' or \
                 '{SOURCE_CONNECTOR_PREFIX}<name>', got '{}'",
                self.source
            ));
        }
        if let Some(v) = &self.value {
            let bytes = serde_json::to_string(v).map(|s| s.len()).unwrap_or(0);
            if bytes > MAX_OUTCOME_VALUE_BYTES {
                return Err(format!(
                    "value is {bytes} bytes as JSON; the limit is {MAX_OUTCOME_VALUE_BYTES}"
                ));
            }
        }
        Ok(())
    }
}

/// Is `s` one of the three documented sources?
pub fn valid_source(s: &str) -> bool {
    if s == SOURCE_SDK || s == SOURCE_CLI {
        return true;
    }
    match s.strip_prefix(SOURCE_CONNECTOR_PREFIX) {
        Some(name) => {
            !name.is_empty()
                && name.len() <= MAX_OUTCOME_TEXT
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        }
        None => false,
    }
}

/// How `GET /v1/outcomes` narrows the ledger. Newest first by `observed_at`.
#[derive(Debug, Clone, Default)]
pub struct OutcomeFilter {
    pub project: Option<String>,
    pub subject: Option<OutcomeSubject>,
    pub signal: Option<String>,
    /// Only outcomes observed at or after this instant.
    pub since: Option<Timestamp>,
    /// Only outcomes observed strictly before this instant.
    pub until: Option<Timestamp>,
    /// `0` means [`OutcomeFilter::DEFAULT_LIMIT`].
    pub limit: usize,
    /// Opaque keyset cursor from a previous page, over `(observed_at, id)`.
    pub cursor: Option<String>,
}

impl OutcomeFilter {
    pub const DEFAULT_LIMIT: usize = 100;
    pub const MAX_LIMIT: usize = 1000;

    pub fn effective_limit(&self) -> usize {
        match self.limit {
            0 => Self::DEFAULT_LIMIT,
            n => n.min(Self::MAX_LIMIT),
        }
    }
}

/// One row of a per-signal count: how many outcomes carry this signal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OutcomeSignalCount {
    pub signal: String,
    pub count: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Outcome {
        Outcome {
            id: "o1".into(),
            project_id: "p".into(),
            subject: OutcomeSubject::Event("e1".into()),
            signal: "labels_applied".into(),
            value: Some(json!({ "kind": "bug", "sigs": ["node"] })),
            actor: None,
            source: SOURCE_SDK.into(),
            observed_at: Timestamp::now(),
            created_at: Timestamp::now(),
        }
    }

    #[test]
    fn a_minimal_body_fills_in_the_rest() {
        let o: Outcome =
            serde_json::from_value(json!({ "subject": "trace:t9", "signal": "thumb" })).unwrap();
        assert_eq!(o.subject, OutcomeSubject::Trace("t9".into()));
        assert_eq!(o.source, "sdk");
        assert!(o.value.is_none() && o.actor.is_none());
        assert!(!o.id.is_empty());
        assert!(o.validate().is_ok());
    }

    #[test]
    fn validation_names_the_field_it_refused() {
        let with = |f: fn(&mut Outcome)| {
            let mut o = sample();
            f(&mut o);
            o.validate()
        };
        assert!(with(|_| {}).is_ok());
        assert!(with(|o| o.signal = "".into())
            .unwrap_err()
            .contains("signal"));
        assert!(with(|o| o.signal = "two words".into()).is_err());
        assert!(with(|o| o.actor = Some("  ".into()))
            .unwrap_err()
            .contains("actor"));
        assert!(with(|o| o.source = "webhook".into())
            .unwrap_err()
            .contains("source"));
        assert!(with(|o| o.source = "connector:github-labels".into()).is_ok());
        assert!(with(|o| o.source = "connector:".into()).is_err());
        assert!(with(|o| o.source = "cli".into()).is_ok());
        let e = with(|o| o.value = Some(json!("x".repeat(MAX_OUTCOME_VALUE_BYTES)))).unwrap_err();
        assert!(e.contains("value is"), "{e}");
    }

    #[test]
    fn the_page_size_is_defaulted_and_clamped() {
        let f = |limit| OutcomeFilter {
            limit,
            ..Default::default()
        };
        assert_eq!(f(0).effective_limit(), OutcomeFilter::DEFAULT_LIMIT);
        assert_eq!(f(7).effective_limit(), 7);
        assert_eq!(f(1_000_000).effective_limit(), OutcomeFilter::MAX_LIMIT);
    }
}
