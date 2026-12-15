//! Observed tool calls: round-trip, duplicate ids, keyset paging, filters, tenant scoping, the
//! per-tool stats golden and a trace's calls — and, on a backend that does not declare the
//! surface, a refusal from every method.

use lighttrack_core::time::{Duration, Timestamp};
use serde_json::json;

use lighttrack_core::{new_id, ToolCall, ToolCallStatus};

use crate::{Result, Scope, Store, StoreError, ToolCallFilter};

fn call(
    pid: &str,
    server: &str,
    tool: &str,
    trace: &str,
    at: Timestamp,
    latency: Option<u64>,
    ok: bool,
) -> ToolCall {
    ToolCall {
        id: format!("{trace}-{}", new_id()),
        project_id: pid.into(),
        trace_id: Some(trace.into()),
        span_id: Some(new_id()),
        parent_span_id: Some("client-span".into()),
        ts: at,
        received_at: at + Duration::milliseconds(5),
        latency_ms: latency,
        server: server.into(),
        tool: tool.into(),
        mcp_method: Some("tools/call".into()),
        protocol_version: Some("2026-07-28".into()),
        transport: Some("pipe".into()),
        status: if ok {
            ToolCallStatus::Success
        } else {
            ToolCallStatus::Error
        },
        error_type: (!ok).then(|| "_OTHER".to_string()),
        arguments: Some(json!({ "status": "available" })),
        result: ok.then(|| json!({ "content": [{ "type": "text", "text": "2 pets" }] })),
        source: "otlp".into(),
        api_key_id: Some("key-1".into()),
        metadata: json!({ "otel": { "span_name": format!("tools/call {tool}") } }),
    }
}

pub(super) fn tool_calls(store: &dyn Store, pid: &str) -> Result<()> {
    // A server name of its own, so a shared database's earlier rows cannot leak into the numbers.
    let server = format!("srv-{}", new_id());
    let (other, trace) = (new_id(), new_id());
    let t0 = Timestamp::now() - Duration::minutes(10);
    let at = |s: i64| t0 + Duration::seconds(s);
    let calls = vec![
        call(pid, &server, "find", &trace, at(1), Some(10), true),
        call(pid, &server, "find", &trace, at(2), Some(30), true),
        call(pid, &server, "find", &trace, at(3), None, false),
        call(pid, &server, "delete", &new_id(), at(4), Some(5), true),
        call(&other, &server, "find", &new_id(), at(5), Some(99), true),
    ];
    let out = store.insert_tool_calls(&calls);
    assert_eq!(out.len(), 5);
    assert!(out.iter().all(|r| r.is_ok()), "{out:?}");

    // A re-sent id is that item's conflict; its sibling still lands.
    let fresh = call(pid, &server, "delete", &new_id(), at(6), Some(6), true);
    let again = store.insert_tool_calls(&[calls[0].clone(), fresh.clone()]);
    assert!(
        matches!(again[0], Err(StoreError::Conflict(_))),
        "{again:?}"
    );
    assert!(again[1].is_ok(), "{again:?}");

    let mine = |f: ToolCallFilter| ToolCallFilter {
        server: Some(server.clone()),
        ..f
    };
    // Newest first, keyset-paged, nothing repeated or skipped; the other tenant is invisible.
    let p1 = store.list_tool_calls(Scope::Project(pid), &mine(Default::default()), 3)?;
    assert_eq!(p1.calls.len(), 3);
    assert_eq!(p1.calls[0].id, fresh.id, "newest first");
    let cursor = p1.next_cursor.clone().expect("more than one page");
    let p2 = store.list_tool_calls(
        Scope::Project(pid),
        &mine(ToolCallFilter {
            cursor: Some(cursor),
            ..Default::default()
        }),
        3,
    )?;
    assert_eq!(p2.calls.len(), 2);
    assert!(p2.next_cursor.is_none());
    assert_eq!(p2.calls[1].id, calls[0].id, "oldest last");
    let all: Vec<&str> = p1
        .calls
        .iter()
        .chain(&p2.calls)
        .map(|c| c.id.as_str())
        .collect();
    assert!(
        !all.contains(&calls[4].id.as_str()),
        "another project's call"
    );

    // A stored call reads back exactly as written.
    let exact = store.list_tool_calls(
        Scope::Project(pid),
        &mine(ToolCallFilter {
            trace_id: Some(trace.clone()),
            status: Some("error".into()),
            ..Default::default()
        }),
        10,
    )?;
    assert_eq!(exact.calls, vec![calls[2].clone()], "round-trip");

    // Filters: tool, and a window that is [since, until).
    let finds = store.list_tool_calls(
        Scope::Project(pid),
        &mine(ToolCallFilter {
            tool: Some("find".into()),
            ..Default::default()
        }),
        10,
    )?;
    assert_eq!(finds.calls.len(), 3);
    let window = store.list_tool_calls(
        Scope::Project(pid),
        &mine(ToolCallFilter {
            since: Some(at(2)),
            until: Some(at(4)),
            ..Default::default()
        }),
        10,
    )?;
    assert_eq!(window.calls.len(), 2, "since inclusive, until exclusive");
    let operator = store.list_tool_calls(Scope::Operator, &mine(Default::default()), 10)?;
    assert_eq!(operator.calls.len(), 6, "the operator sees every project");

    // The stats golden: per tool, nearest-rank percentiles over reported latencies.
    let stats = store.tool_call_stats(Scope::Project(pid), &mine(Default::default()))?;
    let find = stats.iter().find(|s| s.tool == "find").expect("find row");
    assert_eq!((find.calls, find.errors, find.error_rate), (3, 1, 0.3333));
    assert_eq!((find.p50_ms, find.p95_ms), (Some(10), Some(30)));
    assert_eq!(find.last_seen, at(3));
    let delete = stats
        .iter()
        .find(|s| s.tool == "delete")
        .expect("delete row");
    assert_eq!(
        (delete.calls, delete.errors, delete.p95_ms),
        (2, 0, Some(6))
    );
    assert_eq!(stats[0].tool, "find", "most called first");

    // A trace's calls, oldest first, inside the caller's project only.
    let in_trace = store.trace_tool_calls(Scope::Project(pid), &trace)?;
    let ids: Vec<&str> = in_trace.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec![&calls[0].id, &calls[1].id, &calls[2].id]);
    assert!(store
        .trace_tool_calls(Scope::Project(&other), &trace)?
        .is_empty());
    Ok(())
}

/// A backend without a `tool_calls` table must refuse every method: an empty listing would say no
/// tool was ever called, and a write that "succeeded" would drop production telemetry.
pub(super) fn refusals(store: &dyn Store) -> Vec<&'static str> {
    let c = call("p", "s", "t", "tr", Timestamp::now(), None, true);
    for r in store.insert_tool_calls(std::slice::from_ref(&c)) {
        refused("insert_tool_calls", r);
    }
    let f = ToolCallFilter::default();
    refused(
        "list_tool_calls",
        store.list_tool_calls(Scope::Operator, &f, 10),
    );
    refused(
        "tool_call_stats",
        store.tool_call_stats(Scope::Operator, &f),
    );
    refused(
        "trace_tool_calls",
        store.trace_tool_calls(Scope::Operator, "tr"),
    );
    vec![
        "insert_tool_calls",
        "list_tool_calls",
        "tool_call_stats",
        "trace_tool_calls",
    ]
}

fn refused<T: std::fmt::Debug>(what: &str, r: Result<T>) {
    assert!(
        matches!(r, Err(StoreError::Unsupported(_))),
        "{what} must refuse with Unsupported on a backend that does not declare tool_calls, \
         got {r:?}"
    );
}
