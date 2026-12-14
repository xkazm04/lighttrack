//! `POST /v1/label-splits/{id}/accept`: mint the rubric version a `better` threshold earned.
//!
//! The new version starts `unknown`: nothing here writes a calibration, and a version inherits
//! none. It earns trust the way every judge does: a run under the new line, then labels.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{ForgeVerdict, JudgeTrialKind};

use crate::error::ApiError;
use crate::guards::{authenticate, ensure_can_admin};
use crate::judge_forge::load;
use crate::state::{spawn_db, AppState};

#[derive(Deserialize, Default)]
pub(crate) struct AcceptReq {
    #[serde(default)]
    project_id: Option<String>,
}

/// Mint the rubric version a `better` threshold earned. Admin, like every rubric version.
pub(crate) async fn accept_split(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Option<Json<AcceptReq>>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    ensure_can_admin(&p)?;
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let s = load(&st, req.project_id, &id).await?;
    let Some(result) = &s.sealed_result else {
        return Err(ApiError::conflict(
            "not_unsealed: nothing to accept until a candidate has been read on the sealed half",
        ));
    };
    if result.verdict != ForgeVerdict::Better {
        return Err(ApiError::conflict(
            "not_better: the candidate did not beat the stock judge on the sealed half, so there \
             is nothing to accept",
        ));
    }
    if let Some(rid) = &s.accepted_rubric_id {
        return Err(ApiError::conflict(format!(
            "already_accepted: this split already minted rubric '{rid}'"
        )));
    }
    let threshold = match result.kind {
        JudgeTrialKind::Threshold => result.candidate.get("threshold").and_then(Value::as_f64),
        JudgeTrialKind::JudgeModel => None,
    }
    .ok_or_else(|| {
        ApiError::conflict(
            "a judge_model result changes no rubric: set the benchmark's `judge_model` instead",
        )
    })?;

    let (store, pid, rid) = (st.store.clone(), s.project_id.clone(), s.rubric_id.clone());
    let prev = spawn_db(move || store.get_rubric(Some(pid.as_str()).into(), &rid))
        .await?
        .ok_or_else(|| ApiError::not_found("the split's rubric no longer exists"))?;
    let next = prev.next_version(prev.dimensions.clone(), threshold);

    let (store, pid, sid, nid) = (
        st.store.clone(),
        s.project_id.clone(),
        s.id.clone(),
        next.id.clone(),
    );
    if !spawn_db(move || store.accept_label_split(Some(pid.as_str()).into(), &sid, &nid)).await? {
        return Err(ApiError::conflict(
            "already_accepted: another request accepted this split first",
        ));
    }
    let (store, row) = (st.store.clone(), next.clone());
    spawn_db(move || store.create_rubric(&row)).await?;
    Ok(Json(json!({
        "split_id": s.id,
        "rubric": next,
        "supersedes": prev.id,
        "threshold": { "from": prev.threshold, "to": threshold },
        "trust": "unknown",
    })))
}
