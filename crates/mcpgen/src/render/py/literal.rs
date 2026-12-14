//! Python source literals for JSON values, and the identifier rules the template relies on.

use serde_json::Value;

/// A Python string literal. JSON's string syntax is valid Python as long as `/` is not escaped,
/// which serde_json never does.
pub(crate) fn py_str(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

/// `v` as a Python literal, laid out like `json.dumps(indent=4)` with trailing commas: an object
/// or array of containers spans lines from `indent`; an array of scalars stays on one line.
pub(crate) fn lit(v: &Value, indent: usize) -> String {
    let pad = " ".repeat(indent + 4);
    let close = " ".repeat(indent);
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => py_str(s),
        Value::Array(items) if items.is_empty() => "[]".into(),
        Value::Array(items) if items.iter().all(|x| !x.is_object() && !x.is_array()) => {
            let inner: Vec<String> = items.iter().map(|x| lit(x, indent)).collect();
            format!("[{}]", inner.join(", "))
        }
        Value::Array(items) => {
            let inner: String = items
                .iter()
                .map(|x| format!("{pad}{},\n", lit(x, indent + 4)))
                .collect();
            format!("[\n{inner}{close}]")
        }
        Value::Object(map) if map.is_empty() => "{}".into(),
        Value::Object(map) => {
            let inner: String = map
                .iter()
                .map(|(k, x)| format!("{pad}{}: {},\n", py_str(k), lit(x, indent + 4)))
                .collect();
            format!("{{\n{inner}{close}}}")
        }
    }
}

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

pub(crate) fn is_keyword(s: &str) -> bool {
    KEYWORDS.contains(&s)
}

/// An argument name the template can take as a keyword parameter: an ASCII identifier that is not
/// a keyword and does not start with `_` (`MCPServer` refuses those).
pub(crate) fn is_parameter_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !is_keyword(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn literals_are_python() {
        assert_eq!(lit(&json!(null), 0), "None");
        assert_eq!(
            lit(&json!([true, 1, 2.5, "a\"b"]), 0),
            "[True, 1, 2.5, \"a\\\"b\"]"
        );
        assert_eq!(
            lit(&json!({"a": {"b": []}, "c": [{"d": false}]}), 0),
            "{\n    \"a\": {\n        \"b\": [],\n    },\n    \"c\": [\n        {\n            \"d\": False,\n        },\n    ],\n}"
        );
        assert_eq!(py_str("é\n"), "\"é\\n\"");
    }

    #[test]
    fn parameter_names() {
        assert!(is_parameter_name("pet_id"));
        assert!(!is_parameter_name("pet-id"));
        assert!(!is_parameter_name("from"));
        assert!(!is_parameter_name("_x"));
        assert!(!is_parameter_name("1x"));
    }
}
