//! Admitting one answer into a session: the check `POST /v1/labels` makes when a `session_id`
//! comes with the label.

use lighttrack_core::{Label, LabelFilter, LabelSubject, ScoreDim, SessionStatus};

use crate::error::ApiError;
use crate::state::{spawn_db, AppState};

/// Check `label` against session `session_id` and stamp it.
///
/// The subject must be a cell of the session's queue: a session is a fixed sample, and an answer
/// on any other cell would change what the sample is after the fact. An ended session takes no
/// more answers, and a cell is answered once (re-sending the same client `id` is a replay, which
/// the caller settles).
pub(crate) async fn admit(
    st: &AppState,
    session_id: &str,
    label: &mut Label,
) -> Result<(), ApiError> {
    let (store, pid, sid) = (
        st.store.clone(),
        label.project_id.clone(),
        session_id.to_string(),
    );
    let subject = label.subject.clone();
    let (session, earlier) = spawn_db(move || {
        let Some(s) = store.get_label_session(Some(pid.as_str()).into(), &sid)? else {
            return Ok(None);
        };
        let earlier = store.list_labels(&LabelFilter {
            project: Some(pid.clone()),
            subject: Some(subject),
            session_id: Some(sid),
            limit: LabelFilter::MAX_LIMIT,
            ..Default::default()
        })?;
        Ok(Some((s, earlier)))
    })
    .await?
    .ok_or_else(|| ApiError::not_found("label session not found"))?;
    if session.status != SessionStatus::Open {
        return Err(ApiError::conflict(format!(
            "label session '{}' is {}; it takes no more answers",
            session.id,
            session.status.as_str()
        )));
    }
    let in_queue = matches!(&label.subject, LabelSubject::Score(id)
        if session.queue.iter().any(|q| &q.score_id == id));
    if !in_queue {
        return Err(ApiError::conflict(format!(
            "{} is not in the queue of label session '{}'; a session's sample is fixed when it \
             is created",
            label.subject.to_query(),
            session.id
        )));
    }
    if earlier.iter().any(|l| l.id != label.id) {
        return Err(ApiError::conflict(format!(
            "{} is already answered in label session '{}'",
            label.subject.to_query(),
            session.id
        )));
    }
    label.session_id = Some(session.id);
    if label.rubric_id.is_none() {
        label.rubric_id = session.rubric_id;
    }
    // A dimension session's answer is about that dimension: carry it there too, so the same label
    // pairs in a dimension calibration computed outside the session.
    if let Some(dim) = session.dimension {
        if !label.dimensions.iter().any(|d| d.key == dim) {
            label.dimensions.push(ScoreDim {
                key: dim,
                value: label.value,
                weight: 1.0,
                ..Default::default()
            });
        }
    }
    Ok(())
}
