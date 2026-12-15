//! A rubric's `hide_expected` end to end over HTTP: create, replay by name, and versioning.

use axum::http::StatusCode;
use serde_json::{json, Value};

use super::tests_context::{get, post};
use crate::redact::Redactor;
use crate::tests_ingest::setup;

const RUBRICS: &str = "/v1/projects/p1/rubrics";

async fn app() -> axum::Router {
    let (state, _s) = setup(Redactor::off());
    let app = crate::build_router(state);
    post(&app, "/v1/projects", json!({ "id": "p1", "name": "p1" })).await;
    app
}

fn rubric(name: &str, hide: Option<Value>) -> Value {
    let mut b = json!({
        "name": name,
        "dimensions": [{ "key": "owner", "description": "routed to the right SIG", "weight": 1.0 }]
    });
    if let Some(h) = hide {
        b["hide_expected"] = h;
    }
    b
}

fn hidden(r: &Value) -> bool {
    match r.get("hide_expected") {
        None => false,
        Some(v) => {
            assert_eq!(v, &json!(true), "false is the omitted key: {r}");
            true
        }
    }
}

#[tokio::test]
async fn create_stores_it_and_a_replay_must_match_it() {
    let app = app().await;
    let (st, r) = post(&app, RUBRICS, rubric("triage", Some(json!(true)))).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    let id = r["id"].as_str().unwrap();
    assert!(hidden(&r) && hidden(&get(&app, &format!("/v1/rubrics/{id}")).await));

    let (st, same) = post(&app, RUBRICS, rubric("triage", Some(json!(true)))).await;
    assert_eq!((st, same["id"].as_str()), (StatusCode::OK, Some(id)));
    for other in [Some(json!(false)), None] {
        let (st, body) = post(&app, RUBRICS, rubric("triage", other)).await;
        assert_eq!(st, StatusCode::CONFLICT, "{body}");
    }

    // The default, spelled out or left implied, is one definition, and the reverse change is a 409.
    let (_, shown) = post(&app, RUBRICS, rubric("shown", None)).await;
    assert!(!hidden(&shown));
    let (st, same) = post(&app, RUBRICS, rubric("shown", Some(json!(false)))).await;
    assert_eq!((st, &same["id"]), (StatusCode::OK, &shown["id"]));
    let (st, _) = post(&app, RUBRICS, rubric("shown", Some(json!(true)))).await;
    assert_eq!(st, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_version_inherits_it_unless_the_body_sends_one() {
    let app = app().await;
    let (_, v1) = post(&app, RUBRICS, rubric("triage", None)).await;
    let mut prev = v1["id"].as_str().unwrap().to_string();
    for (body, want) in [
        (json!({ "hide_expected": true }), true),
        (json!({ "threshold": 0.8 }), true),
        (json!({ "hide_expected": false }), false),
        (json!({ "threshold": 0.9 }), false),
    ] {
        let uri = format!("/v1/rubrics/{prev}/versions");
        let (st, next) = post(&app, &uri, body.clone()).await;
        assert_eq!(st, StatusCode::OK, "{body}: {next}");
        assert_eq!(hidden(&next), want, "{body}");
        assert_eq!(next["dimensions"], v1["dimensions"], "carried forward");
        assert_eq!(next["supersedes"], prev.as_str(), "a new version");
        prev = next["id"].as_str().unwrap().to_string();
        let read = get(&app, &format!("/v1/rubrics/{prev}")).await;
        assert_eq!(hidden(&read), want, "stored as answered");
    }
}

#[tokio::test]
async fn anything_but_a_boolean_is_a_400_on_both_routes() {
    let app = app().await;
    let (_, v1) = post(&app, RUBRICS, rubric("triage", None)).await;
    let versions = format!("/v1/rubrics/{}/versions", v1["id"].as_str().unwrap());
    for bad in [json!("true"), json!(1)] {
        for (uri, body) in [
            (RUBRICS, rubric("other", Some(bad.clone()))),
            (versions.as_str(), json!({ "hide_expected": bad })),
        ] {
            let (st, answer) = post(&app, uri, body).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{uri}: {answer}");
            assert!(answer.to_string().contains("hide_expected"), "{answer}");
        }
    }
}
