//! What can be noticed about a trace without a model, and for nothing: hints for the model that screens
//! it, and the record of a judged trace the model could not screen. Not a screener of its own, because
//! on 912 labelled runs it ranked failures no better than chance (D81).
//!
//! Each rule raises a named signal a reader can check against the trace. The weights order traces;
//! they were set by hand and are not a probability of failure. Changing a rule or a weight means a
//! new [`lighttrack_core::RULES_SCREENER`] suffix, since stored suspicions are ranked together.

use std::collections::{HashMap, HashSet};

use lighttrack_core::{LlmEvent, Status, ToolCallStatus, Trace, TraceActivity, TraceSpan};

/// Fewest traces a cycle needs before one of them can be called unusual beside the others.
const MIN_COHORT: usize = 8;

/// What the rules read of one trace.
#[derive(Debug, Clone, Default)]
pub(super) struct Facts {
    error: bool,
    timeout: bool,
    tool_error: bool,
    retry: bool,
    repeated_call: bool,
    no_final_answer: bool,
    truncated_answer: bool,
    chars: f64,
    steps: f64,
    /// `None` when a span has no price: a partial sum would hide an expensive trace among cheap
    /// ones.
    cost: Option<f64>,
}

impl Facts {
    pub(super) fn of(trace: &Trace, a: &TraceActivity) -> Facts {
        let mut calls = Vec::new();
        leaves(&trace.spans, &mut calls);
        calls.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.id.cmp(&b.id)));
        // The last outcome each input was sent with: sent again after a failure is a retry, after
        // a success a repetition.
        let mut sent: HashMap<String, bool> = HashMap::new();
        let (mut retry, mut repeated) = (false, false);
        for e in &calls {
            let Some(input) = e.input.as_ref().filter(|v| !v.is_null()) else {
                continue;
            };
            let ok = e.status == Status::Success;
            match sent.insert(input.to_string(), ok) {
                Some(true) => repeated = true,
                Some(false) => retry = true,
                None => {}
            }
        }
        let mut asked = HashSet::new();
        repeated |= a.tool_requests.iter().any(|c| !asked.insert(c));
        let any = |s: Status| all(&trace.spans).any(|e| e.status == s);
        Facts {
            error: any(Status::Error),
            timeout: any(Status::Timeout),
            tool_error: trace
                .tool_calls
                .iter()
                .any(|c| c.status == ToolCallStatus::Error),
            retry,
            repeated_call: repeated,
            no_final_answer: a.no_final_answer,
            truncated_answer: a.answer_cut_off,
            chars: a.chars as f64,
            steps: trace.spans_total as f64,
            cost: (trace.totals.unpriced_spans == 0).then_some(trace.totals.cost_usd),
        }
    }
}

fn all(spans: &[TraceSpan]) -> Box<dyn Iterator<Item = &LlmEvent> + '_> {
    Box::new(
        spans
            .iter()
            .flat_map(|s| std::iter::once(&s.event).chain(all(&s.children))),
    )
}

/// The calls themselves. A span that only wraps others carries its child's input, which is not the
/// same request sent twice.
fn leaves<'a>(spans: &'a [TraceSpan], out: &mut Vec<&'a LlmEvent>) {
    for s in spans {
        if s.children.is_empty() {
            out.push(&s.event);
        }
        leaves(&s.children, out);
    }
}

/// Above which a trace is unusual among the others in its cycle.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Cohort {
    chars: Option<f64>,
    cost: Option<f64>,
    steps: Option<f64>,
}

impl Cohort {
    pub(super) fn of<'a>(facts: impl Iterator<Item = &'a Facts> + Clone) -> Cohort {
        Cohort {
            chars: fence(facts.clone().map(|f| f.chars)),
            cost: fence(facts.clone().filter_map(|f| f.cost)),
            steps: fence(facts.map(|f| f.steps)),
        }
    }
}

/// Tukey's upper fence, and at least twice the median: in a window of near-identical traces the
/// fence alone sits on the median and calls ordinary variation unusual.
fn fence(values: impl Iterator<Item = f64>) -> Option<f64> {
    let mut v: Vec<f64> = values.collect();
    if v.len() < MIN_COHORT {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    let (q1, mid, q3) = (at(0.25), at(0.5), at(0.75));
    Some((q3 + 1.5 * (q3 - q1)).max(2.0 * mid))
}

/// Every rule: its signal, its weight, and whether `f` raises it.
fn rules(f: &Facts, c: &Cohort) -> [(&'static str, f64, bool); 10] {
    let over = |v: f64, limit: Option<f64>| limit.is_some_and(|l| v > l);
    [
        ("error_span", 0.6, f.error),
        ("timeout_span", 0.6, f.timeout),
        ("no_final_answer", 0.5, f.no_final_answer),
        ("truncated_answer", 0.5, f.truncated_answer),
        ("tool_error", 0.4, f.tool_error),
        ("retry", 0.3, f.retry),
        ("repeated_call", 0.3, f.repeated_call),
        ("length_outlier", 0.2, over(f.chars, c.chars)),
        ("cost_outlier", 0.2, f.cost.is_some_and(|v| over(v, c.cost))),
        ("step_outlier", 0.2, over(f.steps, c.steps)),
    ]
}

/// The suspicion of one trace, and the signals that raised it. Signals add up without passing 1.
pub(super) fn screen(f: &Facts, c: &Cohort) -> (f64, Vec<&'static str>) {
    let raised: Vec<_> = rules(f, c).into_iter().filter(|r| r.2).collect();
    let calm = raised.iter().fold(1.0, |p, r| p * (1.0 - r.1));
    // Four decimals: 0.3 rather than 0.30000000000000004 in a stored row.
    let suspicion = ((1.0 - calm) * 10_000.0).round() / 10_000.0;
    (suspicion, raised.iter().map(|r| r.0).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn facts(spans: Vec<Value>) -> Facts {
        let events = spans
            .into_iter()
            .enumerate()
            .map(|(i, extra)| {
                let mut v = json!({ "id": format!("e{i}"), "trace_id": "t", "model": "m",
                    "ts": format!("2026-01-01T00:00:{i:02}Z"), "cost_usd": 0.01 });
                for (k, x) in extra.as_object().expect("object") {
                    v[k] = x.clone();
                }
                serde_json::from_value(v).expect("event")
            })
            .collect();
        let t = Trace::from_events(events).expect("trace");
        let a = lighttrack_core::activity(&t);
        Facts::of(&t, &a)
    }

    fn signals(spans: Vec<Value>) -> Vec<&'static str> {
        screen(&facts(spans), &Cohort::default()).1
    }

    #[test]
    fn each_rule_names_what_it_saw() {
        let ok = |i: &str| json!({ "input": i, "output": "a" });
        let call = json!({ "input": "q", "output": { "role": "assistant", "tool_calls": [{ "id": "c",
            "type": "function", "function": { "name": "f", "arguments": "{\"x\":1}" } }] } });
        let mut again = call.clone();
        again["input"] = json!("q2");
        assert!(signals(vec![ok("a"), ok("b")]).is_empty());
        assert_eq!(
            signals(vec![json!({ "input": "q", "status": "error" }), ok("q")]),
            ["error_span", "retry"]
        );
        assert_eq!(
            signals(vec![json!({ "input": "q", "status": "timeout" }), ok("z")]),
            ["timeout_span"]
        );
        assert_eq!(signals(vec![ok("q"), ok("q")]), ["repeated_call"]);
        assert_eq!(
            signals(vec![call.clone(), again, ok("end")]),
            ["repeated_call"]
        );
        assert_eq!(signals(vec![ok("a"), call]), ["no_final_answer"]);
        assert_eq!(
            signals(vec![
                json!({ "input": "q", "output": "so", "metadata": { "finish_reason": "length" } })
            ]),
            ["truncated_answer"]
        );
    }

    #[test]
    fn a_wrapper_repeating_its_childs_input_is_not_a_repeated_call() {
        assert!(signals(vec![
            json!({ "span_id": "r", "input": "q", "output": "a" }),
            json!({ "span_id": "c", "parent_span_id": "r", "input": "q", "output": "a" }),
        ])
        .is_empty());
    }

    #[test]
    fn an_outlier_needs_others_to_stand_out_from() {
        let steps = |n: usize| {
            facts(
                (0..n)
                    .map(|i| json!({ "input": format!("q{i}"), "output": format!("a{i}") }))
                    .collect(),
            )
        };
        let mut window: Vec<Facts> = (0..9).map(|_| steps(2)).collect();
        window.push(steps(12));
        let c = Cohort::of(window.iter());
        assert_eq!(
            screen(&window[9], &c).1,
            ["length_outlier", "cost_outlier", "step_outlier"]
        );
        assert!(screen(&window[0], &c).1.is_empty());
        let few = Cohort::of(window[4..].iter());
        assert!(screen(&window[9], &few).1.is_empty());
        // One span without a price: the sum says nothing about what the trace cost.
        window[9].cost = None;
        assert!(!screen(&window[9], &c).1.contains(&"cost_outlier"));
    }

    #[test]
    fn more_signals_mean_more_suspicion_and_never_past_one() {
        let mut f = Facts {
            retry: true,
            ..Facts::default()
        };
        let one = screen(&f, &Cohort::default()).0;
        f.error = true;
        let two = screen(&f, &Cohort::default()).0;
        f = Facts {
            timeout: true,
            tool_error: true,
            repeated_call: true,
            no_final_answer: true,
            truncated_answer: true,
            ..f
        };
        let most = screen(&f, &Cohort::default()).0;
        assert!(0.0 < one && one < two && two < most && most < 1.0);
        assert_eq!(screen(&Facts::default(), &Cohort::default()).0, 0.0);
    }
}
