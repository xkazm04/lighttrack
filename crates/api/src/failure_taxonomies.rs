//! Failure-mode lists over HTTP (M34): `POST/GET /v1/failure-taxonomies`, `GET/PUT
//! /v1/failure-taxonomies/{id}`, `POST /v1/failure-taxonomies/{id}/freeze`.
//!
//! A list is what every later count is a count *of*, so writing one is a **manage** act and a
//! `ground_truth` row: an operate key, which an agent under measurement holds, cannot name the ways
//! it fails. A draft is edited in place. Once frozen a list never changes, and an edit is a new
//! version under the same name, because annotations are counted under the version they name.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{
    new_id, normalize_trace_ref, FailureMode, FailureTaxonomy, Scope as KeyScope, TaxonomyStatus,
};
use lighttrack_store::{Scope, Store, StoreError};

use crate::auth::Principal;
use crate::auth_scopes::ensure_scope;
use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::labels::write_project;
use crate::state::{spawn_db, AppState};

/// How often a lost race for a version number is retried before it is reported.
const VERSION_RETRIES: usize = 4;

/// The version, status, dates and freezer are the server's, so a body that sends them (a stored
/// list re-posted as a new version) has them ignored rather than believed.
#[derive(Deserialize)]
pub(crate) struct CreateTaxonomyReq {
    #[serde(default)]
    project_id: Option<String>,
    name: String,
    modes: Vec<FailureMode>,
    #[serde(default)]
    traces_read: u32,
    #[serde(default)]
    last_new_mode_at: Option<u32>,
    #[serde(default)]
    proposed_by: Option<String>,
}

pub(crate) async fn create_taxonomy(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateTaxonomyReq>,
) -> Result<Json<FailureTaxonomy>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let named = req.project_id.as_deref().filter(|s| !s.trim().is_empty());
    let draft = FailureTaxonomy {
        id: new_id(),
        project_id: write_project(&p, named)?,
        name: req.name.trim().to_string(),
        version: 1,
        status: TaxonomyStatus::Draft,
        modes: normalized(req.modes),
        traces_read: req.traces_read,
        last_new_mode_at: req.last_new_mode_at,
        proposed_by: req
            .proposed_by
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| actor(&p)),
        created_at: Timestamp::now(),
        frozen_at: None,
        frozen_by: None,
    };
    draft.validate().map_err(ApiError::bad_request)?;
    let store = st.store.clone();
    Ok(Json(
        spawn_db(move || insert_next_version(store.as_ref(), draft)).await?,
    ))
}

/// Store `t` under the next free version of its name. The store's unique key decides a race; the
/// loser reads again and takes the version after.
fn insert_next_version(
    store: &dyn Store,
    mut t: FailureTaxonomy,
) -> Result<FailureTaxonomy, StoreError> {
    let mut last = StoreError::Conflict(format!("failure taxonomy '{}'", t.name));
    for _ in 0..VERSION_RETRIES {
        t.version = store
            .list_failure_taxonomies(Scope::Project(&t.project_id), None)?
            .iter()
            .filter(|x| x.name == t.name)
            .map(|x| x.version)
            .max()
            .map_or(1, |v| v.saturating_add(1));
        match store.insert_failure_taxonomy(&t) {
            Ok(()) => return Ok(t),
            Err(e @ StoreError::Conflict(_)) => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

#[derive(Deserialize)]
pub(crate) struct TaxonomiesQuery {
    project: Option<String>,
    status: Option<String>,
}

pub(crate) async fn list_taxonomies(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TaxonomiesQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?;
    let status = match q.status.as_deref() {
        None => None,
        Some("draft") => Some(TaxonomyStatus::Draft),
        Some("frozen") => Some(TaxonomyStatus::Frozen),
        Some(_) => return Err(ApiError::bad_request("status must be 'draft' or 'frozen'")),
    };
    let store = st.store.clone();
    let rows =
        spawn_db(move || store.list_failure_taxonomies(project.as_deref().into(), status)).await?;
    Ok(Json(json!({ "taxonomies": rows })))
}

pub(crate) async fn get_taxonomy(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<FailureTaxonomy>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let scope = resolve_read_project(&p, None)?;
    Ok(Json(load(&st, scope, &id).await?))
}

/// What a draft edit may change. The name may be repeated and not changed: `(name, version)` is
/// how a person refers to a list.
#[derive(Deserialize)]
pub(crate) struct UpdateTaxonomyReq {
    #[serde(default)]
    name: Option<String>,
    modes: Vec<FailureMode>,
    #[serde(default)]
    traces_read: Option<u32>,
    #[serde(default)]
    last_new_mode_at: Option<u32>,
    #[serde(default)]
    proposed_by: Option<String>,
}

pub(crate) async fn update_taxonomy(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateTaxonomyReq>,
) -> Result<Json<FailureTaxonomy>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let mut t = load(&st, manage_scope(&p)?, &id).await?;
    if t.status == TaxonomyStatus::Frozen {
        return Err(frozen(&t));
    }
    if req.name.as_deref().is_some_and(|n| n.trim() != t.name) {
        return Err(ApiError::bad_request(format!(
            "a draft keeps its name ('{}'): post a new list to use another",
            t.name
        )));
    }
    t.modes = normalized(req.modes);
    t.traces_read = req.traces_read.unwrap_or(t.traces_read);
    t.last_new_mode_at = req.last_new_mode_at.or(t.last_new_mode_at);
    if let Some(by) = req.proposed_by.filter(|s| !s.trim().is_empty()) {
        t.proposed_by = by;
    }
    t.validate().map_err(ApiError::bad_request)?;
    let store = st.store.clone();
    let t2 = t.clone();
    // The read above only words the refusal. The write is conditional on the row still being a
    // draft, so an edit that raced a freeze lands nowhere.
    if !spawn_db(move || store.update_failure_taxonomy(&t2)).await? {
        return Err(frozen(&t));
    }
    Ok(Json(t))
}

/// Freezing takes no body: who and when are the server's to say.
pub(crate) async fn freeze_taxonomy(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<FailureTaxonomy>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let scope = manage_scope(&p)?;
    let t = load(&st, scope.clone(), &id).await?;
    if t.status == TaxonomyStatus::Frozen {
        return Err(frozen(&t));
    }
    let (store, sc, tid, by) = (st.store.clone(), scope.clone(), id.clone(), actor(&p));
    let done = spawn_db(move || {
        store.freeze_failure_taxonomy(sc.as_deref().into(), &tid, Timestamp::now(), &by)
    })
    .await?;
    if !done {
        return Err(frozen(&t));
    }
    Ok(Json(load(&st, scope, &id).await?))
}

/// One list within `scope`. Another project's reads as 404, so an id proves nothing about it.
async fn load(st: &AppState, scope: Option<String>, id: &str) -> Result<FailureTaxonomy, ApiError> {
    let (store, tid) = (st.store.clone(), id.to_string());
    spawn_db(move || store.get_failure_taxonomy(scope.as_deref().into(), &tid))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("failure taxonomy '{id}' not found")))
}

fn frozen(t: &FailureTaxonomy) -> ApiError {
    ApiError::conflict(format!(
        "failure taxonomy '{}' v{} is frozen and cannot change: traces are counted under it. Post \
         a new version under the same name with POST /v1/failure-taxonomies",
        t.name, t.version
    ))
}

/// The tenant a write by id may touch: a project key's own, with `manage`; every one for an admin.
fn manage_scope(p: &Principal) -> Result<Option<String>, ApiError> {
    ensure_scope(p, KeyScope::Manage)?;
    Ok(match p {
        Principal::Project { project_id, .. } => Some(project_id.clone()),
        Principal::Admin | Principal::Dev => None,
    })
}

/// Who is recorded as having written or frozen a list.
fn actor(p: &Principal) -> String {
    match p {
        Principal::Project { key_id, .. } => key_id.clone(),
        Principal::Admin => "admin".to_string(),
        Principal::Dev => "dev".to_string(),
    }
}

/// Example ids in the form the ingest doors store them, so each one opens.
fn normalized(mut modes: Vec<FailureMode>) -> Vec<FailureMode> {
    for m in &mut modes {
        for id in &mut m.example_trace_ids {
            *id = normalize_trace_ref(id);
        }
    }
    modes
}
