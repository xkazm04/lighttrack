//! The labelled pairs a split is made of, and which half each belongs to.
//!
//! A pair is a stored verdict of the judge under the rubric and the human label on that verdict
//! (or on its event), the same pairing `POST /v1/calibrations/compute` makes. Only pairs whose
//! verdict belongs to a benchmark case can be split, because the cut is a rule on the case; the
//! rest are counted, never silently dropped.

use lighttrack_core::time::Timestamp;
use serde::Serialize;

use lighttrack_core::case_key::case_key;
use lighttrack_core::{
    half_of, pair_for_calibration, ForgePair, Label, PairSpec, Rubric, Score, SplitHalf,
};
use lighttrack_store::ScoreFilter;

use crate::error::ApiError;
use crate::state::{spawn_db, AppState};

/// Most verdicts one split reads; the same ceiling as a server-side calibration.
const MAX_VERDICTS: usize = 10_000;

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub(crate) struct Excluded {
    /// Labelled verdicts that belong to no benchmark case (an event, or a run of another rubric).
    pub(crate) no_case: u32,
    /// Labelled cases of another benchmark, when the split names one.
    pub(crate) other_benchmark: u32,
}

/// Where a pair's verdict came from: enough to fetch the answer it judged and the case it was on.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub(crate) score_id: String,
    pub(crate) benchmark_id: String,
    /// 1-based, as a run report numbers its cases.
    pub(crate) case_index: u32,
}

pub(crate) struct Gathered {
    pub(crate) rubric: Rubric,
    pub(crate) pairs: Vec<ForgePair>,
    /// The verdict behind each pair, in `pairs` order.
    pub(crate) sources: Vec<Source>,
    pub(crate) excluded: Excluded,
}

impl Gathered {
    /// The pairs of one half with the verdict behind each.
    pub(crate) fn half_sources(&self, half: SplitHalf) -> Vec<(&ForgePair, &Source)> {
        self.pairs
            .iter()
            .zip(&self.sources)
            .filter(|(p, _)| half_of(&self.rubric.id, &p.case_key) == half)
            .collect()
    }

    /// The pairs of one half.
    pub(crate) fn half(&self, half: SplitHalf) -> Vec<ForgePair> {
        self.pairs
            .iter()
            .filter(|p| half_of(&self.rubric.id, &p.case_key) == half)
            .cloned()
            .collect()
    }
}

/// How many pairs, cases and human classes a half holds.
#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct HalfCounts {
    pub(crate) n: u32,
    pub(crate) cases: u32,
    pub(crate) human_pass: u32,
    pub(crate) human_fail: u32,
}

pub(crate) fn counts(pairs: &[ForgePair], human_line: f64) -> HalfCounts {
    let cases: std::collections::BTreeSet<&str> =
        pairs.iter().map(|p| p.case_key.as_str()).collect();
    let human_pass = pairs.iter().filter(|p| p.human >= human_line).count() as u32;
    HalfCounts {
        n: pairs.len() as u32,
        cases: cases.len() as u32,
        human_pass,
        human_fail: pairs.len() as u32 - human_pass,
    }
}

/// The pairs of `(rubric, judge)` in `project`, optionally only one benchmark's, using only
/// labels written at or before `upto` (a stored split re-reads the labels it was made of).
pub(crate) async fn gather(
    st: &AppState,
    project: &str,
    rubric_id: &str,
    judge: &str,
    benchmark: Option<&str>,
    upto: Option<Timestamp>,
) -> Result<Gathered, ApiError> {
    let (store, pid, rid, jd) = (
        st.store.clone(),
        project.to_string(),
        rubric_id.to_string(),
        judge.to_string(),
    );
    let (rubric, scores): (Option<Rubric>, Vec<Score>) = spawn_db(move || {
        let scope = || Some(pid.as_str()).into();
        let filter = ScoreFilter {
            rubric_id: Some(rid.clone()),
            kind: None,
            scored_by: Some(jd),
            dimension: None,
        };
        Ok((
            store.get_rubric(scope(), &rid)?,
            store.list_scores_filtered(scope(), &filter, MAX_VERDICTS)?,
        ))
    })
    .await?;
    let rubric =
        rubric.ok_or_else(|| ApiError::not_found(format!("rubric '{rubric_id}' not found")))?;

    let (labels, _) = crate::calibrations_compute::human_labels(st, project).await?;
    let labels: Vec<Label> = labels
        .into_iter()
        .filter(|l| upto.is_none_or(|t| l.created_at <= t))
        .collect();
    let spec = PairSpec {
        dimension: None,
        rubric_id: Some(rubric_id.to_string()),
    };
    let paired = pair_for_calibration(&scores, &labels, &spec);
    let owners = crate::calibration_interval::run_owners(st, project, Some(rubric_id)).await?;

    let mut out = Gathered {
        rubric,
        pairs: Vec::new(),
        sources: Vec::new(),
        excluded: Excluded::default(),
    };
    for ((&(human, judge), subject), anchor) in paired
        .pairs
        .iter()
        .zip(&paired.subjects)
        .zip(&paired.anchors)
    {
        let owner = anchor.run_id.as_ref().and_then(|r| owners.get(r));
        match (owner, anchor.case_index) {
            (Some(bench), Some(_)) if benchmark.is_some_and(|b| b != bench) => {
                out.excluded.other_benchmark += 1;
            }
            (Some(bench), Some(case)) => {
                out.pairs.push(ForgePair {
                    subject: subject.clone(),
                    case_key: case_key(bench, case),
                    human,
                    judge,
                });
                out.sources.push(Source {
                    score_id: anchor.score_id.clone(),
                    benchmark_id: bench.clone(),
                    case_index: case,
                });
            }
            _ => out.excluded.no_case += 1,
        }
    }
    Ok(out)
}
