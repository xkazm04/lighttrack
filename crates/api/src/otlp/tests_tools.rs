//! MCP tool spans through the wired router: the fixture becomes one `tool_calls` row and no event,
//! a client's span of the same call is not a second row, a trace shows its tool calls, and the
//! stats route answers a golden over seeded rows.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use chrono::{Duration, Utc};
use serde_json::{json, Value};
use tower::ServiceExt;

use lighttrack_core::{ToolCall, ToolCallStatus};
use lighttrack_store::{Scope, Store, ToolCallFilter};

use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};

const FIXTURE: &str = include_str!("../../../../fixtures/mcp/otlp-tools-call.json");

/// The fixture with its span moved to a minute ago (42 ms long), so the test does not depend on
/// the calendar.
fn fixture() -> Value {
    let mut v: Value = serde_json::from_str(FIXTURE).expect("fixture is JSON");
    let start = (Utc::now() - Duration::seconds(60))
        .timestamp_nanos_opt()
        .expect("representable");
    let span = &mut v["resourceSpans"][0]["scopeSpans"][0]["spans"][0];
    span["startTimeUnixNano"] = json!(start.to_string());
    span["endTimeUnixNano"] = json!((start + 42_000_000).to_string());
    v
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    key: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"))
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

#[tokio::test]
async fn the_tools_call_fixture_is_one_tool_call_and_no_event() {
    // The default posture (scrub on), as an operator who configured nothing runs it.
    let (state, store) = setup(Redactor::defaulted());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let costs_before = store.cost_summary(Scope::Project("proj-a")).unwrap();

    let (status, body) = send(&app, "POST", "/v1/traces", &key, Some(fixture())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let lt = &body["lighttrack"];
    assert_eq!(
        (lt["accepted"].as_u64(), lt["tool_calls_accepted"].as_u64()),
        (Some(0), Some(1)),
        "{body}"
    );
    assert_eq!(lt["results"][0]["kind"], "tool_call");
    assert_eq!(lt["results"][0]["status"], "accepted");
    assert!(
        body.get("partialSuccess").is_none(),
        "a clean export: {body}"
    );

    let page = store
        .list_tool_calls(Scope::Project("proj-a"), &ToolCallFilter::default(), 10)
        .unwrap();
    assert_eq!(page.calls.len(), 1);
    let c = &page.calls[0];
    assert_eq!(c.id, "4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7");
    assert_eq!(
        (c.status, c.error_type.as_deref()),
        (ToolCallStatus::Error, Some("_OTHER"))
    );
    assert_eq!(
        (c.server.as_str(), c.tool.as_str()),
        ("petstore-mcp", "petstore_find_pets")
    );
    assert_eq!(c.latency_ms, Some(42));
    assert_eq!(
        c.parent_span_id.as_deref(),
        Some("a3ce929d0e0e4736"),
        "never reparented"
    );
    assert_eq!(c.mcp_method.as_deref(), Some("tools/call"));
    assert!(c.api_key_id.is_some(), "stamped from the key");
    // Captured arguments: structured, scrubbed, and stamped.
    let args = c.arguments.as_ref().expect("captured");
    assert_eq!(args["status"], "available");
    assert!(!args.to_string().contains("jane@example.com"), "{args}");
    assert_eq!(c.metadata["redaction"]["scrub"], true, "{}", c.metadata);

    // Not an event, so nothing in cost, usage or the event list.
    assert!(store
        .list_events(Scope::Project("proj-a"), 10)
        .unwrap()
        .is_empty());
    assert_eq!(
        format!(
            "{:?}",
            store.cost_summary(Scope::Project("proj-a")).unwrap()
        ),
        format!("{costs_before:?}")
    );

    // A retried export is the same row, acknowledged.
    let (_, again) = send(&app, "POST", "/v1/traces", &key, Some(fixture())).await;
    assert_eq!(again["lighttrack"]["tool_calls_accepted"], 1, "{again}");
    let n = store
        .list_tool_calls(Scope::Project("proj-a"), &ToolCallFilter::default(), 10)
        .unwrap()
        .calls
        .len();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn a_clients_tools_call_span_is_not_a_second_row() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let mut v = fixture();
    v["resourceSpans"][0]["scopeSpans"][0]["spans"][0]["kind"] = json!("SPAN_KIND_CLIENT");
    let (status, body) = send(&app, "POST", "/v1/traces", &key, Some(v)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["lighttrack"]["results"][0]["code"], "mcp_client_span",
        "{body}"
    );
    assert_eq!(body["lighttrack"]["tool_calls_accepted"], 0);
    let page = store
        .list_tool_calls(Scope::Operator, &ToolCallFilter::default(), 10)
        .unwrap();
    assert!(page.calls.is_empty());
}

#[tokio::test]
async fn a_trace_lists_its_tool_calls_and_the_routes_read_them() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    // The tool span plus an LLM span in the same trace, so the trace exists as a trace.
    let mut v = fixture();
    let start = v["resourceSpans"][0]["scopeSpans"][0]["spans"][0]["startTimeUnixNano"].clone();
    let llm = json!({
        "traceId": "4bf92f3577b34da6a3ce929d0e0e4736", "spanId": "1111222233334444",
        "name": "chat claude-haiku-4-5", "startTimeUnixNano": start, "endTimeUnixNano": start,
        "attributes": [
            { "key": "gen_ai.system", "value": { "stringValue": "anthropic" } },
            { "key": "gen_ai.request.model", "value": { "stringValue": "claude-haiku-4-5" } },
            { "key": "gen_ai.usage.input_tokens", "value": { "intValue": "10" } },
            { "key": "gen_ai.usage.output_tokens", "value": { "intValue": "5" } }
        ]
    });
    v["resourceSpans"][0]["scopeSpans"][0]["spans"]
        .as_array_mut()
        .unwrap()
        .push(llm);
    let (_, body) = send(&app, "POST", "/v1/traces", &key, Some(v)).await;
    assert_eq!(body["lighttrack"]["accepted"], 1, "{body}");
    assert_eq!(body["lighttrack"]["tool_calls_accepted"], 1, "{body}");

    let (status, trace) = send(
        &app,
        "GET",
        "/v1/traces/4bf92f3577b34da6a3ce929d0e0e4736",
        &key,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{trace}");
    assert_eq!(
        trace["tool_calls"][0]["tool"], "petstore_find_pets",
        "{trace}"
    );
    assert_eq!(
        trace["totals"]["spans"], 1,
        "a tool call is not a span of the event tree"
    );

    let (status, list) = send(
        &app,
        "GET",
        "/v1/tool-calls?trace_id=4bf92f3577b34da6a3ce929d0e0e4736&status=error",
        &key,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    let (status, _) = send(&app, "GET", "/v1/tool-calls?status=broken", &key, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn stats_answer_a_golden_over_seeded_rows() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let t0 = Utc::now() - Duration::minutes(5);
    let row = |i: i64, tool: &str, latency: Option<u64>, ok: bool| ToolCall {
        id: format!("t-{i}"),
        project_id: "proj-a".into(),
        trace_id: Some("t".into()),
        span_id: Some(format!("s{i}")),
        parent_span_id: None,
        ts: t0 + Duration::seconds(i),
        received_at: t0 + Duration::seconds(i),
        latency_ms: latency,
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
        error_type: (!ok).then(|| "_OTHER".into()),
        arguments: None,
        result: None,
        source: "otlp".into(),
        api_key_id: None,
        metadata: json!({}),
    };
    let rows = vec![
        row(1, "petstore_find_pets", Some(10), true),
        row(2, "petstore_find_pets", Some(20), true),
        row(3, "petstore_find_pets", Some(90), false),
        row(4, "petstore_add_pet", Some(7), true),
    ];
    assert!(store.insert_tool_calls(&rows).iter().all(Result::is_ok));
    let (status, stats) = send(&app, "GET", "/v1/tool-calls/stats", &key, None).await;
    assert_eq!(status, StatusCode::OK, "{stats}");
    let at = |i: i64| json!(t0 + Duration::seconds(i));
    assert_eq!(
        stats,
        json!([
            { "server": "petstore-mcp", "tool": "petstore_find_pets", "calls": 3, "errors": 1,
              "error_rate": 0.3333, "p50_ms": 20, "p95_ms": 90, "last_seen": at(3) },
            { "server": "petstore-mcp", "tool": "petstore_add_pet", "calls": 1, "errors": 0,
              "error_rate": 0.0, "p50_ms": 7, "p95_ms": 7, "last_seen": at(4) },
        ])
    );
}
