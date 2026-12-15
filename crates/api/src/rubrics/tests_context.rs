//! A rubric's judge `context` end to end over HTTP: create, replay by name, and versioning.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use lighttrack_core::MAX_RUBRIC_CONTEXT_CHARS;

use crate::redact::Redactor;
use crate::tests_ingest::setup;

pub(super) async fn post(app: &axum::Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("authorization", "Bearer admin-secret")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let b = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

pub(super) async fn get(app: &axum::Router, uri: &str) -> Value {
    let req = Request::builder()
        .uri(uri)
        .header("authorization", "Bearer admin-secret")
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let b = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice(&b).unwrap()
}

fn rubric(name: &str, context: Option<&str>) -> Value {
    let mut b = json!({
        "name": name,
        "dimensions": [{ "key": "owner", "description": "routed to the right SIG", "weight": 1.0 }]
    });
    if let Some(c) = context {
        b["context"] = json!(c);
    }
    b
}

const MAP: &str = "sig-node: kubelet, cri\nsig-network: kube-proxy, dns";

#[tokio::test]
async fn create_stores_the_context_and_a_replay_must_match_it() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    post(&app, "/v1/projects", json!({ "id": "p1", "name": "p1" })).await;
    let uri = "/v1/projects/p1/rubrics";

    let (st, r) = post(&app, uri, rubric("triage", Some(MAP))).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    let id = r["id"].as_str().unwrap().to_string();
    let read = get(&app, &format!("/v1/rubrics/{id}")).await;
    assert_eq!(read["context"], MAP, "persisted and read back");

    let (st, same) = post(&app, uri, rubric("triage", Some(MAP))).await;
    assert_eq!(st, StatusCode::OK, "the same context is idempotent");
    assert_eq!(same["id"], id.as_str());
    let (st, body) = post(&app, uri, rubric("triage", Some("sig-api: apiserver"))).await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "a different context is a new version: {body}"
    );
    let (st, _) = post(&app, uri, rubric("triage", None)).await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "dropping the context is a change too"
    );

    let (st, blank) = post(&app, uri, rubric("blank", Some("  \n "))).await;
    assert_eq!(st, StatusCode::OK);
    assert!(blank.get("context").is_none(), "blank is absent: {blank}");

    let long = "x".repeat(MAX_RUBRIC_CONTEXT_CHARS + 1);
    let (st, body) = post(&app, uri, rubric("long", Some(&long))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        body.to_string()
            .contains(&MAX_RUBRIC_CONTEXT_CHARS.to_string()),
        "the refusal names the cap: {body}"
    );
}

#[tokio::test]
async fn a_version_inherits_the_context_unless_the_body_supplies_one() {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    post(&app, "/v1/projects", json!({ "id": "p1", "name": "p1" })).await;
    let (_, v1) = post(&app, "/v1/projects/p1/rubrics", rubric("triage", Some(MAP))).await;
    let v1_id = v1["id"].as_str().unwrap();

    let (st, v2) = post(
        &app,
        &format!("/v1/rubrics/{v1_id}/versions"),
        json!({ "threshold": 0.8 }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v2}");
    assert_eq!(v2["context"], MAP, "omitted is carried forward");
    let v2_id = v2["id"].as_str().unwrap();

    let (_, v3) = post(
        &app,
        &format!("/v1/rubrics/{v2_id}/versions"),
        json!({ "context": "sig-api: apiserver" }),
    )
    .await;
    assert_eq!(v3["context"], "sig-api: apiserver");
    assert_eq!(v3["threshold"], 0.8, "the other fields still carry forward");
    let v3_id = v3["id"].as_str().unwrap();
    let read = get(&app, &format!("/v1/rubrics/{v3_id}")).await;
    assert_eq!(read["context"], "sig-api: apiserver");

    let (_, v4) = post(
        &app,
        &format!("/v1/rubrics/{v3_id}/versions"),
        json!({ "context": "" }),
    )
    .await;
    assert!(
        v4.get("context").is_none(),
        "an explicit blank drops it: {v4}"
    );

    let long = "x".repeat(MAX_RUBRIC_CONTEXT_CHARS + 1);
    let (st, body) = post(
        &app,
        &format!("/v1/rubrics/{v3_id}/versions"),
        json!({ "context": long }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
}
