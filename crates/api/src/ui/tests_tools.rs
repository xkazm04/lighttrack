//! The Tools page over a real in-memory store: production rows from `tool_calls` beside the newest
//! eval run that lists cases, one reading per tool, and the window narrowing the production side.

use axum::http::StatusCode;
use lighttrack_core::time::{Duration, Timestamp};
use lighttrack_core::{ToolCall, ToolCallStatus};
use lighttrack_store::Store;
use serde_json::{json, Value};

use super::tests::{get, post, region};
use crate::redact::Redactor;
use crate::tests_ingest::setup;

const KEY: Option<&str> = Some("admin-secret");

fn case(tool: Option<&str>, pass: bool) -> Value {
    let expected: Vec<&str> = tool.into_iter().collect();
    json!({ "tool": { "expected": expected }, "pass": pass })
}

fn run(id: &str, bid: &str, age_min: i64, cases: Option<Vec<Value>>) -> Value {
    let at = Timestamp::now() - Duration::minutes(age_min);
    let mut report = json!({ "target": "openrouter/some-model", "judge_model": "judge-1" });
    if let Some(c) = cases {
        report["cases"] = json!(c);
    }
    json!({
        "id": id, "benchmark_id": bid, "started_at": at, "finished_at": at, "n_cases": 0,
        "status": "no_baseline", "report": report
    })
}

fn call(i: i64, tool: &str, age: Duration, ok: bool) -> ToolCall {
    let at = Timestamp::now() - age;
    ToolCall {
        id: format!("tc-{i}"),
        project_id: "p1".into(),
        trace_id: Some("t".into()),
        span_id: Some(format!("s{i}")),
        parent_span_id: None,
        ts: at,
        received_at: at,
        latency_ms: Some(10 * i as u64),
        server: "petstore-mcp".into(),
        tool: tool.into(),
        mcp_method: Some("tools/call".into()),
        protocol_version: None,
        transport: None,
        status: if ok {
            ToolCallStatus::Success
        } else {
            ToolCallStatus::Error
        },
        error_type: (!ok).then(|| "tool_error".into()),
        arguments: None,
        result: None,
        source: "otlp".into(),
        api_key_id: None,
        metadata: json!({}),
    }
}

/// Three runs: an old one that passed everything, the newest with cases (find_pets fails one case),
/// and a newer one still without cases, which must not blank the eval side. Production: find_pets
/// errors once, add_pet is clean, list_orders has no case, and delete_pet erred three days ago.
async fn seed() -> (axum::Router, String) {
    let (state, store) = setup(Redactor::off());
    let api = crate::build_router(state.clone());
    let app = super::router(state);
    post(&api, "/v1/projects", json!({ "id": "p1", "name": "p1" })).await;
    let b = post(
        &api,
        "/v1/projects/p1/benchmarks",
        json!({ "name": "petstore tools", "rubric": "r", "judge_model": "judge-1" }),
    )
    .await;
    let bid = b["id"].as_str().unwrap().to_string();
    let find = Some("petstore_find_pets");
    let old = vec![case(find, true), case(find, true)];
    let new = vec![
        case(find, true),
        case(find, false),
        case(Some("petstore_add_pet"), true),
        case(Some("petstore_delete_pet"), true),
        case(None, true),
    ];
    for body in [
        run("run-old", &bid, 120, Some(old)),
        run("run-new", &bid, 30, Some(new)),
        run("run-pending", &bid, 5, None),
    ] {
        post(&api, "/v1/benchmark-runs", body).await;
    }
    let rows = vec![
        call(1, "petstore_find_pets", Duration::minutes(3), true),
        call(2, "petstore_find_pets", Duration::minutes(2), false),
        call(3, "petstore_add_pet", Duration::minutes(2), true),
        call(4, "petstore_list_orders", Duration::minutes(1), true),
        call(5, "petstore_delete_pet", Duration::days(3), false),
    ];
    assert!(store.insert_tool_calls(&rows).iter().all(Result::is_ok));
    (app, bid)
}

/// The markup of one tool's row.
fn row<'a>(body: &'a str, tool: &str) -> &'a str {
    let start = body
        .find(&format!("data-tool=\"{tool}\""))
        .unwrap_or_else(|| panic!("no row for {tool}"));
    let end = body[start..]
        .find("</tr>")
        .map_or(body.len(), |e| start + e);
    &body[start..end]
}

#[tokio::test]
async fn tools_page_joins_production_with_the_newest_run_that_has_cases() {
    let (app, bid) = seed().await;
    let (status, body, _) = get(&app, &format!("/ui/tools?project=p1&benchmark={bid}"), KEY).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("<h1 id=\"page-title\">Tools</h1>"), "{body}");
    assert!(
        body.contains("title=\"run-new\""),
        "the eval side reads run-new"
    );
    assert!(!body.contains("title=\"run-pending\"") && !body.contains("title=\"run-old\""));
    assert!(body.contains("production: last 7 days"));
    assert!(
        body.contains("<span>4 tools</span>"),
        "the negative-case row is not a tool: {body}"
    );
    let find = row(&body, "petstore_find_pets");
    assert!(
        find.contains("fails both") && find.contains("1 / 2"),
        "{find}"
    );
    assert!(row(&body, "petstore_add_pet").contains(">clean<"));
    assert!(row(&body, "petstore_list_orders").contains("no eval case"));
    let delete = row(&body, "petstore_delete_pet");
    assert!(
        delete.contains("passes eval, errors in production"),
        "{delete}"
    );
    assert!(row(&body, "(no call)").contains("negative cases"));
    assert!(!body.contains("does not record tool calls"));
}

#[tokio::test]
async fn the_window_narrows_the_production_side_only() {
    let (app, bid) = seed().await;
    let uri = format!("/ui/tools?project=p1&benchmark={bid}&window=24h");
    let (status, body, _) = get(&app, &uri, KEY).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("production: last 24 hours"));
    let delete = row(&body, "petstore_delete_pet");
    assert!(delete.contains("not called in production"), "{delete}");
    assert!(
        delete.contains("1 / 1"),
        "the eval side is unchanged: {delete}"
    );
    assert!(
        body.contains("aria-current=\"true\"><span>24h</span>"),
        "{body}"
    );
}

#[tokio::test]
async fn tools_answers_app_and_the_tab_shows_on_every_benchmark_view() {
    let (app, bid) = seed().await;
    let uri = format!("/ui/tools?project=p1&benchmark={bid}");
    let swapped = region(&app, &uri, "app").await;
    assert!(swapped.starts_with("<title>Tools · petstore tools · LightTrack</title>"));
    assert!(!swapped.contains("<html"));
    for page in ["/ui/", "/ui/runs", "/ui/judge"] {
        let (_, body, _) = get(&app, &format!("{page}?project=p1&benchmark={bid}"), KEY).await;
        assert!(
            body.contains(&format!("/ui/tools?project=p1&amp;benchmark={bid}")),
            "{page} links the Tools tab"
        );
    }
}

#[tokio::test]
async fn a_benchmark_with_no_tool_runs_and_no_calls_says_how_to_get_some() {
    let (state, _store) = setup(Redactor::off());
    let api = crate::build_router(state.clone());
    let app = super::router(state);
    post(&api, "/v1/projects", json!({ "id": "p2", "name": "p2" })).await;
    let b = post(
        &api,
        "/v1/projects/p2/benchmarks",
        json!({ "name": "fresh", "rubric": "r", "judge_model": "judge-1" }),
    )
    .await;
    let bid = b["id"].as_str().unwrap();
    let (status, body, _) = get(&app, &format!("/ui/tools?project=p2&benchmark={bid}"), KEY).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("no eval run with cases yet"));
    assert!(body.contains("lt-runner bench --spec evals/mcp/lighttrack.yml"));
}
