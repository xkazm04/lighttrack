//! `POST /v1/label-sessions/{id}/finish`: end a session if it can be ended, and say what it
//! measured.
//!
//! Three endings write something. The whole queue answered in a blind session writes the
//! session's calibration, trusted or not as the rule reads it. A judge that can no longer clear
//! the bar is stopped and recorded `untrusted`. Anything else writes nothing: an open session
//! stays open, and a session that was never blind ends without a record.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;

use lighttrack_core::label_session::{REASON_NOT_BLIND, STOP_FUTILE};
use lighttrack_core::{
    JudgeTrustVerdict, LabelSession, LabelSessionResult, SessionEnd, SessionStatus,
};

use super::{gate_trust, load, standing};
use crate::auth::Principal;
use crate::error::ApiError;
use crate::guards::authenticate;
use crate::label_sessions_result::{outcome, progress, record, UNMEASURABLE};
use crate::labels::write_project;
use crate::state::{spawn_db, AppState};

#[derive(Deserialize, Default)]
pub(crate) struct FinishReq {
    #[serde(default)]
    project_id: Option<String>,
}

/// The scope a write to an existing session runs in: a project key's own project (it must carry
/// `manage`), or whatever an admin names (nothing = any project).
pub(crate) fn write_scope(
    p: &Principal,
    project: Option<&str>,
) -> Result<Option<String>, ApiError> {
    match p {
        Principal::Project { .. } => write_project(p, project).map(Some),
        _ => Ok(project.map(str::to_string)),
    }
}

/// End a session if it can be ended, and report what it measured.
pub(crate) async fn finish_session(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Option<Json<FinishReq>>,
) -> Result<Json<LabelSessionResult>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let s = load(&st, write_scope(&p, req.project_id.as_deref())?, &id).await?;
    let prog = progress(&st, &s).await?;
    if s.status != SessionStatus::Open {
        return Ok(Json(standing(&st, &s, &prog).await?));
    }
    let done = prog.remaining() == 0;
    let stop = !done && prog.futile(&s);
    // Partial evidence never certifies: nothing ends, nothing is written, and a blind labeler is
    // not shown where κ stands.
    if !done && (!stop || !s.blind) {
        return Ok(Json(standing(&st, &s, &prog).await?));
    }
    let mut rec = if s.blind {
        record(&s, &prog, stop)
    } else {
        None
    };
    if let Some(e) = rec.as_mut().and_then(|r| r.evidence.as_mut()) {
        e.baseline = crate::calibration_baseline::for_session(&st, &s, &prog).await;
    }
    let end = SessionEnd {
        status: if stop {
            SessionStatus::Stopped
        } else {
            SessionStatus::Finished
        },
        stop_reason: stop.then(|| STOP_FUTILE.to_string()),
        calibration_id: rec.as_ref().map(|r| r.id.clone()),
        finished_at: Timestamp::now(),
    };
    // The compare-and-set first: only the call that ends the session writes its calibration.
    let (store, pid, sid, end2) = (
        st.store.clone(),
        s.project_id.clone(),
        s.id.clone(),
        end.clone(),
    );
    let won = spawn_db(move || store.finish_label_session(Some(pid.as_str()).into(), &sid, &end2))
        .await?;
    if !won {
        let s = load(&st, Some(s.project_id.clone()), &id).await?;
        return Ok(Json(standing(&st, &s, &prog).await?));
    }
    if let Some(r) = rec.clone() {
        let store = st.store.clone();
        spawn_db(move || store.insert_calibration(&r)).await?;
    }
    let ended = LabelSession {
        status: end.status,
        stop_reason: end.stop_reason,
        calibration_id: end.calibration_id,
        finished_at: Some(end.finished_at),
        ..s
    };
    let why = match (&rec, ended.blind) {
        (Some(_), _) => None,
        (None, false) => Some(REASON_NOT_BLIND),
        (None, true) => Some(UNMEASURABLE),
    };
    let trust = match &rec {
        Some(r) => JudgeTrustVerdict::from_record(Some(r.clone())),
        None => gate_trust(&st, &ended).await?,
    };
    Ok(Json(outcome(&ended, &prog, rec, why, trust, true)))
}
