//! The closed vocabulary of a job's lifecycle, and the transitions that are legal.
//!
//! `Job::status` stays a `String` on the row (a status written by a newer release must not poison
//! a list read), but every *write* is validated here. Before this the finish door accepted any
//! string, and the one illegal move that mattered happened in production code: a `cancelling` job
//! whose run then failed was finished as `queued` by the worker's retry logic, so the operator's
//! cancel was silently undone and the run — and its spend — started again.
//!
//! Claim and cancel are store-internal transitions (`queued → running`, `queued → cancelled`,
//! `running → cancelling`); [`JobStatus::finishable_from`] describes the one door a *worker* has.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{Job, JobFinish};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Cancelling,
    Cancelled,
    Done,
    Failed,
}

impl JobStatus {
    pub const ALL: [JobStatus; 6] = [
        JobStatus::Queued,
        JobStatus::Running,
        JobStatus::Cancelling,
        JobStatus::Cancelled,
        JobStatus::Done,
        JobStatus::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Cancelling => "cancelling",
            JobStatus::Cancelled => "cancelled",
            JobStatus::Done => "done",
            JobStatus::Failed => "failed",
        }
    }

    pub fn from_wire(s: &str) -> Option<JobStatus> {
        JobStatus::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Every literal, joined — for a 400's "expected" list.
    pub fn vocabulary() -> String {
        JobStatus::ALL.map(|s| s.as_str()).join(" | ")
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            JobStatus::Done | JobStatus::Failed | JobStatus::Cancelled
        )
    }

    /// The statuses a job may be in for a finish to `self` to be legal; empty when `self` is never a
    /// finish target (`running` is a claim, `cancelling` is a cancel).
    ///
    /// `queued` (a retry) is reachable only from `running`: from `cancelling` it would undo the
    /// operator's cancel, and from `queued` it is not a transition at all. A `cancelling` job can
    /// end only as the outcome its run actually had — `cancelled`, `done` or `failed`.
    pub fn finishable_from(self) -> &'static [JobStatus] {
        match self {
            JobStatus::Queued => &[JobStatus::Running],
            JobStatus::Done | JobStatus::Failed | JobStatus::Cancelled => {
                &[JobStatus::Queued, JobStatus::Running, JobStatus::Cancelling]
            }
            JobStatus::Running | JobStatus::Cancelling => &[],
        }
    }

    /// SQL fragment for `status IN (...)` over [`JobStatus::finishable_from`]. The literals are this
    /// enum's own constants, never caller input. `None` when nothing may finish into `self`.
    pub fn finishable_from_sql(self) -> Option<String> {
        let from = self.finishable_from();
        (!from.is_empty()).then(|| {
            let quoted: Vec<String> = from.iter().map(|s| format!("'{}'", s.as_str())).collect();
            quoted.join(",")
        })
    }
}

/// Why a finish to `to` did not land, given the job as it stands now. A terminal job, or one whose
/// lease is not the caller's, is `NotHeld` (someone else owns the outcome); a live job the caller
/// does hold that simply cannot move there is `IllegalTransition` (the caller is wrong).
pub fn finish_refusal(job: &Job, to: JobStatus, fence: Option<DateTime<Utc>>) -> JobFinish {
    let terminal = JobStatus::from_wire(&job.status).is_some_and(JobStatus::is_terminal);
    let fence_mismatch = fence.is_some_and(|f| job.claimed_at != Some(f));
    if terminal || fence_mismatch {
        JobFinish::NotHeld {
            status: job.status.clone(),
            claimed_at: job.claimed_at,
        }
    } else {
        JobFinish::IllegalTransition {
            from: job.status.clone(),
            to: to.as_str().to_string(),
        }
    }
}

/// What a progress write did. Progress is a write about a job the caller believes it holds, so it is
/// fenced and refused exactly like a finish — a zombie worker must not keep painting a job its
/// replacement owns, nor resurrect the progress line of a finished one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum JobProgress {
    Recorded,
    /// The job is not live (queued or terminal) or the caller's lease is not the current one.
    NotHeld {
        status: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        claimed_at: Option<DateTime<Utc>>,
    },
    /// There is no such job (-> 404).
    NoSuchJob,
}

/// Classify a refused progress write from the job as it stands now.
pub fn progress_refusal(job: Option<&Job>) -> JobProgress {
    match job {
        Some(j) => JobProgress::NotHeld {
            status: j.status.clone(),
            claimed_at: j.claimed_at,
        },
        None => JobProgress::NoSuchJob,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adding a `JobStatus` breaks this build until the wildcard-free match and `listed` are
    /// updated, and `assert_exhaustive` then fails until `ALL` agrees.
    #[test]
    fn all_lists_every_job_status() {
        let listed = [
            JobStatus::Queued,
            JobStatus::Running,
            JobStatus::Cancelling,
            JobStatus::Cancelled,
            JobStatus::Done,
            JobStatus::Failed,
        ];
        for s in listed {
            match s {
                JobStatus::Queued
                | JobStatus::Running
                | JobStatus::Cancelling
                | JobStatus::Cancelled
                | JobStatus::Done
                | JobStatus::Failed => {}
            }
        }
        crate::vocab_check::assert_exhaustive(&JobStatus::ALL, &listed);
    }

    #[test]
    fn the_vocabulary_round_trips() {
        for s in JobStatus::ALL {
            assert_eq!(JobStatus::from_wire(s.as_str()), Some(s));
            assert_eq!(
                serde_json::to_value(s).expect("serialize"),
                serde_json::Value::String(s.as_str().into())
            );
        }
        assert_eq!(JobStatus::from_wire("Done"), None);
        assert_eq!(JobStatus::from_wire("paused"), None);
    }

    #[test]
    fn terminal_set_agrees_with_the_string_predicate() {
        for s in JobStatus::ALL {
            assert_eq!(s.is_terminal(), crate::job_is_terminal(s.as_str()), "{s:?}");
        }
    }

    #[test]
    fn a_cancelling_job_can_never_be_requeued() {
        assert!(!JobStatus::Queued
            .finishable_from()
            .contains(&JobStatus::Cancelling));
        for to in [JobStatus::Done, JobStatus::Failed, JobStatus::Cancelled] {
            assert!(to.finishable_from().contains(&JobStatus::Cancelling));
        }
    }

    #[test]
    fn terminal_statuses_are_never_a_source_and_claims_are_never_a_target() {
        for to in JobStatus::ALL {
            assert!(to.finishable_from().iter().all(|f| !f.is_terminal()));
        }
        assert!(JobStatus::Running.finishable_from_sql().is_none());
        assert!(JobStatus::Cancelling.finishable_from_sql().is_none());
        assert_eq!(
            JobStatus::Queued.finishable_from_sql().as_deref(),
            Some("'running'")
        );
    }
}
