//! `lt mcp evals check`: whether a suite can be trusted to gate anything, before it ever runs.
//!
//! | Rule | Severity | Fires when |
//! |---|---|---|
//! | `MF-EVAL-ID` | error | a case has no `id`, or two share one |
//! | `MF-EVAL-TODO` | error | an input or expectation still carries the skeleton's placeholder |
//! | `MF-EVAL-ARGS` | error | an expectation names an unknown tool or argument, or its known-good call violates the tool's input schema (type, enum, closed properties); warn when a required argument is not listed |
//! | `MF-EVAL-COVER` | error / warn | a catalog tool no case expects (error, naming its confusable partner) / fewer than 3 cases (warn) |
//! | `MF-EVAL-NEG` | error | fewer than 10% of cases are negative (no tool should be called) |
//! | `MF-EVAL-HOLDOUT` | error | fewer than the holdout share are `holdout: true`, or a case writes `holdout` as anything but `true` |
//! | `MF-EVAL-INTENT` | error | a call to a tool the catalog marks destructive carries `result` constraints: the lane-2 harness records it as an intent and never runs it, so they can never hold |
//! | `MF-EVAL-LEAK` | error | see [`crate::lint::eval_leak`] |

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use lighttrack_core::{known_good, ExpectedCalls, ToolEffect};

use super::schema_subset::violation;
use super::Suite;
use crate::finding::{sort, Finding, Severity};
use crate::lint::{confusable_pairs, eval_leak, eval_leak::case_at};

/// The default holdout share `evals init` draws and `evals check` requires.
pub const HOLDOUT_SHARE: f64 = 0.25;
/// The share of negative cases a suite needs.
pub const NEGATIVE_SHARE: f64 = 0.10;
/// Cases per tool below which coverage is thin.
pub const MIN_PER_TOOL: usize = 3;
/// The skeleton's placeholder; a suite carrying it has not been written yet.
pub const TODO: &str = "TODO";

fn err(rule: &str, at: impl Into<String>, msg: impl Into<String>) -> Finding {
    Finding::new(rule, Severity::Error, at, msg)
}

/// Every finding for `suite`, sorted errors first.
pub fn check(suite: &Suite, holdout_share: f64) -> Vec<Finding> {
    let mut out = Vec::new();
    let cat = &suite.catalog;
    let n = suite.cases.len();
    let mut ids = BTreeSet::new();
    let mut per_tool: BTreeMap<&str, usize> =
        cat.tools.iter().map(|t| (t.name.as_str(), 0)).collect();
    let (mut negatives, mut held) = (0usize, 0usize);

    for (i, c) in suite.cases.iter().enumerate() {
        let at = case_at(c, i);
        match c["id"].as_str().map(str::trim) {
            Some(id) if !id.is_empty() => {
                if !ids.insert(id.to_string()) {
                    out.push(err("MF-EVAL-ID", &at, "this id is used by another case"));
                }
            }
            _ => out.push(err("MF-EVAL-ID", &at, "every case needs a non-empty string `id` (the try ledger and reports name cases by it)")),
        }
        let input = c["input"].as_str().unwrap_or("");
        if input.trim().is_empty() || input.contains(TODO) {
            out.push(err(
                "MF-EVAL-TODO",
                &at,
                "write this case's user request (the input still carries the placeholder)",
            ));
        }
        if c["expected"].to_string().contains(TODO) {
            out.push(err(
                "MF-EVAL-TODO",
                &at,
                "the expectation still carries a TODO value; write the value the request names",
            ));
        }
        match c.get("holdout") {
            None => {}
            Some(Value::Bool(true)) => held += 1,
            Some(_) => out.push(err(
                "MF-EVAL-HOLDOUT",
                &at,
                "`holdout` is `true` or absent; never `false` or another value",
            )),
        }
        let exp = match ExpectedCalls::parse(&c["expected"].to_string()) {
            Ok(e) if c["expected"].get("calls").is_some() => e,
            Ok(_) | Err(_) => {
                out.push(err(
                    "MF-EVAL-ARGS",
                    &at,
                    "`expected` is not a tool-call expectation (`{\"calls\": [...]}`)",
                ));
                continue;
            }
        };
        if exp.is_negative() {
            negatives += 1;
        }
        let mut seen_here = BTreeSet::new();
        for call in &exp.calls {
            if seen_here.insert(call.name.as_str()) {
                if let Some(k) = per_tool.get_mut(call.name.as_str()) {
                    *k += 1;
                }
            }
        }
        let intents = intents(suite, &exp, &at);
        out.extend(args(suite, &exp, &at, intents.is_empty()));
        out.extend(intents);
    }

    let pairs = confusable_pairs(cat);
    for (tool, k) in &per_tool {
        let partner = pairs
            .iter()
            .find_map(|(a, b, _)| (a == tool).then_some(b).or((b == tool).then_some(a)));
        if *k == 0 {
            let why = match partner {
                Some(p) => format!(
                    "no case expects this tool, and its description is confusable with `{p}`: a \
                     model that swaps them goes unseen"
                ),
                None => "no case expects this tool".to_string(),
            };
            out.push(err("MF-EVAL-COVER", *tool, why));
        } else if *k < MIN_PER_TOOL {
            out.push(Finding::new(
                "MF-EVAL-COVER",
                Severity::Warn,
                *tool,
                format!("{k} case(s) expect this tool; write at least {MIN_PER_TOOL} (a direct request and paraphrases)"),
            ));
        }
    }
    let need_neg = (n as f64 * NEGATIVE_SHARE).floor() as usize;
    if negatives < need_neg {
        out.push(err(
            "MF-EVAL-NEG",
            "suite",
            format!("{negatives} of {n} cases are negative; at least {need_neg} must expect no call (requests near the domain that no tool serves)"),
        ));
    }
    let need_held = (n as f64 * holdout_share).floor() as usize;
    if held < need_held {
        out.push(err(
            "MF-EVAL-HOLDOUT",
            "suite",
            format!("{held} of {n} cases are `holdout: true`; at least {need_held} must be (`lt-runner try` never shows them, the gate always runs them)"),
        ));
    }
    out.extend(eval_leak(cat, &suite.cases));
    sort(&mut out);
    out
}

/// `MF-EVAL-INTENT` for one expectation: result constraints on a call the harness never runs.
fn intents(suite: &Suite, exp: &ExpectedCalls, at: &str) -> Vec<Finding> {
    exp.calls
        .iter()
        .filter(|c| !c.result.is_empty())
        .filter(|c| {
            suite
                .catalog
                .tool(&c.name)
                .is_some_and(|t| t.annotations.effect() == ToolEffect::Destructive)
        })
        .map(|c| {
            err(
                "MF-EVAL-INTENT",
                at,
                format!(
                    "`{}` is destructive, so the eval harness records it as an intent and never \
                     runs it; drop its `result` constraints (its name and arguments are still scored)",
                    c.name
                ),
            )
        })
        .collect()
}

/// `MF-EVAL-ARGS` for one expectation. `synth` is false when `MF-EVAL-INTENT` already explains why
/// no known-good answer exists, so the case is not reported twice.
fn args(suite: &Suite, exp: &ExpectedCalls, at: &str, synth: bool) -> Vec<Finding> {
    let cat = &suite.catalog;
    let mut out = Vec::new();
    for call in &exp.calls {
        let Some(tool) = cat.tool(&call.name) else {
            out.push(err(
                "MF-EVAL-ARGS",
                at,
                format!("expects `{}`, which the catalog does not list", call.name),
            ));
            continue;
        };
        let schema = &tool.input_schema;
        let props = schema["properties"].as_object();
        for arg in call.args.keys() {
            let declared = props.is_some_and(|p| p.contains_key(arg));
            if !declared && schema["additionalProperties"] == Value::Bool(false) {
                out.push(err(
                    "MF-EVAL-ARGS",
                    at,
                    format!("`{}.{arg}` is not an argument the tool declares", call.name),
                ));
            }
        }
        for req in schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !call.args.contains_key(req) {
                out.push(Finding::new(
                    "MF-EVAL-ARGS",
                    Severity::Warn,
                    at,
                    format!("`{}` requires `{req}`, which this case does not constrain; a wrong value would pass", call.name),
                ));
            }
        }
    }
    if let (true, Err(why)) = (synth, known_good(exp, Some(cat))) {
        out.push(err(
            "MF-EVAL-ARGS",
            at,
            format!("no known-good call can be built: {why}"),
        ));
    }
    // Every value the case names (`eq`, each of `in`, an `example`) must be one a valid call could
    // send; `present` / `any` name no value, and `regex` / `range` / `contains` are checked as written.
    for call in &exp.calls {
        let Some(tool) = cat.tool(&call.name) else {
            continue;
        };
        for (arg, con) in &call.args {
            let Some(s) = tool.input_schema["properties"].get(arg) else {
                continue;
            };
            let named = con
                .eq
                .iter()
                .chain(con.one_of.iter().flatten())
                .chain(con.example.iter());
            if let Some(why) = named
                .filter_map(|v| violation(s, v, &format!("{}.{arg}", call.name)))
                .next()
            {
                out.push(err(
                    "MF-EVAL-ARGS",
                    at,
                    format!("a value this case expects is invalid: {why}"),
                ));
            }
        }
    }
    out
}
