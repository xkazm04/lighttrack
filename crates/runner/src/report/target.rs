//! One target's line of the gate report, read off the run report the runner posted — never
//! recomputed. Every number here is a field the verdict already wrote; this only renames it.

use serde_json::{json, Map, Value};

use lighttrack_core::BenchmarkRun;

use crate::history::{case_scores, dataset_version, previous_run, Comparable, Instrument};

/// What the gate report says about a target's run status. `downgraded` is the gate having turned
/// the runner's verdict into unverified — the line may never be stronger than the decision.
pub(crate) fn verdict_of(status: &str, downgraded: bool) -> &'static str {
    match status {
        "passed" if !downgraded => "passed",
        "regressed" if !downgraded => "regressed",
        _ => "unverified",
    }
}

/// The comparison a run's verdict rested on, from its `significance` block: `paired` only when the
/// paired test ran, `scalar` for a compare against the benchmark's `baseline_score` (a CI test, or
/// at n<2 a bare compare — either way against a constant, not a previous run), `none` otherwise.
pub(crate) fn baseline_of(run: &BenchmarkRun, baseline_score: Option<f64>) -> Value {
    let sig = &run.report["significance"];
    let kind = match sig["method"].as_str() {
        Some("paired-z") => "paired",
        Some("unpaired-ci") | Some("scalar") => "scalar",
        _ => "none",
    };
    let mut b = Map::new();
    b.insert("kind".into(), json!(kind));
    if kind == "paired" {
        put(&mut b, "n", &sig["paired_cases"]);
        put(&mut b, "mean_delta", &sig["mean_delta_vs_previous"]);
        put(&mut b, "p", &sig["p_value"]);
        put(&mut b, "alpha", &sig["alpha_per_comparison"]);
    }
    if kind != "none" {
        if let Some(s) = baseline_score {
            b.insert("score".into(), json!(s));
        }
    }
    Value::Object(b)
}

/// The target's entry: `{target, run_id, n, mean, ci_low, ci_high, pass_rate, cost_usd?, verdict,
/// baseline, power?}`. A value the run did not record is omitted, never written as 0 or null.
pub(crate) fn entry(run: &BenchmarkRun, baseline_score: Option<f64>, downgraded: bool) -> Value {
    let r = &run.report;
    let mut e = Map::new();
    put(&mut e, "target", &r["target"]);
    e.insert("run_id".into(), json!(run.id));
    let n = r["n"].as_u64().unwrap_or(run.n_cases as u64);
    e.insert("n".into(), json!(n));
    // Cells a spent seat kept from running (track residue): beside `n`, so a small one explains
    // itself. Only when there were any.
    if r["not_run"].as_u64().is_some_and(|k| k > 0) {
        put(&mut e, "not_run", &r["not_run"]);
    }
    if n == 0 {
        // Nothing was judged: a mean, an interval, a pass rate or a cost of 0 would be numbers
        // this run never measured. Absent, not zero.
        e.insert("verdict".into(), json!(verdict_of(&run.status, downgraded)));
        e.insert("baseline".into(), json!({ "kind": "none" }));
        return Value::Object(e);
    }
    match &r["mean"] {
        Value::Null => {
            if let Some(m) = run.mean_score {
                e.insert("mean".into(), json!(m));
            }
        }
        m => {
            e.insert("mean".into(), m.clone());
        }
    }
    put(&mut e, "ci_low", &r["ci95"][0]);
    put(&mut e, "ci_high", &r["ci95"][1]);
    if let Some(p) = run.pass_rate {
        e.insert("pass_rate".into(), json!(p));
    }
    // An unpriced model makes the figure a lower bound the report cannot label, so it says nothing.
    let unpriced = r["price_warnings"]
        .as_array()
        .is_some_and(|w| !w.is_empty());
    if !unpriced {
        e.insert("cost_usd".into(), json!(run.cost_usd));
    }
    e.insert("verdict".into(), json!(verdict_of(&run.status, downgraded)));
    e.insert("baseline".into(), baseline_of(run, baseline_score));
    // What the paired test could have seen, as the verdict recorded it. Copied, never recomputed.
    put(&mut e, "power", &r["significance"]["power"]);
    Value::Object(e)
}

/// The run this one's paired test ran against, chosen by the same rule the verdict used.
pub(crate) fn paired_previous<'a>(
    run: &BenchmarkRun,
    history: &'a [BenchmarkRun],
) -> Option<&'a BenchmarkRun> {
    if run.report["significance"]["method"].as_str() != Some("paired-z") {
        return None;
    }
    let target = run.report["target"].as_str()?;
    let mine = case_scores(&run.report)?;
    previous_run(
        history,
        &Comparable {
            target,
            current: &mine,
            dsv: dataset_version(&run.report),
            instrument: &Instrument::of_report(&run.report),
        },
    )
    .map(|(r, _)| r)
}

/// Per-dimension means across `runs`, weighted by each run's `n`.
pub(crate) fn dimension_means(runs: &[&BenchmarkRun]) -> Map<String, Value> {
    let mut acc: Map<String, Value> = Map::new();
    let mut sums: std::collections::BTreeMap<String, (f64, f64)> = Default::default();
    for run in runs {
        let w = run.report["n"]
            .as_f64()
            .unwrap_or(run.n_cases as f64)
            .max(1.0);
        if let Some(dims) = run.report["dimensions"].as_object() {
            for (k, v) in dims {
                if let Some(m) = v.as_f64() {
                    let s = sums.entry(k.clone()).or_default();
                    s.0 += m * w;
                    s.1 += w;
                }
            }
        }
    }
    for (k, (s, w)) in sums {
        acc.insert(k, json!(((s / w) * 1000.0).round() / 1000.0));
    }
    acc
}

fn put(m: &mut Map<String, Value>, k: &str, v: &Value) {
    if !v.is_null() {
        m.insert(k.into(), v.clone());
    }
}
