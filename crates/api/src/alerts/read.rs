//! The alert ledger's read/act surface: `GET /v1/alerts`, `POST /v1/alerts/:id/ack`,
//! `POST /v1/alerts/:id/resolution`.
//!
//! Before these routes there was no way to ask what had fired. An alert existed as a webhook post
//! and a `tracing::warn!`, so "what did LightTrack tell us last week, and did anyone act on it" was
//! a question about the receiver's inbox rather than about LightTrack. Acknowledgement and
//! resolution are separate facts on purpose: someone *saw* it, and something *came of it*.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{Alert, AlertKind, Scope};
use lighttrack_store::AlertFilter;

use crate::auth::Principal;
use crate::auth_scopes::ensure_scope;
use crate::error::ApiError;
use crate::guards::{authenticate, ensure_can_admin, resolve_read_project};
use crate::state::{spawn_db, AppState};

#[derive(Deserialize)]
pub(crate) struct AlertsQuery {
    project: Option<String>,
    kind: Option<String>,
    since: Option<String>,
    acked: Option<bool>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn list_alerts(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<AlertsQuery>,
) -> Result<Json<Value>, ApiError> {
    let principal = authenticate(&st, &headers).await?;
    // Project scoping goes through the same guard every other read uses, so a project key cannot
    // read another tenant's alerts by naming it.
    let project = resolve_read_project(&principal, q.project.as_deref())?;
    let kind = match q.kind.as_deref() {
        Some(k) => Some(AlertKind::from_wire(k).ok_or_else(|| {
            ApiError::bad_request(format!(
                "unknown alert kind '{k}'. Known kinds: {}",
                AlertKind::ALL
                    .iter()
                    .map(|k| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?),
        None => None,
    };
    let since = match q.since.as_deref() {
        Some(s) => Some(parse_since(s)?),
        None => None,
    };
    let filter = AlertFilter {
        project,
        kind,
        since,
        acked: q.acked,
        limit: q.limit.unwrap_or(0),
        cursor: q.cursor,
    };
    let page_limit = filter.effective_limit();
    let store = st.store.clone();
    let rows = spawn_db(move || store.list_alerts(&filter)).await?;
    let next = next_page_cursor(&rows, page_limit);
    Ok(Json(json!({ "alerts": rows, "next_cursor": next })))
}

/// A cursor is the last row's keyset position, and only when this page filled the limit. A shorter
/// page is the last page: handing back a cursor makes the client fetch one empty page. The cursor
/// is exclusive, so that extra fetch is empty rather than a loop.
fn next_page_cursor(rows: &[Alert], page_limit: usize) -> Option<String> {
    if rows.len() != page_limit {
        return None;
    }
    rows.last().map(|a| {
        lighttrack_store::codec::encode_event_cursor(
            &lighttrack_store::codec::fmt_ts(a.fired_at),
            &a.id,
        )
    })
}

#[derive(Deserialize)]
pub(crate) struct AckReq {
    /// Who acknowledged it. Free text — an on-call handle, an email, a runbook link.
    #[serde(default)]
    by: Option<String>,
}

pub(crate) async fn ack_alert(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Option<Json<AckReq>>,
) -> Result<Json<Value>, ApiError> {
    let principal = authenticate(&st, &headers).await?;
    ensure_scope(&principal, Scope::Manage)?;
    let by = body
        .and_then(|Json(b)| b.by)
        .unwrap_or_else(|| principal_label(&principal));
    let store = st.store.clone();
    let id2 = id.clone();
    let at = Timestamp::now();
    let sc = principal.scope_owned();
    if !spawn_db(move || store.ack_alert(sc.as_deref().into(), &id2, &by, at)).await? {
        return Err(ApiError::not_found(format!("alert '{id}' not found")));
    }
    Ok(Json(json!({ "acked": id, "acked_at": at })))
}

/// `POST /v1/alerts/:id/resolution` — what came of the alert. The responder posts its diagnosis
/// here, which is what turns a fired alert into a closed loop rather than a notification.
pub(crate) async fn attach_resolution(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(resolution): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    ensure_can_admin(&p)?;
    let store = st.store.clone();
    let id2 = id.clone();
    let r = resolution.clone();
    let sc = p.scope_owned();
    if !spawn_db(move || store.attach_alert_resolution(sc.as_deref().into(), &id2, &r)).await? {
        return Err(ApiError::not_found(format!("alert '{id}' not found")));
    }
    Ok(Json(json!({ "resolved": id })))
}

fn principal_label(p: &Principal) -> String {
    match p {
        Principal::Admin => "admin".into(),
        Principal::Dev => "dev".into(),
        Principal::Project { key_id, .. } => format!("key:{key_id}"),
    }
}

/// `since` accepts an RFC3339 instant or a relative `7d` / `24h` / `30m`, matching the other
/// windowed reads.
fn parse_since(s: &str) -> Result<Timestamp, ApiError> {
    if let Ok(t) = Timestamp::parse_from_rfc3339(s) {
        return Ok(t);
    }
    let (num, unit) = s.split_at(s.len().saturating_sub(1));
    let n: i64 = num.parse().map_err(|_| {
        ApiError::bad_request(format!(
            "since '{s}' is neither an RFC3339 instant nor a relative window like 24h / 7d / 30m"
        ))
    })?;
    let d = match unit {
        "d" => lighttrack_core::time::Duration::days(n),
        "h" => lighttrack_core::time::Duration::hours(n),
        "m" => lighttrack_core::time::Duration::minutes(n),
        _ => {
            return Err(ApiError::bad_request(format!(
                "since '{s}' has an unknown unit '{unit}' (use d, h or m)"
            )))
        }
    };
    Ok(Timestamp::now() - d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(id: &str) -> Alert {
        let mut alert = Alert::new(
            AlertKind::LimitBreach,
            Some("p".into()),
            "k".into(),
            json!({}),
        );
        alert.id = id.into();
        alert
    }

    #[test]
    fn a_short_page_has_no_next_cursor() {
        let rows = vec![row("a"), row("b")];
        assert!(
            next_page_cursor(&rows, 100).is_none(),
            "a short page has no following page; a cursor would fetch an empty one"
        );
        let full = next_page_cursor(&rows, rows.len()).expect("a full page still continues");
        let last = rows.last().expect("row");
        assert_eq!(
            full,
            lighttrack_store::codec::encode_event_cursor(
                &lighttrack_store::codec::fmt_ts(last.fired_at),
                &last.id,
            )
        );
        assert!(next_page_cursor(&[], 100).is_none());
    }
}
