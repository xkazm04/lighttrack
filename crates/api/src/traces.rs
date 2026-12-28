//! Traces: roll the events of one user request (sharing a `trace_id`) into an end-to-end view, and
//! score a whole trace rather than a single call.
//!
//! - `GET  /v1/traces?project=&limit=`  list recent traces (compact rollups, newest first)
//! - `GET  /v1/traces/:id`              one trace: totals + span tree + any scores within it
//! - `POST /v1/traces/:id/score`        record a judge verdict for the whole trace
//!   (handler in `traces_score.rs`)
//!
//! Trace scoring reuses the `scores` table: the verdict is anchored to the trace's root span event
//! (unless the body names a specific `event_id`), so it links back to the trace through the same
//! `event_id → trace_id` path the read side joins on — no separate schema.
//!
//! A whole-trace verdict also records **what it judged** (`ScoreDetail::coverage`: the trace's span
//! count and a fingerprint of the judged text: the root exchange, or every step when the verdict was
//! formed over the whole trace). A trace has no completion signal, so a span
//! that lands after scoring is folded straight into the next read while the verdict stays put; the
//! detail read compares each verdict's coverage against the trace as it now stands and marks the
//! ones that stopped describing it (`scores[].stale`).

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::{Deserialize, Serialize};

use lighttrack_core::{Score, Trace, TraceCoverage, TraceEvidence, TraceRef};
use lighttrack_store::{TraceFilter, MAX_TRACE_SPANS};

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::state::{spawn_db, AppState};

#[derive(Deserialize)]
pub(crate) struct TracesParams {
    project: Option<String>,
    limit: Option<usize>,
    /// RFC3339 bounds on the trace's `ended` time (`since` inclusive lower, `until` exclusive upper).
    since: Option<String>,
    until: Option<String>,
    /// `success` | `error` — keep only traces of that status.
    status: Option<String>,
    /// Minimum whole-trace cost (USD).
    min_cost: Option<f64>,
    /// Opaque keyset cursor from a prior page's `X-Next-Cursor` header.
    cursor: Option<String>,
}

/// Parse an optional RFC3339 query param into a UTC instant, 400 on malformed input.
fn parse_opt_ts(field: &str, raw: Option<&str>) -> Result<Option<Timestamp>, ApiError> {
    match raw {
        Some(s) => Ok(Some(Timestamp::parse_from_rfc3339(s).map_err(|e| {
            ApiError::bad_request(format!("invalid '{field}' timestamp: {e}"))
        })?)),
        None => Ok(None),
    }
}

/// List recent traces (one rollup row per `trace_id`), newest first-seen first
/// (`MIN(received_at)`, which a late span cannot move). Optional `since`/`until` window, `status`,
/// and `min_cost` filters narrow the set; keyset paging on `(first_seen, trace_id)`
/// returns the next cursor in the `X-Next-Cursor` header when more traces remain (mirrors
/// `/v1/events`). The JSON body stays a bare array so render/CLI shape is unchanged.
pub(crate) async fn list_traces(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TracesParams>,
) -> Result<Response, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?;
    if let Some(s) = q.status.as_deref() {
        if s != "success" && s != "error" {
            return Err(ApiError::bad_request("status must be 'success' or 'error'"));
        }
    }
    let since = parse_opt_ts("since", q.since.as_deref())?;
    let until = parse_opt_ts("until", q.until.as_deref())?;
    // The same refusals `/v1/events` makes: an inverted window and a non-finite cost floor both
    // used to page back empty and read as "no such traces".
    if let (Some(s), Some(u)) = (since, until) {
        if u <= s {
            return Err(ApiError::bad_request("until must be after since"));
        }
    }
    if q.min_cost.is_some_and(|c| !c.is_finite()) {
        return Err(ApiError::bad_request("min_cost must be a finite number"));
    }
    let filter = TraceFilter {
        since,
        until,
        status: q.status.clone(),
        min_cost: q.min_cost,
        cursor: q.cursor.clone(),
    };
    let store = st.store.clone();
    let limit = q.limit.unwrap_or(50).min(1000);
    let page =
        spawn_db(move || store.list_traces_filtered(project.as_deref().into(), &filter, limit))
            .await?;

    let mut resp = Json(page.traces).into_response();
    if let Some(cursor) = page.next_cursor {
        if let Ok(v) = HeaderValue::from_str(&cursor) {
            resp.headers_mut().insert("x-next-cursor", v);
        }
    }
    Ok(resp)
}

/// The detail payload: the trace rollup flattened together with the scores recorded within it.
#[derive(Serialize)]
pub(crate) struct TraceDetail {
    #[serde(flatten)]
    trace: Trace,
    scores: Vec<TraceScoreView>,
}

/// A score as it reads *against this trace right now*: the stored row, plus whether the verdict has
/// stopped covering the trace it was written about. Flattened, so every existing consumer of
/// `scores[]` sees the same fields it always did.
#[derive(Serialize)]
pub(crate) struct TraceScoreView {
    #[serde(flatten)]
    score: Score,
    /// Present only when the verdict no longer covers the trace as it now reads. Absent for a
    /// current verdict *and* for one that recorded no coverage (an older or third-party score) —
    /// silence means "nothing to report", never "verified fresh".
    #[serde(skip_serializing_if = "Option::is_none")]
    stale: Option<VerdictStaleness>,
}

/// Why a stored verdict no longer covers its trace, in the terms an operator needs to act on.
#[derive(Serialize)]
pub(crate) struct VerdictStaleness {
    /// `changed` — the judged text itself differs, so the verdict describes text that is no longer
    /// there (this is what earns a re-score). A verdict over the whole trace reads every span, so a
    /// span added later is `changed` for it. `grown` — the same judged root exchange, but the trace
    /// has gained or lost spans since; the verdict is narrower than the trace it sits on.
    reason: &'static str,
    scored_spans: usize,
    current_spans: usize,
}

/// Compare each stored verdict's recorded coverage against the trace as it now reads, over the
/// evidence that verdict was formed from. Comparing a whole-trace digest with the root's would call
/// every whole-trace verdict changed the moment it was written.
fn views(scores: Vec<Score>, trace: &Trace) -> Vec<TraceScoreView> {
    let root = trace.coverage();
    // Rendering every step costs more than hashing the root, and most verdicts never need it.
    let mut whole: Option<TraceCoverage> = None;
    scores
        .into_iter()
        .map(|score| {
            let stale = score
                .detail
                .as_ref()
                .and_then(|d| d.coverage.as_ref())
                .and_then(|cov| {
                    let current = match cov.evidence {
                        TraceEvidence::Root => &root,
                        e => whole.get_or_insert_with(|| trace.coverage_of(e)),
                    };
                    cov.drift(current).reason().map(|reason| VerdictStaleness {
                        reason,
                        scored_spans: cov.spans,
                        current_spans: current.spans,
                    })
                });
            TraceScoreView { score, stale }
        })
        .collect()
}

/// One trace: totals + span tree, plus any per-call or whole-trace scores attached to it.
pub(crate) async fn get_trace(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<TraceRef>,
) -> Result<Json<TraceDetail>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let scope = resolve_read_project(&p, None)?;
    let mut trace = load_trace(&st, scope.clone(), id.as_str()).await?;

    let store = st.store.clone();
    let tid = id.to_string();
    let sc = scope.clone();
    let scores = spawn_db(move || store.list_trace_scores(sc.as_deref().into(), &tid)).await?;
    // Before the comparison: a whole-trace verdict covers the tool calls too.
    trace.tool_calls = crate::tool_calls::trace_spans(&st, scope, id.as_str()).await?;
    let scores = views(scores, &trace);
    Ok(Json(TraceDetail { trace, scores }))
}

/// Fetch a trace by id **within `scope`**, mapping an unknown trace to 404.
///
/// A `trace_id` is caller-supplied, so isolation is enforced by the query's project filter rather
/// than by authorizing a cross-project merge after the fact: two projects using the same natural id
/// (accidentally or otherwise) each see only their own spans. Consequently another project's trace
/// reads as 404 (not 403) — it is invisible, which also removes the existence oracle. `scope` is
/// `None` only for admin/dev, whose deliberate cross-project view is preserved.
pub(crate) async fn load_trace(
    st: &AppState,
    scope: Option<String>,
    id: &str,
) -> Result<Trace, ApiError> {
    let store = st.store.clone();
    let tid = id.to_string();
    spawn_db(move || store.get_trace(scope.as_deref().into(), &tid, MAX_TRACE_SPANS))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("trace '{id}' not found")))
}
