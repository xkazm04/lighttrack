//! `POST /v1/projects/{id}/outcome-policies/{name}/derive` (track residue, M32): turn settled
//! outcomes into labels.
//!
//! One label per settled answer, on the **event** (a trace subject is resolved to its successful
//! call first), written by `outcome:<name>@v<n>` under a deterministic id. That id is what makes
//! this door idempotent: deriving twice writes nothing the second time, and two derives racing
//! write each label once.
//!
//! A label is never rewritten. If a later outcome changes what the policy would decide for an
//! answer already labelled under this version, the stored label stands and the answer is counted
//! as `superseded` — the response says the ledger and the outcomes disagree instead of silently
//! moving a label that a calibration may already have counted. A new policy version re-derives
//! everything under a new labeler.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{derived_label, labeler_for, Label, LabelFilter, OutcomePolicy};
use lighttrack_store::{Store, StoreError};

use crate::error::ApiError;
use crate::guards::authenticate;
use crate::labels::write_project;
use crate::outcome_policies;
use crate::outcomes_survey::{survey, Survey};
use crate::state::{spawn_db, AppState};

#[derive(Deserialize, Default)]
pub(crate) struct DeriveReq {
    /// The policy version to derive under. Omitted = the newest.
    #[serde(default)]
    version: Option<u32>,
    /// Count what would be written, and write nothing.
    #[serde(default)]
    dry_run: bool,
}

pub(crate) async fn derive_labels(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((pid, name)): Path<(String, String)>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = write_project(&p, Some(&pid))?;
    // Both fields are optional, so no body at all is a complete request: `curl -X POST` and a
    // client that sets a JSON content type on an empty body both mean "the newest version, for
    // real". Anything that is sent must still parse.
    let req: DeriveReq = if body.iter().all(u8::is_ascii_whitespace) {
        DeriveReq::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| ApiError::bad_request(format!("the derive body is not valid: {e}")))?
    };
    let policy = outcome_policies::resolve(&st, &project, &name, req.version).await?;
    let store = st.store.clone();
    let dry_run = req.dry_run;
    let now = Timestamp::now();
    let (s, w, policy) = spawn_db(move || {
        let s = survey(store.as_ref(), &policy.project_id, &policy.rule, now)?;
        let w = write(store.as_ref(), &policy, &s, now, dry_run)?;
        Ok((s, w, policy))
    })
    .await?;
    Ok(Json(json!({
        "project_id": policy.project_id,
        "policy": policy.name,
        "version": policy.version,
        "labeler": labeler_for(&policy.name, policy.version),
        "dry_run": dry_run,
        "outcomes": s.outcomes,
        "answers_with_outcomes": s.answers_with_outcomes,
        "settled": s.settled(),
        "pass": s.passes(),
        "fail": s.settled() - s.passes(),
        "written": w.written,
        "unchanged": w.unchanged,
        "superseded": w.superseded,
        "pending": s.pending,
        "no_signal": s.no_signal,
        "unusable": s.unusable,
        "unusable_reasons": s.unusable_reasons,
        "unresolved": s.unresolved,
        "ambiguous": s.ambiguous,
        "truncated": s.truncated,
    })))
}

#[derive(Default)]
struct Written {
    written: u64,
    unchanged: u64,
    superseded: u64,
}

fn write(
    store: &dyn Store,
    policy: &OutcomePolicy,
    s: &Survey,
    now: Timestamp,
    dry_run: bool,
) -> Result<Written, StoreError> {
    let mut w = Written::default();
    for (event_id, decided) in &s.decided {
        let label = derived_label(policy, event_id, decided, now).capped();
        let stored = if dry_run {
            existing(store, &label)?
        } else {
            match store.insert_label(&label) {
                Ok(()) => None,
                Err(StoreError::Conflict(_)) => match existing(store, &label)? {
                    Some(l) => Some(l),
                    // The id is taken where this project cannot see it. It is a hash of this
                    // project's own id, so that is a collision nobody arranged by accident.
                    None => {
                        return Err(StoreError::Conflict(format!(
                            "derived label id '{}' is held outside project '{}'",
                            label.id, label.project_id
                        )))
                    }
                },
                Err(e) => return Err(e),
            }
        };
        match stored {
            None => w.written += 1,
            Some(l) if l.pass == label.pass => w.unchanged += 1,
            Some(_) => w.superseded += 1,
        }
    }
    Ok(w)
}

/// The label already stored under this derived id, looked up by its subject.
fn existing(store: &dyn Store, label: &Label) -> Result<Option<Label>, StoreError> {
    let f = LabelFilter {
        project: Some(label.project_id.clone()),
        subject: Some(label.subject.clone()),
        limit: LabelFilter::MAX_LIMIT,
        ..Default::default()
    };
    Ok(store
        .list_labels(&f)?
        .into_iter()
        .find(|l| l.id == label.id))
}
