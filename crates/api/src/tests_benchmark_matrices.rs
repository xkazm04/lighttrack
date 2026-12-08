//! The matrix verdict route: stored as the runner computed it, readable by id and as `latest`,
//! stamped with the benchmark's own project, and refused when malformed.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::redact::Redactor;
use crate::tests_ingest::setup;

async fn call(app: &axum::Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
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

async fn benchmark(app: &axum::Router) -> String {
    let (st, b) = call(
        app,
        "POST",
        "/v1/projects/p1/benchmarks",
        json!({ "name": "m", "rubric": "r" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{b}");
    b["id"].as_str().unwrap().to_string()
}

fn body(status: &str) -> Value {
    json!({
        "status": status, "n_cases": 6, "run_ids": ["r1", "r2"],
        // Whatever the body claims about identity is overwritten from the authorized benchmark.
        "benchmark_id": "forged", "project_id": "forged",
        "summary": {
            "frontier": { "non_dominated": ["a"] },
            "recommendation": { "label": "a", "caveats": ["subset"] },
        },
    })
}

#[tokio::test]
async fn a_posted_matrix_reads_back_by_id_and_as_latest() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    let bid = benchmark(&app).await;
    let uri = format!("/v1/benchmarks/{bid}/matrices");

    let (st, first) = call(&app, "POST", &uri, body("partial")).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    assert_eq!(
        first["benchmark_id"],
        bid.as_str(),
        "identity is not the body's"
    );
    assert_eq!(first["project_id"], "p1");
    let (_, second) = call(&app, "POST", &uri, body("passed")).await;

    let (st, got) = call(
        &app,
        "GET",
        &format!("{uri}/{}", first["id"].as_str().unwrap()),
        Value::Null,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{got}");
    assert_eq!(got["summary"]["recommendation"]["caveats"][0], "subset");
    let (_, latest) = call(&app, "GET", &format!("{uri}/latest"), Value::Null).await;
    assert_eq!(latest["id"], second["id"]);
    let (_, list) = call(&app, "GET", &uri, Value::Null).await;
    assert_eq!(list.as_array().map(Vec::len), Some(2));
    assert_eq!(list[0]["id"], second["id"], "newest first");
}

#[tokio::test]
async fn a_missing_matrix_a_foreign_benchmark_and_a_malformed_body_are_refused() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    let bid = benchmark(&app).await;
    let uri = format!("/v1/benchmarks/{bid}/matrices");

    let (st, v) = call(&app, "GET", &format!("{uri}/latest"), Value::Null).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "no matrix yet: {v}");
    let (st, _) = call(
        &app,
        "GET",
        "/v1/benchmarks/nope/matrices/latest",
        Value::Null,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = call(&app, "POST", "/v1/benchmarks/nope/matrices", body("passed")).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let mut bad = body("passed");
    bad["summary"] = json!("not an object");
    assert_eq!(
        call(&app, "POST", &uri, bad).await.0,
        StatusCode::BAD_REQUEST
    );
    let mut reserved = body("passed");
    reserved["id"] = json!("latest");
    assert_eq!(
        call(&app, "POST", &uri, reserved).await.0,
        StatusCode::BAD_REQUEST
    );

    let (_, ok) = call(&app, "POST", &uri, body("passed")).await;
    let mut dup = body("regressed");
    dup["id"] = ok["id"].clone();
    assert_eq!(
        call(&app, "POST", &uri, dup).await.0,
        StatusCode::CONFLICT,
        "append-only: a stored verdict is never overwritten"
    );
}
