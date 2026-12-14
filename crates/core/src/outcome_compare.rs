//! The reference comparator: does a served answer match what the world recorded? (M32)
//!
//! One typed vocabulary — `normalized_equal` and `member_of` over RFC 6901 pointers — used in
//! three places that must not disagree: deriving a label from an outcome, scoring both arms of a
//! replay against the same reference, and proving that a mined case fails on the answer that
//! caused it. Pure, so all three are the same function.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How one field of the answer is compared with one field of the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompareOp {
    /// Equal after normalization: strings trimmed, lower-cased and whitespace-collapsed; arrays
    /// and objects compared member by member under the same rule.
    NormalizedEqual,
    /// The answer's value is one of the reference's values. The reference field is an array; a
    /// scalar there is read as a set of one.
    MemberOf,
}

/// One comparison. Both pointers are RFC 6901 (`""` is the whole document, `/kind` a field).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Comparator {
    /// Into the served answer, read as JSON (see [`answer_json`]).
    pub answer_ptr: String,
    /// Into the outcome's `value`.
    pub ref_ptr: String,
    pub op: CompareOp,
}

impl Comparator {
    pub fn validate(&self) -> Result<(), String> {
        for (what, p) in [("answer_ptr", &self.answer_ptr), ("ref_ptr", &self.ref_ptr)] {
            if !(p.is_empty() || p.starts_with('/')) {
                return Err(format!(
                    "{what} '{p}' is not an RFC 6901 pointer: use \"\" for the whole document or \
                     a path starting with '/'"
                ));
            }
        }
        Ok(())
    }
}

/// The served answer as JSON. An event's output is whatever the application stored: already
/// structured, or the model's text. Text that *is* JSON (bare, or inside one Markdown code fence)
/// is parsed, because that is what a structured-output call stores; anything else is the string
/// itself, so a `""` pointer still compares whole answers.
pub fn answer_json(output: &Value) -> Value {
    let Value::String(text) = output else {
        return output.clone();
    };
    let t = text.trim();
    let unfenced = t
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix("```"))
        .map(|inner| match inner.split_once('\n') {
            // The opening fence's info string (`json`) is not part of the document.
            Some((info, body)) if !info.trim_start().starts_with(['{', '[']) => body,
            _ => inner,
        })
        .unwrap_or(t);
    match serde_json::from_str::<Value>(unfenced.trim()) {
        Ok(v @ (Value::Object(_) | Value::Array(_))) => v,
        _ => output.clone(),
    }
}

fn normalize_str(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Structural equality under string normalization.
fn normalized_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => normalize_str(x) == normalize_str(y),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| normalized_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| normalized_eq(v, w)))
        }
        _ => a == b,
    }
}

/// Does `answer` match `reference` under every comparator?
///
/// `Ok(false)` when the answer lacks a compared field or holds another value: that is a wrong
/// answer. `Err` when the **reference** lacks a compared field: the observation cannot decide
/// this answer either way, and a caller counts it as unusable rather than guessing a fail. An
/// empty comparator list is an error for the same reason — it would pass everything.
pub fn compare(
    comparators: &[Comparator],
    answer: &Value,
    reference: &Value,
) -> Result<bool, String> {
    if comparators.is_empty() {
        return Err("no comparators: nothing says how the answer is compared".into());
    }
    let mut all = true;
    for c in comparators {
        let want = reference
            .pointer(&c.ref_ptr)
            .ok_or_else(|| format!("the reference has nothing at '{}'", c.ref_ptr))?;
        let Some(got) = answer.pointer(&c.answer_ptr) else {
            all = false;
            continue;
        };
        let holds = match c.op {
            CompareOp::NormalizedEqual => normalized_eq(got, want),
            CompareOp::MemberOf => match want {
                Value::Array(items) => items.iter().any(|w| normalized_eq(got, w)),
                scalar => normalized_eq(got, scalar),
            },
        };
        all &= holds;
    }
    Ok(all)
}

/// `v` as compact JSON with object keys sorted at every level, so the same reference always
/// produces the same bytes — it is stored in a label's `note` and compared on replay.
pub fn canonical_json(v: &Value) -> String {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                Value::Object(
                    keys.into_iter()
                        .map(|k| (k.clone(), sorted(&m[k])))
                        .collect(),
                )
            }
            Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_string(&sorted(v)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn triage() -> Vec<Comparator> {
        vec![
            Comparator {
                answer_ptr: "/kind".into(),
                ref_ptr: "/kind".into(),
                op: CompareOp::NormalizedEqual,
            },
            Comparator {
                answer_ptr: "/sig".into(),
                ref_ptr: "/sigs".into(),
                op: CompareOp::MemberOf,
            },
        ]
    }

    #[test]
    fn every_comparator_must_hold() {
        let reference = json!({ "kind": "bug", "sigs": ["node", "scheduling"] });
        let ok = |a: Value| compare(&triage(), &a, &reference);
        assert_eq!(ok(json!({ "kind": " Bug ", "sig": "node" })), Ok(true));
        assert_eq!(ok(json!({ "kind": "bug", "sig": "network" })), Ok(false));
        assert_eq!(ok(json!({ "kind": "feature", "sig": "node" })), Ok(false));
        // A missing answer field is a wrong answer, not an error.
        assert_eq!(ok(json!({ "kind": "bug" })), Ok(false));
        assert_eq!(ok(json!("not an object")), Ok(false));
    }

    /// A reference that cannot decide is an error, never a silent fail.
    #[test]
    fn a_reference_without_the_compared_field_is_unusable() {
        let e = compare(
            &triage(),
            &json!({ "kind": "bug", "sig": "node" }),
            &json!({ "kind": "bug" }),
        );
        assert!(e.is_err_and(|m| m.contains("/sigs")));
        assert!(compare(&[], &json!(1), &json!(1)).is_err());
    }

    #[test]
    fn member_of_reads_a_scalar_reference_as_a_set_of_one() {
        let c = [Comparator {
            answer_ptr: "".into(),
            ref_ptr: "/accepted".into(),
            op: CompareOp::MemberOf,
        }];
        assert_eq!(
            compare(&c, &json!("Yes"), &json!({ "accepted": "yes" })),
            Ok(true)
        );
        assert_eq!(
            compare(&c, &json!("no"), &json!({ "accepted": ["yes", "maybe"] })),
            Ok(false)
        );
    }

    #[test]
    fn a_text_answer_that_is_json_is_read_as_json() {
        let want = json!({ "kind": "bug" });
        assert_eq!(answer_json(&json!("{\"kind\": \"bug\"}")), want);
        assert_eq!(
            answer_json(&json!("```json\n{\"kind\": \"bug\"}\n```")),
            want
        );
        assert_eq!(answer_json(&want), want);
        // Prose stays the string it is, and a bare JSON scalar is not promoted out of its string.
        assert_eq!(answer_json(&json!("it is a bug")), json!("it is a bug"));
        assert_eq!(answer_json(&json!("42")), json!("42"));
    }

    #[test]
    fn canonical_json_does_not_depend_on_key_order() {
        let a: Value = serde_json::from_str(r#"{"b":[{"y":1,"x":2}],"a":"z"}"#).expect("json");
        let b: Value = serde_json::from_str(r#"{"a":"z","b":[{"x":2,"y":1}]}"#).expect("json");
        assert_eq!(canonical_json(&a), canonical_json(&b));
        assert_eq!(canonical_json(&a), r#"{"a":"z","b":[{"x":2,"y":1}]}"#);
    }
}
