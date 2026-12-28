//! What a JSON value is, and how it reads as text: the questions [`super::entries`] asks of every
//! value it walks.

use serde_json::{Map, Value};

use super::entries::NOISE;

/// Longest unbroken run of base64 kept inside a JSON part. An image is not text, and one would
/// take the whole length limit from the conversation around it.
const MAX_BINARY: usize = 1_000;

/// The provider's own word that the answer stopped at a length limit, on the output or in the
/// event's metadata (where the OpenTelemetry door keeps `finish_reasons`).
pub(super) fn cut_off(e: &crate::LlmEvent) -> bool {
    const KEYS: &[&str] = &[
        "finish_reason",
        "finish_reasons",
        "finishReason",
        "stop_reason",
        "stopReason",
        "done_reason",
    ];
    fn limit(v: &Value) -> bool {
        match v {
            Value::String(s) => matches!(
                s.to_ascii_lowercase().as_str(),
                "length" | "max_tokens" | "max_output_tokens" | "model_length"
            ),
            Value::Array(a) => a.iter().any(limit),
            _ => false,
        }
    }
    /// Envelope levels only: a tool argument named `stop_reason` is content.
    fn scan(v: &Value, depth: usize) -> bool {
        match v {
            Value::Object(o) => o.iter().any(|(k, v)| {
                KEYS.contains(&k.as_str()) && limit(v) || depth > 0 && scan(v, depth - 1)
            }),
            Value::Array(a) => depth > 0 && a.iter().any(|v| scan(v, depth - 1)),
            _ => false,
        }
    }
    let output = e.output.as_ref().is_some_and(|v| match v.as_str() {
        Some(s) => encoded(s).is_some_and(|v| scan(&v, 2)),
        None => scan(v, 2),
    });
    output || scan(&e.metadata, 1)
}

/// `true` for an element a conversation array may hold.
pub(super) fn is_item(v: &Value) -> bool {
    let Some(o) = v.as_object() else { return false };
    const KEYS: &[&str] = &["functionCall", "functionResponse"];
    const TYPES: &[&str] = &[
        "text",
        "input_text",
        "output_text",
        "thinking",
        "tool_use",
        "tool_call",
        "tool-call",
        "tool_result",
        "tool-result",
        "tool_call_response",
        "function_call",
        "function_call_output",
        "message",
    ];
    let kind = o.get("type").and_then(Value::as_str).unwrap_or("");
    o.get("role").is_some_and(Value::is_string)
        || KEYS.iter().any(|k| o.contains_key(*k))
        || TYPES.contains(&kind)
        || matches!(kind, "human" | "ai" | "system" | "tool") && o.contains_key("content")
        || o.len() == 1 && o.get("text").is_some_and(Value::is_string)
}

/// One of a response's alternatives: OpenAI `choices[]`, Gemini `candidates[]`.
pub(super) fn is_answer(v: &Value) -> bool {
    v.get("message").or_else(|| v.get("content")).is_some()
}

/// A conversation that was logged as a JSON string, as OpenTelemetry attributes are.
pub(super) fn encoded(s: &str) -> Option<Value> {
    let t = s.trim_start();
    if !(t.starts_with('[') || t.starts_with('{')) {
        return None;
    }
    let v: Value = serde_json::from_str(t).ok()?;
    let holds_items = |v: Option<&Value>| {
        v.and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(is_item))
    };
    let conversation = holds_items(Some(&v))
        || ["messages", "contents", "content", "parts", "output"]
            .iter()
            .any(|k| holds_items(v.get(k)))
        || v.get("role").is_some_and(Value::is_string);
    conversation.then_some(v)
}

pub(super) fn speaker(role: &str) -> String {
    match role {
        "model" | "ai" => "assistant",
        "human" => "user",
        "developer" => "system",
        "function" => "tool",
        other => other,
    }
    .to_string()
}

pub(super) fn first_str<'a>(
    o: &'a Map<String, Value>,
    keys: &[&'static str],
) -> Option<(&'static str, &'a str)> {
    keys.iter()
        .find_map(|k| o.get(*k).and_then(Value::as_str).map(|s| (*k, s)))
}

/// Arguments as compact JSON, whether they were stored as an object or as a JSON string.
pub(super) fn arguments(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(parsed) => parsed.to_string(),
            Err(_) => s.clone(),
        },
        _ => v.to_string(),
    }
}

pub(super) fn result_text(v: &Value) -> String {
    let block = |b: &Value| match b {
        Value::String(s) => s.clone(),
        Value::Object(o) if o.keys().all(|k| k == "text" || NOISE.contains(&k.as_str())) => {
            match o.get("text").and_then(Value::as_str) {
                Some(s) => s.to_string(),
                None => elided(b).to_string(),
            }
        }
        _ => elided(b).to_string(),
    };
    match v {
        Value::Null => String::new(),
        Value::Array(items) if items.iter().any(is_item) => {
            items.iter().map(block).collect::<Vec<_>>().join("\n")
        }
        _ => block(v),
    }
}

pub(super) fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

/// `v` with long base64 replaced by its size and fingerprint: two different images still read as
/// two different values.
pub(super) fn elided(v: &Value) -> Value {
    match v {
        Value::String(s) if is_binary(s) => Value::String(format!(
            "[{} characters of binary data, {}]",
            s.len(),
            crate::trace::fingerprint(&[s])
        )),
        Value::Array(a) => Value::Array(a.iter().map(elided).collect()),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), elided(v))).collect(),
        _ => v.clone(),
    }
}

pub(super) fn is_binary(s: &str) -> bool {
    s.len() > MAX_BINARY
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=-_:;,.".contains(&b))
}
