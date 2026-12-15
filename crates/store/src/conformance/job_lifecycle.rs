//! `Surface::JobLeases`, the vocabulary half: a job moves only along legal edges, and progress is a
//! fenced write like every other. The defect these pin was a `cancelling` job finished as `queued`
//! by a worker's retry logic: the operator's cancel undone, the run started again.

use serde_json::{json, Value};

use lighttrack_core::{JobCancel, JobFinish, JobProgress};

use super::jobs::new_job;
use crate::Scope;
use crate::{Result, Store};

fn status(store: &dyn Store, id: &str) -> Result<String> {
    Ok(store
        .get_job(Scope::Operator, id)?
        .expect("job exists")
        .status)
}

/// Settle everything live as cancelled, so the next claim can only be this check's own job. (A bare
/// drain is not enough: with a "now" staleness cutoff it just keeps re-claiming the same running
/// rows, oldest first, and never reaches a newer job.)
fn clear_queue(store: &dyn Store) -> Result<()> {
    for _ in 0..200 {
        let Some(j) = store.claim_job(lighttrack_core::time::Timestamp::now(), &[])? else {
            return Ok(());
        };
        store.finish_job(&j.id, "cancelled", &Value::Null, None, j.claimed_at)?;
    }
    panic!("the job queue would not drain");
}

fn claim_own(store: &dyn Store) -> Result<lighttrack_core::Job> {
    clear_queue(store)?;
    let j = new_job();
    store.create_job(&j)?;
    let claimed = store
        .claim_job(lighttrack_core::time::Timestamp::now(), &[])?
        .expect("claim");
    assert_eq!(claimed.id, j.id, "the drained queue's only job is ours");
    Ok(claimed)
}

pub(super) fn job_lifecycle(store: &dyn Store) -> Result<()> {
    // A status outside the vocabulary is refused outright, not stored.
    let held = claim_own(store)?;
    let fence = held.claimed_at;
    assert!(
        store
            .finish_job(&held.id, "paused", &Value::Null, None, fence)
            .is_err(),
        "an unknown status literal must be an error"
    );
    // Claim/cancel literals are not verdicts a worker may write.
    for to in ["running", "cancelling"] {
        assert!(
            matches!(
                store.finish_job(&held.id, to, &Value::Null, None, fence)?,
                JobFinish::IllegalTransition { .. }
            ),
            "finishing into '{to}' is not a legal move"
        );
    }
    assert_eq!(
        status(store, &held.id)?,
        "running",
        "refusals write nothing"
    );

    // Progress: fenced, and only on a live job.
    let stale_fence = fence.map(|f| f - lighttrack_core::time::Duration::seconds(5));
    assert!(matches!(
        store.update_job_progress(&held.id, "x", stale_fence)?,
        JobProgress::NotHeld { .. }
    ));
    assert_eq!(
        store.update_job_progress(&held.id, "25%", fence)?,
        JobProgress::Recorded
    );
    assert_eq!(
        store
            .get_job(Scope::Operator, &held.id)?
            .expect("get")
            .progress
            .as_deref(),
        Some("25%")
    );
    assert_eq!(
        store.update_job_progress("no-such-job", "x", None)?,
        JobProgress::NoSuchJob
    );

    // The defect: cancel a running job, then the run fails and asks to be re-queued.
    assert_eq!(
        store.cancel_job(Scope::Operator, &held.id)?,
        Some(JobCancel::Cancelling)
    );
    assert_eq!(
        store.update_job_progress(&held.id, "winding down", fence)?,
        JobProgress::Recorded,
        "a cancelling run is still live and may report progress"
    );
    let undo = store.finish_job(
        &held.id,
        "queued",
        &Value::Null,
        Some("benchmark failure: judge failed"),
        fence,
    )?;
    assert!(
        matches!(undo, JobFinish::IllegalTransition { ref from, ref to } if from == "cancelling" && to == "queued"),
        "a cancelling job must not be re-queued: {undo:?}"
    );
    assert_eq!(status(store, &held.id)?, "cancelling", "the cancel stands");
    assert_eq!(
        store.finish_job(
            &held.id,
            "cancelled",
            &json!({ "partial": true }),
            None,
            fence
        )?,
        JobFinish::Finished,
        "…and the job can still end as cancelled"
    );

    // Terminal: no more progress, finality unchanged.
    assert!(matches!(
        store.update_job_progress(&held.id, "late", fence)?,
        JobProgress::NotHeld { .. }
    ));
    assert_eq!(
        store
            .get_job(Scope::Operator, &held.id)?
            .expect("get")
            .progress
            .as_deref(),
        Some("winding down")
    );

    // A queued job is not live (no progress) and cannot be "finished" into queued.
    clear_queue(store)?;
    let queued = new_job();
    store.create_job(&queued)?;
    assert!(matches!(
        store.update_job_progress(&queued.id, "x", None)?,
        JobProgress::NotHeld { .. }
    ));
    assert!(matches!(
        store.finish_job(&queued.id, "queued", &Value::Null, None, None)?,
        JobFinish::IllegalTransition { .. }
    ));
    // A running job's retry is the one legal way back to queued.
    let retry = claim_own(store)?;
    assert_eq!(
        store.finish_job(
            &retry.id,
            "queued",
            &Value::Null,
            Some("e"),
            retry.claimed_at
        )?,
        JobFinish::Finished
    );
    assert_eq!(status(store, &retry.id)?, "queued");
    clear_queue(store)?;
    Ok(())
}
