//! Track residue (M32): an `agent` target and a task-shaped case through the real benchmark door.
//!
//! A spec with an agent target lands here (`bench --spec` posts it), so the door has to store one
//! a runner could run and refuse — whole, and by name — one it could not.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use crate::redact::Redactor;
use crate::tests_ingest::setup;

const ADMIN: &str = "admin-secret";

async fn post(app: &axum::Router, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri("/v1/projects/p1/benchmarks")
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

fn app() -> axum::Router {
    let (state, _store) = setup(Redactor::off());
    crate::build_router(state)
}

fn agent(harness: &str, config: Value) -> Value {
    json!({
        "provider": "claude", "model": "sonnet", "label": "with-skills",
        "kind": { "type": "agent", "harness": harness, "config": config, "config_ref": "main" },
    })
}

fn bench(targets: Value, dataset: Value) -> Value {
    json!({ "name": "harness", "rubric": "", "targets": targets, "dataset": dataset })
}

#[tokio::test]
async fn an_agent_benchmark_is_stored_as_the_spec_stated_it() {
    let app = app();
    let (status, b) = post(
        &app,
        bench(
            json!([agent("claude-code", json!(["CLAUDE.md", ".claude/skills"]))]),
            json!([{ "id": "t1", "input": "do it", "ref": "v1.2.0", "env": { "TASK": "slugify" } }]),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{b}");
    assert_eq!(
        b["target"][0]["kind"],
        json!({ "type": "agent", "harness": "claude-code",
                "config": ["CLAUDE.md", ".claude/skills"], "config_ref": "main" })
    );
    assert_eq!(b["dataset"][0]["ref"], "v1.2.0");
    assert_eq!(b["dataset"][0]["env"]["TASK"], "slugify");
}

#[tokio::test]
async fn what_no_runner_could_run_is_a_400_that_names_it() {
    let app = app();
    let task = json!([{ "input": "do it" }]);
    for (targets, dataset, needle) in [
        (json!([agent("aider", json!([]))]), task.clone(), "`aider`"),
        (
            json!([agent("claude-code", json!(["../outside"]))]),
            task.clone(),
            "../outside",
        ),
        (
            json!([agent("claude-code", json!([".git/config"]))]),
            task.clone(),
            ".git",
        ),
        // A case's env reaches the sandbox its check runs in; its ref is handed to git.
        (
            json!([agent("claude-code", json!([]))]),
            json!([{ "input": "x", "env": { "GITHUB_TOKEN": "abc" } }]),
            "GITHUB_TOKEN",
        ),
        (
            json!([agent("claude-code", json!([]))]),
            json!([{ "input": "x", "ref": "--upload-pack=evil" }]),
            "dataset case 0",
        ),
    ] {
        let (status, body) = post(&app, bench(targets, dataset)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{needle}: {body}");
        let msg = body["error"]["message"].as_str().expect("message");
        assert!(msg.contains(needle), "wanted `{needle}` in: {msg}");
    }
}
