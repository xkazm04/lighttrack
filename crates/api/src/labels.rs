//! The human verdict ledger's HTTP surface (M11): `POST /v1/labels`, `GET /v1/labels`,
//! `POST /v1/datasets/:id/items/from-label`, `GET /v1/calibrations`, `POST /v1/calibrations`.
//!
//! A label is ground truth, so it is deliberately not a [`Score`](lighttrack_core::Score): it is
//! never budgeted, never costed, and never alerted on. The one thing it *is* required to carry is
//! `labeler` — a calibration result whose provenance cannot be reconstructed is a number nobody can
//! defend, which is how D15's "n=12 and ours" caveat came about.

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{
    new_id, CalibrationRecord, Label, LabelFilter, LabelSubject, Scope, ScoreDim,
};

use crate::auth::Principal;
use crate::auth_scopes::ensure_scope;
use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::replay;
use crate::state::{spawn_db, AppState};

/// A posted label. `project_id` is derived from a project key and required from an admin one, the
/// same asymmetry every keyed write here has.
#[derive(Deserialize)]
pub(crate) struct CreateLabelReq {
    /// The client's own id for this verdict, so a re-shipped run replays rather than duplicates it
    /// (crate::replay). Omitted = the server mints one, and every post is a new label.
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    /// `"event:<id>"` / `"dataset_item:<id>"` / `"score:<id>"`.
    subject: String,
    #[serde(default)]
    rubric_id: Option<String>,
    value: f64,
    #[serde(default)]
    pass: Option<bool>,
    #[serde(default)]
    dimensions: Vec<ScoreDim>,
    labeler: String,
    #[serde(default)]
    note: Option<String>,
    /// The label session this answers ([`crate::label_sessions`]). The subject must be in that
    /// session's queue.
    #[serde(default)]
    session_id: Option<String>,
}

pub(crate) async fn create_label(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateLabelReq>,
) -> Result<Json<Label>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = write_project(&p, req.project_id.as_deref())?;
    let subject = LabelSubject::parse(&req.subject).ok_or_else(|| {
        ApiError::bad_request(
            "subject must be '<kind>:<id>' with kind one of event, dataset_item, score",
        )
    })?;
    if req.labeler.trim().is_empty() {
        return Err(ApiError::bad_request(
            "labeler is required: a human verdict with no attribution cannot be audited",
        ));
    }
    // `outcome:` is the derive door's signature. A hand-posted label wearing it would be counted
    // as something the world did, in the one partition that is supposed to hold no opinions.
    if lighttrack_core::is_outcome_labeler(&req.labeler) {
        return Err(ApiError::bad_request(
            "labeler may not start with 'outcome:': that prefix is reserved for labels an \
             outcome policy derives (POST /v1/projects/{id}/outcome-policies/{name}/derive)",
        ));
    }
    let id = match req.id {
        Some(id) => replay::client_id(id)?,
        None => new_id(),
    };
    let mut l = Label {
        id,
        project_id: project,
        subject,
        rubric_id: req.rubric_id,
        value: req.value,
        pass: req.pass,
        dimensions: req.dimensions,
        labeler: req.labeler,
        note: req.note,
        session_id: None,
        created_at: Timestamp::now(),
    }
    .capped();
    if let Some(sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        crate::label_sessions::admit(&st, sid.trim(), &mut l).await?;
    }
    let store = st.store.clone();
    let l2 = l.clone();
    // The stored row is looked up by its subject: a replay that is identical names the same one,
    // and a body naming another subject is a conflict whatever the lookup finds.
    let outcome = spawn_db(move || {
        replay::insert_or_read(
            || store.insert_label(&l2),
            || {
                let f = LabelFilter {
                    project: Some(l2.project_id.clone()),
                    subject: Some(l2.subject.clone()),
                    limit: LabelFilter::MAX_LIMIT,
                    ..Default::default()
                };
                Ok(store.list_labels(&f)?.into_iter().find(|x| x.id == l2.id))
            },
        )
    })
    .await?;
    let id = l.id.clone();
    Ok(Json(replay::settle("label", &id, l, outcome)?))
}

/// A project key may write a label when it carries `manage`; an admin key may write any project's.
///
/// `manage` rather than `ingest`: a label is a *configuration* of what "good" means for this
/// project, not traffic. An ingest key that could quietly move ground truth would let the thing
/// being measured edit the measurement.
pub(crate) fn write_project(p: &Principal, body_project: Option<&str>) -> Result<String, ApiError> {
    match p {
        Principal::Project { project_id, .. } => {
            ensure_scope(p, Scope::Manage)?;
            if let Some(b) = body_project {
                if b != project_id {
                    return Err(ApiError::forbidden("key not authorized for that project"));
                }
            }
            Ok(project_id.clone())
        }
        _ => body_project
            .map(str::to_string)
            .ok_or_else(|| ApiError::bad_request("project_id is required with an admin key")),
    }
}

#[derive(Deserialize)]
pub(crate) struct LabelsQuery {
    project: Option<String>,
    subject: Option<String>,
    rubric_id: Option<String>,
    session_id: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn list_labels(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LabelsQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?;
    let subject = match q.subject.as_deref() {
        // A malformed subject is a 400, never an unnarrowed page: answering the whole ledger to a
        // question about one event is worse than saying the question was wrong.
        Some(s) => Some(LabelSubject::parse(s).ok_or_else(|| {
            ApiError::bad_request(format!(
                "unknown subject '{s}'; expected '<kind>:<id>' with kind one of event, \
                 dataset_item, score"
            ))
        })?),
        None => None,
    };
    let filter = LabelFilter {
        project,
        subject,
        rubric_id: q.rubric_id,
        session_id: q.session_id,
        limit: q.limit.unwrap_or(0),
        cursor: q.cursor,
    };
    let store = st.store.clone();
    let page = filter.effective_limit();
    let rows = spawn_db(move || store.list_labels(&filter)).await?;
    // A cursor only on a full page: a short page is the last one, and a cursor there sends a
    // pager on one more round trip to read nothing.
    let next = rows.last().filter(|_| rows.len() >= page).map(|l| {
        lighttrack_store::codec::encode_event_cursor(
            &lighttrack_store::codec::fmt_ts(l.created_at),
            &l.id,
        )
    });
    Ok(Json(json!({ "labels": rows, "next_cursor": next })))
}

#[derive(Deserialize)]
pub(crate) struct CalibrationsQuery {
    project: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub(crate) async fn list_calibrations(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<CalibrationsQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?;
    let store = st.store.clone();
    let (limit, cursor) = (q.limit.unwrap_or(0), q.cursor);
    // Every backend pages the calibration ledger with the label ledger's bounds (0 = 100, max 1000).
    let page = LabelFilter {
        limit,
        ..Default::default()
    }
    .effective_limit();
    let rows = spawn_db(move || {
        store.list_calibrations(project.as_deref().into(), limit, cursor.as_deref())
    })
    .await?;
    // The stored badge as today's evidence rule reads it: a pre-WP7 row that never reported its
    // class balance does not keep a `trusted` it would not earn now.
    let rows: Vec<CalibrationRecord> = rows.into_iter().map(CalibrationRecord::earned).collect();
    let next = rows.last().filter(|_| rows.len() >= page).map(|c| {
        lighttrack_store::codec::encode_event_cursor(
            &lighttrack_store::codec::fmt_ts(c.created_at),
            &c.id,
        )
    });
    Ok(Json(json!({ "calibrations": rows, "next_cursor": next })))
}

/// A posted calibration: the record plus the pass counts it was measured over. The counts are
/// evidence for the server's checks and are not stored on the record.
#[derive(Deserialize)]
pub(crate) struct CalibrationBody {
    #[serde(flatten)]
    record: CalibrationRecord,
    #[serde(default)]
    human_pass: Option<u32>,
    #[serde(default)]
    judge_pass: Option<u32>,
}

/// `POST /v1/calibrations` — the runner records a completed measurement.
///
/// Admin or a `manage` project key, for the same reason a label is: this row is what a gate reads
/// to decide whether a promotion may happen, so a key that can only send traffic must not be able
/// to declare its own judge trustworthy. `trusted` is derived server-side; `n = 0` is a 400.
pub(crate) async fn create_calibration(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(CalibrationBody {
        record: mut rec,
        human_pass,
        judge_pass,
    }): Json<CalibrationBody>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    // The class balance the runner measured κ over. κ is undefined when either side is one class,
    // so a record whose own counts say so cannot carry a κ at all. Counts are optional (older
    // runners do not send them): without them the degenerate case is not detectable here.
    if let (Some(h), Some(j)) = (human_pass, judge_pass) {
        if let Some(why) = lighttrack_core::degenerate_reason(rec.n, h, j) {
            return Err(ApiError::bad_request(format!(
                "kappa is undefined, so this cannot be a calibration result: {why}"
            )));
        }
    }
    let body_project = (!rec.project_id.is_empty()).then(|| rec.project_id.clone());
    rec.project_id = write_project(&p, body_project.as_deref())?;
    if rec.judge.trim().is_empty() {
        return Err(ApiError::bad_request("judge is required"));
    }
    if let Some(why) = rec.refusal() {
        return Err(ApiError::bad_request(why));
    }
    // A posted kappa is a claim: the server never saw the pairs. Whatever provenance or evidence
    // the body carried is replaced — the class counts it sent (if any) become the evidence, marked
    // client-claimed, and without them the record can never be trusted.
    rec.provenance = lighttrack_core::CalibrationProvenance::ClientClaimed;
    let sent = rec.evidence.take();
    rec.evidence = match (human_pass, judge_pass) {
        (Some(h), Some(j)) => Some(lighttrack_core::CalibrationEvidence::from_counts(
            rec.n, h, j,
        )),
        _ => None,
    };
    // `calibrate`'s flip rate and no-model baseline: client-reported like the counts,
    // range-checked, kept as sent.
    rec.evidence = crate::calibrations_repeat::carry(sent, rec.evidence.take(), rec.n)?;
    rec.dimension = rec.dimension.take().filter(|d| !d.trim().is_empty());
    // An interval and a session are things only the server can vouch for: it resampled the pairs,
    // it ran the queue. A posted record keeps neither.
    (rec.kappa_lo, rec.kappa_hi, rec.session_id) = (None, None, None);
    // A posted record is measured against labels the server never saw, so it cannot claim to be
    // outcome-sourced: only `POST /v1/calibrations/compute` pairs a policy's derived labels.
    rec.label_source = None;
    // A client-sent `trusted` is ignored and recomputed under the full rule (bar, n, class
    // balance): a `manage` key can record a measurement, not declare a verdict.
    rec.recompute_trusted();
    if rec.id.is_empty() {
        rec.id = new_id();
    }
    let store = st.store.clone();
    let rec2 = rec.clone();
    spawn_db(move || store.insert_calibration(&rec2)).await?;
    Ok(Json(calibration_response(&rec)?))
}

/// A stored record as the write doors answer it: the record, `low_n`, and `trust_reasons` (the
/// `code: sentence` blockers, empty when trusted).
pub(crate) fn calibration_response(rec: &CalibrationRecord) -> Result<Value, ApiError> {
    let mut out = serde_json::to_value(rec).map_err(|e| ApiError::bad_request(e.to_string()))?;
    out["low_n"] = json!(rec.low_n());
    out["trust_reasons"] = json!(rec.trust_reasons());
    Ok(out)
}

#[cfg(test)]
#[path = "tests_labels.rs"]
mod tests;

#[cfg(test)]
#[path = "tests_calibrations.rs"]
mod tests_calibrations;
