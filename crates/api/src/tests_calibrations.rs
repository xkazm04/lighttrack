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
    assert_eq!(v["trusted"], true, "{v}");
    assert_eq!(v["low_n"], true, "n=5 is disclosed as low-n: {v}");
}

#[tokio::test]
async fn a_measurement_of_nothing_is_refused() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (st, v) = post(&app, "/v1/calibrations", rec(0.0, 0, false)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
}
