//! What the runner records about whole traces (M34): `POST/GET /v1/trace-screens` and
//! `POST/GET /v1/trace-annotations`.
//!
//! Both writes take one object or an array and store all of it or none: a partly stored batch
//! would leave the runner unable to say which traces it still owes. Writing the same look again
//! replaces the row, so a resend is safe.

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

use lighttrack_core::failure_modes_check::valid_mode_key;
use lighttrack_core::{
    new_id, normalize_trace_ref, AdmittedBy, FailureTaxonomy, TaxonomyStatus, TraceAnnotation,
    TraceScreen,
};
use lighttrack_store::codec::{encode_event_cursor, fmt_ts};
use lighttrack_store::{Scope, TraceAnnotationFilter, TraceScreenFilter};

use crate::auth::Principal;
use crate::error::ApiError;
use crate::guards::{authenticate, resolve_ingest_project, resolve_read_project};
use crate::state::{spawn_db, AppState};

/// Most rows one write may carry; the event batch door's default.
const MAX_ITEMS: usize = 500;

/// One object or an array, each parsed on its own so a refusal names the item that caused it.
fn items<T: DeserializeOwned>(body: Value) -> Result<Vec<T>, ApiError> {
    let rows = match body {
        Value::Array(rows) => rows,
        one => vec![one],
    };
    if rows.len() > MAX_ITEMS {
        return Err(ApiError::bad_request(format!(
            "{} items exceed the limit of {MAX_ITEMS} per request",
            rows.len()
        )));
    }
    rows.into_iter()
        .enumerate()
        .map(|(i, v)| {
            serde_json::from_value(v).map_err(|e| ApiError::bad_request(format!("item {i}: {e}")))
        })
        .collect()
}

/// The project a row is stored under. A key's own project always wins, and a row that names
/// another one is refused rather than moved.
fn row_project(p: &Principal, i: usize, named: &str) -> Result<String, ApiError> {
    let project = resolve_ingest_project(p, named)?;
    if !named.trim().is_empty() && named != project {
        return Err(ApiError::forbidden(format!(
            "item {i}: key not authorized for that project"
        )));
    }
    Ok(project)
}

fn at(i: usize) -> impl Fn(String) -> ApiError {
    move |e| ApiError::bad_request(format!("item {i}: {e}"))
}

pub(crate) async fn create_screens(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let mut rows: Vec<TraceScreen> = items(body)?;
    let now = Timestamp::now();
    for (i, s) in rows.iter_mut().enumerate() {
        s.project_id = row_project(&p, i, &s.project_id)?;
        s.id = new_id();
        s.created_at = now;
        s.trace_id = normalize_trace_ref(&s.trace_id);
        s.validate().map_err(at(i))?;
    }
    let (store, batch) = (st.store.clone(), rows.clone());
    let ids = spawn_db(move || store.upsert_trace_screens(&batch)).await?;
    for (s, id) in rows.iter_mut().zip(ids) {
        s.id = id;
    }
    Ok(Json(json!({ "screens": rows })))
}

pub(crate) async fn create_annotations(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let mut rows: Vec<TraceAnnotation> = items(body)?;
    let now = Timestamp::now();
    let mut lists: BTreeMap<(String, String), FailureTaxonomy> = BTreeMap::new();
    for (i, a) in rows.iter_mut().enumerate() {
        a.project_id = row_project(&p, i, &a.project_id)?;
        a.id = new_id();
        a.created_at = now;
        a.trace_id = normalize_trace_ref(&a.trace_id);
        let key = (a.project_id.clone(), a.taxonomy_id.clone());
        if !lists.contains_key(&key) {
            let list = frozen_list(&st, i, &key.0, &key.1).await?;
            lists.insert(key.clone(), list);
        }
        a.validate(&lists[&key]).map_err(at(i))?;
    }
    let (store, batch) = (st.store.clone(), rows.clone());
    let ids = spawn_db(move || store.upsert_trace_annotations(&batch)).await?;
    for (a, id) in rows.iter_mut().zip(ids) {
        a.id = id;
    }
    Ok(Json(json!({ "annotations": rows })))
}

/// The taxonomy an annotation names, in the annotation's own project, frozen. Checking before the
/// write cannot race: a frozen list never thaws and is never deleted.
async fn frozen_list(
    st: &AppState,
    i: usize,
    project: &str,
    id: &str,
) -> Result<FailureTaxonomy, ApiError> {
    let (store, pid, tid) = (st.store.clone(), project.to_string(), id.to_string());
    let t = spawn_db(move || store.get_failure_taxonomy(Scope::Project(&pid), &tid))
        .await?
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "item {i}: failure taxonomy '{id}' not found in project '{project}'"
            ))
        })?;
    if t.status != TaxonomyStatus::Frozen {
        return Err(ApiError::conflict(format!(
            "item {i}: failure taxonomy '{}' v{} is a draft, and a draft can still change under \
             the count. Freeze it first: lt failures freeze {id}",
            t.name, t.version
        )));
    }
    Ok(t)
}

/// A listing and, on a full page only, the cursor for the next one: a short page is the last.
fn page<T: Serialize>(
    key: &str,
    rows: &[T],
    full: usize,
    last: impl Fn(&T) -> (Timestamp, &str),
) -> Json<Value> {
    let mut out = json!({ key: rows });
    if let Some(r) = rows.last().filter(|_| rows.len() >= full) {
        let (ts, id) = last(r);
        out["next_cursor"] = json!(encode_event_cursor(&fmt_ts(ts), id));
    }
    Json(out)
}

#[derive(Deserialize)]
pub(crate) struct ScreensQuery {
    project: Option<String>,
    trace_id: Option<String>,
    screener: Option<String>,
    admitted_by: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn list_screens(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ScreensQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let admitted_by = match q.admitted_by.as_deref() {
        None => None,
        Some("suspicion") => Some(AdmittedBy::Suspicion),
        Some("random") => Some(AdmittedBy::Random),
        Some("error") => Some(AdmittedBy::Error),
        Some(_) => {
            return Err(ApiError::bad_request(
                "admitted_by must be 'suspicion', 'random' or 'error'",
            ))
        }
    };
    let f = TraceScreenFilter {
        project: resolve_read_project(&p, q.project.as_deref())?,
        trace_id: q.trace_id.as_deref().map(normalize_trace_ref),
        screener: q.screener,
        admitted_by,
        limit: q.limit.unwrap_or(0),
        cursor: q.cursor,
    };
    let (store, full) = (st.store.clone(), f.effective_limit());
    let rows = spawn_db(move || store.list_trace_screens(&f)).await?;
    Ok(page("screens", &rows, full, |s| (s.created_at, &s.id)))
}

#[derive(Deserialize)]
pub(crate) struct AnnotationsQuery {
    project: Option<String>,
    taxonomy: Option<String>,
    mode: Option<String>,
    trace_id: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn list_annotations(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<AnnotationsQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    // The store matches the key as text, so a key that is not one must stop here: `%` would match
    // every annotation.
    if let Some(m) = q.mode.as_deref().filter(|m| !valid_mode_key(m)) {
        return Err(ApiError::bad_request(format!(
            "mode '{m}' is not a mode key (lowercase kebab-case)"
        )));
    }
    let f = TraceAnnotationFilter {
        project: resolve_read_project(&p, q.project.as_deref())?,
        taxonomy_id: q.taxonomy,
        trace_id: q.trace_id.as_deref().map(normalize_trace_ref),
        mode: q.mode,
        limit: q.limit.unwrap_or(0),
        cursor: q.cursor,
    };
    let (store, full) = (st.store.clone(), f.effective_limit());
    let rows = spawn_db(move || store.list_trace_annotations(&f)).await?;
    Ok(page("annotations", &rows, full, |a| (a.created_at, &a.id)))
}
