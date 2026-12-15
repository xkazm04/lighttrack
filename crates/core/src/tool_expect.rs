//! What a tool-use case expects.
//!
//! A case's `expected` is [`ExpectedCalls`], stored as compact JSON text in the existing
//! `BenchmarkCase.expected` field. A candidate from a tool-bearing target is rendered as
//! `{"tool_calls":[{"name","arguments"}],"content"}` ([`crate::CandidateCalls`]) and stored in
//! `detail.candidate` like any other answer. The `tool_call` rubric kind compares the two.
//!
//! Lane 2 (a harness that executes the calls, M8) adds two optional parts: per call, `result`
//! constraints on what the call returned (keyed by JSON Pointer), and per case, the reference
//! `answer` the model-judged `answer_correct` dimension reads.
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
    /// Lane 2: constraints on what the executed call returned, keyed by JSON Pointer (RFC 6901,
    /// `""` for the whole result). Scored by the `result` part; a lane-1 run executes nothing, so
    /// it never meets one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub result: BTreeMap<String, ArgConstraint>,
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
    /// Lane 2: the reference reply. A rubric with a `tool_call` dimension shows its model-judged
    /// dimensions this as the expected answer (see [`crate::tool_answer::judge_view`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

fn is_default_order(o: &CallOrder) -> bool {
    *o == CallOrder::Any
}

fn is_default_extra(e: &ExtraPolicy) -> bool {
    *e == ExtraPolicy::Forbid
}

/// One operator, and a non-empty pattern when it is a regex.
fn valid(con: &ArgConstraint) -> Result<(), String> {
    con.op()?;
    match &con.regex {
        Some(r) if r.is_empty() => Err("empty regex".into()),
        _ => Ok(()),
    }
}

impl ExpectedCalls {
    /// Parse a case's `expected` text. `Err` is an operator error (not JSON, wrong shape, a
    /// malformed constraint), never a candidate's failure.
    pub fn parse(text: &str) -> Result<ExpectedCalls, String> {
        let e: ExpectedCalls = serde_json::from_str(text.trim())
            .map_err(|e| format!("`expected` is not a tool-call expectation ({e})"))?;
        for c in &e.calls {
            for (arg, con) in &c.args {
                valid(con)
                    .map_err(|why| format!("expected call `{}` arg `{arg}`: {why}", c.name))?;
            }
            for (at, con) in &c.result {
                if !(at.is_empty() || at.starts_with('/')) {
                    return Err(format!(
                        "expected call `{}` result `{at}`: not a JSON Pointer (use `/field`, or \
                         `\"\"` for the whole result)",
                        c.name
                    ));
                }
                valid(con)
                    .map_err(|why| format!("expected call `{}` result `{at}`: {why}", c.name))?;
            }
        }
        Ok(e)
    }

    /// Whether any expected call constrains its result (a lane-2 case).
    pub fn constrains_results(&self) -> bool {
        self.calls.iter().any(|c| !c.result.is_empty())
    }

    pub fn is_negative(&self) -> bool {
        self.calls.is_empty()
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
    fn a_lane_two_expectation_carries_results_and_an_answer() {
        let src = json!({ "calls": [{ "name": "get_pet", "args": { "id": { "eq": 7 } },
            "result": { "/name": { "eq": "Rex" }, "": { "present": true } } }],
            "answer": "The pet is Rex." });
        let e = ExpectedCalls::parse(&src.to_string()).unwrap();
        assert!(e.constrains_results());
        assert_eq!(e.answer.as_deref(), Some("The pet is Rex."));
        assert_eq!(serde_json::to_value(&e).unwrap(), src);
        let bad = json!({ "calls": [{ "name": "a", "result": { "name": { "eq": 1 } } }] });
        let why = ExpectedCalls::parse(&bad.to_string()).unwrap_err();
        assert!(why.contains("JSON Pointer"), "{why}");
        let two = json!({ "calls": [{ "name": "a", "result": { "/x": { "eq": 1, "in": [1] } } }] });
        assert!(ExpectedCalls::parse(&two.to_string())
            .unwrap_err()
            .contains("result `/x`"));
    }
}
