//! `/v1/label-sessions`: a fixed queue of a comparison's cells, answered by one person.
//!
//! - `POST /v1/label-sessions` samples the queue and pins it.
//! - `GET …/{id}/next` hands out the first unanswered item. Blind: nothing of the judge's.
//! - `POST /v1/labels` with `session_id` records an answer ([`admit`] checks it against the queue).
//! - `POST …/{id}/finish` computes the result. It writes a calibration only when the whole queue
//!   is answered in a blind session, or when the judge can no longer clear the bar (`untrusted`).
//!
//! The server decides which cells are asked and when the evidence is enough, so neither is the
//! labeler's to choose. See `docs/CALIBRATION.md`, "Label sprint".

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::label_queue::{sample, strata_of};
use lighttrack_core::label_session::{
    DEFAULT_SESSION_BUDGET, MAX_SESSION_BUDGET, REASON_NOT_BLIND,
};
use lighttrack_core::{
    canonical_judge_key, new_id, CalibrationRecord, JudgeTrustVerdict, LabelFilter, LabelSession,
    LabelSessionResult, SessionStatus, DEFAULT_RUBRIC_THRESHOLD,
};

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::label_sessions_queue::population;
use crate::label_sessions_result::{outcome, progress, Progress, UNANSWERED, UNMEASURABLE};
use crate::labels::write_project;
use crate::state::{spawn_db, AppState};

mod admit;
mod finish;
mod next;
pub(crate) use admit::admit;
pub(crate) use finish::{finish_session, write_scope};
pub(crate) use next::next_item;

#[derive(Deserialize)]
pub(crate) struct CreateReq {
    #[serde(default)]
    project_id: Option<String>,
    benchmark_id: String,
    /// A matrix id, or omitted / `latest` for the benchmark's newest comparison.
    #[serde(default)]
    matrix: Option<String>,
    labeler: String,
    #[serde(default)]
    budget: Option<u32>,
    /// One rubric dimension. Omitted = the overall verdict, the only one a gate reads.
    #[serde(default)]
    dimension: Option<String>,
    /// The pass line of a dimension session (default 0.7). The overall verdict uses the rubric's.
    #[serde(default)]
    threshold: Option<f64>,
    /// `false` shows the judge's verdict beside each item; such a session never certifies.
    #[serde(default)]
    blind: Option<bool>,
}

pub(crate) async fn create_session(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateReq>,
) -> Result<Json<LabelSession>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = write_project(&p, req.project_id.as_deref())?;
    if req.labeler.trim().is_empty() {
        return Err(ApiError::bad_request(
            "labeler is required: a session with no attribution cannot be audited",
        ));
    }
    let dimension = req.dimension.filter(|d| !d.trim().is_empty());
    let matrix_id = req.matrix.filter(|m| !m.is_empty() && m != "latest");
    let (store, pid, bid) = (st.store.clone(), project.clone(), req.benchmark_id.clone());
    let (bench, matrix, rubric) = spawn_db(move || {
        let scope = || Some(pid.as_str()).into();
        let Some(bench) = store.get_benchmark(scope(), &bid)? else {
            return Ok(None);
        };
        let matrix = store.get_benchmark_matrix(scope(), &bid, matrix_id.as_deref())?;
        let rubric = match &bench.rubric_id {
            Some(rid) => store.get_rubric(scope(), rid)?,
            None => None,
        };
        Ok(Some((bench, matrix, rubric)))
    })
    .await?
    .ok_or_else(|| ApiError::not_found("benchmark not found"))?;
    let matrix = matrix.ok_or_else(|| {
        ApiError::not_found(
            "this benchmark has no stored comparison to label; run `lt-runner bench --spec` first",
        )
    })?;

    let rubric_line = rubric.as_ref().map(|r| r.threshold);
    let threshold = match (&dimension, req.threshold, rubric_line) {
        (None, Some(t), Some(line)) if (t - line).abs() > 1e-9 => {
            return Err(ApiError::bad_request(format!(
                "threshold_not_rubric: the overall verdict is read at the rubric's own line \
                 ({line}); omit `threshold`"
            )))
        }
        (None, _, Some(line)) => line,
        (_, Some(t), _) if t.is_finite() && t > 0.0 && t <= 1.0 => t,
        (_, Some(_), _) => return Err(ApiError::bad_request("threshold must be within (0, 1]")),
        (_, None, _) => DEFAULT_RUBRIC_THRESHOLD,
    };
    let judge = canonical_judge_key(&bench.judge_model);
    let pop = population(
        &st,
        &project,
        &matrix,
        &judge,
        dimension.as_deref(),
        threshold,
    )
    .await?;
    if pop.candidates.is_empty() {
        return Err(ApiError::conflict(format!(
            "nothing to label: no cell of this comparison judged by {judge} still holds its \
             answer and lacks a label (no_candidate: {}, already_labelled: {})",
            pop.excluded.no_candidate, pop.excluded.already_labelled
        )));
    }
    let budget = req
        .budget
        .unwrap_or(DEFAULT_SESSION_BUDGET)
        .clamp(2, MAX_SESSION_BUDGET);
    let id = new_id();
    let session = LabelSession {
        queue: sample(&pop.candidates, budget, &id),
        id,
        project_id: project,
        benchmark_id: bench.id,
        matrix_id: matrix.id,
        rubric_id: rubric.as_ref().map(|r| r.id.clone()),
        rubric_version: rubric.as_ref().map(|r| r.version),
        judge,
        dimension,
        threshold,
        labeler: req.labeler.trim().chars().take(200).collect(),
        blind: req.blind.unwrap_or(true),
        budget,
        strata: strata_of(&pop.candidates),
        excluded: pop.excluded,
        status: SessionStatus::Open,
        stop_reason: None,
        calibration_id: None,
        created_at: Timestamp::now(),
        finished_at: None,
    };
    let (store, s2) = (st.store.clone(), session.clone());
    spawn_db(move || store.insert_label_session(&s2)).await?;
    Ok(Json(session))
}

#[derive(Deserialize)]
pub(crate) struct ListQuery {
    project: Option<String>,
    limit: Option<usize>,
}

pub(crate) async fn list_sessions(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?;
    let (store, limit) = (st.store.clone(), q.limit.unwrap_or(20));
    let rows =
        spawn_db(move || store.list_label_sessions(project.as_deref().into(), limit)).await?;
    Ok(Json(json!({ "sessions": rows })))
}

#[derive(Deserialize)]
pub(crate) struct ReadQuery {
    pub(super) project: Option<String>,
    /// `next` only: skip to the first unanswered item after this position (wraps around).
    pub(super) after: Option<usize>,
}

/// The session `id` as this caller may see it, or 404.
pub(super) async fn load(
    st: &AppState,
    project: Option<String>,
    id: &str,
) -> Result<LabelSession, ApiError> {
    let (store, id) = (st.store.clone(), id.to_string());
    spawn_db(move || store.get_label_session(project.as_deref().into(), &id))
        .await?
        .ok_or_else(|| ApiError::not_found("label session not found"))
}

/// The stored calibration a session wrote. Looked up in the project's recent history: a session's
/// record is among the newest by construction.
async fn stored_calibration(
    st: &AppState,
    s: &LabelSession,
) -> Result<Option<CalibrationRecord>, ApiError> {
    let Some(cid) = s.calibration_id.clone() else {
        return Ok(None);
    };
    let (store, pid) = (st.store.clone(), s.project_id.clone());
    let rows = spawn_db(move || {
        store.list_calibrations(Some(pid.as_str()).into(), LabelFilter::MAX_LIMIT, None)
    })
    .await?;
    Ok(rows.into_iter().find(|c| c.id == cid))
}

pub(super) async fn gate_trust(
    st: &AppState,
    s: &LabelSession,
) -> Result<JudgeTrustVerdict, ApiError> {
    crate::judges::lookup_dimension(
        st,
        &s.project_id,
        s.rubric_id.as_deref(),
        &s.judge,
        s.dimension.as_deref(),
    )
    .await
}

/// The result of a session that is not being ended by this call.
pub(super) async fn standing(
    st: &AppState,
    s: &LabelSession,
    p: &Progress,
) -> Result<LabelSessionResult, ApiError> {
    let calibration = stored_calibration(st, s).await?;
    let open = s.status == SessionStatus::Open;
    let why = match (&calibration, s.blind, open) {
        (Some(_), _, _) => None,
        (None, false, _) => Some(REASON_NOT_BLIND),
        (None, true, true) => Some(UNANSWERED),
        (None, true, false) => Some(UNMEASURABLE),
    };
    let reveal = !open || !s.blind;
    Ok(outcome(
        s,
        p,
        calibration,
        why,
        gate_trust(st, s).await?,
        reveal,
    ))
}

pub(crate) async fn get_session(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ReadQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let s = load(&st, resolve_read_project(&p, q.project.as_deref())?, &id).await?;
    let prog = progress(&st, &s).await?;
    let result = standing(&st, &s, &prog).await?;
    Ok(Json(json!({ "session": s, "result": result })))
}

#[cfg(test)]
#[path = "tests_label_sessions.rs"]
mod tests;
