//! MCP tool spans RECORDED from a server rendered by `lt mcp new --lang py` (Python SDK `mcp`
//! 2.3.0 over stdio, exported by the vendored `otel_json.py`, capture on): one successful call with
//! its arguments and result, and one call the template's argument check refused. Both are rows;
//! the protocol spans around them (`server/discover`, `tools/list`) are not.

use axum::http::StatusCode;

use lighttrack_core::ToolCallStatus;
use lighttrack_store::{Scope, Store, ToolCallFilter};

use super::tests_tools::{recorded, result_for, send};
use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};

const EXPORT: &str = include_str!("../../../../fixtures/mcp/otlp-tools-call-python.json");
/// The successful call, and the one refused for an unknown argument.
const OK_SPAN: &str = "462d4b76f47eba52";
const REFUSED_SPAN: &str = "943087d2e113b1bd";

#[tokio::test]
async fn the_recorded_python_export_is_two_tool_calls_and_no_event() {
    let (state, store) = setup(Redactor::defaulted());
    let key = make_key(&store, "proj-py");
    let app = crate::build_router(state);

    let (status, body) = send(&app, "POST", "/v1/traces", &key, Some(recorded(EXPORT))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let lt = &body["lighttrack"];
    assert_eq!(
        (lt["accepted"].as_u64(), lt["tool_calls_accepted"].as_u64()),
        (Some(0), Some(2)),
        "{body}"
    );
    assert_eq!(
        lt["unmapped"], 2,
        "server/discover and tools/list are protocol: {body}"
    );
    for span in [OK_SPAN, REFUSED_SPAN] {
        assert_eq!(result_for(&body, span)["kind"], "tool_call", "{body}");
    }

    let page = store
        .list_tool_calls(Scope::Project("proj-py"), &ToolCallFilter::default(), 10)
        .unwrap();
    assert_eq!(page.calls.len(), 2);
    let by_span = |s: &str| {
        page.calls
            .iter()
            .find(|c| c.span_id.as_deref() == Some(s))
            .unwrap_or_else(|| panic!("no row for {s}"))
    };

    let ok = by_span(OK_SPAN);
    assert_eq!(ok.status, ToolCallStatus::Success);
    assert_eq!(
        (ok.server.as_str(), ok.tool.as_str()),
        ("petstore-mcp", "petstore_find_pets")
    );
    assert_eq!(ok.latency_ms, Some(26), "26.84 ms recorded, truncated");
    // The Python SDK speaks the stateless revision over stdio (server/discover, no initialize).
    assert_eq!(ok.protocol_version.as_deref(), Some("2026-07-28"));
    assert_eq!(ok.metadata["otel"]["scope"], "mcp-python-sdk");
    assert_eq!(ok.parent_span_id, None, "a root span stays a root");
    let args = ok.arguments.as_ref().expect("captured");
    assert_eq!(
        (&args["status"], &args["limit"]),
        (&"available".into(), &5.into())
    );
    let result = ok.result.as_ref().expect("captured").to_string();
    assert!(result.contains("Rex"), "{result}");

    let refused = by_span(REFUSED_SPAN);
    assert_eq!(
        (refused.status, refused.error_type.as_deref()),
        (ToolCallStatus::Error, Some("tool_error"))
    );
    // The argument check runs before capture: a refused call records no arguments.
    assert_eq!(refused.arguments, None);

    assert!(store
        .list_events(Scope::Project("proj-py"), 10)
        .unwrap()
        .is_empty());
}
