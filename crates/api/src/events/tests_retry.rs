//! Retry/replay contract of the three ingest doors, driven through the wired router: a re-sent event
//! is acknowledged (`duplicate: true`), never 409'd and never double-counted — including when the
//! client supplied an `id` but no `ts`.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use lighttrack_store::{Scope as TenantScope, Store};

use crate::redact::Redactor;
use crate::tests_ingest::{ingest, make_key, setup};

pub(super) async fn post(app: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let v = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, v)
}

fn event_no_ts(id: &str) -> Value {
    json!({ "id": id, "provider": "anthropic", "model": "claude-haiku-4-5",
            "usage": { "input": 10, "output": 5 } })
}

#[tokio::test]
async fn a_retry_with_an_id_but_no_ts_is_acknowledged_on_the_single_door() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);

    let (s1, _) = ingest(&app, &key, event_no_ts("no-ts-1")).await;
    assert_eq!(s1, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (s2, b2) = ingest(&app, &key, event_no_ts("no-ts-1")).await;
    assert_eq!(s2, StatusCode::OK, "a retry is an acknowledgement: {b2}");
    assert_eq!(b2["duplicate"], true, "{b2}");

    // A client-pinned ts that differs is still a genuine conflict.
    let mut pinned = event_no_ts("no-ts-1");
    pinned["ts"] = json!((lighttrack_core::time::Timestamp::now()
        - lighttrack_core::time::Duration::minutes(1))
    .to_rfc3339());
    let (s3, _) = ingest(&app, &key, pinned).await;
    assert_eq!(s3, StatusCode::CONFLICT);
    assert_eq!(
        store
            .list_events(TenantScope::Project("proj-a"), 10)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_retried_batch_of_id_only_events_is_acknowledged() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let body = json!([event_no_ts("b-1"), event_no_ts("b-2")]);

    let (_, first) = post(&app, "/v1/events/batch", &key, body.clone()).await;
    assert_eq!(first["accepted"], 2, "{first}");
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (_, again) = post(&app, "/v1/events/batch", &key, body).await;
    assert_eq!(again["accepted"], 2, "{again}");
    assert_eq!(again["invalid"], 0, "{again}");
    assert_eq!(again["results"][0]["duplicate"], true, "{again}");
}

/// A span with no start time gets a server-defaulted ts; its deterministic id must still replay.
#[tokio::test]
async fn an_otlp_span_without_a_start_time_replays_instead_of_conflicting() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let export = json!({ "resourceSpans": [{ "scopeSpans": [{ "spans": [{
        "traceId": "5b8efff798038103d269b633813fc60c", "spanId": "eee19b7ec3c1b174",
        "name": "chat", "attributes": [
            { "key": "gen_ai.system", "value": { "stringValue": "anthropic" } },
            { "key": "gen_ai.request.model", "value": { "stringValue": "claude-haiku-4-5" } },
            { "key": "gen_ai.usage.input_tokens", "value": { "intValue": "10" } }
        ] }] }] }] });

    let (_, a) = post(&app, "/v1/traces", &key, export.clone()).await;
    assert_eq!(a["lighttrack"]["accepted"], 1, "{a}");
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (_, b) = post(&app, "/v1/traces", &key, export).await;
    assert_eq!(
        b["lighttrack"]["accepted"], 1,
        "the retry is acknowledged: {b}"
    );
    assert_eq!(b["lighttrack"]["invalid"], 0, "{b}");
    assert_eq!(
        store
            .list_events(TenantScope::Project("proj-a"), 10)
            .unwrap()
            .len(),
        1
    );
}
