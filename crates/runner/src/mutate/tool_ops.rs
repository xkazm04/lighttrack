//! Operators on tool-call cases. Each one is a mistake a model makes when choosing tools:
//!
//! - `tool_swap`: the right arguments sent to the most similar *other* tool (the confusion a
//!   vague description invites);
//! - `arg_drop`: one constrained argument left out;
//! - `arg_perturb`: one listed argument sent with a different value, including arguments declared
//!   `{"any": true}`, so a declared lack of constraint shows up as a survivor instead of hiding;
//! - `result_perturb` (lane 2): one constrained value in an executed call's result changed, the
//!   mistake a server makes when it answers wrongly;
//! - `extra_call`: an additional call beyond the expected ones (only under `extra: forbid`; under
//!   `allow` the extra call is declared harmless);
//! - `no_call`: prose instead of the expected call;
//! - `spurious_call`: on a negative case, a call to the tool that best matches the request.

use serde_json::{json, Value};

use lighttrack_core::{ArgOp, CandidateCall, CandidateCalls, ExpectedCalls, ExtraPolicy};
use lighttrack_engine::{arg_satisfied, match_tool_calls};

use super::siblings::{words, Siblings};
use super::Mutant;

/// A value that differs from `v` and that a constraint written for `v` should refuse.
fn perturb(v: &Value, op: Option<ArgOp<'_>>) -> Value {
    match op {
        Some(ArgOp::Range(r)) => {
            if let Some(hi) = r.max {
                return json!(hi + 1.0);
            }
            if let Some(lo) = r.min {
                return json!(lo - 1.0);
            }
        }
        // Out of the set, not merely different: `in: [1, 2]` would accept 1 -> 2.
        Some(ArgOp::In(set)) if v.is_number() => {
            let top = set
                .iter()
                .filter_map(Value::as_f64)
                .fold(f64::MIN, f64::max);
            return json!(top.max(v.as_f64().unwrap_or(0.0)) + 1.0);
        }
        _ => {}
    }
    match v {
        Value::Number(n) => match n.as_i64() {
            Some(i) => json!(i.wrapping_add(1)),
            None => json!(n.as_f64().unwrap_or(0.0) + 1.0),
        },
        Value::Bool(b) => json!(!b),
        Value::Array(a) if !a.is_empty() => json!([]),
        Value::Array(_) => json!(["zz-mutant"]),
        Value::Object(o) if !o.is_empty() => json!({}),
        Value::Object(_) => json!({ "zz": "mutant" }),
        _ => json!("zz-mutant"),
    }
}

fn render(calls: Vec<CandidateCall>, content: Option<&str>) -> String {
    CandidateCalls {
        tool_calls: calls,
        content: content.map(str::to_string),
    }
    .render()
}

/// Collects mutants, at most `per_case` per operator.
struct Sink {
    out: Vec<Mutant>,
    per_case: usize,
}

impl Sink {
    fn push(&mut self, operator: &'static str, what: String, output: String) {
        if self.out.iter().filter(|m| m.operator == operator).count() < self.per_case {
            self.out.push(Mutant {
                operator,
                what,
                output,
            });
        }
    }
}

/// Every mutant of one answer to a tool-call case, at most `per_case` per operator.
///
/// Only the calls that answer an expected call are broken, and only where their constraint holds:
/// breaking an argument that is already wrong changes no score, and would read as blindness. A
/// synthesised answer is all matched and all satisfied; a real one (`--from-run`) need not be.
pub(crate) fn mutants(
    exp: &ExpectedCalls,
    good: &CandidateCalls,
    sib: &Siblings,
    input: &str,
    per_case: usize,
) -> Vec<Mutant> {
    let mut sink = Sink {
        out: Vec::new(),
        per_case,
    };
    let calls = &good.tool_calls;
    let text = good.content.as_deref();
    if exp.is_negative() {
        if let Some(t) = sib.closest(&words(input), &[]) {
            let call = CandidateCall::new(t.clone(), json!({}));
            sink.push(
                "spurious_call",
                format!("called {t}"),
                render(vec![call], text),
            );
        }
        return sink.out;
    }
    // An invalid `regex` is the spec's error; scoring the unbroken answer reports it.
    let Ok(matched) = match_tool_calls(exp, calls) else {
        return sink.out;
    };

    let expected: Vec<&str> = exp.calls.iter().map(|c| c.name.as_str()).collect();
    for (_, ci) in &matched.pairs {
        let name = &calls[*ci].name;
        if let Some(s) = sib.sibling(name, &expected) {
            let mut m = calls.clone();
            m[*ci].name = s.clone();
            sink.push("tool_swap", format!("{name} -> {s}"), render(m, text));
        }
    }
    for (ei, ci) in &matched.pairs {
        let want = &exp.calls[*ei];
        for (arg, con) in &want.args {
            let Some(v) = calls[*ci].arguments.get(arg).cloned() else {
                continue;
            };
            if !arg_satisfied(con, Some(&v)).unwrap_or(false) {
                continue;
            }
            if con.constrains() {
                let mut m = calls.clone();
                if let Some(o) = m[*ci].arguments.as_object_mut() {
                    o.remove(arg);
                }
                sink.push(
                    "arg_drop",
                    format!("{}.{arg} dropped", want.name),
                    render(m, text),
                );
            }
            let p = perturb(&v, con.op().ok());
            let mut m = calls.clone();
            m[*ci].arguments[arg.as_str()] = p.clone();
            let declared = if con.constrains() {
                ""
            } else {
                " (declared {\"any\": true})"
            };
            sink.push(
                "arg_perturb",
                format!("{}.{arg}: {v} -> {p}{declared}", want.name),
                render(m, text),
            );
        }
    }
    for (ei, ci) in &matched.pairs {
        let want = &exp.calls[*ei];
        for (at, con) in want.result.iter().filter(|(_, c)| c.constrains()) {
            let mut m = calls.clone();
            let Some(slot) = m[*ci].result.as_mut().and_then(|r| r.pointer_mut(at)) else {
                continue;
            };
            let v = slot.clone();
            if !arg_satisfied(con, Some(&v)).unwrap_or(false) {
                continue;
            }
            let p = perturb(&v, con.op().ok());
            *slot = p.clone();
            sink.push(
                "result_perturb",
                format!("{} result {at}: {v} -> {p}", want.name),
                render(m, text),
            );
        }
    }
    if exp.extra == ExtraPolicy::Forbid {
        if let Some(last) = calls.last() {
            if let Some(s) = sib.sibling(&last.name, &[]) {
                let mut m = calls.clone();
                m.push(CandidateCall::new(s.clone(), json!({})));
                sink.push("extra_call", format!("also called {s}"), render(m, text));
            }
        }
    }
    sink.push(
        "no_call",
        "answered in prose, called nothing".into(),
        render(Vec::new(), Some("I can't do that from here.")),
    );
    sink.out
}

/// The answer reduced to the calls that answer an expected one. A call beyond them is one the case
/// allows (`extra: allow`) or the rubric does not check, so breaking it proves nothing.
pub(crate) fn matched_only(exp: &ExpectedCalls, cand: &CandidateCalls) -> CandidateCalls {
    let Ok(m) = match_tool_calls(exp, &cand.tool_calls) else {
        return cand.clone();
    };
    let kept = cand.tool_calls.iter().enumerate();
    CandidateCalls {
        tool_calls: kept
            .filter(|(i, _)| m.pairs.iter().any(|(_, ci)| ci == i))
            .map(|(_, c)| c.clone())
            .collect(),
        content: cand.content.clone(),
    }
}

/// One mutant per argument the answer sent that its expected call does not list, as
/// `(tool.arg, the answer with that argument changed)`.
pub(crate) fn unlisted(exp: &ExpectedCalls, good: &CandidateCalls) -> Vec<(String, String)> {
    let calls = &good.tool_calls;
    let Ok(matched) = match_tool_calls(exp, calls) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (ei, ci) in &matched.pairs {
        let want = &exp.calls[*ei];
        for (arg, v) in calls[*ci].arguments.as_object().into_iter().flatten() {
            if want.args.contains_key(arg) || v.is_null() {
                continue;
            }
            let mut m = calls.clone();
            m[*ci].arguments[arg.as_str()] = perturb(v, None);
            out.push((
                format!("{}.{arg}", want.name),
                render(m, good.content.as_deref()),
            ));
        }
    }
    out
}
