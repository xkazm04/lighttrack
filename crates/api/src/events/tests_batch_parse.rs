//! Batch and OTLP robustness: one bad item must not sink its siblings, and a body that is not even a
//! batch answers in the API error envelope.

use axum::http::StatusCode;
use serde_json::{json, Value};

use lighttrack_store::{Scope as TenantScope, Store};

use super::tests_retry::post;
use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};

fn good(id: &str) -> Value {
    json!({ "id": id, "provider": "anthropic", "model": "claude-haiku-4-5",
            "usage": { "input": 1, "output": 1 } })
}

#[tokio::test]
async fn a_malformed_item_fails_alone_with_a_coded_per_item_error() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let body = json!([
        good("ok-1"),
        { "id": "no-model", "provider": "openai" },
        { "id": "str-tokens", "model": "m", "usage": { "input": "ten" } },
        good("ok-2"),
    ]);

    let (status, v) = post(&app, "/v1/events/batch", &key, body).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(
        (v["accepted"].as_u64(), v["invalid"].as_u64()),
        (Some(2), Some(2)),
        "{v}"
    );
    let r = &v["results"];
    assert_eq!(r[1]["status"], "invalid");
    assert_eq!(r[1]["code"], "bad_request");
    assert_eq!(r[1]["index"], 1);
    assert_eq!(r[1]["id"], "no-model", "the readable id is echoed back");
    assert_eq!(r[2]["code"], "bad_request");
    assert_eq!(r[3]["status"], "accepted");
    assert_eq!(
        store
            .list_events(TenantScope::Project("proj-a"), 10)
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn a_body_that_is_not_a_json_array_answers_in_the_error_envelope() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);

    let (s, v) = post(&app, "/v1/events/batch", &key, good("x")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(v["error"]["code"], "bad_request", "{v}");

    let (s, v) = post(&app, "/v1/events/batch", &key, json!("nope")).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("bad_request"))
    );

    // Syntactically broken JSON, not just the wrong shape.
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/v1/events/batch")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"))
        .body(axum::body::Body::from("[{"))
        .unwrap();
    let resp = tower::ServiceExt::oneshot(app.clone(), req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&bytes).expect("an envelope, not plain text");
    assert_eq!(v["error"]["code"], "bad_request");
}

/// The native door's cap is unchanged: 501 is still a whole-request 400, in the envelope.
#[tokio::test]
async fn a_native_batch_over_the_cap_is_still_a_400() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let items: Vec<Value> = (0..501).map(|i| good(&format!("c-{i}"))).collect();

    let (s, v) = post(&app, "/v1/events/batch", &key, Value::Array(items)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(v["error"]["code"], "bad_request", "{v}");
    assert_eq!(
        store
            .list_events(TenantScope::Project("proj-a"), 10)
            .unwrap()
            .len(),
        0
    );
}

/// One OTLP export over the batch cap is chunked: every span lands and the export gets one answer.
#[tokio::test]
async fn an_otlp_export_over_the_batch_cap_is_ingested_in_chunks() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let spans: Vec<Value> = (0..520)
        .map(|i| {
            json!({ "traceId": "5b8efff798038103d269b633813fc60c",
                    "spanId": format!("{i:016x}"), "name": "chat",
                    "attributes": [
                        { "key": "gen_ai.system", "value": { "stringValue": "anthropic" } },
                        { "key": "gen_ai.request.model", "value": { "stringValue": "claude-haiku-4-5" } },
                        { "key": "gen_ai.usage.input_tokens", "value": { "intValue": "1" } }
                    ] })
        })
        .collect();
    let export = json!({ "resourceSpans": [{ "scopeSpans": [{ "spans": spans }] }] });

    let (s, v) = post(&app, "/v1/traces", &key, export).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v["lighttrack"]["accepted"], 520,
        "no span lost to the cap: {}",
        v["partialSuccess"]
    );
    assert!(v.get("partialSuccess").is_none_or(Value::is_null), "{v}");
    assert_eq!(
        store
            .list_events(TenantScope::Project("proj-a"), 1000)
            .unwrap()
            .len(),
        520
    );
}
