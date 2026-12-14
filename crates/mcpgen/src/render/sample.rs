//! A value that satisfies a schema, for the rendered tests: the arguments of a valid call, and an
//! upstream answer that passes the output schema. Deterministic and minimal (required fields only),
//! so a sample that stops passing means the schema changed, not the dice.

use serde_json::{json, Map, Value};

/// A minimal valid instance of `schema`.
pub(crate) fn sample(schema: &Value) -> Value {
    let Some(o) = schema.as_object() else {
        return Value::Null;
    };
    if let Some(v) = o.get("const") {
        return v.clone();
    }
    if let Some(v) = o
        .get("examples")
        .and_then(Value::as_array)
        .and_then(|e| e.first())
    {
        return v.clone();
    }
    if let Some(v) = o
        .get("enum")
        .and_then(Value::as_array)
        .and_then(|e| e.first())
    {
        return v.clone();
    }
    if let Some(first) = o
        .get("anyOf")
        .or_else(|| o.get("oneOf"))
        .or_else(|| o.get("allOf"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        return sample(first);
    }
    let t = match o.get("type") {
        Some(Value::String(t)) => t.as_str(),
        Some(Value::Array(ts)) => ts
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .unwrap_or("null"),
        _ if o.contains_key("properties") => "object",
        _ => return Value::Null,
    };
    match t {
        "string" => string(o),
        "integer" => json!(number(o).ceil() as i64),
        "number" => json!(number(o)),
        "boolean" => json!(true),
        "array" => {
            let n = o
                .get("minItems")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .max(1) as usize;
            let item = o.get("items").map_or(Value::Null, sample);
            Value::Array(vec![item; n])
        }
        "object" => object(o),
        _ => Value::Null,
    }
}

fn string(o: &Map<String, Value>) -> Value {
    let base = match o.get("format").and_then(Value::as_str) {
        Some("date-time") => "2026-01-01T00:00:00Z",
        Some("date") => "2026-01-01",
        Some("email") => "user@example.com",
        Some("uri" | "url") => "https://example.com/",
        Some("uuid") => "00000000-0000-4000-8000-000000000000",
        _ => "example",
    };
    let mut s = base.to_string();
    let min = o.get("minLength").and_then(Value::as_u64).unwrap_or(0) as usize;
    while s.chars().count() < min {
        s.push('x');
    }
    if let Some(max) = o.get("maxLength").and_then(Value::as_u64) {
        s = s.chars().take(max as usize).collect();
    }
    Value::String(s)
}

/// The lowest allowed value, else 1 when the range allows it.
fn number(o: &Map<String, Value>) -> f64 {
    let f = |k: &str| o.get(k).and_then(Value::as_f64);
    if let Some(m) = f("minimum") {
        return m;
    }
    if let Some(m) = f("exclusiveMinimum") {
        return m + 1.0;
    }
    match f("maximum").or_else(|| f("exclusiveMaximum").map(|m| m - 1.0)) {
        Some(max) if max < 1.0 => max,
        _ => 1.0,
    }
}

fn object(o: &Map<String, Value>) -> Value {
    let props = o.get("properties").and_then(Value::as_object);
    let required = o
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let mut out = Map::new();
    for k in required {
        let v = props.and_then(|p| p.get(k)).map_or(Value::Null, sample);
        out.insert(k.to_string(), v);
    }
    Value::Object(out)
}

/// Arguments the input schema must refuse, built from a valid call: an unknown key when extras are
/// forbidden, else a missing required field, else a wrongly-typed one. `None` when the schema
/// accepts anything.
pub(crate) fn invalid(input: &Value, valid: &Value) -> Option<Value> {
    let o = input.as_object()?;
    let mut args = valid.as_object().cloned().unwrap_or_default();
    if o.get("additionalProperties") == Some(&Value::Bool(false)) {
        args.insert("not_an_argument".into(), json!(true));
        return Some(Value::Object(args));
    }
    if let Some(r) = o
        .get("required")
        .and_then(Value::as_array)
        .and_then(|r| r.first())
        .and_then(Value::as_str)
    {
        args.remove(r);
        return Some(Value::Object(args));
    }
    let (k, schema) = o.get("properties")?.as_object()?.iter().find(|(_, s)| {
        matches!(
            s.get("type").and_then(Value::as_str),
            Some("string" | "integer" | "number" | "boolean")
        )
    })?;
    let wrong = match schema.get("type").and_then(Value::as_str) {
        Some("string") => json!(12345),
        _ => json!("not-a-value"),
    };
    args.insert(k.clone(), wrong);
    Some(Value::Object(args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_samples_respect_bounds_formats_and_required() {
        let s = json!({
            "type": "object", "required": ["id", "n", "when", "tags", "kind"],
            "properties": {
                "id": {"type": "string", "minLength": 9},
                "n": {"type": "integer", "minimum": 5},
                "when": {"type": "string", "format": "date-time"},
                "tags": {"type": "array", "items": {"type": "string"}},
                "kind": {"enum": ["a", "b"]},
                "optional": {"type": "string"}
            }
        });
        assert_eq!(
            sample(&s),
            json!({"id": "examplexx", "n": 5, "when": "2026-01-01T00:00:00Z", "tags": ["example"], "kind": "a"})
        );
        assert_eq!(sample(&json!({"type": "number", "maximum": 0})), json!(0.0));
        assert_eq!(sample(&json!({"type": ["integer", "null"]})), json!(1));
    }

    #[test]
    fn invalid_arguments_by_schema_shape() {
        let strict = json!({"type": "object", "additionalProperties": false, "properties": {}});
        assert_eq!(
            invalid(&strict, &json!({})),
            Some(json!({"not_an_argument": true}))
        );
        let req =
            json!({"type": "object", "required": ["a"], "properties": {"a": {"type": "string"}}});
        assert_eq!(invalid(&req, &json!({"a": "x"})), Some(json!({})));
        let typed = json!({"type": "object", "properties": {"n": {"type": "integer"}}});
        assert_eq!(
            invalid(&typed, &json!({})),
            Some(json!({"n": "not-a-value"}))
        );
        assert_eq!(invalid(&json!({"type": "object"}), &json!({})), None);
    }
}
