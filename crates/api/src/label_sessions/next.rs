//! `GET /v1/label-sessions/{id}/next`: the first unanswered item, or why there is none.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use serde_json::{json, Value};

use lighttrack_core::label_session::STOP_FUTILE;
use lighttrack_core::SessionStatus;

use super::{load, ReadQuery};
use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::label_sessions_queue::item;
use crate::label_sessions_result::progress;
use crate::state::{spawn_db, AppState};

/// The next unanswered item, or why there is none.
pub(crate) async fn next_item(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ReadQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let s = load(&st, resolve_read_project(&p, q.project.as_deref())?, &id).await?;
    let prog = progress(&st, &s).await?;
    let mut out = json!({
        "session_id": s.id, "status": s.status, "answered": prog.answered(),
        "remaining": prog.remaining(), "total": s.queue.len(), "item": null,
    });
    if s.status != SessionStatus::Open {
        out["stop"] = json!(s.stop_reason);
        return Ok(Json(out));
    }
    if prog.futile(&s) {
        out["stop"] = json!(STOP_FUTILE);
        out["labels_saved"] = json!(prog.remaining());
        return Ok(Json(out));
    }
    let after = q.after.unwrap_or(0);
    let pick = prog
        .open
        .iter()
        .find(|(i, _)| *i + 1 > after)
        .or_else(|| prog.open.first());
    if let Some((index, _)) = pick {
        let (store, pid, bid, rid) = (
            st.store.clone(),
            s.project_id.clone(),
            s.benchmark_id.clone(),
            s.rubric_id.clone(),
        );
        let (bench, rubric) = spawn_db(move || {
            let scope = || Some(pid.as_str()).into();
            let rubric = match &rid {
                Some(rid) => store.get_rubric(scope(), rid)?,
                None => None,
            };
            Ok((store.get_benchmark(scope(), &bid)?, rubric))
        })
        .await?;
        let bench = bench.ok_or_else(|| ApiError::not_found("the session's benchmark is gone"))?;
        if let Some(score) = prog.scores.get(&s.queue[*index].score_id) {
            out["item"] = item(&s, *index, score, &bench, rubric.as_ref());
        }
    }
    Ok(Json(out))
}
