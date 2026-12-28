//! `Surface::LabelSessions`: a session round-trips whole and ends exactly once.

use lighttrack_core::time::Timestamp;

use lighttrack_core::{
    new_id, LabelFilter, LabelSession, LabelSubject, QueueItem, SessionEnd, SessionExcluded,
    SessionStatus, Strata,
};

use super::labels::sample_label;
use crate::{Result, Scope, Store, StoreError};

pub(super) fn sample_session(project: &str) -> LabelSession {
    LabelSession {
        id: new_id(),
        project_id: project.to_string(),
        benchmark_id: new_id(),
        matrix_id: new_id(),
        rubric_id: Some(new_id()),
        rubric_version: Some(2),
        judge: "anthropic/claude-conformance".to_string(),
        dimension: None,
        threshold: 0.8,
        labeler: "conformance".to_string(),
        blind: true,
        budget: 40,
        strata: Strata {
            judge_fail: 26,
            judge_pass: 118,
        },
        excluded: SessionExcluded {
            no_candidate: 3,
            already_labelled: 1,
        },
        queue: vec![
            QueueItem {
                score_id: new_id(),
                case_key: "b:1".to_string(),
            },
            QueueItem {
                score_id: new_id(),
                case_key: "b:2".to_string(),
            },
        ],
        status: SessionStatus::Open,
        stop_reason: None,
        calibration_id: None,
        created_at: Timestamp::now(),
        finished_at: None,
    }
}

pub(super) fn label_sessions(store: &dyn Store, pid: &str) -> Result<()> {
    let s = sample_session(pid);
    store.insert_label_session(&s)?;
    let scope = Scope::Project(pid);

    let got = store.get_label_session(scope, &s.id)?.expect("the session");
    assert_eq!(got.queue, s.queue, "the queue keeps its order");
    assert_eq!(got.strata, s.strata, "the population round-trips");
    assert_eq!(got.excluded, s.excluded);
    assert_eq!(got.rubric_version, Some(2));
    assert!(got.blind, "blind round-trips");
    assert!((got.threshold - 0.8).abs() < 1e-9);
    assert_eq!(got.status, SessionStatus::Open);
    assert!(got.finished_at.is_none() && got.calibration_id.is_none());

    assert!(
        matches!(store.insert_label_session(&s), Err(StoreError::Conflict(_))),
        "a duplicate session id is a conflict, never an overwrite of a pinned queue"
    );

    // Newest first, and never another project's.
    let mut newer = sample_session(pid);
    newer.created_at = s.created_at + lighttrack_core::time::Duration::seconds(5);
    newer.blind = false;
    store.insert_label_session(&newer)?;
    let listed = store.list_label_sessions(scope, 10)?;
    let ids: Vec<&str> = listed.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(&ids[..2], [newer.id.as_str(), s.id.as_str()]);
    assert!(!listed[0].blind);
    assert_eq!(store.list_label_sessions(scope, 1)?.len(), 1, "limit");
    let other = new_id();
    assert!(store
        .get_label_session(Scope::Project(&other), &s.id)?
        .is_none());
    assert!(store
        .list_label_sessions(Scope::Project(&other), 10)?
        .is_empty());

    // Ending is one compare-and-set: the first call wins, the second changes nothing.
    let end = SessionEnd {
        status: SessionStatus::Finished,
        stop_reason: None,
        calibration_id: Some(new_id()),
        finished_at: Timestamp::now(),
    };
    assert!(
        !store.finish_label_session(Scope::Project(&other), &s.id, &end)?,
        "another project cannot end this session"
    );
    assert!(store.finish_label_session(scope, &s.id, &end)?);
    let again = SessionEnd {
        status: SessionStatus::Stopped,
        stop_reason: Some("futile".to_string()),
        calibration_id: Some(new_id()),
        finished_at: Timestamp::now(),
    };
    assert!(
        !store.finish_label_session(scope, &s.id, &again)?,
        "an ended session cannot be ended again"
    );
    let ended = store.get_label_session(scope, &s.id)?.expect("the session");
    assert_eq!(ended.status, SessionStatus::Finished);
    assert_eq!(ended.calibration_id, end.calibration_id);
    assert!(ended.stop_reason.is_none() && ended.finished_at.is_some());

    assert!(store.finish_label_session(scope, &newer.id, &again)?);
    let stopped = store
        .get_label_session(scope, &newer.id)?
        .expect("the session");
    assert_eq!(stopped.status, SessionStatus::Stopped);
    assert_eq!(stopped.stop_reason.as_deref(), Some("futile"));

    session_labels(store, pid, &s.id)
}

/// A label's `session_id` round-trips and narrows the ledger: a session's answers are exactly the
/// labels stamped with it. Held on every backend that stores labels, including one with no session
/// table, because the column is the ledger's.
pub(super) fn session_labels(store: &dyn Store, pid: &str, session_id: &str) -> Result<()> {
    let mut mine = sample_label(pid, LabelSubject::Score(new_id()), 1.0);
    mine.session_id = Some(session_id.to_string());
    let outside = sample_label(pid, LabelSubject::Score(new_id()), 0.0);
    store.insert_label(&mine)?;
    store.insert_label(&outside)?;
    let page = store.list_labels(&LabelFilter {
        project: Some(pid.to_string()),
        session_id: Some(session_id.to_string()),
        ..Default::default()
    })?;
    assert_eq!(page.len(), 1, "only the session's own answers");
    assert_eq!(page[0].id, mine.id);
    assert_eq!(page[0].session_id.as_deref(), Some(session_id));
    let other = store.list_labels(&LabelFilter {
        project: Some(pid.to_string()),
        subject: Some(outside.subject.clone()),
        ..Default::default()
    })?;
    assert!(
        other.iter().all(|l| l.session_id.is_none()),
        "a label written outside a session carries none"
    );
    Ok(())
}
