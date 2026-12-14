use serde_json::{json, Value};

use lighttrack_core::{Benchmark, BenchmarkRun};

use super::md::{badge, marker_for, MARKER_PREFIX};
use super::{build, render_md, ReportInput};
use crate::gate::{decide, unused_baseline, GateDecision, JudgeTrust, TRUST_NOT_APPLICABLE};

fn bench(baseline: Option<f64>) -> Benchmark {
    serde_json::from_value(json!({
        "id": "b1", "name": "support-replies", "rubric": "", "judge_model": "opus@xhigh",
        "rubric_id": "r1", "baseline_score": baseline,
    }))
    .unwrap()
}

/// A compare-mode run the way `post_run` writes one, with the significance block `verdict` left.
fn run(id: &str, status: &str, method: &str, finished: &str, scores: &[f64]) -> BenchmarkRun {
    let cases: Vec<Value> = scores
        .iter()
        .enumerate()
        .map(|(i, s)| json!({ "case": i + 1, "score": s }))
        .collect();
    let mut sig = json!({ "method": method, "alpha_per_comparison": 0.05, "caveats": ["small-n"] });
    if method == "paired-z" {
        sig["p_value"] = json!(0.012);
        sig["mean_delta_vs_previous"] = json!(-0.5);
        sig["paired_cases"] = json!(scores.len());
    }
    serde_json::from_value(json!({
        "id": id, "benchmark_id": "b1", "finished_at": finished, "n_cases": scores.len(),
        "mean_score": 0.5, "pass_rate": 0.5, "cost_usd": 0.0, "status": status,
        "report": { "mode": "compare", "target": "svc", "n": scores.len(), "mean": 0.5,
                    "ci95": [0.1, 0.9], "partial": false, "cases": cases,
                    "dimensions": { "ok": 0.5 }, "significance": sig,
                    "price_warnings": ["openai/fake"] },
    }))
    .unwrap()
}

fn report(
    b: &Benchmark,
    status: &str,
    d: &GateDecision,
    trust: &str,
    runs: &[BenchmarkRun],
    history: &[BenchmarkRun],
) -> Value {
    let trust = JudgeTrust {
        trust: Some(trust.into()),
        ..Default::default()
    };
    build(&ReportInput {
        bench: b,
        project: "ci",
        spec_digest: None,
        status,
        decision: d,
        trust: &trust,
        runs,
        history,
        notes: &[],
    })
}

#[test]
fn absent_values_are_omitted_keys_never_zero_or_null() {
    let b = bench(None);
    let d = decide("no_baseline", Some(TRUST_NOT_APPLICABLE));
    let mine = [run(
        "r2",
        "no_baseline",
        "none",
        "2026-12-02T00:00:00Z",
        &[1.0, 0.0],
    )];
    let r = report(&b, "no_baseline", &d, TRUST_NOT_APPLICABLE, &mine, &[]);
    assert_eq!(r["schema"], json!("lighttrack-gate-report/1"));
    assert!(r.get("spec_digest").is_none(), "no spec, no digest key");
    let t = &r["targets"][0];
    assert!(
        t.get("cost_usd").is_none(),
        "unpriced: the figure is a lower bound, so it is not stated"
    );
    assert_eq!(t["baseline"], json!({ "kind": "none" }));
    assert_eq!(r["decision"]["verdict"], json!("unverified"));
    assert_eq!(r["decision"]["code"], json!(4));
    assert_eq!(
        r["judge"],
        json!({ "trust": "not_applicable" }),
        "no model named for no judge"
    );
    assert!(r["dimensions"][0].get("baseline_mean").is_none());
    for v in r["targets"][0].as_object().unwrap().values() {
        assert!(!v.is_null(), "{t}");
    }
}

#[test]
fn a_deterministic_regression_is_reported_as_one_and_exits_3() {
    let b = bench(Some(0.3));
    let d = decide("regressed", Some(TRUST_NOT_APPLICABLE));
    let prev = [run(
        "r1",
        "passed",
        "unpaired-ci",
        "2026-12-01T00:00:00Z",
        &[1.0, 1.0],
    )];
    let mine = [run(
        "r2",
        "regressed",
        "paired-z",
        "2026-12-02T00:00:00Z",
        &[0.0, 1.0],
    )];
    let r = report(&b, "regressed", &d, TRUST_NOT_APPLICABLE, &mine, &prev);
    assert_eq!(r["decision"]["code"], json!(3));
    assert_eq!(r["decision"]["verdict"], json!("regressed"));
    let base = &r["targets"][0]["baseline"];
    assert_eq!(base["kind"], json!("paired"));
    assert_eq!(base["p"], json!(0.012));
    assert_eq!(base["score"], json!(0.3));
    assert_eq!(r["targets"][0]["verdict"], json!("regressed"));
    assert_eq!(
        r["dimensions"][0]["baseline_mean"],
        json!(0.5),
        "from the paired previous run"
    );
}

#[test]
fn a_regression_an_unproven_judge_produced_is_reported_unverified_everywhere() {
    let b = bench(Some(0.3));
    let d = decide("regressed", Some("unknown"));
    let mine = [run(
        "r2",
        "regressed",
        "unpaired-ci",
        "2026-12-02T00:00:00Z",
        &[0.0, 0.0],
    )];
    let r = report(&b, "regressed", &d, "unknown", &mine, &[]);
    assert_eq!(r["decision"]["verdict"], json!("unverified"));
    assert_eq!(
        r["targets"][0]["verdict"],
        json!("unverified"),
        "never stronger than the decision"
    );
    assert_eq!(
        r["targets"][0]["baseline"]["kind"],
        json!("scalar"),
        "a floor compare is labelled one"
    );
    assert_eq!(r["judge"]["model"], json!("opus@xhigh"));
    let md = render_md(&r);
    assert!(!md.contains('✅'), "{md}");
}

#[test]
fn the_badge_is_never_green_for_unverified_or_partial() {
    assert_eq!(badge("passed", false), "✅ PASSED");
    assert!(!badge("passed", true).contains('✅'), "partial");
    assert!(!badge("unverified", false).contains('✅'));
    assert!(badge("regressed", false).contains("REGRESSED"));
    let b = bench(Some(0.3));
    let d = decide("partial", Some(TRUST_NOT_APPLICABLE));
    let mut partial = run(
        "r2",
        "partial",
        "unpaired-ci",
        "2026-12-02T00:00:00Z",
        &[1.0],
    );
    partial.report["partial"] = json!(true);
    // Partial because a seat ran out (track residue): the report says how many cells that was,
    // and the decision is the same unverified exit 4 any partial run gets.
    partial.report["not_run"] = json!(2);
    let r = report(&b, "partial", &d, TRUST_NOT_APPLICABLE, &[partial], &[]);
    assert_eq!(r["targets"][0]["not_run"], json!(2));
    assert_eq!(r["decision"]["code"], json!(4));
    let md = render_md(&r);
    assert!(
        md.contains("**Seat spent** — `svc` did not run 2 case(s)"),
        "{md}"
    );
    assert!(
        md.starts_with(&format!(
            "{}\n",
            marker_for(r["benchmark"]["name"].as_str().unwrap())
        )),
        "the per-benchmark marker is the first line"
    );
    assert!(md.starts_with(MARKER_PREFIX));
    assert!(md.contains("⚠️ UNVERIFIED") && !md.contains('✅'), "{md}");
}

#[test]
fn a_paired_pass_without_a_floor_names_no_score() {
    let b = bench(None);
    let d = decide("passed", Some(TRUST_NOT_APPLICABLE));
    let mine = [run(
        "r2",
        "passed",
        "paired-z",
        "2026-12-02T00:00:00Z",
        &[1.0, 1.0],
    )];
    let r = report(&b, "passed", &d, TRUST_NOT_APPLICABLE, &mine, &[]);
    assert_eq!(r["decision"]["verdict"], json!("passed"));
    let base = &r["targets"][0]["baseline"];
    assert_eq!(base["kind"], json!("paired"));
    assert!(base.get("score").is_none(), "no floor, no score key");
}

#[test]
fn a_pass_forced_unverified_by_an_unused_baseline_is_unverified_on_every_line() {
    let b = bench(Some(0.3));
    let why = "baseline b.json was recorded for a different spec; not used";
    let d = unused_baseline(decide("passed", Some(TRUST_NOT_APPLICABLE)), Some(why));
    let mine = [run(
        "r2",
        "passed",
        "unpaired-ci",
        "2026-12-02T00:00:00Z",
        &[1.0, 1.0],
    )];
    let r = report(&b, "passed", &d, TRUST_NOT_APPLICABLE, &mine, &[]);
    assert_eq!(r["decision"]["code"], json!(4));
    assert_eq!(r["decision"]["verdict"], json!("unverified"));
    assert!(r["decision"]["reason"].as_str().unwrap().contains(why));
    assert_eq!(
        r["targets"][0]["verdict"],
        json!("unverified"),
        "never stronger than the decision"
    );
    assert!(!render_md(&r).contains('✅'));
}

#[test]
fn two_gates_get_two_markers_and_an_html_comment_cannot_be_closed_early() {
    assert_ne!(marker_for("support"), marker_for("billing"));
    assert_eq!(marker_for("a--b"), "<!-- lighttrack-eval-gate:a-b -->");
    assert_eq!(badge("errored", false), "⛔ ERRORED");
}
