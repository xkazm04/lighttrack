//! What a tool-use case expects, and what a candidate actually called.
//!
//! A case's `expected` is [`ExpectedCalls`], stored as compact JSON text in the existing
//! `BenchmarkCase.expected` field. A candidate from a tool-bearing target is rendered as
//! `{"tool_calls":[{"name","arguments"}],"content"}` ([`CandidateCalls`]) and stored in
//! `detail.candidate` like any other answer. The `tool_call` rubric kind compares the two.
//!
//! An argument constraint is an object with exactly one operator. `any` is a *declared* lack of
//! constraint: it is accepted, and `lt-runner spec check` reports it as blindness rather than letting
//! it hide.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Whether the expected calls must appear in order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallOrder {
    #[default]
    Any,
    Exact,
}

/// What to do about calls beyond the expected ones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtraPolicy {
    #[default]
    Forbid,
    Allow,
}

/// A numeric interval; either end may be open.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ArgRange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

/// One argument's constraint: exactly one operator, plus an optional `example` (the value a
/// synthesised known-good call uses when the operator does not imply one) and `ci` (compare text
/// case-insensitively).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ArgConstraint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eq: Option<Value>,
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    pub one_of: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<ArgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub present: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub any: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ci: bool,
}

/// A constraint's one operator, borrowed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ArgOp<'a> {
    Eq(&'a Value),
    In(&'a [Value]),
    Regex(&'a str),
    Range(&'a ArgRange),
    Contains(&'a str),
    Present,
    Any,
}

impl ArgOp<'_> {
    pub fn name(&self) -> &'static str {
        match self {
            ArgOp::Eq(_) => "eq",
            ArgOp::In(_) => "in",
            ArgOp::Regex(_) => "regex",
            ArgOp::Range(_) => "range",
            ArgOp::Contains(_) => "contains",
            ArgOp::Present => "present",
            ArgOp::Any => "any",
        }
    }
}

impl ArgConstraint {
    /// The single operator, or why the constraint is malformed (none, or more than one).
    pub fn op(&self) -> Result<ArgOp<'_>, String> {
        let mut ops = Vec::new();
        if let Some(v) = &self.eq {
            ops.push(ArgOp::Eq(v));
        }
        if let Some(v) = &self.one_of {
            ops.push(ArgOp::In(v));
        }
        if let Some(v) = &self.regex {
            ops.push(ArgOp::Regex(v));
        }
        if let Some(v) = &self.range {
            ops.push(ArgOp::Range(v));
        }
        if let Some(v) = &self.contains {
            ops.push(ArgOp::Contains(v));
        }
        if self.present == Some(true) {
            ops.push(ArgOp::Present);
        }
        if self.any == Some(true) {
            ops.push(ArgOp::Any);
        }
        match ops.as_slice() {
            [one] => Ok(*one),
            [] => Err("no operator (one of eq, in, regex, range, contains, present, any)".into()),
            many => Err(format!(
                "{} operators ({}); give exactly one",
                many.len(),
                many.iter().map(ArgOp::name).collect::<Vec<_>>().join(", ")
            )),
        }
    }

    /// Does the constraint actually constrain? `any` does not.
    pub fn constrains(&self) -> bool {
        !matches!(self.op(), Ok(ArgOp::Any))
    }
}

/// One call the case expects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpectedCall {
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub args: BTreeMap<String, ArgConstraint>,
}

/// A tool-use case's reference: the calls a correct answer makes. Empty `calls` is a negative case
/// (no tool should be called).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExpectedCalls {
    pub calls: Vec<ExpectedCall>,
    #[serde(default, skip_serializing_if = "is_default_order")]
    pub order: CallOrder,
    #[serde(default, skip_serializing_if = "is_default_extra")]
    pub extra: ExtraPolicy,
}

fn is_default_order(o: &CallOrder) -> bool {
    *o == CallOrder::Any
}

fn is_default_extra(e: &ExtraPolicy) -> bool {
    *e == ExtraPolicy::Forbid
}

impl ExpectedCalls {
    /// Parse a case's `expected` text. `Err` is an operator error (not JSON, wrong shape, a
    /// malformed constraint), never a candidate's failure.
    pub fn parse(text: &str) -> Result<ExpectedCalls, String> {
        let e: ExpectedCalls = serde_json::from_str(text.trim())
            .map_err(|e| format!("`expected` is not a tool-call expectation ({e})"))?;
        for c in &e.calls {
            for (arg, con) in &c.args {
                con.op()
                    .map_err(|why| format!("expected call `{}` arg `{arg}`: {why}", c.name))?;
                if let Some(r) = &con.regex {
                    if r.is_empty() {
                        return Err(format!(
                            "expected call `{}` arg `{arg}`: empty regex",
                            c.name
                        ));
                    }
                }
            }
        }
        Ok(e)
    }

    pub fn is_negative(&self) -> bool {
        self.calls.is_empty()
    }
}

/// One call a candidate made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateCall {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

/// A rendered tool-bearing candidate: the calls, plus any text the model wrote beside them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CandidateCalls {
    #[serde(default)]
    pub tool_calls: Vec<CandidateCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

impl CandidateCalls {
    /// Parse a stored candidate. Arguments given as a JSON *string* (OpenAI's wire form) are
    /// decoded; an undecodable string stays a string, which no object constraint will match.
    pub fn parse(text: &str) -> Result<CandidateCalls, String> {
        let mut c: CandidateCalls = serde_json::from_str(text.trim())
            .map_err(|e| format!("the candidate is not a rendered tool-call answer ({e})"))?;
        for call in &mut c.tool_calls {
            if let Value::String(s) = &call.arguments {
                if let Ok(v) = serde_json::from_str::<Value>(s) {
                    call.arguments = v;
                }
            }
            if call.arguments.is_null() {
                call.arguments = Value::Object(Default::default());
            }
        }
        Ok(c)
    }

    /// The compact text stored as the candidate.
    pub fn render(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{\"tool_calls\":[]}".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_expectation_round_trips_and_defaults_stay_off_the_wire() {
        let src = json!({ "calls": [{ "name": "pets_find",
            "args": { "status": { "in": ["available", "pending"] }, "limit": { "any": true } } }] });
        let e = ExpectedCalls::parse(&src.to_string()).unwrap();
        assert_eq!(e.order, CallOrder::Any);
        assert_eq!(e.extra, ExtraPolicy::Forbid);
        assert_eq!(serde_json::to_value(&e).unwrap(), src);
        let status = &e.calls[0].args["status"];
        assert!(matches!(status.op(), Ok(ArgOp::In(v)) if v.len() == 2));
        assert!(!e.calls[0].args["limit"].constrains());
    }

    #[test]
    fn a_constraint_with_zero_or_two_operators_is_refused_by_name() {
        let none = json!({ "calls": [{ "name": "a", "args": { "x": {} } }] }).to_string();
        assert!(ExpectedCalls::parse(&none)
            .unwrap_err()
            .contains("no operator"));
        let two = json!({ "calls": [{ "name": "a", "args": { "x": { "eq": 1, "any": true } } }] })
            .to_string();
        let e = ExpectedCalls::parse(&two).unwrap_err();
        assert!(e.contains("eq, any"), "{e}");
        assert!(ExpectedCalls::parse("plain text").is_err());
    }

    #[test]
    fn a_candidate_decodes_string_arguments() {
        let c = CandidateCalls::parse(
            r#"{"tool_calls":[{"name":"a","arguments":"{\"x\":1}"},{"name":"b"}],"content":"ok"}"#,
        )
        .unwrap();
        assert_eq!(c.tool_calls[0].arguments, json!({ "x": 1 }));
        assert_eq!(c.tool_calls[1].arguments, json!({}));
        let back = CandidateCalls::parse(&c.render()).unwrap();
        assert_eq!(back, c);
    }
}
