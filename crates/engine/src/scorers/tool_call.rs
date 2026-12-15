//! The `tool_call` kind: a candidate's rendered calls against the case's expected calls.
//!
//! Three parts, each its own dimension so a rubric can weight and floor them separately:
//! - `name`: 1 iff every expected call is matched by a call of the same tool (in order, under
//!   `order: exact`); for a negative case (no calls expected), iff nothing was called.
//! - `args`: the fraction of argument constraints (`any` excluded) the matched calls satisfy; 0
//!   when `name` failed, so a wrong tool never earns partial argument credit.
//! - `extra`: 0 when calls beyond the matched ones were made under `extra: forbid`.
//! - `result` (lane 2, [`super::tool_result`]): the fraction of result constraints the matched
//!   calls' results satisfy; 0 when `name` failed.
//!
//! An unparseable candidate scores 0 on all three, with the reason. A malformed expectation or an
//! invalid regex is the operator's error and is returned as one, never scored.

use regex::RegexBuilder;
use serde_json::Value;

use lighttrack_core::{
    ArgConstraint, ArgOp, CallOrder, CandidateCall, CandidateCalls, ExpectedCalls, ExtraPolicy,
    RubricDimension, ToolCallPart,
};

use crate::{EngineError, Result};

/// Score one `tool_call` dimension.
pub(super) fn evaluate(
    d: &RubricDimension,
    expected: Option<&str>,
    output: &str,
) -> Result<(Option<f64>, String)> {
    let part = d.check.part.ok_or_else(|| {
        EngineError::Other(format!(
            "rubric dimension '{}' (tool_call) has no `check.part` (name, args, extra or result)",
            d.key
        ))
    })?;
    let exp_text = expected.ok_or_else(|| {
        EngineError::Other(format!(
            "rubric dimension '{}' (tool_call) needs the case's `expected` calls",
            d.key
        ))
    })?;
    let exp = ExpectedCalls::parse(exp_text)
        .map_err(|e| EngineError::Other(format!("rubric dimension '{}': {e}", d.key)))?;
    let tag = format!("tool_call/{}", part.as_str());
    let cand = match CandidateCalls::parse(output) {
        Ok(c) => c,
        Err(why) => return Ok((Some(0.0), format!("{tag}: {why} → fail"))),
    };
    let s = score(part, &exp, &cand)
        .map_err(|e| EngineError::Other(format!("rubric dimension '{}': {e}", d.key)))?;
    Ok((
        Some(s.score),
        format!("{tag}: {} → {}", s.detail, mark(s.score)),
    ))
}

fn mark(score: f64) -> &'static str {
    if score >= 1.0 {
        "pass"
    } else {
        "fail"
    }
}

/// One part's score and the sentence that explains it.
#[derive(Debug, Clone, PartialEq)]
pub struct PartScore {
    pub score: f64,
    pub detail: String,
}

/// Score `part` of `cand` against `exp`. `Err` only for an operator error (an invalid regex).
pub fn score(
    part: ToolCallPart,
    exp: &ExpectedCalls,
    cand: &CandidateCalls,
) -> std::result::Result<PartScore, String> {
    let m = matching(exp, &cand.tool_calls)?;
    let called: Vec<&str> = cand.tool_calls.iter().map(|c| c.name.as_str()).collect();
    let wanted: Vec<&str> = exp.calls.iter().map(|c| c.name.as_str()).collect();
    let name_ok = if exp.is_negative() {
        cand.tool_calls.is_empty()
    } else {
        m.unmatched.is_empty()
    };
    Ok(match part {
        ToolCallPart::Name => PartScore {
            score: if name_ok { 1.0 } else { 0.0 },
            detail: format!("expected {wanted:?}, called {called:?}"),
        },
        ToolCallPart::Args => {
            if !name_ok {
                return Ok(PartScore {
                    score: 0.0,
                    detail: "the expected tools were not called, so no argument credit".into(),
                });
            }
            let (mut ok, mut total, mut misses) = (0usize, 0usize, Vec::new());
            for (ei, ci) in &m.pairs {
                let call = &exp.calls[*ei];
                for (arg, con) in &call.args {
                    if !con.constrains() {
                        continue;
                    }
                    total += 1;
                    if satisfied(con, cand.tool_calls[*ci].arguments.get(arg))? {
                        ok += 1;
                    } else {
                        misses.push(format!("{}.{arg}", call.name));
                    }
                }
            }
            let score = if total == 0 {
                1.0
            } else {
                ok as f64 / total as f64
            };
            let detail = if misses.is_empty() {
                format!("{ok}/{total} argument constraints hold")
            } else {
                format!(
                    "{ok}/{total} argument constraints hold; missed {}",
                    misses.join(", ")
                )
            };
            PartScore { score, detail }
        }
        ToolCallPart::Result => super::tool_result::score(exp, cand, &m, name_ok)?,
        ToolCallPart::Extra => {
            let extra: Vec<&str> = m
                .extra
                .iter()
                .map(|i| cand.tool_calls[*i].name.as_str())
                .collect();
            let fail = exp.extra == ExtraPolicy::Forbid && !extra.is_empty();
            PartScore {
                score: if fail { 0.0 } else { 1.0 },
                detail: if extra.is_empty() {
                    "no calls beyond the expected ones".into()
                } else {
                    format!("extra calls {extra:?} ({:?})", exp.extra)
                },
            }
        }
    })
}

/// Which candidate call answers which expected call.
#[derive(Debug, Default)]
pub struct Matching {
    /// `(expected index, candidate index)`.
    pub pairs: Vec<(usize, usize)>,
    /// Expected calls nothing answered.
    pub unmatched: Vec<usize>,
    /// Candidate calls that answer nothing.
    pub extra: Vec<usize>,
}

/// Greedy, in expected order: each expected call takes the unused candidate call of the same name
/// that satisfies the most of its constraints (the earliest on a tie). Under `order: exact` the
/// candidate must also come after the previous match.
pub fn matching(
    exp: &ExpectedCalls,
    calls: &[CandidateCall],
) -> std::result::Result<Matching, String> {
    let mut used = vec![false; calls.len()];
    let mut m = Matching::default();
    let mut after: Option<usize> = None;
    for (ei, want) in exp.calls.iter().enumerate() {
        let mut best: Option<(usize, usize)> = None;
        for (ci, c) in calls.iter().enumerate() {
            if used[ci] || c.name != want.name {
                continue;
            }
            if exp.order == CallOrder::Exact && after.is_some_and(|a| ci <= a) {
                continue;
            }
            let mut hits = 0;
            for (arg, con) in &want.args {
                if satisfied(con, c.arguments.get(arg))? {
                    hits += 1;
                }
            }
            if best.is_none_or(|(_, h)| hits > h) {
                best = Some((ci, hits));
            }
        }
        match best {
            Some((ci, _)) => {
                used[ci] = true;
                after = Some(ci);
                m.pairs.push((ei, ci));
            }
            None => m.unmatched.push(ei),
        }
    }
    m.extra = (0..calls.len()).filter(|i| !used[*i]).collect();
    Ok(m)
}

/// Does `value` (the argument, absent = `None`) satisfy `con`?
pub fn satisfied(con: &ArgConstraint, value: Option<&Value>) -> std::result::Result<bool, String> {
    let op = con.op()?;
    let value = value.filter(|v| !v.is_null());
    Ok(match op {
        ArgOp::Any => true,
        ArgOp::Present => value.is_some(),
        ArgOp::Eq(want) => value.is_some_and(|v| same(v, want, con.ci)),
        ArgOp::In(set) => value.is_some_and(|v| set.iter().any(|w| same(v, w, con.ci))),
        ArgOp::Contains(needle) => value.and_then(text).is_some_and(|t| {
            if con.ci {
                t.to_lowercase().contains(&needle.to_lowercase())
            } else {
                t.contains(needle)
            }
        }),
        ArgOp::Regex(pattern) => {
            let re = RegexBuilder::new(pattern)
                .case_insensitive(con.ci)
                .build()
                .map_err(|e| format!("invalid regex `{pattern}`: {e}"))?;
            value.and_then(text).is_some_and(|t| re.is_match(&t))
        }
        ArgOp::Range(r) => value
            .and_then(number)
            .is_some_and(|n| r.min.is_none_or(|lo| n >= lo) && r.max.is_none_or(|hi| n <= hi)),
    })
}

/// JSON equality with numbers compared by value (`1 == 1.0`) and text optionally case-folded.
fn same(a: &Value, b: &Value, ci: bool) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::String(x), Value::String(y)) if ci => x.to_lowercase() == y.to_lowercase(),
        _ => a == b,
    }
}

/// A scalar as text, for `contains` / `regex`.
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(v.to_string()),
        _ => None,
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
#[path = "tool_call_tests.rs"]
mod tests;
