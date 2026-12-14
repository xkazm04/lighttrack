//! The `tools` block: which tools a suite's cases expect, what the model chose instead, which
//! arguments it got wrong, and how much better it does on the cases a tuning agent saw than on the
//! ones it never did (`holdout_gap`). Shared by the gate report and `lt-runner try`.
//!
//! Built from per-case **facts** recorded when a case is scored — expected tool names, called tool
//! names, and the constrained arguments the matched calls missed — so the block reads the same rule
//! the `tool_call` scorer used and never re-parses an answer later.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use lighttrack_core::CandidateCalls;
use lighttrack_engine::{arg_satisfied, match_tool_calls};

use crate::mutate::{subject, Subject};

/// What the model is said to have chosen on a negative case, and when it called nothing.
const NO_CALL: &str = "(no call)";
/// Rows kept per list; the block is for a reader, not an export.
const TOP: usize = 10;

/// `{expected[], called[], arg_misses[]}` for one tool-call case, or `None` when the case does not
/// expect tool calls or there was no answer. An unparseable answer counts as calling nothing.
pub(crate) fn case_facts(expected: Option<&str>, answer: Option<&str>) -> Option<Value> {
    let Subject::Tools(exp) = subject(expected) else {
        return None;
    };
    let cand = CandidateCalls::parse(answer?).unwrap_or_default();
    let m = match_tool_calls(&exp, &cand.tool_calls).ok()?;
    let mut misses = Vec::new();
    for (ei, ci) in &m.pairs {
        let want = &exp.calls[*ei];
        for (arg, con) in &want.args {
            let got = cand.tool_calls[*ci].arguments.get(arg);
            if con.constrains() && !arg_satisfied(con, got).unwrap_or(false) {
                misses.push(format!("{}.{arg}", want.name));
            }
        }
    }
    Some(json!({
        "expected": exp.calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        "called": cand.tool_calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        "arg_misses": misses,
    }))
}

/// One scored case, as the aggregation needs it.
pub(crate) struct Row<'a> {
    pub(crate) target: &'a str,
    pub(crate) facts: &'a Value,
    pub(crate) pass: bool,
    pub(crate) holdout: bool,
}

fn names(v: &Value) -> Vec<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// `(expected, chose)` pairs for one case: each expected tool that was not called, against each
/// called tool that was not expected (or "(no call)").
fn confusions_of(f: &Value) -> Vec<(String, String)> {
    let (exp, called) = (names(&f["expected"]), names(&f["called"]));
    let missing: Vec<&str> = exp
        .iter()
        .filter(|e| !called.contains(e))
        .copied()
        .collect();
    let extra: Vec<&str> = called
        .iter()
        .filter(|c| !exp.contains(c))
        .copied()
        .collect();
    let missing = if exp.is_empty() && !extra.is_empty() {
        vec![NO_CALL]
    } else {
        missing
    };
    let extra = if extra.is_empty() {
        vec![NO_CALL]
    } else {
        extra
    };
    let mut out = Vec::new();
    for m in &missing {
        for x in &extra {
            if m != x {
                out.push((m.to_string(), x.to_string()));
            }
        }
    }
    out
}

fn top(counts: BTreeMap<(String, String), u64>, a: &str, b: &str) -> Vec<Value> {
    let mut v: Vec<_> = counts.into_iter().collect();
    v.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
    v.into_iter()
        .take(TOP)
        .map(|((x, y), n)| json!({ a: x, b: y, "n": n }))
        .collect()
}

fn rate(pass: u64, n: u64) -> Option<f64> {
    (n > 0).then(|| ((pass as f64 / n as f64) * 1000.0).round() / 1000.0)
}

/// The block over every row: `{by_tool, confusions, arg_misses, holdout_gap}`.
pub(crate) fn block(rows: &[Row]) -> Value {
    let mut by_tool: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut conf: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut misses: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut split: BTreeMap<&str, [(u64, u64); 2]> = BTreeMap::new();
    for r in rows {
        let key = names(&r.facts["expected"])
            .first()
            .map_or(NO_CALL.to_string(), |s| s.to_string());
        let e = by_tool.entry(key).or_default();
        e.0 += 1;
        e.1 += u64::from(r.pass);
        for c in confusions_of(r.facts) {
            *conf.entry(c).or_default() += 1;
        }
        for m in names(&r.facts["arg_misses"]) {
            let (tool, arg) = m.split_once('.').unwrap_or((m, ""));
            *misses.entry((tool.into(), arg.into())).or_default() += 1;
        }
        let s = &mut split.entry(r.target).or_default()[usize::from(r.holdout)];
        s.0 += 1;
        s.1 += u64::from(r.pass);
    }
    let by_tool: Vec<Value> = by_tool
        .into_iter()
        .map(|(tool, (n, p))| json!({ "tool": tool, "n": n, "passed": p, "pass_rate": rate(p, n) }))
        .collect();
    let gap: Vec<Value> = split
        .into_iter()
        .filter(|(_, [dev, held])| dev.0 > 0 && held.0 > 0)
        .map(|(target, [dev, held])| {
            let (d, h) = (rate(dev.1, dev.0).unwrap_or(0.0), rate(held.1, held.0).unwrap_or(0.0));
            json!({ "target": target, "dev": d, "holdout": h,
                    "gap": ((d - h) * 1000.0).round() / 1000.0, "n_dev": dev.0, "n_holdout": held.0 })
        })
        .collect();
    json!({
        "by_tool": by_tool,
        "confusions": top(conf, "expected", "chose"),
        "arg_misses": top(misses, "tool", "arg"),
        "holdout_gap": gap,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exp(calls: Value) -> String {
        json!({ "calls": calls }).to_string()
    }

    #[test]
    fn facts_name_the_wrong_tool_and_the_missed_argument() {
        let e = exp(json!([{ "name": "find", "args": { "status": { "eq": "sold" } } }]));
        let wrong = r#"{"tool_calls":[{"name":"count","arguments":{}}]}"#;
        let f = case_facts(Some(&e), Some(wrong)).unwrap();
        assert_eq!(confusions_of(&f), vec![("find".into(), "count".into())]);
        let bad_arg = r#"{"tool_calls":[{"name":"find","arguments":{"status":"available"}}]}"#;
        let f = case_facts(Some(&e), Some(bad_arg)).unwrap();
        assert_eq!(f["arg_misses"], json!(["find.status"]));
        assert!(confusions_of(&f).is_empty());
        assert!(case_facts(Some("plain text"), Some("x")).is_none());
        // A negative case that called something is a confusion with "(no call)".
        let neg = case_facts(Some(&exp(json!([]))), Some(wrong)).unwrap();
        assert_eq!(confusions_of(&neg), vec![(NO_CALL.into(), "count".into())]);
    }

    #[test]
    fn the_block_counts_per_tool_and_splits_dev_from_holdout() {
        let ok = json!({ "expected": ["find"], "called": ["find"], "arg_misses": [] });
        let swap = json!({ "expected": ["find"], "called": ["count"], "arg_misses": [] });
        let rows = [
            Row {
                target: "t",
                facts: &ok,
                pass: true,
                holdout: false,
            },
            Row {
                target: "t",
                facts: &ok,
                pass: true,
                holdout: false,
            },
            Row {
                target: "t",
                facts: &swap,
                pass: false,
                holdout: true,
            },
            Row {
                target: "t",
                facts: &ok,
                pass: true,
                holdout: true,
            },
        ];
        let b = block(&rows);
        assert_eq!(
            b["by_tool"][0],
            json!({ "tool": "find", "n": 4, "passed": 3, "pass_rate": 0.75 })
        );
        assert_eq!(
            b["confusions"][0],
            json!({ "expected": "find", "chose": "count", "n": 1 })
        );
        assert_eq!(b["holdout_gap"][0]["gap"], json!(0.5));
    }
}
