//! What a label session can ask about, and what one question looks like.
//!
//! A comparison's cells are the verdicts of its runs. A cell is eligible when the session's judge
//! gave it, it still holds the answer it judged (`detail.candidate`), and nobody has labelled it
//! yet. Everything else is counted by reason, never silently dropped.

use std::collections::HashSet;

use serde_json::{json, Value};

use lighttrack_core::case_key::case_key;
use lighttrack_core::label_queue::Candidate;
use lighttrack_core::{
    canonical_judge_key, Benchmark, BenchmarkMatrix, LabelSession, LabelSubject, Rubric, Score,
    SessionExcluded,
};

use crate::error::ApiError;
use crate::state::{spawn_db, AppState};

/// Verdicts read per run of the comparison.
const MAX_RUN_SCORES: usize = 5_000;

/// The judge's own decision on a cell. The overall verdict is the verdict's pass flag, which is
/// what a run's pass rate counts (a dimension floor can fail a case whose score clears the line);
/// a dimension has no flag, so it is read at the session's threshold. `None` when the verdict
/// carries no value for the dimension.
pub(crate) fn judge_pass(s: &Score, dimension: Option<&str>, threshold: f64) -> Option<bool> {
    match dimension {
        None => Some(
            s.pass
                .unwrap_or(s.max > 0.0 && s.value / s.max >= threshold),
        ),
        Some(k) => judge_value(s, Some(k)).map(|v| v >= threshold),
    }
}

/// The judge's value in 0..1 on the overall verdict or one dimension.
pub(crate) fn judge_value(s: &Score, dimension: Option<&str>) -> Option<f64> {
    match dimension {
        None => (s.max > 0.0).then(|| (s.value / s.max).clamp(0.0, 1.0)),
        Some(k) => s
            .detail
            .as_ref()?
            .dimensions
            .iter()
            .find(|d| d.key == k && !d.voided && d.value.is_finite())
            .map(|d| d.value.clamp(0.0, 1.0)),
    }
}

pub(crate) struct Population {
    pub(crate) candidates: Vec<Candidate>,
    pub(crate) excluded: SessionExcluded,
}

/// The eligible cells of `matrix` for `judge`, and the cells that were left out.
pub(crate) async fn population(
    st: &AppState,
    project: &str,
    matrix: &BenchmarkMatrix,
    judge: &str,
    dimension: Option<&str>,
    threshold: f64,
) -> Result<Population, ApiError> {
    let (store, pid, run_ids) = (
        st.store.clone(),
        project.to_string(),
        matrix.run_ids.clone(),
    );
    let scores: Vec<Score> = spawn_db(move || {
        let mut out = Vec::new();
        for run in &run_ids {
            out.extend(store.list_run_scores(run, Some(pid.as_str()).into(), MAX_RUN_SCORES)?);
        }
        Ok(out)
    })
    .await?;
    let (labels, _) = crate::calibrations_compute::human_labels(st, project).await?;
    let labelled: HashSet<&str> = labels
        .iter()
        .filter_map(|l| match &l.subject {
            LabelSubject::Score(id) => Some(id.as_str()),
            _ => None,
        })
        .collect();

    let mut out = Population {
        candidates: Vec::new(),
        excluded: SessionExcluded::default(),
    };
    for s in &scores {
        if canonical_judge_key(&s.scored_by) != judge {
            continue;
        }
        let (Some(case), Some(pass)) = (s.case_index, judge_pass(s, dimension, threshold)) else {
            continue;
        };
        if s.detail
            .as_ref()
            .and_then(|d| d.candidate.as_ref())
            .is_none()
        {
            out.excluded.no_candidate += 1;
        } else if labelled.contains(s.id.as_str()) {
            out.excluded.already_labelled += 1;
        } else {
            out.candidates.push(Candidate {
                score_id: s.id.clone(),
                case_key: case_key(&matrix.benchmark_id, case),
                judge_pass: pass,
            });
        }
    }
    Ok(out)
}

/// What the labeler is asked to judge by: the rubric's criteria, or the benchmark's rubric text
/// when it has no structured rubric.
fn rubric_view(bench: &Benchmark, rubric: Option<&Rubric>, dimension: Option<&str>) -> Value {
    match rubric {
        Some(r) => json!({
            "name": r.name,
            "criteria": r
                .dimensions
                .iter()
                .filter(|d| dimension.is_none_or(|k| d.key == k))
                .map(|d| json!({
                    "key": d.key, "description": d.description, "anchors": d.anchors,
                }))
                .collect::<Vec<_>>(),
        }),
        None => json!({ "name": bench.name, "text": bench.rubric }),
    }
}

/// One question. A blind session's item carries the case, the answer and the rubric and nothing
/// of the judge's: no verdict, no score, no reasoning, no judge name, and no stratum. A non-blind
/// session adds a `judge` block, which is the whole difference between the two.
pub(crate) fn item(
    session: &LabelSession,
    index: usize,
    score: &Score,
    bench: &Benchmark,
    rubric: Option<&Rubric>,
) -> Value {
    let candidate = score.detail.as_ref().and_then(|d| d.candidate.as_ref());
    let input = score
        .case_index
        .and_then(|i| usize::try_from(i.checked_sub(1)?).ok())
        .and_then(|i| bench.dataset.get(i))
        .map(|c| c.input.clone());
    let mut out = json!({
        "position": index + 1,
        "total": session.queue.len(),
        "subject": LabelSubject::Score(score.id.clone()).to_query(),
        "case_index": score.case_index,
        "input": input,
        "candidate": candidate.map(|c| c.text.clone()),
        "candidate_truncated": candidate.is_some_and(|c| c.truncated),
        "rubric": rubric_view(bench, rubric, session.dimension.as_deref()),
        "dimension": session.dimension,
    });
    if !session.blind {
        out["judge"] = json!({
            "value": judge_value(score, session.dimension.as_deref()),
            "pass": judge_pass(score, session.dimension.as_deref(), session.threshold),
            "reasoning": score.reasoning,
            "scored_by": score.scored_by,
        });
    }
    out
}
