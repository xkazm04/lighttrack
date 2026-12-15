//! MCP tool spans through the wired router, on exports RECORDED from a server rendered by
//! `lt mcp new` (TypeScript SDK 2.5.0, `isError` answer from a failing upstream, capture on) and
//! from the instrumented client that called it: the server's export becomes one `tool_calls` row
//! and no event, the client's span of the same call is not a second row, a trace shows its tool
//! calls, and the stats route answers a golden over seeded rows.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use lighttrack_core::time::{Duration, Timestamp};
use serde_json::{json, Value};
use tower::ServiceExt;

use lighttrack_core::{ToolCall, ToolCallStatus};
use lighttrack_store::{Scope, Store, ToolCallFilter};

use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};

const SERVER_EXPORT: &str = include_str!("../../../../fixtures/mcp/otlp-tools-call.json");
const CLIENT_EXPORT: &str = include_str!("../../../../fixtures/mcp/otlp-tools-call-client.json");
/// The recorded `tools/call petstore_find_pets` span, and the client span it is a child of.
const TRACE: &str = "052e5623347c2a941b294454e3e73599";
const SPAN: &str = "b6a081d0fae2942d";
const PARENT: &str = "6f887e3c7b569c90";

/// An export with every span moved so the earliest starts a minute ago, durations and offsets
/// kept, so the test does not depend on the calendar.
pub(super) fn recorded(export: &str) -> Value {
    let mut v: Value = serde_json::from_str(export).expect("fixture is JSON");
    let nanos = |x: &Value| x.as_str().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let spans = v["resourceSpans"][0]["scopeSpans"][0]["spans"]
        .as_array_mut()
        .expect("spans");
    let earliest = spans
        .iter()
        .map(|s| nanos(&s["startTimeUnixNano"]))
        .min()
        .unwrap_or(0);
    let now = (Timestamp::now() - Duration::seconds(60))
        .timestamp_nanos_opt()
        .expect("representable");
    for s in spans.iter_mut() {
        for k in ["startTimeUnixNano", "endTimeUnixNano"] {
            let t = nanos(&s[k]) - earliest + now;
            s[k] = json!(t.to_string());
        }
    }
    v
}

pub(super) fn result_for<'a>(body: &'a Value, span_id: &str) -> &'a Value {
    body["lighttrack"]["results"]
        .as_array()
        .and_then(|r| r.iter().find(|x| x["spanId"] == span_id))
        .unwrap_or(&Value::Null)
}

pub(super) async fn send(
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
async fn the_recorded_server_export_is_one_tool_call_and_no_event() {
    // The default posture (scrub on), as an operator who configured nothing runs it.
    let (state, store) = setup(Redactor::defaulted());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let costs_before = store.cost_summary(Scope::Project("proj-a")).unwrap();

    let (status, body) = send(
        &app,
        "POST",
        "/v1/traces",
        &key,
        Some(recorded(SERVER_EXPORT)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let lt = &body["lighttrack"];
    assert_eq!(
        (lt["accepted"].as_u64(), lt["tool_calls_accepted"].as_u64()),
        (Some(0), Some(1)),
        "{body}"
    );
    let tool = result_for(&body, SPAN);
    assert_eq!(
        (&tool["kind"], &tool["status"]),
        (&json!("tool_call"), &json!("accepted"))
    );
    // The SDK's `initialize` and `notifications/initialized` spans are protocol, not calls.
    assert_eq!(lt["unmapped"], 2, "{body}");
    for r in lt["results"].as_array().unwrap() {
        if r["spanId"] != SPAN {
            assert_eq!(r["code"], "not_genai", "{r}");
        }
    }

    let page = store
        .list_tool_calls(Scope::Project("proj-a"), &ToolCallFilter::default(), 10)
        .unwrap();
    assert_eq!(page.calls.len(), 1);
    let c = &page.calls[0];
    assert_eq!(c.id, format!("{TRACE}-{SPAN}"));
    // The TypeScript SDK's own word for an `isError` result.
    assert_eq!(
        (c.status, c.error_type.as_deref()),
        (ToolCallStatus::Error, Some("tool_error"))
    );
    assert_eq!(
        (c.server.as_str(), c.tool.as_str()),
        ("petstore-mcp", "petstore_find_pets")
    );
    assert_eq!(c.latency_ms, Some(31), "31.85 ms recorded, truncated");
    assert_eq!(
        c.parent_span_id.as_deref(),
        Some(PARENT),
        "never reparented"
    );
    assert_eq!(c.mcp_method.as_deref(), Some("tools/call"));
    assert_eq!(c.protocol_version.as_deref(), Some("2025-11-25"));
    assert_eq!(c.metadata["otel"]["scope"], "@modelcontextprotocol/server");
    assert!(c.api_key_id.is_some(), "stamped from the key");
    // Captured arguments: structured, scrubbed, and stamped. The result is the isError text.
    let args = c.arguments.as_ref().expect("captured");
    assert_eq!(args["status"], "available");
    assert!(!args.to_string().contains("jane@example.com"), "{args}");
    assert_eq!(c.metadata["redaction"]["scrub"], true, "{}", c.metadata);
    assert!(c
        .result
        .as_ref()
        .expect("captured")
        .to_string()
        .contains("503"));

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
    let (_, again) = send(
        &app,
        "POST",
        "/v1/traces",
        &key,
        Some(recorded(SERVER_EXPORT)),
    )
    .await;
    assert_eq!(again["lighttrack"]["tool_calls_accepted"], 1, "{again}");
    let n = store
        .list_tool_calls(Scope::Project("proj-a"), &ToolCallFilter::default(), 10)
        .unwrap()
        .calls
        .len();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn the_recorded_client_export_is_not_a_second_row() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let (status, body) = send(
        &app,
        "POST",
        "/v1/traces",
        &key,
        Some(recorded(CLIENT_EXPORT)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        result_for(&body, PARENT)["code"],
        "mcp_client_span",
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
    // The recorded tool span plus an LLM call made inside it, so the trace exists as a trace.
    let mut v = recorded(SERVER_EXPORT);
    let spans = v["resourceSpans"][0]["scopeSpans"][0]["spans"]
        .as_array_mut()
        .unwrap();
    let start = spans
        .iter()
        .find(|s| s["spanId"] == SPAN)
        .map(|s| s["startTimeUnixNano"].clone())
        .unwrap();
    spans.push(json!({
        "traceId": TRACE, "spanId": "1111222233334444", "parentSpanId": SPAN,
        "name": "chat claude-haiku-4-5", "startTimeUnixNano": start, "endTimeUnixNano": start,
        "attributes": [
            { "key": "gen_ai.system", "value": { "stringValue": "anthropic" } },
            { "key": "gen_ai.request.model", "value": { "stringValue": "claude-haiku-4-5" } },
            { "key": "gen_ai.usage.input_tokens", "value": { "intValue": "10" } },
            { "key": "gen_ai.usage.output_tokens", "value": { "intValue": "5" } }
        ]
    }));
    let (_, body) = send(&app, "POST", "/v1/traces", &key, Some(v)).await;
    assert_eq!(body["lighttrack"]["accepted"], 1, "{body}");
    assert_eq!(body["lighttrack"]["tool_calls_accepted"], 1, "{body}");

    let (status, trace) = send(&app, "GET", &format!("/v1/traces/{TRACE}"), &key, None).await;
    assert_eq!(status, StatusCode::OK, "{trace}");
    assert_eq!(
        trace["tool_calls"][0]["tool"], "petstore_find_pets",
        "{trace}"
    );
    assert_eq!(
        trace["totals"]["spans"], 1,
        "a tool call is not a span of the event tree"
    );

    let uri = format!("/v1/tool-calls?trace_id={TRACE}&status=error");
    let (status, list) = send(&app, "GET", &uri, &key, None).await;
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
    let t0 = Timestamp::now() - Duration::minutes(5);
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
        error_type: (!ok).then(|| "tool_error".into()),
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
