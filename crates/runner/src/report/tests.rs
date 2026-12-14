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

/// The Lab fixture's power block (36 paired cases, sd 0.2262) as `annotate_verdict` writes it.
fn with_power(mut r: BenchmarkRun) -> BenchmarkRun {
    r.report["significance"]["power"] = json!({
        "detectable_drop": 0.1056, "power": 0.8, "alpha_per_comparison": 0.05,
        "sd_paired": 0.2262, "paired_cases": 36, "cases_for": { "0.05": 161, "0.03": 447 },
    });
    r
}

#[test]
fn a_pass_says_once_what_drop_it_could_have_seen() {
    let b = bench(None);
    let d = decide("passed", Some(TRUST_NOT_APPLICABLE));
    let mine = [with_power(run(
        "r2",
        "passed",
        "paired-z",
        "2026-12-02T00:00:00Z",
        &[1.0, 1.0],
    ))];
    let r = report(&b, "passed", &d, TRUST_NOT_APPLICABLE, &mine, &[]);
    assert_eq!(
        r["targets"][0]["power"]["detectable_drop"],
        json!(0.1056),
        "copied from the run report"
    );
    let md = render_md(&r);
    let sentence = "Passed. This run could detect a drop of 10.6 pts or more; a smaller one would \
                    pass unnoticed. 161 cases would detect 5 pts.";
    assert_eq!(md.matches(sentence).count(), 1, "{md}");
    assert_eq!(md.matches("could detect").count(), 1, "{md}");
    // The marker is still the first line, unchanged.
    assert_eq!(
        md.lines().next(),
        Some("<!-- lighttrack-eval-gate:support-replies -->")
    );
    // The sentence sits directly under the table, before the caveats.
    let table_end = md.rfind("| svc |").expect("the target row");
    let at = md.find(sentence).expect("the sentence");
    assert!(table_end < at && at < md.find("**Caveats**").expect("caveats"));
}

#[test]
fn no_paired_test_means_no_power_sentence() {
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
    assert!(r["targets"][0].get("power").is_none());
    assert!(!render_md(&r).contains("could detect"));
}

#[test]
fn an_unverified_run_states_its_floor_without_claiming_a_pass() {
    let b = bench(None);
    let why = "baseline b.json was recorded for a different spec; not used";
    let d = unused_baseline(decide("passed", Some(TRUST_NOT_APPLICABLE)), Some(why));
    let mine = [with_power(run(
        "r2",
        "passed",
        "paired-z",
        "2026-12-02T00:00:00Z",
        &[1.0, 1.0],
    ))];
    let md = render_md(&report(&b, "passed", &d, TRUST_NOT_APPLICABLE, &mine, &[]));
    assert!(
        md.contains("This run could detect a drop of 10.6 pts or more."),
        "{md}"
    );
    assert!(!md.contains("Passed. This run"), "{md}");
}

#[test]
fn the_judge_line_prints_the_interval_when_the_record_has_one() {
    let b = bench(Some(0.3));
    let d = decide("passed", Some("trusted"));
    let mine = [run(
        "r2",
        "passed",
        "unpaired-ci",
        "2026-12-02T00:00:00Z",
        &[1.0, 1.0],
    )];
    let with = |trust: &str, interval: Option<Value>| {
        let trust = JudgeTrust {
            trust: Some(trust.into()),
            interval,
            ..Default::default()
        };
        build(&ReportInput {
            bench: &b,
            project: "ci",
            spec_digest: None,
            status: "passed",
            decision: &d,
            trust: &trust,
            runs: &mine,
            history: &[],
            notes: &[],
        })
    };
    let iv = json!({ "lo": 0.36, "hi": 0.79, "decided": "undecided",
                     "labels_to_decide": 4700, "method": "bootstrap_by_case" });
    let r = with("trusted", Some(iv.clone()));
    assert_eq!(r["judge"]["interval"], iv);
    let md = render_md(&r);
    assert!(
        md.contains(
            "trust: trusted · κ 95% interval [0.36, 0.79], undecided: about 4700 more labels \
             would decide"
        ),
        "{md}"
    );
    let decided = json!({ "lo": 0.65, "hi": 0.9, "decided": "trusted",
                          "method": "bootstrap_by_case" });
    let md = render_md(&with("trusted", Some(decided)));
    assert!(
        md.contains("κ 95% interval [0.65, 0.90], decided (trusted)"),
        "{md}"
    );
    // No interval on the record, or no judge to qualify: the line is as it was.
    let r = with("trusted", None);
    assert!(r["judge"].get("interval").is_none());
    assert!(!render_md(&r).contains("95% interval"));
    assert!(with(TRUST_NOT_APPLICABLE, Some(iv))["judge"]
        .get("interval")
        .is_none());
}
