//! `POST /v1/calibrations`: the server derives `trusted`, and refuses a measurement of nothing.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use crate::redact::Redactor;
use crate::tests_ingest::setup;

async fn post(app: &axum::Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("authorization", "Bearer admin-secret")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn rec(kappa: f64, n: u32, trusted: bool) -> Value {
    json!({
        "project_id": "p1", "judge": "anthropic/haiku", "rubric_id": "rb1",
        "kappa": kappa, "pearson": 0.5, "mae": 0.1, "rmse": 0.2,
        "n": n, "kappa_bar": 0.6, "trusted": trusted,
    })
}

#[tokio::test]
async fn a_declared_verdict_is_ignored_and_recomputed() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (st, v) = post(&app, "/v1/calibrations", rec(0.2, 40, true)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(
        v["trusted"], false,
        "client claimed trusted at kappa 0.2: {v}"
    );
    assert_eq!(v["low_n"], false);
    let (_, v) = post(&app, "/v1/calibrations", rec(0.9, 5, false)).await;
    // WP7: low_n is binding, and a claim with no class counts can never be trusted.
    assert_eq!(v["trusted"], false, "{v}");
    assert_eq!(v["low_n"], true, "n=5 is disclosed as low-n: {v}");
    assert_eq!(v["provenance"], "client_claimed", "{v}");
    let reasons = v["trust_reasons"].to_string();
    assert!(
        reasons.contains("insufficient_n") && reasons.contains("no_class_counts"),
        "{v}"
    );
    // Even a large, high-kappa claim stays untrusted without its class balance.
    let (_, v) = post(&app, "/v1/calibrations", rec(0.9, 500, true)).await;
    assert_eq!(v["trusted"], false, "{v}");
}

#[tokio::test]
async fn a_measurement_of_nothing_is_refused() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (st, v) = post(&app, "/v1/calibrations", rec(0.0, 0, false)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
}

#[tokio::test]
async fn a_record_whose_class_counts_make_kappa_undefined_is_refused() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    // The runner's own counts: every human label is pass, so a kappa of 1.0 is a number about nothing.
    for (h, j) in [(40, 40), (40, 12), (0, 12), (12, 0), (12, 40)] {
        let mut body = rec(1.0, 40, true);
        body["human_pass"] = json!(h);
        body["judge_pass"] = json!(j);
        let (st, v) = post(&app, "/v1/calibrations", body).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "human={h} judge={j}: {v}");
    }
    // n=1 can never hold two classes on a side.
    let mut one = rec(1.0, 1, true);
    one["human_pass"] = json!(1);
    one["judge_pass"] = json!(1);
    let (st, _) = post(&app, "/v1/calibrations", one).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // Mixed classes on both sides are fine, and counts are not echoed as stored fields.
    let mut ok = rec(0.9, 40, false);
    ok["human_pass"] = json!(20);
    ok["judge_pass"] = json!(18);
    let (st, v) = post(&app, "/v1/calibrations", ok).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["trusted"], true);
}

#[tokio::test]
async fn a_kappa_outside_unit_range_is_a_400_and_a_negative_one_is_accepted() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (st, v) = post(&app, "/v1/calibrations", rec(-0.6, 40, false)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["trusted"], false);
    let (st, _) = post(&app, "/v1/calibrations", rec(1.4, 40, false)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_negative_kappa_score_reaches_the_score_store() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    let score = |kind: &str, value: f64| {
        json!({
            "project_id": "p1", "rubric": "lt:calibration:anthropic/haiku", "kind": kind,
            "value": value, "max": 1.0, "scored_by": "anthropic/haiku",
        })
    };
    let (st, v) = post(&app, "/v1/scores", score("calibration", -0.5)).await;
    assert_eq!(
        st,
        StatusCode::OK,
        "worse-than-chance kappa must reach alerting: {v}"
    );
    let (st, _) = post(&app, "/v1/scores", score("calibration", -1.5)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // Only a calibration score may be negative.
    let (st, _) = post(&app, "/v1/scores", score("freeform", -0.5)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_invented_determinism_label_is_not_stored_and_says_why() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    let body = |d: &str| {
        json!({
            "project_id": "p1", "rubric": "quality", "value": 0.8, "max": 1.0,
            "scored_by": "anthropic/haiku", "detail": { "determinism": d },
        })
    };
    let (st, v) = post(&app, "/v1/scores", body("Best-Effort")).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["detail"]["determinism"], "best-effort");
    let (st, v) = post(&app, "/v1/scores", body("perfectly-reproducible")).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(v["detail"].get("determinism").is_none(), "{v}");
    assert!(v["detail"]["notes"][0]
        .as_str()
        .unwrap()
        .contains("perfectly-reproducible"));
}

/// The gate looks a judge up by the benchmark's own spelling, and calibrations are written under
/// `provider/model`. A benchmark naming a bare model used to read `unknown` forever.
#[tokio::test]
async fn a_bare_judge_model_finds_the_calibration_under_its_canonical_key() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (st, b) = post(
        &app,
        "/v1/projects/p1/benchmarks",
        json!({ "name": "triage", "rubric": "", "rubric_id": "rb1",
                "judge_model": "claude-haiku-4-5", "dataset": [{ "input": "x" }] }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{b}");
    let gate = format!("/v1/benchmarks/{}/gate", b["id"].as_str().unwrap());
    let get = |uri: String| {
        let app = app.clone();
        async move {
            let req = Request::builder()
                .uri(uri)
                .header("authorization", "Bearer admin-secret")
                .body(Body::empty())
                .unwrap();
            let resp = app.oneshot(req).await.unwrap();
            let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null)
        }
    };
    let before = get(gate.clone()).await;
    assert_eq!(before["judge_trust"]["trust"], "unknown", "{before}");

    let mut trusted = rec(0.9, 40, false);
    trusted["judge"] = json!("anthropic/claude-haiku-4-5");
    trusted["human_pass"] = json!(20);
    trusted["judge_pass"] = json!(18);
    let (st, v) = post(&app, "/v1/calibrations", trusted).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["trusted"], true, "{v}");

    let after = get(gate).await;
    assert_eq!(after["judge_trust"]["trust"], "trusted", "{after}");
    // The trust endpoint answers the same for either spelling.
    for judge in ["claude-haiku-4-5", "anthropic/claude-haiku-4-5"] {
        let t = get(format!(
            "/v1/judges/trust?project=p1&rubric_id=rb1&judge={judge}"
        ))
        .await;
        assert_eq!(t["trust"], "trusted", "{judge}: {t}");
    }
    // Another provider's model of the same name is another judge.
    let other =
        get("/v1/judges/trust?project=p1&rubric_id=rb1&judge=openai/claude-haiku-4-5".into()).await;
    assert_eq!(other["trust"], "unknown", "{other}");
}
