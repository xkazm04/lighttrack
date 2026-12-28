//! The body of `POST /v1/outcomes` - what [`Client::outcome`](crate::Client::outcome) sends.
//!
//! An outcome is a neutral fact about an answer the app already served: a signal name (`merged`,
//! `sent_edited`, `labels_applied`) and an optional value, reported against the event or the trace.
//! It is not a verdict - whether a signal means "good" is a policy's decision on the server, which
//! is why the key an app ships with may report one.
//!
//! Kept apart from the client so the wire shape is a pure function:
//! `clients/contract/fixtures/outcomes.json` holds it to the same bodies and the same error keys in
//! every language.

use lighttrack_core::time::{SecondsFormat, Timestamp};
use serde_json::{json, Value};

/// One fact to report. Build with [`OutcomeReport::event`] or [`OutcomeReport::trace`]; the fields
/// are public so a caller holding both ids optional can fill them and let [`OutcomeReport::body`]
/// say which is missing.
#[derive(Debug, Clone, Default)]
pub struct OutcomeReport {
    pub signal: String,
    pub event_id: Option<String>,
    pub trace_id: Option<String>,
    /// Any JSON detail. `None` and `Some(Value::Null)` mean "no value"; `0`, `false` and `""` are
    /// values.
    pub value: Option<Value>,
    pub actor: Option<String>,
    /// When the outcome happened, if not now. Sent as RFC 3339 with nine fractional digits and `Z`.
    pub observed_at: Option<Timestamp>,
    /// Your own id, so a re-sent batch is a replay rather than a second row. Minted when `None`.
    pub id: Option<String>,
    /// Overrides the client's project.
    pub project: Option<String>,
}

/// Why an outcome was not sent. [`OutcomeError::key`] is the contract; `Display` is prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeError {
    SubjectRequired,
    SubjectAmbiguous,
    SignalInvalid,
}

impl OutcomeError {
    pub fn key(self) -> &'static str {
        match self {
            OutcomeError::SubjectRequired => "subject_required",
            OutcomeError::SubjectAmbiguous => "subject_ambiguous",
            OutcomeError::SignalInvalid => "signal_invalid",
        }
    }
}

impl std::fmt::Display for OutcomeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OutcomeError::SubjectRequired => "an outcome needs a subject: set event_id or trace_id",
            OutcomeError::SubjectAmbiguous => {
                "an outcome is about one thing: set event_id or trace_id, not both"
            }
            OutcomeError::SignalInvalid => {
                "signal must be one non-blank token, e.g. 'merged' or 'sent_edited'"
            }
        })
    }
}

impl std::error::Error for OutcomeError {}

impl OutcomeReport {
    /// A fact about one event - the id the event was tracked with.
    pub fn event(event_id: impl Into<String>, signal: impl Into<String>) -> Self {
        Self {
            signal: signal.into(),
            event_id: Some(event_id.into()),
            ..Default::default()
        }
    }

    /// A fact about a whole trace.
    pub fn trace(trace_id: impl Into<String>, signal: impl Into<String>) -> Self {
        Self {
            signal: signal.into(),
            trace_id: Some(trace_id.into()),
            ..Default::default()
        }
    }

    pub fn value(mut self, v: Value) -> Self {
        self.value = Some(v);
        self
    }

    pub fn actor(mut self, a: impl Into<String>) -> Self {
        self.actor = Some(a.into());
        self
    }

    /// Takes a [`Timestamp`] or anything that converts into one, such as a `jiff::Timestamp`.
    pub fn observed_at(mut self, at: impl Into<Timestamp>) -> Self {
        self.observed_at = Some(at.into());
        self
    }

    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn project(mut self, p: impl Into<String>) -> Self {
        self.project = Some(p.into());
        self
    }

    /// The wire body, or the reason there is none. `default_project` is the client's own project,
    /// used when the report names none. An `id` is always present: it is the replay key that makes
    /// a retried send a no-op instead of a second row.
    pub fn body(&self, default_project: Option<&str>) -> Result<Value, OutcomeError> {
        let given = |o: &Option<String>| o.as_deref().filter(|s| !s.is_empty()).map(str::to_string);
        let subject = match (given(&self.event_id), given(&self.trace_id)) {
            (Some(_), Some(_)) => return Err(OutcomeError::SubjectAmbiguous),
            (None, None) => return Err(OutcomeError::SubjectRequired),
            (Some(e), None) => format!("event:{e}"),
            (None, Some(t)) => format!("trace:{t}"),
        };
        let signal = self.signal.trim();
        if signal.is_empty() || signal.chars().any(char::is_whitespace) {
            return Err(OutcomeError::SignalInvalid);
        }
        let mut body = json!({
            "id": given(&self.id).unwrap_or_else(lighttrack_core::new_id),
            "subject": subject,
            "signal": signal,
        });
        if let Some(p) = given(&self.project).or_else(|| default_project.map(str::to_string)) {
            if !p.is_empty() {
                body["project_id"] = json!(p);
            }
        }
        if let Some(v) = self.value.as_ref().filter(|v| !v.is_null()) {
            body["value"] = v.clone();
        }
        if let Some(a) = given(&self.actor) {
            body["actor"] = json!(a);
        }
        if let Some(at) = self.observed_at {
            body["observed_at"] = json!(at.to_rfc3339_opts(SecondsFormat::Nanos, true));
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_builds_the_wire_body_and_always_carries_an_id() {
        let at = "2026-12-01T10:00:00Z".parse::<Timestamp>().unwrap();
        let body = OutcomeReport::event("e-1", "thumb")
            .value(json!(0))
            .actor("user-7")
            .observed_at(at)
            .body(Some("p"))
            .unwrap();
        assert_eq!(body["subject"], "event:e-1");
        assert_eq!(body["project_id"], "p");
        assert_eq!(body["value"], 0, "a zero is a value");
        assert_eq!(body["observed_at"], "2026-12-01T10:00:00.000000000Z");
        assert!(body["id"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(body.get("source").is_none(), "the server stamps the door");

        let pinned = OutcomeReport::trace("t-1", "merged").id("o-1");
        assert_eq!(pinned.body(None).unwrap()["id"], "o-1");
    }

    #[test]
    fn a_report_about_nothing_or_two_things_is_refused_by_key() {
        let none = OutcomeReport {
            signal: "merged".into(),
            ..Default::default()
        };
        assert_eq!(none.body(None).unwrap_err().key(), "subject_required");
        let mut both = OutcomeReport::event("e", "merged");
        both.trace_id = Some("t".into());
        assert_eq!(both.body(None).unwrap_err().key(), "subject_ambiguous");
        let blank = OutcomeReport::event("e", "two words");
        assert_eq!(blank.body(None).unwrap_err().key(), "signal_invalid");
    }
}
