//! Observed MCP tool calls (mcp-forge): rows the OTLP door writes from `tools/call` /
//! `execute_tool` spans, read here.
//!
//! - `GET /v1/tool-calls?project=&server=&tool=&status=&trace_id=&since=&until=&limit=&cursor=`
//!   newest first, keyset paged through `X-Next-Cursor` (the events/traces shape)
//! - `GET /v1/tool-calls/stats?project=&server=&since=&until=`
//!   per `(server, tool)`: calls, errors, error rate, p50/p95 latency, last seen
//!
//! Both are reads with a `read`-scope key; a project key reads its own project only. The write path
//! is [`ingest`]; payload redaction is [`redact`].

pub(crate) mod ingest;
pub(crate) mod redact;

use axum::{
    extract::{Query, State},
    http::{HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use lighttrack_core::ToolCallStats;
use lighttrack_store::{codec::decode_event_cursor, ToolCallFilter, MAX_TOOL_CALL_PAGE};

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::state::{spawn_db, AppState};

#[derive(Deserialize)]
pub(crate) struct ListParams {
    project: Option<String>,
    server: Option<String>,
    tool: Option<String>,
    status: Option<String>,
    trace_id: Option<String>,
    since: Option<String>,
    until: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct StatsParams {
    project: Option<String>,
    server: Option<String>,
    since: Option<String>,
    until: Option<String>,
}

fn ts(field: &str, raw: Option<&str>) -> Result<Option<DateTime<Utc>>, ApiError> {
    raw.map(|s| {
        DateTime::parse_from_rfc3339(s)
            .map(|t| t.with_timezone(&Utc))
            .map_err(|e| ApiError::bad_request(format!("invalid '{field}' timestamp: {e}")))
    })
    .transpose()
}

/// A `[since, until)` bound pair, either side open.
type Window = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// The window both reads share; an inverted one is a 400, not an empty page.
fn window(since: Option<&str>, until: Option<&str>) -> Result<Window, ApiError> {
    let (s, u) = (ts("since", since)?, ts("until", until)?);
    if let (Some(s), Some(u)) = (s, u) {
        if u <= s {
            return Err(ApiError::bad_request("until must be after since"));
        }
    }
    Ok((s, u))
}

/// Tool calls, newest first.
pub(crate) async fn list_tool_calls(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ListParams>,
) -> Result<Response, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?;
    if let Some(s) = q.status.as_deref() {
        if s != "success" && s != "error" {
            return Err(ApiError::bad_request("status must be 'success' or 'error'"));
        }
    }
    if let Some(c) = q.cursor.as_deref() {
        if decode_event_cursor(c).is_none() {
            return Err(ApiError::bad_request("invalid cursor"));
        }
    }
    let (since, until) = window(q.since.as_deref(), q.until.as_deref())?;
    let filter = ToolCallFilter {
        server: q.server,
        tool: q.tool,
        status: q.status,
        trace_id: q.trace_id,
        since,
        until,
        cursor: q.cursor,
    };
    let limit = q.limit.unwrap_or(50).clamp(1, MAX_TOOL_CALL_PAGE);
    let store = st.store.clone();
    let page =
        spawn_db(move || store.list_tool_calls(project.as_deref().into(), &filter, limit)).await?;
    let mut resp = Json(page.calls).into_response();
    if let Some(cursor) = page.next_cursor {
        if let Ok(v) = HeaderValue::from_str(&cursor) {
            resp.headers_mut().insert("x-next-cursor", v);
        }
    }
    Ok(resp)
}

/// A trace's tool calls as spans, oldest first. A backend without the surface leaves the list
/// empty: the trace is still a trace, and `GET /v1/capabilities` (and the contract's `degrades`)
/// say this backend records no tool calls.
pub(crate) async fn trace_spans(
    st: &AppState,
    scope: Option<String>,
    trace_id: &str,
) -> Result<Vec<lighttrack_core::ToolCallSpan>, ApiError> {
    let store = st.store.clone();
    let tid = trace_id.to_string();
    let calls = spawn_db(
        move || match store.trace_tool_calls(scope.as_deref().into(), &tid) {
            Err(lighttrack_store::StoreError::Unsupported(_)) => Ok(Vec::new()),
            other => other,
        },
    )
    .await?;
    Ok(calls
        .iter()
        .map(lighttrack_core::ToolCallSpan::from)
        .collect())
}

/// Per-tool counts, error rate and latency percentiles over the window.
pub(crate) async fn tool_call_stats(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<StatsParams>,
) -> Result<Json<Vec<ToolCallStats>>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?;
    let (since, until) = window(q.since.as_deref(), q.until.as_deref())?;
    let filter = ToolCallFilter {
        server: q.server,
        since,
        until,
        ..Default::default()
    };
    let store = st.store.clone();
    let rows = spawn_db(move || store.tool_call_stats(project.as_deref().into(), &filter)).await?;
    Ok(Json(rows))
}
