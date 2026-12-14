//! What an [`Outcome`](crate::Outcome) is about: an event or a trace, in the wire form
//! `event:<id>` | `trace:<id>`. Apart from `outcome.rs` so the subject grammar — and the one kind it
//! reserves — is one small file.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::outcome::MAX_OUTCOME_TEXT;

/// The subject kind reserved for a later build: an outcome about one tool call.
///
/// Refused by name rather than as an unknown kind, so a generated server that tries it learns the
/// kind is coming and not that it mistyped `trace`.
pub const RESERVED_SUBJECT_KIND: &str = "tool_call";

/// What an [`Outcome`] is about.
///
/// An event id when the caller chose it (the SDKs do), or a trace id when it could not: `lt-gateway`
/// mints the event id per attempt and hands the caller only `x-lighttrack-request-id`, which is the
/// event's `trace_id`. A trace subject resolves to that trace's successful event when a policy is
/// derived, so an outcome may arrive before the event it names — events are emitted asynchronously.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum OutcomeSubject {
    Event(String),
    Trace(String),
}

impl OutcomeSubject {
    /// The stored discriminator column.
    pub fn kind(&self) -> &'static str {
        match self {
            OutcomeSubject::Event(_) => "event",
            OutcomeSubject::Trace(_) => "trace",
        }
    }

    /// The stored id column.
    pub fn id(&self) -> &str {
        match self {
            OutcomeSubject::Event(id) | OutcomeSubject::Trace(id) => id,
        }
    }

    /// Rebuild from the two stored columns. `None` for a kind this binary does not know, so a
    /// newer writer's row is skipped by the caller rather than misfiled as an event.
    pub fn from_parts(kind: &str, id: &str) -> Option<Self> {
        match kind {
            "event" => Some(OutcomeSubject::Event(id.to_string())),
            "trace" => Some(OutcomeSubject::Trace(id.to_string())),
            _ => None,
        }
    }

    /// Parse the wire form `"<kind>:<id>"`. The error is the sentence a caller is shown.
    pub fn parse(s: &str) -> Result<Self, String> {
        let (kind, id) = s
            .split_once(':')
            .map(|(k, i)| (k.trim(), i.trim()))
            .ok_or_else(|| Self::shape_error(s))?;
        if kind == RESERVED_SUBJECT_KIND {
            return Err(format!(
                "subject kind '{RESERVED_SUBJECT_KIND}' is reserved and not accepted yet: an \
                 outcome names 'event:<id>' or 'trace:<id>'. Report feedback on a tool call \
                 against the trace it ran in."
            ));
        }
        if id.is_empty() || id.len() > MAX_OUTCOME_TEXT || id.chars().any(char::is_whitespace) {
            return Err(Self::shape_error(s));
        }
        Self::from_parts(kind, id).ok_or_else(|| Self::shape_error(s))
    }

    fn shape_error(s: &str) -> String {
        format!("unknown subject '{s}'; expected 'event:<id>' or 'trace:<id>'")
    }

    /// The wire form — the inverse of [`OutcomeSubject::parse`].
    pub fn to_wire(&self) -> String {
        format!("{}:{}", self.kind(), self.id())
    }
}

impl Serialize for OutcomeSubject {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_wire())
    }
}

impl<'de> Deserialize<'de> for OutcomeSubject {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        OutcomeSubject::parse(&raw).map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for OutcomeSubject {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "OutcomeSubject".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "'event:<id>' or 'trace:<id>'",
            "pattern": "^(event|trace):\\S+$"
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn subject_round_trips_through_its_stored_columns_and_its_wire_form() {
        for s in [
            OutcomeSubject::Event("e1".into()),
            OutcomeSubject::Trace("t1".into()),
        ] {
            assert_eq!(
                OutcomeSubject::from_parts(s.kind(), s.id()).as_ref(),
                Some(&s)
            );
            assert_eq!(OutcomeSubject::parse(&s.to_wire()).as_ref(), Ok(&s));
            let wire = serde_json::to_value(&s).unwrap();
            assert_eq!(wire, json!(s.to_wire()), "the wire form is one string");
            assert_eq!(serde_json::from_value::<OutcomeSubject>(wire).unwrap(), s);
        }
    }

    /// `tool_call` is reserved, and the refusal has to say so: "unknown subject" would send the
    /// author of a generated server looking for a typo.
    #[test]
    fn the_reserved_subject_kind_is_refused_by_name() {
        let e = OutcomeSubject::parse("tool_call:tc1").expect_err("reserved");
        assert!(e.contains("'tool_call' is reserved"), "{e}");
        assert!(OutcomeSubject::from_parts("tool_call", "tc1").is_none());
        let e = serde_json::from_value::<OutcomeSubject>(json!("tool_call:tc1"))
            .expect_err("reserved")
            .to_string();
        assert!(e.contains("reserved"), "{e}");
    }

    #[test]
    fn a_malformed_subject_is_refused_with_the_two_accepted_shapes() {
        for bad in ["", "event", "event:", "score:s1", "trace: ", "event:a b"] {
            let e = OutcomeSubject::parse(bad).expect_err(bad);
            assert!(e.contains("'event:<id>' or 'trace:<id>'"), "{bad}: {e}");
        }
    }
}
