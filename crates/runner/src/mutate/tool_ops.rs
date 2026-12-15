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

use std::collections::BTreeSet;

use serde_json::{json, Value};

use lighttrack_core::{
    ArgOp, BenchmarkCase, CandidateCall, CandidateCalls, ExpectedCalls, ExtraPolicy, ToolCatalog,
};

use super::{subject, Mutant, Subject};

/// The tool names mutants may swap in, with the text their similarity is measured over.
pub(crate) struct Siblings {
    tools: Vec<(String, BTreeSet<String>)>,
}

fn words(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .map(str::to_lowercase)
        .collect()
}

fn name_words(name: &str) -> BTreeSet<String> {
    words(&name.replace(['_', '-', '.'], " "))
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let union = a.union(b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(b).count() as f64 / union as f64
}

impl Siblings {
    /// From the catalog when there is one (name + title + description); else from every tool name
    /// the spec's cases expect.
    pub(crate) fn new(cat: Option<&ToolCatalog>, cases: &[BenchmarkCase]) -> Siblings {
        let tools = match cat {
            Some(c) => c
                .tools
                .iter()
                .map(|t| {
                    let mut w = name_words(&t.name);
                    w.extend(words(t.title.as_deref().unwrap_or("")));
                    w.extend(words(&t.description));
                    (t.name.clone(), w)
                })
                .collect(),
            None => {
                let mut names = BTreeSet::new();
                for c in cases {
                    if let Subject::Tools(e) = subject(c.expected.as_deref()) {
                        names.extend(e.calls.into_iter().map(|c| c.name));
                    }
                }
                names
                    .into_iter()
                    .map(|n| {
                        let w = name_words(&n);
                        (n, w)
                    })
                    .collect()
            }
        };
        Siblings { tools }
    }

    fn text_of(&self, name: &str) -> BTreeSet<String> {
        self.tools
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, w)| w.clone())
            .unwrap_or_else(|| name_words(name))
    }

    /// The tool most similar to `text` that is not in `avoid` (ties: the first in catalog order).
    pub(crate) fn closest(&self, text: &BTreeSet<String>, avoid: &[&str]) -> Option<String> {
        let mut best: Option<(&str, f64)> = None;
        for (n, w) in &self.tools {
            if avoid.contains(&n.as_str()) {
                continue;
            }
            let s = jaccard(text, w);
            if best.is_none_or(|(_, b)| s > b) {
                best = Some((n, s));
            }
        }
        best.map(|(n, _)| n.to_string())
    }

    /// The most similar other tool to `name`.
    pub(crate) fn sibling(&self, name: &str, avoid: &[&str]) -> Option<String> {
        let mut skip = avoid.to_vec();
        skip.push(name);
        self.closest(&self.text_of(name), &skip)
    }
}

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

/// Every mutant of one tool-call case, at most `per_case` per operator.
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
    if exp.is_negative() {
        if let Some(t) = sib.closest(&words(input), &[]) {
            let call = CandidateCall::new(t.clone(), json!({}));
            sink.push(
                "spurious_call",
                format!("called {t}"),
                render(vec![call], None),
            );
        }
        return sink.out;
    }

    let expected: Vec<&str> = exp.calls.iter().map(|c| c.name.as_str()).collect();
    for (i, c) in calls.iter().enumerate() {
        if let Some(s) = sib.sibling(&c.name, &expected) {
            let mut m = calls.clone();
            m[i].name = s.clone();
            sink.push("tool_swap", format!("{} -> {s}", c.name), render(m, None));
        }
    }
    for (i, want) in exp.calls.iter().enumerate() {
        for (arg, con) in &want.args {
            if con.constrains() {
                let mut m = calls.clone();
                if let Some(o) = m[i].arguments.as_object_mut() {
                    o.remove(arg);
                }
                sink.push(
                    "arg_drop",
                    format!("{}.{arg} dropped", want.name),
                    render(m, None),
                );
            }
            let Some(v) = calls[i].arguments.get(arg).cloned() else {
                continue;
            };
            let p = perturb(&v, con.op().ok());
            let mut m = calls.clone();
            m[i].arguments[arg.as_str()] = p.clone();
            let declared = if con.constrains() {
                ""
            } else {
                " (declared {\"any\": true})"
            };
            sink.push(
                "arg_perturb",
                format!("{}.{arg}: {v} -> {p}{declared}", want.name),
                render(m, None),
            );
        }
    }
    for (i, want) in exp.calls.iter().enumerate() {
        for (at, con) in want.result.iter().filter(|(_, c)| c.constrains()) {
            let mut m = calls.clone();
            let Some(slot) = m[i].result.as_mut().and_then(|r| r.pointer_mut(at)) else {
                continue;
            };
            let v = slot.clone();
            let p = perturb(&v, con.op().ok());
            *slot = p.clone();
            sink.push(
                "result_perturb",
                format!("{} result {at}: {v} -> {p}", want.name),
                render(m, None),
            );
        }
    }
    if exp.extra == ExtraPolicy::Forbid {
        if let Some(last) = calls.last() {
            if let Some(s) = sib.sibling(&last.name, &[]) {
                let mut m = calls.clone();
                m.push(CandidateCall::new(s.clone(), json!({})));
                sink.push("extra_call", format!("also called {s}"), render(m, None));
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
