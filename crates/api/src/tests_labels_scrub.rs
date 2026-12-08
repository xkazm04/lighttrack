//! Promote-from-label must scrub production text the way the dataset import path does.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::redact::Redactor;
use crate::tests_ingest::setup;

async fn call(app: &axum::Router, method: &str, uri: &str, body: Value) -> Value {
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
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert_eq!(status, StatusCode::OK, "{method} {uri}: {v}");
    v
}

#[tokio::test]
async fn a_promoted_case_is_scrubbed_and_audited_and_the_verdict_is_untouched() {
    let (state, store) = setup(Redactor::off());
    let app = crate::build_router(state);
    call(
        &app,
        "POST",
        "/v1/events",
        json!({ "id": "ev-pii", "project_id": "p1", "provider": "anthropic",
                "model": "claude-haiku-4-5",
                "input": "mail jane.doe@example.com, key sk-abcd1234efgh5678ijkl",
                "output": "sent to jane.doe@example.com" }),
    )
    .await;
    let l = call(
        &app,
        "POST",
        "/v1/labels",
        json!({ "project_id": "p1", "subject": "event:ev-pii", "value": 0.7,
                "pass": true, "labeler": "rev@example.com", "note": "fine" }),
    )
    .await;
    let ds = call(
        &app,
        "POST",
        "/v1/projects/p1/datasets",
        json!({ "name": "golden" }),
    )
    .await;
    let dsid = ds["id"].as_str().unwrap().to_string();
    let item = call(
        &app,
        "POST",
        &format!("/v1/datasets/{dsid}/items/from-label"),
        json!({ "label_id": l["id"] }),
    )
    .await;

    for field in ["input", "output"] {
        let t = item[field].as_str().unwrap();
        assert!(!t.contains("jane.doe@example.com"), "{field} leaked: {t}");
        assert!(!t.contains("sk-abcd"), "{field} leaked: {t}");
    }
    assert_eq!(item["anonymization"]["method"], "regex", "{item}");
    assert_eq!(item["anonymization"]["redactions"], 3, "{item}");

    let copied = call(
        &app,
        "GET",
        &format!(
            "/v1/labels?project=p1&subject=dataset_item:{}",
            item["id"].as_str().unwrap()
        ),
        json!({}),
    )
    .await;
    let row = &copied["labels"][0];
    assert_eq!(
        (row["value"].as_f64(), row["pass"].as_bool()),
        (Some(0.7), Some(true))
    );
    assert_eq!(row["note"], "fine");
    drop(store);
}
