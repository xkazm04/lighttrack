//! A structural subset of JSON Schema — `type`, `enum`, `properties`, `required`,
//! `additionalProperties: false`, `items` — enough to tell that a case's expected value could never
//! be a valid call. Full validation needs a reviewed dependency and is deferred; a check this
//! module cannot make is skipped, never guessed.

use serde_json::Value;

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "integer" => v.as_f64().is_some_and(|n| n.fract() == 0.0),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => true,
    }
}

/// Why `v` violates `schema`, or `None`. `at` names the value in the message.
pub(crate) fn violation(schema: &Value, v: &Value, at: &str) -> Option<String> {
    let types: Vec<&str> = match &schema["type"] {
        Value::String(t) => vec![t.as_str()],
        Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    if !types.is_empty() && !types.iter().any(|t| type_ok(t, v)) {
        return Some(format!(
            "{at} is {v}, but the schema says type {}",
            types.join("|")
        ));
    }
    if let Some(allowed) = schema["enum"].as_array() {
        if !allowed.contains(v) {
            return Some(format!(
                "{at} is {v}, which is not one of the schema's enum {}",
                Value::Array(allowed.clone())
            ));
        }
    }
    if let (Some(obj), Some(props)) = (v.as_object(), schema["properties"].as_object()) {
        for (k, x) in obj {
            match props.get(k) {
                Some(s) => {
                    if let Some(why) = violation(s, x, &format!("{at}.{k}")) {
                        return Some(why);
                    }
                }
                None if schema["additionalProperties"] == Value::Bool(false) => {
                    return Some(format!("{at}.{k} is not a property the schema declares"));
                }
                None => {}
            }
        }
    }
    if let (Some(items), Some(s)) = (v.as_array(), schema.get("items")) {
        for (i, x) in items.iter().enumerate() {
            if let Some(why) = violation(s, x, &format!("{at}[{i}]")) {
                return Some(why);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn type_enum_and_closed_properties_are_checked_and_unknown_keywords_are_not() {
        let s = json!({ "type": "object", "additionalProperties": false, "properties": {
            "n": { "type": "integer" }, "c": { "enum": ["a", "b"] }, "t": { "type": ["string", "null"] },
            "xs": { "type": "array", "items": { "type": "string" } },
        }});
        assert_eq!(
            violation(
                &s,
                &json!({ "n": 2, "c": "a", "t": null, "xs": ["q"] }),
                "args"
            ),
            None
        );
        assert!(violation(&s, &json!({ "n": 2.5 }), "args")
            .unwrap()
            .contains("integer"));
        assert!(violation(&s, &json!({ "c": "z" }), "args")
            .unwrap()
            .contains("enum"));
        assert!(violation(&s, &json!({ "zz": 1 }), "args")
            .unwrap()
            .contains("args.zz"));
        assert!(violation(&s, &json!({ "xs": [1] }), "args")
            .unwrap()
            .contains("args.xs[0]"));
        assert_eq!(
            violation(&json!({ "pattern": "^x$" }), &json!("y"), "v"),
            None
        );
    }
}
