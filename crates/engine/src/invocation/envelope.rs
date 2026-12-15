//! Reading the `--output-format json` result envelope. Pure functions over a [`Value`] — no
//! process, no I/O — so the parsing every caller depends on is testable without a `claude` on PATH.

use serde_json::Value;

/// The completion text. With `--json-schema` the model's structured answer lands in
/// `structured_output` (an object) — prefer it, serialized, so downstream JSON extraction sees clean
/// JSON; otherwise fall back to the free-text `result`.
pub(crate) fn completion_text(envelope: &Value) -> String {
    if let Some(v) = structured(envelope) {
        return v.to_string();
    }
    envelope
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// The structured answer, when the call asked for one and the CLI returned one.
pub(crate) fn structured(envelope: &Value) -> Option<&Value> {
    envelope.get("structured_output").filter(|v| !v.is_null())
}

/// What a failed call said, for the failure classifier. Stderr when the CLI wrote any; otherwise the
/// envelope's `result`, which is where an error envelope carries its message, so a model the seat
/// will not serve is not reduced to an empty string the classifier cannot read.
pub(crate) fn failure_text(stderr: String, envelope: &Value) -> String {
    if !stderr.is_empty() {
        return stderr;
    }
    envelope
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

/// Total (input, output) tokens from a claude `usage` block (input includes cache read + creation).
pub(crate) fn token_counts(envelope: &Value) -> (Option<u64>, Option<u64>) {
    let usage = envelope.get("usage");
    let input = usage.map(|u| {
        let f = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
        f("input_tokens") + f("cache_read_input_tokens") + f("cache_creation_input_tokens")
    });
    let output = usage.and_then(|u| u.get("output_tokens").and_then(Value::as_u64));
    (input, output)
}

/// Resolve the model name reported in the envelope, falling back to `fallback`.
pub(crate) fn model_of(envelope: &Value, fallback: &str) -> String {
    envelope
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn completion_text_prefers_the_structured_answer() {
        let env = json!({ "result": "prose", "structured_output": { "score": 1 } });
        assert_eq!(completion_text(&env), "{\"score\":1}");
        assert_eq!(structured(&env), Some(&json!({ "score": 1 })));

        let env = json!({ "result": "prose", "structured_output": Value::Null });
        assert_eq!(completion_text(&env), "prose");
        assert!(structured(&env).is_none());

        assert_eq!(completion_text(&json!({})), "");
    }

    #[test]
    fn token_counts_fold_the_cache_buckets_into_input() {
        let env = json!({ "usage": {
            "input_tokens": 10, "cache_read_input_tokens": 5,
            "cache_creation_input_tokens": 2, "output_tokens": 7
        }});
        assert_eq!(token_counts(&env), (Some(17), Some(7)));
        assert_eq!(token_counts(&json!({ "usage": {} })), (Some(0), None));
        assert_eq!(token_counts(&json!({})), (None, None));
    }

    #[test]
    fn a_failure_with_no_stderr_is_read_from_the_error_envelope() {
        let env =
            json!({ "is_error": true, "result": "There's an issue with the selected model (x)." });
        assert_eq!(
            failure_text(String::new(), &env),
            "There's an issue with the selected model (x)."
        );
        assert_eq!(failure_text("usage limit".into(), &env), "usage limit");
        assert_eq!(failure_text(String::new(), &json!({})), "");
    }

    #[test]
    fn model_of_falls_back_to_the_requested_model() {
        assert_eq!(
            model_of(&json!({ "model": "claude-x" }), "haiku"),
            "claude-x"
        );
        assert_eq!(model_of(&json!({}), "haiku"), "haiku");
    }
}
