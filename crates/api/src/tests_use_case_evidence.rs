//! End to end over the wired router: a benchmark certifies a declared use case, and the coverage
//! report says - per use case - whether evidence exists, how old it is and whether it measured the
//! model the use case expects. An unbenchmarked use case is a finding, never a refusal.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use crate::redact::Redactor;
use crate::tests_ingest::setup;

const ADMIN: &str = "admin-secret";

async fn send(app: &axum::Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {ADMIN}"))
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

async fn ok(app: &axum::Router, method: &str, uri: &str, body: Value) -> Value {
    let (st, v) = send(app, method, uri, body).await;
    assert_eq!(st, StatusCode::OK, "{method} {uri}: {v}");
    v
}

fn app() -> axum::Router {
    let (state, _store) = setup(Redactor::off());
    crate::build_router(state)
}

async fn declare(app: &axum::Router, key: &str, models: &[&str]) {
    ok(
        app,
        "POST",
        "/v1/projects/p1/use-cases",
        json!({ "key": key, "name": key, "expected_models": models }),
    )
    .await;
}

fn row<'a>(cov: &'a Value, key: &str) -> &'a Value {
    cov["declared"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["key"] == key)
        .unwrap_or_else(|| panic!("{key} missing from {cov}"))
}

#[tokio::test]
async fn an_unknown_use_case_is_a_400_that_names_the_declared_keys() {
    let app = app();
    declare(&app, "judge.freeform", &["opus@xhigh"]).await;
    let (status, body) = send(
        &app,
        "POST",
        "/v1/projects/p1/benchmarks",
        json!({ "name": "b", "rubric": "r", "use_case": "judge.typo" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let msg = body["error"]["message"].as_str().unwrap();
    assert!(
        msg.contains("judge.typo") && msg.contains("judge.freeform"),
        "{msg}"
    );
    // Absent stays allowed.
    ok(
        &app,
        "POST",
        "/v1/projects/p1/benchmarks",
        json!({ "name": "b", "rubric": "r" }),
    )
    .await;
}

#[tokio::test]
async fn coverage_reports_evidence_staleness_and_model_agreement() {
    let app = app();
    declare(&app, "judge.agree", &["opus@xhigh"]).await;
    declare(&app, "judge.disagree", &["opus@xhigh"]).await;
    declare(&app, "judge.stale", &["opus@xhigh"]).await;
    declare(&app, "judge.none", &["opus@xhigh"]).await;
    declare(&app, "judge.simple", &["opus@xhigh"]).await;

    let report = |effort: Value| json!({ "mode": "compare", "provider": "anthropic", "model": "opus", "effort": effort });
    let cases = [
        (
            "judge.agree",
            "2999-01-01T00:00:00.000000000Z",
            report(json!("xhigh")),
        ),
        (
            "judge.disagree",
            "2999-01-01T00:00:00.000000000Z",
            report(json!("low")),
        ),
        (
            "judge.stale",
            "2020-01-01T00:00:00.000000000Z",
            report(json!("xhigh")),
        ),
        (
            "judge.simple",
            "2999-01-01T00:00:00.000000000Z",
            json!({ "mode": "simple" }),
        ),
    ];
    for (key, started, rep) in cases {
        let b = ok(
            &app,
            "POST",
            "/v1/projects/p1/benchmarks",
            json!({ "name": format!("bench {key}"), "rubric": "r", "use_case": key }),
        )
        .await;
        assert_eq!(b["use_case"], key);
        ok(
            &app,
            "POST",
            "/v1/benchmark-runs",
            json!({ "benchmark_id": b["id"], "started_at": started, "status": "passed",
                    "mean_score": 0.9, "report": rep }),
        )
        .await;
    }
    // A benchmark whose only run is still in flight certifies nothing yet.
    let b = ok(
        &app,
        "POST",
        "/v1/projects/p1/benchmarks",
        json!({ "name": "in flight", "rubric": "r", "use_case": "judge.none" }),
    )
    .await;
    ok(
        &app,
        "POST",
        "/v1/benchmark-runs",
        json!({ "benchmark_id": b["id"], "status": "running" }),
    )
    .await;

    let cov = ok(
        &app,
        "GET",
        "/v1/projects/p1/use-cases/coverage",
        Value::Null,
    )
    .await;
    assert_eq!(cov["evidence_max_age_days"], 30);

    // 2999 is in the future: age clamps to 0 and the run is fresh.
    let agree = &row(&cov, "judge.agree")["evidence"];
    assert_eq!(agree["state"], "fresh", "{agree}");
    assert_eq!(agree["model_agreement"]["state"], "agrees");
    assert_eq!(agree["status"], "passed");

    let dis = &row(&cov, "judge.disagree")["evidence"]["model_agreement"];
    assert_eq!(dis["state"], "disagrees");
    assert_eq!(dis["run"], "anthropic/opus@low");
    assert_eq!(dis["expected"], json!(["opus@xhigh"]));

    let stale = &row(&cov, "judge.stale")["evidence"];
    assert_eq!(stale["state"], "stale", "{stale}");
    // The same run under a threshold wider than its age is fresh: the knob is the caller's.
    let wide = ok(
        &app,
        "GET",
        "/v1/projects/p1/use-cases/coverage?max_age_days=3650",
        Value::Null,
    )
    .await;
    assert_eq!(row(&wide, "judge.stale")["evidence"]["state"], "fresh");
    let (st, _) = send(
        &app,
        "GET",
        "/v1/projects/p1/use-cases/coverage?max_age_days=0",
        Value::Null,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let none = &row(&cov, "judge.none")["evidence"];
    assert_eq!(none["state"], "none");
    assert_eq!(none["reason"], "no_finished_run");
    assert!(none["run_id"].is_null() && none.get("run_id").is_some());

    let simple = &row(&cov, "judge.simple")["evidence"]["model_agreement"];
    assert_eq!(simple["state"], "not_comparable");
    assert!(simple["reason"]
        .as_str()
        .unwrap()
        .contains("no target model"));

    // Which benchmarks cover a use case.
    let covering = ok(
        &app,
        "GET",
        "/v1/projects/p1/use-cases/judge.agree/benchmarks",
        Value::Null,
    )
    .await;
    assert_eq!(covering.as_array().unwrap().len(), 1);
    let (st, _) = send(
        &app,
        "GET",
        "/v1/projects/p1/use-cases/nope/benchmarks",
        Value::Null,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_use_case_nothing_certifies_is_a_finding_not_an_error() {
    let app = app();
    declare(&app, "lonely", &[]).await;
    let cov = ok(
        &app,
        "GET",
        "/v1/projects/p1/use-cases/coverage",
        Value::Null,
    )
    .await;
    let e = &row(&cov, "lonely")["evidence"];
    assert_eq!(
        (e["state"].as_str(), e["reason"].as_str()),
        (Some("none"), Some("no_benchmark"))
    );
    assert_eq!(e["model_agreement"]["state"], "not_comparable");
}
