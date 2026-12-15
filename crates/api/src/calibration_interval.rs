//! The pairs of a server-side calibration, grouped by case, for the κ interval.
//!
//! The interval resamples whole cases, because the verdicts of several targets on one case rise
//! and fall together. A verdict knows its run and its case index; which benchmark that run belongs
//! to is a lookup, done here once per computation.

use std::collections::HashMap;

use lighttrack_core::case_key::case_key;
use lighttrack_core::{IntervalPair, Paired};

use crate::error::ApiError;
use crate::state::{spawn_db, AppState};

/// Benchmarks whose runs are read to resolve a verdict's case. A project with more than this under
/// one rubric keeps the coarser grouping for the rest (see [`cluster_of`]).
const MAX_BENCHMARKS: usize = 64;

/// `run_id -> benchmark_id` for the project's benchmarks under `rubric_id` (all of them when the
/// calibration is freeform).
pub(crate) async fn run_owners(
    st: &AppState,
    project: &str,
    rubric_id: Option<&str>,
) -> Result<HashMap<String, String>, ApiError> {
    let (store, pid, rid) = (
        st.store.clone(),
        project.to_string(),
        rubric_id.map(str::to_string),
    );
    spawn_db(move || {
        let mut owners = HashMap::new();
        let benchmarks = store.list_benchmarks(&pid)?;
        for b in benchmarks
            .iter()
            .filter(|b| rid.is_none() || b.rubric_id == rid)
            .take(MAX_BENCHMARKS)
        {
            for run in store.list_benchmark_runs(Some(pid.as_str()).into(), &b.id)? {
                owners.insert(run.id, b.id.clone());
            }
        }
        Ok(owners)
    })
    .await
}

/// What a pair is resampled with. A benchmark cell is its case; a cell whose run could not be
/// resolved, or a verdict that names its case but no run (a judge that scored a run's stored answers
/// afterwards), is grouped with every other such pair of the same case index, which can only merge
/// clusters and so can only widen the interval; anything else (an event) stands alone.
fn cluster_of(
    subject: &str,
    run_id: Option<&str>,
    case_index: Option<u32>,
    owners: &HashMap<String, String>,
) -> String {
    match (run_id, case_index) {
        (Some(run), Some(case)) => match owners.get(run) {
            Some(bench) => case_key(bench, case),
            None => case_key("?", case),
        },
        (None, Some(case)) => case_key("?", case),
        _ => subject.to_string(),
    }
}

/// [`run_owners`] for a set of pairs, read only when one of them belongs to a run.
pub(crate) async fn owners_of(
    st: &AppState,
    project: &str,
    rubric_id: Option<&str>,
    paired: &Paired,
) -> Result<HashMap<String, String>, ApiError> {
    if paired.anchors.iter().any(|a| a.run_id.is_some()) {
        run_owners(st, project, rubric_id).await
    } else {
        Ok(HashMap::new())
    }
}

/// The paired values binarized at `threshold` (the same `>=` rule `agreement` applies), each with
/// the case it is resampled with.
pub(crate) fn interval_pairs(
    paired: &Paired,
    owners: &HashMap<String, String>,
    threshold: f64,
) -> Vec<IntervalPair> {
    paired
        .pairs
        .iter()
        .zip(&paired.subjects)
        .zip(&paired.anchors)
        .map(|((&(human, judge), subject), anchor)| IntervalPair {
            subject: subject.clone(),
            cluster: cluster_of(subject, anchor.run_id.as_deref(), anchor.case_index, owners),
            human_pass: human >= threshold,
            judge_pass: judge >= threshold,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_grouped_by_its_case_and_an_event_stands_alone() {
        let owners: HashMap<String, String> = [("run-a", "b1"), ("run-b", "b1"), ("run-z", "b2")]
            .into_iter()
            .map(|(r, b)| (r.to_string(), b.to_string()))
            .collect();
        // Two targets' runs of one benchmark, same case: one cluster.
        assert_eq!(
            cluster_of("score:1", Some("run-a"), Some(3), &owners),
            "b1:3"
        );
        assert_eq!(
            cluster_of("score:2", Some("run-b"), Some(3), &owners),
            "b1:3"
        );
        // Another benchmark's case 3 is another case.
        assert_eq!(
            cluster_of("score:3", Some("run-z"), Some(3), &owners),
            "b2:3"
        );
        assert_eq!(cluster_of("score:4", Some("gone"), Some(3), &owners), "?:3");
        assert_eq!(cluster_of("ev-1", None, None, &owners), "ev-1");
        // Judged after the run: the case is known, the run is not. Four targets' answers to one case
        // are one cluster, not four independent events.
        assert_eq!(
            cluster_of("ev-2", None, Some(3), &owners),
            cluster_of("ev-3", None, Some(3), &owners)
        );
    }
}
