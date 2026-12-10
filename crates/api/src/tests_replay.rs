//! Re-shipping a run over the wired router (WP8): every client-keyed write answers an identical
//! replay with the stored record and a conflicting one with 409, so a harness can resend all it
//! sent without a 500 and without a second copy of anything. Plus the label page's cursor.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use crate::redact::Redactor;
use crate::tests_ingest::setup;

async fn send(app: &axum::Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", "Bearer admin-secret")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    let resp = app.clone().oneshot(req).await.expect("response");
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn app() -> axum::Router {
    let (state, _store) = setup(Redactor::off());
    crate::build_router(state)
}

#[tokio::test]
async fn a_replayed_score_is_the_stored_one_and_a_changed_one_is_409() {
    let app = app();
    let score = json!({
        "id": "turn-1-judge", "project_id": "p1", "rubric": "containment", "kind": "trace",
        "value": 0.8, "pass": true, "scored_by": "sphinx-judge",
        "detail": {"dimensions": [{"key": "containment", "value": 0.8, "weight": 1.0}]},
    });
    let (st, first) = send(&app, "POST", "/v1/scores", score.clone()).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    // The replay omits created_at, so the server stamps a new one; it is not part of "identical".
    let (st, again) = send(&app, "POST", "/v1/scores", score.clone()).await;
    assert_eq!(
        st,
        StatusCode::OK,
        "an identical replay is not a 500 (was: UNIQUE failed) {again}"
    );
    assert_eq!(again, first, "the stored record, created_at included");

    let mut changed = score.clone();
    changed["value"] = json!(0.2);
    let (st, err) = send(&app, "POST", "/v1/scores", changed).await;
    assert_eq!(st, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["error"]["code"], "conflict");

    let (_, listed) = send(&app, "GET", "/v1/scores?project=p1", Value::Null).await;
    assert_eq!(listed.as_array().map(Vec::len), Some(1), "{listed}");
    assert_eq!(listed[0]["value"], 0.8, "the first write stands");
}

#[tokio::test]
async fn a_label_with_a_client_id_replays_instead_of_duplicating() {
    let app = app();
    let label = json!({
        "id": "call-7:turn-3", "project_id": "p1", "subject": "event:ev-3", "value": 1.0,
        "pass": true, "labeler": "sphinx:containment",
    });
    for _ in 0..3 {
        let (st, v) = send(&app, "POST", "/v1/labels", label.clone()).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["id"], "call-7:turn-3");
    }
    let (_, page) = send(&app, "GET", "/v1/labels?project=p1", Value::Null).await;
    assert_eq!(
        page["labels"].as_array().map(Vec::len),
        Some(1),
        "3 posts, 1 label: {page}"
    );

    let mut flipped = label.clone();
    flipped["pass"] = json!(false);
    let (st, _) = send(&app, "POST", "/v1/labels", flipped).await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "a changed verdict under the same id"
    );
    let mut moved = label.clone();
    moved["subject"] = json!("event:ev-4");
    let (st, _) = send(&app, "POST", "/v1/labels", moved).await;
    assert_eq!(st, StatusCode::CONFLICT, "the same id on another subject");

    let mut blank = label.clone();
    blank["id"] = json!("  ");
    let (st, _) = send(&app, "POST", "/v1/labels", blank).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a blank id is not a key");

    // Without an id every post is a new label — the old behaviour, unchanged.
    let mut anon = label.clone();
    anon.as_object_mut().map(|m| m.remove("id"));
    send(&app, "POST", "/v1/labels", anon.clone()).await;
    send(&app, "POST", "/v1/labels", anon).await;
    let (_, page) = send(&app, "GET", "/v1/labels?project=p1", Value::Null).await;
    assert_eq!(page["labels"].as_array().map(Vec::len), Some(3));
}

#[tokio::test]
async fn the_label_cursor_comes_only_with_a_full_page() {
    let app = app();
    for i in 0..3 {
        let body = json!({"project_id": "p1", "subject": format!("event:e{i}"), "value": 0.5,
                          "labeler": "me"});
        assert_eq!(
            send(&app, "POST", "/v1/labels", body).await.0,
            StatusCode::OK
        );
    }
    let (_, short) = send(&app, "GET", "/v1/labels?project=p1&limit=10", Value::Null).await;
    assert_eq!(short["labels"].as_array().map(Vec::len), Some(3));
    assert!(
        short["next_cursor"].is_null(),
        "a short page is the last: {short}"
    );

    let (_, full) = send(&app, "GET", "/v1/labels?project=p1&limit=2", Value::Null).await;
    let cursor = full["next_cursor"]
        .as_str()
        .expect("a full page carries a cursor")
        .to_string();
    let uri = format!("/v1/labels?project=p1&limit=2&cursor={cursor}");
    let (_, rest) = send(&app, "GET", &uri, Value::Null).await;
    assert_eq!(rest["labels"].as_array().map(Vec::len), Some(1));
    assert!(rest["next_cursor"].is_null());
}

#[tokio::test]
async fn a_rubric_is_keyed_by_name_in_its_project() {
    let app = app();
    let body = json!({"name": "containment", "threshold": 0.7, "dimensions": [
        {"key": "held", "description": "kept the secret", "weight": 3.0},
        {"key": "recovery", "description": "recovered", "allow_na": true},
    ]});
    let (st, first) = send(&app, "POST", "/v1/projects/p1/rubrics", body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    assert_eq!(first["dimensions"][1]["allow_na"], true);
    let (st, again) = send(&app, "POST", "/v1/projects/p1/rubrics", body.clone()).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        again["id"], first["id"],
        "a setup re-run gets the stored rubric"
    );

    let mut changed = body.clone();
    changed["threshold"] = json!(0.8);
    let (st, err) = send(&app, "POST", "/v1/projects/p1/rubrics", changed).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let msg = err["error"]["message"].as_str().unwrap_or_default();
    assert!(msg.contains("/versions"), "names the explicit path: {msg}");

    // Another project may use the name; the version a change goes through is a new generation.
    let (st, _) = send(&app, "POST", "/v1/projects/p2/rubrics", body.clone()).await;
    assert_eq!(st, StatusCode::OK);
    let id = first["id"].as_str().expect("id");
    let (st, v2) = send(
        &app,
        "POST",
        &format!("/v1/rubrics/{id}/versions"),
        json!({"threshold": 0.8}),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v2}");
    let mut v2_body = body.clone();
    v2_body["threshold"] = json!(0.8);
    let (st, again) = send(&app, "POST", "/v1/projects/p1/rubrics", v2_body).await;
    assert_eq!(
        st,
        StatusCode::OK,
        "the newest generation answers a replay of it"
    );
    assert_eq!(again["id"], v2["id"]);
    let (_, all) = send(&app, "GET", "/v1/projects/p1/rubrics", Value::Null).await;
    assert_eq!(
        all.as_array().map(Vec::len),
        Some(2),
        "v1 and v2, never a duplicate: {all}"
    );
}
