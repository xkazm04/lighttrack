//! "Not reported" is not "zero": the marker that keeps an unmeasured token count distinguishable
//! from a measured `0`.
//!
//! `TokenUsage.input` / `output` are plain `u64` columns, so an event whose sender never counted
//! tokens (an OTLP span without `gen_ai.usage.*`, an SDK that could not read the provider's usage
//! block, a crash-journal recovery) is stored with `0` — identical, in the columns, to a call that
//! really used no tokens. Rather than widen every backend's schema, the fact rides in
//! `metadata.lt_usage_unreported` as a list of the missing fields (`"input"`, `"output"`), exactly
//! the shape the Python/TypeScript SDKs already emit. `metadata` is carried unchanged by every store
//! backend, so parity is free and no migration is needed.
//!
//! The ingest boundary is the only writer of the *canonical* marker ([`merge`]): it unions what the
//! sender declared with what it observed to be absent, drops anything that is not a known field, and
//! removes a field the sender also gave a non-zero count for (a measurement beats a marker). A wire
//! event that simply carries `0` is a measured zero and is left alone — old clients keep their
//! meaning.

use serde_json::Value;

use crate::event::LlmEvent;

/// The metadata key carrying the list of unreported usage fields.
pub const USAGE_UNREPORTED_KEY: &str = "lt_usage_unreported";

/// `metadata.cost_source` for a cost priced from the book over a usage record with unreported
/// fields: only the measured side was priced, so the figure is a **floor**, never plain `book`.
pub const COST_SOURCE_BOOK_PARTIAL: &str = "book_partial";

const FIELDS: [&str; 2] = ["input", "output"];

/// The usage fields this event's sender did not report, in canonical order. Empty for a fully
/// measured (or pre-marker) event.
pub fn unreported(ev: &LlmEvent) -> Vec<&'static str> {
    let listed = ev
        .metadata
        .get(USAGE_UNREPORTED_KEY)
        .and_then(Value::as_array);
    FIELDS
        .into_iter()
        .filter(|f| listed.is_some_and(|l| l.iter().any(|v| v.as_str() == Some(f))))
        .collect()
}

/// Union `absent` (fields the ingest door saw missing) into the event's marker and canonicalize it.
/// Pass `&[]` to only canonicalize what the client declared.
pub fn merge(ev: &mut LlmEvent, absent: &[&str]) {
    let declared = unreported(ev);
    let fields: Vec<&'static str> = FIELDS
        .into_iter()
        .filter(|f| declared.contains(f) || absent.contains(f))
        .filter(|f| count_of(ev, f) == 0)
        .collect();
    let value = Value::Array(
        fields
            .iter()
            .map(|f| Value::String((*f).to_string()))
            .collect(),
    );
    match &mut ev.metadata {
        Value::Object(m) => {
            if fields.is_empty() {
                m.remove(USAGE_UNREPORTED_KEY);
            } else {
                m.insert(USAGE_UNREPORTED_KEY.to_string(), value);
            }
        }
        // Null metadata can carry the marker; a client-owned scalar/array cannot, and is left alone
        // rather than clobbered (same rule as the other server-owned keys).
        v @ Value::Null if !fields.is_empty() => {
            *v = Value::Object(
                [(USAGE_UNREPORTED_KEY.to_string(), value)]
                    .into_iter()
                    .collect(),
            )
        }
        _ => {}
    }
}

fn count_of(ev: &LlmEvent, field: &str) -> u64 {
    match field {
        "input" => ev.usage.input,
        _ => ev.usage.output,
    }
}

/// Which of `input` / `output` a raw wire `usage` value does not carry (missing key, JSON null, or
/// the whole object absent). An explicit `0` is present.
pub fn absent_in_wire(raw_event: &Value) -> Vec<&'static str> {
    let usage = raw_event.get("usage").and_then(Value::as_object);
    FIELDS
        .into_iter()
        .filter(|f| usage.is_none_or(|u| u.get(*f).is_none_or(Value::is_null)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(v: Value) -> LlmEvent {
        let mut base = json!({ "provider": "openai", "model": "gpt-4o" });
        base.as_object_mut()
            .unwrap()
            .extend(v.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn wire_absence_is_missing_key_null_or_no_usage_but_never_an_explicit_zero() {
        assert_eq!(absent_in_wire(&json!({})), ["input", "output"]);
        assert_eq!(absent_in_wire(&json!({"usage": {"output": 3}})), ["input"]);
        assert_eq!(
            absent_in_wire(&json!({"usage": {"input": null, "output": 0}})),
            ["input"]
        );
        assert!(absent_in_wire(&json!({"usage": {"input": 0, "output": 0}})).is_empty());
    }

    #[test]
    fn merge_unions_declared_and_observed_and_lets_a_measurement_win() {
        let mut e = ev(json!({
            "usage": { "input": 9 },
            "metadata": { "lt_usage_unreported": ["output", "input", "bogus"] }
        }));
        merge(&mut e, &[]);
        assert_eq!(e.metadata[USAGE_UNREPORTED_KEY], json!(["output"]));
        merge(&mut e, &["input"]);
        assert_eq!(
            e.metadata[USAGE_UNREPORTED_KEY],
            json!(["output"]),
            "input=9 is a measurement; an 'absent' claim cannot override it"
        );
    }

    #[test]
    fn merge_creates_the_marker_on_null_metadata_and_clears_an_empty_one() {
        let mut e = ev(json!({}));
        merge(&mut e, &["input", "output"]);
        assert_eq!(e.metadata[USAGE_UNREPORTED_KEY], json!(["input", "output"]));
        let mut z = ev(json!({ "metadata": { "lt_usage_unreported": [], "k": 1 } }));
        merge(&mut z, &[]);
        assert_eq!(z.metadata, json!({ "k": 1 }));
        assert!(unreported(&z).is_empty());
    }
}
