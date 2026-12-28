//! Outcome policies over HTTP (track residue, M32):
//! `PUT /v1/projects/{id}/outcome-policies/{name}`, `GET /v1/projects/{id}/outcome-policies`.
//!
//! A policy is where a signal acquires a meaning, so writing one is a **manage** act and a
//! `ground_truth` row: the ingest key that may report "the reply was edited" cannot also decide
//! that an edit is a fail, and an operate key cannot write one at all.
//!
//! A version is never edited. A `PUT` whose rule equals the newest stored one is a replay and
//! answers that version; any other rule becomes version n+1. Every derived label names the version
//! that produced it, so the old labels keep meaning what they meant.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde_json::{json, Value};

use lighttrack_core::{valid_policy_name, OutcomePolicy, PolicyRule};
use lighttrack_store::{Scope, Store, StoreError};

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::labels::write_project;
use crate::state::{spawn_db, AppState};

/// How often a lost race for a version number is retried before it is reported.
const VERSION_RETRIES: usize = 4;

pub(crate) async fn put_policy(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((pid, name)): Path<(String, String)>,
    Json(rule): Json<PolicyRule>,
) -> Result<Json<OutcomePolicy>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = write_project(&p, Some(&pid))?;
    if !valid_policy_name(&name) {
        return Err(ApiError::bad_request(format!(
            "policy name '{name}' must be 1-{} characters of lowercase letters, digits, '-', \
             '_' or '.': it is embedded in the labeler 'outcome:<name>@v<n>'",
            lighttrack_core::label_source::MAX_POLICY_NAME
        )));
    }
    rule.validate().map_err(ApiError::bad_request)?;
    let store = st.store.clone();
    Ok(Json(
        spawn_db(move || store_version(store.as_ref(), &project, &name, rule)).await?,
    ))
}

/// The newest version when its rule is the one sent, otherwise a new version holding it.
fn store_version(
    store: &dyn Store,
    project: &str,
    name: &str,
    rule: PolicyRule,
) -> Result<OutcomePolicy, StoreError> {
    let mut last = StoreError::Conflict(format!("outcome policy '{name}'"));
    for _ in 0..VERSION_RETRIES {
        let newest = store.get_outcome_policy(project, name, None)?;
        if let Some(n) = newest.as_ref().filter(|n| n.rule == rule) {
            return Ok(n.clone());
        }
        let next = OutcomePolicy {
            project_id: project.to_string(),
            name: name.to_string(),
            version: newest.map(|n| n.version + 1).unwrap_or(1),
            rule: rule.clone(),
            created_at: Timestamp::now(),
        };
        match store.put_outcome_policy(&next) {
            Ok(()) => return Ok(next),
            // Another writer took this version between the read and the write: read again. Its
            // rule may be this one (then that version is the answer) or another (then n+2).
            Err(e @ StoreError::Conflict(_)) => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// Every version of every policy in the project, by name, newest version first.
pub(crate) async fn list_policies(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(pid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    resolve_read_project(&p, Some(&pid))?;
    let store = st.store.clone();
    let policies = spawn_db(move || store.list_outcome_policies(Scope::Project(&pid))).await?;
    Ok(Json(json!({ "policies": policies })))
}

/// The policy version a derive, a coverage read or an unversioned `label_source` names: the given
/// version, or the newest. A missing one is a 404 that says how to create it.
pub(crate) async fn resolve(
    st: &AppState,
    project: &str,
    name: &str,
    version: Option<u32>,
) -> Result<OutcomePolicy, ApiError> {
    let store = st.store.clone();
    let (p, n) = (project.to_string(), name.to_string());
    spawn_db(move || store.get_outcome_policy(&p, &n, version))
        .await?
        .ok_or_else(|| {
            let which = version.map(|v| format!(" v{v}")).unwrap_or_default();
            ApiError::not_found(format!(
                "no outcome policy '{name}'{which} in project '{project}': write one with \
                 PUT /v1/projects/{project}/outcome-policies/{name}"
            ))
        })
}
