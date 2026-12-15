//! The operate key, end to end through the wired router (track residue, R0).
//!
//! `tests_access_matrix` proves the derived property over every row; these are the named cases a
//! person reads: what the mint refuses, what the key is told on a label write, and what it may
//! actually start.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use lighttrack_core::time::Timestamp;
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use lighttrack_core::{new_id, Benchmark, Scope};
use lighttrack_store::Store;

use crate::redact::Redactor;
use crate::tests_access_probe::scoped_key;
use crate::tests_ingest::setup;

async fn post(app: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

fn bench(project: &str) -> Benchmark {
    Benchmark {
        id: new_id(),
        project_id: project.into(),
        name: "triage".into(),
        rubric: "is it right".into(),
        judge_model: "haiku".into(),
        target: json!([{ "provider": "anthropic", "model": "haiku" }]),
        dataset_ref: None,
        rubric_id: None,
        dataset: Vec::new(),
        baseline_score: None,
        use_case: None,
        created_at: Timestamp::now(),
    }
}

/// `operate` is minted alone or beside `read`. Beside anything that writes, it is a 400 — a key
/// that could start a run and edit what the run is graded against is the thing being prevented.
#[tokio::test]
async fn minting_operate_beside_a_writing_scope_is_refused() {
    let (state, store) = setup(Redactor::off());
    scoped_key(&store, "p-mint", vec![Scope::Read]);
    let app = crate::build_router(state);
    let uri = "/v1/projects/p-mint/keys";

    for scopes in [json!(["operate", "manage"]), json!(["ingest", "operate"])] {
        let (status, body) = post(&app, uri, "admin-secret", json!({ "scopes": scopes })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let msg = body["error"]["message"].as_str().unwrap_or("");
        assert!(msg.contains("combines only with 'read'"), "{msg}");
    }
    for scopes in [json!(["operate"]), json!(["read", "operate"])] {
        let (status, body) = post(&app, uri, "admin-secret", json!({ "scopes": scopes })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body["scopes"]
            .as_array()
            .is_some_and(|a| a.contains(&json!("operate"))));
    }
}

/// The acceptance triple: an operate key is told `ground_truth` on a label write, starts a stored
/// benchmark, and a read-only key cannot start one.
#[tokio::test]
async fn an_operate_key_starts_a_run_and_writes_no_label() {
    let (state, store) = setup(Redactor::off());
    let operate = scoped_key(&store, "p-op", vec![Scope::Read, Scope::Operate]);
    let b = bench("p-op");
    store.create_benchmark(&b).unwrap();
    let app = crate::build_router(state);

    let (status, body) = post(
        &app,
        "/v1/labels",
        &operate,
        json!({ "subject": "event:e1", "value": 1.0, "labeler": "agent" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "ground_truth");
    assert!(body["error"]["message"]
        .as_str()
        .is_some_and(|m| m.contains("an operate key cannot write labels")));

    let uri = format!("/v1/benchmarks/{}/enqueue", b.id);
    let (status, body) = post(&app, &uri, &operate, json!({ "max_cost_usd": 2.5 })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["type"], "bench_run", "{body}");
    assert_eq!(body["project_id"], "p-op");
    assert_eq!(body["payload"]["max_cost_usd"], 2.5);
    assert_eq!(body["payload"]["benchmark_id"], b.id.as_str());
}

/// Decision O3's condition: a project key states the ceiling for the run it starts. An operator
/// may omit it (the worker's own `--max-cost` still applies).
#[tokio::test]
async fn an_operate_enqueue_must_state_its_spend_ceiling() {
    let (state, store) = setup(Redactor::off());
    let operate = scoped_key(&store, "p-cap", vec![Scope::Operate]);
    let b = bench("p-cap");
    store.create_benchmark(&b).unwrap();
    let app = crate::build_router(state);
    let uri = format!("/v1/benchmarks/{}/enqueue", b.id);

    let (status, body) = post(&app, &uri, &operate, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .is_some_and(|m| m.contains("max_cost_usd is required")));

    for bad in [json!(0), json!(-1.0)] {
        let (status, _) = post(&app, &uri, &operate, json!({ "max_cost_usd": bad })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    let (status, body) = post(&app, &uri, "admin-secret", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["payload"].get("max_cost_usd").is_none(), "{body}");
}

/// Reading is not operating, and neither is configuring: only the scope itself opens the door.
/// And the door is per project — another tenant's benchmark is not found, never forbidden.
#[tokio::test]
async fn only_the_operate_scope_starts_a_run_and_only_in_its_own_project() {
    let (state, store) = setup(Redactor::off());
    let read_only = scoped_key(&store, "p-ro", vec![Scope::Read]);
    let manage = scoped_key(
        &store,
        "p-mg",
        vec![Scope::Ingest, Scope::Read, Scope::Manage],
    );
    let stranger = scoped_key(&store, "p-other", vec![Scope::Read, Scope::Operate]);
    let b = bench("p-ro");
    store.create_benchmark(&b).unwrap();
    let app = crate::build_router(state);
    let uri = format!("/v1/benchmarks/{}/enqueue", b.id);
    let body = json!({ "max_cost_usd": 1.0 });

    for key in [&read_only, &manage] {
        let (status, resp) = post(&app, &uri, key, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{resp}");
        assert_eq!(resp["error"]["code"], "forbidden");
        assert!(resp["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("needs 'operate'")));
    }
    let (status, resp) = post(&app, &uri, &stranger, body).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{resp}");
}
