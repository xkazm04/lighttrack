//! `GET /v1/benchmarks/{id}/case-stats` — which cases still tell the targets apart (M32).
//!
//! A run answers "what was the mean"; the regression diff answers "which cases moved between two
//! runs". Neither answers the question a suite's owner has once a quarter: which of these cases
//! does every target pass every time, which does none pass, and on which is the judge itself in
//! doubt. Every input is already stored — the runs, their per-case scores, the labels — so this is
//! a pure fold ([`lighttrack_core::case_stats::fold`]) and adds **no `Store` method**.
//!
//! What it reuses rather than restates: the comparability rule is
//! [`crate::benchmarks::instrument_moved`] (the gate's), and "a label contradicts the judge" is
//! [`crate::scores_review::contradicts`] (the review queue's).

use std::collections::{BTreeMap, HashMap};

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;
use serde_json::Value;

use lighttrack_core::case_stats::fold;
use lighttrack_core::{
    Benchmark, BenchmarkCaseStats, BenchmarkRun, CaseObservation, CaseStatsRun, Label, LabelSource,
    Score, ScoreKind, DEFAULT_RUBRIC_THRESHOLD,
};

use crate::benchmarks::{instrument_moved, load_benchmark_authorized};
use crate::error::ApiError;
use crate::guards::authenticate;
use crate::scores_review::contradicts;
use crate::state::{spawn_db, AppState};

/// Same page the run-scoped score listing allows: a run's cases are one dataset pass.
const CASE_LIMIT: usize = 10_000;
const DEFAULT_RUNS: u32 = 5;
const MAX_RUNS: u32 = 50;
/// The target name of a single-target (`simple`) run, whose report names none.
const SINGLE_TARGET: &str = "(benchmark)";
/// `label_source` when the caller named none: a hand label and a derived one both raise the flag,
/// and each flagged case says which did.
const ANY_SOURCE: &str = "any";

#[derive(Debug, Deserialize)]
pub(crate) struct CaseStatsParams {
    /// The newest N comparable runs **per target**.
    #[serde(default)]
    runs: Option<u32>,
    /// Which labels may raise `judge_check`: `human`, `outcome:<policy>[@v<n>]`; omitted = any.
    #[serde(default)]
    label_source: Option<String>,
    /// Pass bar for a label that carries no explicit pass/fail.
    #[serde(default)]
    threshold: Option<f64>,
}

fn target_of(run: &BenchmarkRun) -> String {
    run.report
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or(SINGLE_TARGET)
        .to_string()
}

fn pinned_u64(run: &BenchmarkRun, key: &str) -> Option<u64> {
    run.report.get(key).and_then(Value::as_u64)
}

/// The newest `n` comparable runs of each target, and a count of what was left out by reason.
///
/// Comparable means: finished; scored by the instrument the benchmark uses now; and measured on
/// the case list the newest such run was measured on — the same `dataset_version` and the same
/// number of planned cases, wherever both runs recorded one. Case identity is the case *index*
/// until cases carry ids, so a run over a different list would fold different cases under one
/// number. (An edit that keeps the count is invisible to this check; it is to the gate too.)
pub(crate) fn select_runs<'a>(
    runs: &'a [BenchmarkRun],
    bench: &Benchmark,
    n: usize,
) -> (Vec<&'a BenchmarkRun>, BTreeMap<String, u32>) {
    let mut excluded: BTreeMap<String, u32> = BTreeMap::new();
    let mut skip = |why: &str| *excluded.entry(why.to_string()).or_insert(0) += 1;
    let mut usable: Vec<&BenchmarkRun> = Vec::new();
    for r in runs {
        if r.finished_at.is_none() {
            skip("unfinished");
        } else if r.report.get("mode").and_then(Value::as_str) == Some("pairwise") {
            // A pairwise game has a winner, not a per-target pass on a case.
            skip("pairwise");
        } else if instrument_moved(r, bench).is_some() {
            skip("instrument_moved");
        } else {
            usable.push(r);
        }
    }
    // Newest first by finish time, whatever order the store returned.
    usable.sort_by_key(|r| std::cmp::Reverse(r.finished_at));
    let reference = usable.first().copied();
    let same = |r: &BenchmarkRun, key: &str| match (
        reference.and_then(|x| pinned_u64(x, key)),
        pinned_u64(r, key),
    ) {
        // Absence is not disagreement: a legacy run that pinned nothing stays usable.
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    let mut per_target: HashMap<String, usize> = HashMap::new();
    let mut picked = Vec::new();
    for r in usable {
        if !same(r, "dataset_version") {
            skip("dataset_version");
        } else if !same(r, "cases_planned") {
            skip("case_count");
        } else {
            let seen = per_target.entry(target_of(r)).or_insert(0);
            if *seen < n {
                *seen += 1;
                picked.push(r);
            }
        }
    }
    (picked, excluded)
}

/// The newest label per (subject id, source), admitted by `source` when one was named.
fn index_labels<'a>(
    labels: &'a [Label],
    source: Option<&LabelSource>,
) -> HashMap<&'a str, Vec<(String, &'a Label)>> {
    let mut by_subject: HashMap<&str, Vec<(String, &Label)>> = HashMap::new();
    // Newest first from the store, so the first label seen per source is the current one.
    for l in labels {
        if source.is_some_and(|s| !s.admits(&l.labeler)) {
            continue;
        }
        let wire = LabelSource::of_labeler(&l.labeler).to_wire();
        let slot = by_subject.entry(l.subject.id()).or_default();
        if !slot.iter().any(|(w, _)| *w == wire) {
            slot.push((wire, l));
        }
    }
    by_subject
}

/// One run's scores as observed cells. A label on the verdict itself or on the event it judged is
/// "the same subject" — a grade on either contradicts the verdict (the review queue's join).
pub(crate) fn observe(
    target: &str,
    scores: &[Score],
    labels: &HashMap<&str, Vec<(String, &Label)>>,
    threshold: f64,
) -> Vec<CaseObservation> {
    let mut out = Vec::new();
    for s in scores {
        let (Some(case), Some(pass)) = (s.case_index, s.pass) else {
            continue;
        };
        if !matches!(s.kind, ScoreKind::BenchCase | ScoreKind::CompareCell) {
            continue;
        }
        let on = |id: &str| labels.get(id).into_iter().flatten();
        let judge_check = on(&s.id)
            .chain(s.event_id.as_deref().into_iter().flat_map(on))
            .find(|(_, l)| contradicts(s, threshold, l))
            .map(|(wire, _)| wire.clone());
        out.push(CaseObservation {
            case,
            case_id: None,
            target: target.to_string(),
            pass,
            judge_check,
        });
    }
    out
}

/// Give each cell its case's `id`, where the benchmark's own case list names one. Only the
/// inline list can: a case that came from a referenced dataset has a position and nothing else.
pub(crate) fn name_cases(observations: &mut [CaseObservation], bench: &Benchmark) {
    for o in observations {
        o.case_id = (o.case as usize)
            .checked_sub(1)
            .and_then(|i| bench.dataset.get(i))
            .and_then(|c| c.id.clone());
    }
}

pub(crate) async fn benchmark_case_stats(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<CaseStatsParams>,
) -> Result<Json<BenchmarkCaseStats>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let bench = load_benchmark_authorized(&st, &p, &id).await?;
    let runs_requested = q.runs.unwrap_or(DEFAULT_RUNS);
    if runs_requested == 0 || runs_requested > MAX_RUNS {
        return Err(ApiError::bad_request(format!(
            "runs must be between 1 and {MAX_RUNS}"
        )));
    }
    let source = match q.label_source.as_deref().map(str::trim) {
        None | Some("") | Some(ANY_SOURCE) => None,
        Some(s) => Some(LabelSource::parse(s).map_err(ApiError::bad_request)?),
    };
    let threshold = q.threshold.unwrap_or(DEFAULT_RUBRIC_THRESHOLD);

    let store = st.store.clone();
    let sc = p.scope_owned();
    let bid = id.clone();
    let all = spawn_db(move || store.list_benchmark_runs(sc.as_deref().into(), &bid)).await?;
    let (picked, excluded) = select_runs(&all, &bench, runs_requested as usize);

    // A store that cannot serve labels errors (501) rather than answering with `judge_check`
    // quietly false everywhere: "nobody contradicted the judge" and "nobody could be asked" are
    // opposite findings.
    let (labels, labels_truncated) =
        crate::calibrations_compute::all_labels(&st, &bench.project_id).await?;
    let by_subject = index_labels(&labels, source.as_ref());

    let mut observations = Vec::new();
    for r in &picked {
        let (store, sc, rid) = (st.store.clone(), p.scope_owned(), r.id.clone());
        let scores =
            spawn_db(move || store.list_run_scores(&rid, sc.as_deref().into(), CASE_LIMIT)).await?;
        observations.extend(observe(&target_of(r), &scores, &by_subject, threshold));
    }
    name_cases(&mut observations, &bench);

    Ok(Json(BenchmarkCaseStats {
        benchmark_id: bench.id,
        runs_requested,
        runs: picked
            .iter()
            .map(|r| CaseStatsRun {
                id: r.id.clone(),
                target: target_of(r),
                status: r.status.clone(),
            })
            .collect(),
        excluded,
        label_source: source.map_or_else(|| ANY_SOURCE.to_string(), |s| s.to_wire()),
        labels_truncated,
        stats: fold(&observations),
    }))
}

#[cfg(test)]
mod tests;
