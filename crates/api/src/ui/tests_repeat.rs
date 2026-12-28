//! The judge against itself on the viewer: a "Flips" cell on the Judge Card and on every κ series
//! row of the Judge page — `12% (3 runs)` when `calibrate --repeat` measured it, `—` when not.

use axum::http::StatusCode;
use lighttrack_core::time::Timestamp;
use lighttrack_core::{CalibrationEvidence, CalibrationRecord, Repeatability};
use serde_json::{json, Value};

use super::judge_view::flips;
use super::tests::{get, post};
use crate::redact::Redactor;
use crate::tests_ingest::setup;

const KEY: Option<&str> = Some("admin-secret");

fn record(repeat: Option<Repeatability>) -> CalibrationRecord {
    let mut r: CalibrationRecord = serde_json::from_value(json!({
        "judge": "j", "kappa": 0.7, "pearson": 0.6, "mae": 0.1, "rmse": 0.2, "n": 40,
        "kappa_bar": 0.6, "trusted": true,
    }))
    .unwrap();
    r.evidence = Some(CalibrationEvidence {
        repeatability: repeat,
        ..CalibrationEvidence::from_counts(40, 20, 20)
    });
    r
}

#[test]
fn the_flips_cell_reads_rate_and_runs_or_a_dash() {
    let measured = record(Some(Repeatability {
        repeats: 3,
        items: 25,
        flipped: 3,
        flip_rate: 0.12,
    }));
    assert_eq!(flips(Some(&measured)), "12% (3 runs)");
    assert_eq!(flips(Some(&record(None))), "\u{2014}");
    assert_eq!(flips(None), "\u{2014}");
    let mut bare = record(None);
    bare.evidence = None;
    assert_eq!(flips(Some(&bare)), "\u{2014}", "a pre-evidence record");
}

/// A project, a benchmark judged by `judge-1`, one finished run, and a calibration of that judge.
async fn seeded(evidence: Value) -> (axum::Router, String) {
    let (state, _s) = setup(Redactor::off());
    let api = crate::build_router(state.clone());
    let app = super::router(state);
    post(&api, "/v1/projects", json!({ "id": "p1", "name": "p1" })).await;
    let b = post(
        &api,
        "/v1/projects/p1/benchmarks",
        json!({ "name": "triage", "rubric": "r", "judge_model": "judge-1" }),
    )
    .await;
    let bid = b["id"].as_str().unwrap().to_string();
    let at = Timestamp::now();
    post(
        &api,
        "/v1/benchmark-runs",
        json!({
            "id": "run-a", "benchmark_id": bid, "started_at": at, "finished_at": at, "n_cases": 1,
            "mean_score": 0.6, "pass_rate": 1.0, "cost_usd": 0.0, "status": "passed",
            "report": { "target": "claude/haiku@low", "judge_model": "judge-1" }
        }),
    )
    .await;
    let rec = post(
        &api,
        "/v1/calibrations",
        json!({
            "project_id": "p1", "judge": "judge-1", "kappa": 0.7, "pearson": 0.6, "mae": 0.1,
            "rmse": 0.2, "n": 40, "kappa_bar": 0.6, "trusted": false,
            "human_pass": 20, "judge_pass": 20, "evidence": evidence,
        }),
    )
    .await;
    assert_eq!(rec["judge"], "judge-1", "{rec}");
    (app, bid)
}

#[tokio::test]
async fn the_judge_page_shows_the_flip_rate_on_the_card_and_the_series_row() {
    let ev = json!({ "human_pass": 0, "human_fail": 0, "judge_pass": 0, "judge_fail": 0,
        "repeatability": { "repeats": 3, "items": 25, "flipped": 3, "flip_rate": 0.12 } });
    let (app, bid) = seeded(ev).await;
    let (st, body, _) = get(&app, &format!("/ui/judge?benchmark={bid}"), KEY).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(
        body.contains("<dt>Flips</dt><dd class=\"num\">12% (3 runs)</dd>"),
        "the Judge Card's Flips cell: {body}"
    );
    assert!(
        body.contains("flips <strong class=\"num\">12% (3 runs)</strong>"),
        "the series row: {body}"
    );
}

#[tokio::test]
async fn an_unmeasured_judge_shows_a_dash_not_zero() {
    let (app, bid) = seeded(Value::Null).await;
    let (st, body, _) = get(&app, &format!("/ui/judge?benchmark={bid}"), KEY).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(
        body.contains("<dt>Flips</dt><dd class=\"num\">\u{2014}</dd>"),
        "{body}"
    );
    assert!(
        !body.contains("(3 runs)") && !body.contains("0% ("),
        "{body}"
    );
}

/// The server's sentence about the best rule with no model, under the interval of the same card.
#[tokio::test]
async fn the_judge_page_carries_the_no_model_baseline() {
    let baseline = |kappa: f64, lo: f64, hi: f64| {
        json!({ "human_pass": 0, "human_fail": 0, "judge_pass": 0, "judge_fail": 0,
            "baseline": { "rule": "check:kind", "kappa": kappa, "judge_kappa": 0.7,
                          "lo": lo, "hi": hi, "n": 40 } })
    };
    for (ev, standing, text) in [
        (
            baseline(0.7, -0.1, 0.1),
            "no_better",
            "No better than a rule",
        ),
        (baseline(0.6, -0.1, 0.3), "not_shown", "Not shown to beat"),
        (baseline(0.36, 0.2, 0.5), "beaten", "Beats the <code>kind"),
    ] {
        let (app, bid) = seeded(ev).await;
        let (_, body, _) = get(&app, &format!("/ui/judge?benchmark={bid}"), KEY).await;
        let shown = format!("data-standing=\"{standing}\"");
        assert!(body.contains(&shown) && body.contains(text), "{body}");
        assert!(body.contains("verdict v-trusted"), "still trusted: {body}");
    }
}
