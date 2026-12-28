//! The outcome ledger's HTTP surface (track residue, M32): `POST /v1/outcomes`, `GET /v1/outcomes`.
//!
//! An outcome is a fact the application reports about an answer it already served — it is posted
//! with the **ingest** key, like the event it is about. That is safe only because the ledger holds
//! no verdict: a manage-scoped policy decides what a signal means, so the key a shipped app carries
//! can say "the user edited the reply" and cannot say "and that was a pass". The row is still
//! flagged `ground_truth`, so an operate key — the one an agent under measurement holds — is refused
//! here by the access layer before this module runs.

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::outcome::SOURCE_SDK;
use lighttrack_core::{new_id, Outcome, OutcomeFilter, OutcomeSubject};
use lighttrack_store::codec::{encode_event_cursor, fmt_ts};
use lighttrack_store::{Store, StoreError};

use crate::error::ApiError;
use crate::events_query::parse_window;
use crate::guards::{authenticate, resolve_ingest_project, resolve_read_project};
use crate::replay::{self, Write};
use crate::state::{spawn_db, AppState};

/// A posted outcome. `subject` arrives as a string so a refused kind is a 400 that names the
/// reservation, rather than whatever a typed extractor makes of a failed deserialize.
#[derive(Deserialize)]
pub(crate) struct CreateOutcomeReq {
    /// The client's own id, so a re-shipped batch replays rather than duplicates (crate::replay).
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    subject: String,
    signal: String,
    #[serde(default)]
    value: Option<Value>,
    #[serde(default)]
    actor: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    observed_at: Option<Timestamp>,
}

pub(crate) async fn create_outcome(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateOutcomeReq>,
) -> Result<Json<Outcome>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_ingest_project(&p, req.project_id.as_deref().unwrap_or(""))?;
    let subject = OutcomeSubject::parse(&req.subject).map_err(ApiError::bad_request)?;
    let id = match req.id {
        Some(id) => replay::client_id(id)?,
        None => new_id(),
    };
    let now = Timestamp::now();
    let client_dated = req.observed_at.is_some();
    let mut o = Outcome {
        id,
        project_id: project,
        subject,
        signal: req.signal.trim().to_string(),
        // An explicit JSON `null` is "no value", the same as leaving the field out.
        value: req.value.filter(|v| !v.is_null()),
        actor: req.actor,
        source: req.source.unwrap_or_else(|| SOURCE_SDK.to_string()),
        observed_at: req.observed_at.unwrap_or(now),
        created_at: now,
    };
    o.validate().map_err(ApiError::bad_request)?;

    let store = st.store.clone();
    let o2 = o.clone();
    let written = spawn_db(move || {
        replay::insert_or_read(|| store.insert_outcome(&o2), || stored(store.as_ref(), &o2))
    })
    .await?;
    // A client that left `observed_at` to the server cannot resend the instant it was given, so on
    // a replay the stored one stands in for it: otherwise every such replay would differ by the
    // clock and answer 409 for a body that is, as far as the client can tell, identical.
    if let (false, Write::Taken(Some(s))) = (client_dated, &written) {
        o.observed_at = s.observed_at;
    }
    let id = o.id.clone();
    Ok(Json(replay::settle("outcome", &id, o, written)?))
}

/// The row already stored under `o.id`, looked up where an identical replay would have put it: the
/// same project, subject and signal. A body that names another of those finds nothing, which
/// `replay::settle` answers 409 — the right answer for a changed body. Paged to the end because one
/// busy subject can hold more rows than a single page.
fn stored(store: &dyn Store, o: &Outcome) -> Result<Option<Outcome>, StoreError> {
    let mut f = OutcomeFilter {
        project: Some(o.project_id.clone()),
        subject: Some(o.subject.clone()),
        signal: Some(o.signal.clone()),
        limit: OutcomeFilter::MAX_LIMIT,
        ..Default::default()
    };
    loop {
        let rows = store.list_outcomes(&f)?;
        let next = rows
            .last()
            .filter(|_| rows.len() >= OutcomeFilter::MAX_LIMIT)
            .map(cursor_after);
        if let Some(hit) = rows.into_iter().find(|x| x.id == o.id) {
            return Ok(Some(hit));
        }
        match next {
            Some(c) => f.cursor = Some(c),
            None => return Ok(None),
        }
    }
}

fn cursor_after(o: &Outcome) -> String {
    encode_event_cursor(&fmt_ts(o.observed_at), &o.id)
}

#[derive(Deserialize)]
pub(crate) struct OutcomesQuery {
    project: Option<String>,
    subject: Option<String>,
    signal: Option<String>,
    since: Option<String>,
    until: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn list_outcomes(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<OutcomesQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?;
    // A malformed subject is a 400, never an unnarrowed page.
    let subject = q
        .subject
        .as_deref()
        .map(OutcomeSubject::parse)
        .transpose()
        .map_err(ApiError::bad_request)?;
    let (since, until) = parse_window(q.since.as_deref(), q.until.as_deref())?;
    let filter = OutcomeFilter {
        project,
        subject,
        signal: q.signal.filter(|s| !s.trim().is_empty()),
        since,
        until,
        limit: q.limit.unwrap_or(0),
        cursor: q.cursor,
    };
    let store = st.store.clone();
    let page = filter.effective_limit();
    let rows = spawn_db(move || store.list_outcomes(&filter)).await?;
    // A cursor only on a full page: a short page is the last one.
    let next = rows.last().filter(|_| rows.len() >= page).map(cursor_after);
    Ok(Json(json!({ "outcomes": rows, "next_cursor": next })))
}
