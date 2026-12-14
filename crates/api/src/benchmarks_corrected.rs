//! `GET /v1/benchmarks/{id}/corrected`: each target's pass rate as a person would have scored it.
//!
//! A comparison's pass rates are the judge's. Once some of its cells carry a human label (a label
//! session, or labels posted one by one), the judge's error on those cells is measured and taken
//! out of every target's rate, with an interval that says how far to believe the result. The
//! estimator is [`lighttrack_core::stats::corrected`]; this module only gathers its input.
//!
//! Computed on read. Runs are insert-only and labels arrive after them, so nothing is written
//! back, and the same request answers differently after the next label. Reads used:
//! `get_benchmark`, `get_benchmark_matrix`, `list_benchmark_runs`, `list_run_scores`,
//! `list_labels`, so every backend that stores labels answers it.
//!
//! It changes no verdict. The gate, the run status and the exit code read the judged numbers.

use std::collections::{BTreeMap, HashMap};

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use serde::{Deserialize, Serialize};

use lighttrack_core::stats::corrected::{corrected_rate, Cell, CorrectedEstimate};
use lighttrack_core::stats::{paired_z, CORRECTED_MIN_LABELS};
use lighttrack_core::{BenchmarkRun, Label, LabelSubject, Score, DEFAULT_RUBRIC_THRESHOLD};

use crate::benchmarks::load_benchmark_authorized;
use crate::error::ApiError;
use crate::guards::authenticate;
use crate::label_sessions_queue::judge_pass;
use crate::state::{spawn_db, AppState};

/// Verdicts read per run of the comparison.
const MAX_RUN_SCORES: usize = 10_000;

#[derive(Debug, Deserialize)]
pub(crate) struct CorrectedQuery {
    /// A matrix id; omitted or `latest` is the benchmark's newest comparison.
    #[serde(default)]
    matrix: Option<String>,
    /// A target of the comparison to test the others against, on the labels.
    #[serde(default)]
    baseline: Option<String>,
}

/// One target against the baseline, on the cases a person labelled for both.
#[derive(Debug, Serialize)]
pub(crate) struct PairedOnLabels {
    target: String,
    /// Always `label`: the differences are between human classes, not judge scores.
    source: &'static str,
    /// Cases labelled for this target and for the baseline.
    n: u32,
    /// `ok`, or `insufficient_pairs` under [`CORRECTED_MIN_LABELS`] such cases: no test is run,
    /// because three cases that all moved would otherwise print p = 0.
    status: &'static str,
    /// The judge's pass-rate difference over all cells, for the same two targets.
    judged_delta: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    mean_delta: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    z: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    p: Option<f64>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Baseline {
    target: String,
    paired: Vec<PairedOnLabels>,
}

#[derive(Debug, Serialize)]
pub(crate) struct CorrectedReport {
    pub(crate) benchmark_id: String,
    pub(crate) matrix_id: String,
    /// The pass line a label with no pass flag is read at: the rubric's.
    threshold: f64,
    min_labels: usize,
    confidence: f64,
    pub(crate) targets: Vec<CorrectedEstimate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<Baseline>,
    /// The label read hit its page cap; rows may use fewer labels than the project holds.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    labels_truncated: bool,
}

/// One target's cells, keyed by case.
struct TargetCells {
    target: String,
    run_id: String,
    by_case: BTreeMap<u32, Cell>,
}

/// The newest label on each verdict, as a human pass or fail at `threshold`.
fn human_calls(labels: &[Label], threshold: f64) -> HashMap<&str, bool> {
    let mut out = HashMap::new();
    // Newest first, so the first one seen for a verdict is the one that stands.
    for l in labels {
        if let LabelSubject::Score(id) = &l.subject {
            out.entry(id.as_str())
                .or_insert_with(|| l.pass.unwrap_or(l.value >= threshold));
        }
    }
    out
}

/// A run's cells: one per case (the first verdict of a case stands), the judge's own decision,
/// and the human one where a label exists.
fn cells_of(scores: &[Score], human: &HashMap<&str, bool>, threshold: f64) -> BTreeMap<u32, Cell> {
    let mut out = BTreeMap::new();
    for s in scores {
        let (Some(case), Some(pass)) = (s.case_index, judge_pass(s, None, threshold)) else {
            continue;
        };
        out.entry(case).or_insert(Cell {
            judge_pass: pass,
            human_pass: human.get(s.id.as_str()).copied(),
        });
    }
    out
}

fn target_of(run_id: &str, runs: &[BenchmarkRun]) -> String {
    runs.iter()
        .find(|r| r.id == run_id)
        .and_then(|r| r.report.get("target")?.as_str())
        .map_or_else(|| run_id.to_string(), str::to_string)
}

fn paired(t: &TargetCells, base: &TargetCells, rows: &[CorrectedEstimate]) -> PairedOnLabels {
    let deltas: Vec<f64> = t
        .by_case
        .iter()
        .filter_map(|(case, c)| {
            let (a, b) = (c.human_pass?, base.by_case.get(case)?.human_pass?);
            Some(f64::from(u8::from(a)) - f64::from(u8::from(b)))
        })
        .collect();
    let judged = |name: &str| {
        rows.iter()
            .find(|r| r.target == name)
            .map_or(0.0, |r| r.judged_rate)
    };
    let enough = deltas.len() >= CORRECTED_MIN_LABELS;
    let test = enough.then(|| paired_z(&deltas)).flatten();
    PairedOnLabels {
        target: t.target.clone(),
        source: "label",
        n: deltas.len() as u32,
        status: if enough { "ok" } else { "insufficient_pairs" },
        judged_delta: judged(&t.target) - judged(&base.target),
        mean_delta: test.map(|t| t.0),
        // A z with no spread behind it is infinite, which JSON cannot carry.
        z: test.map(|t| t.1).filter(|z| z.is_finite()),
        p: test.map(|t| t.2),
    }
}

pub(crate) async fn benchmark_corrected(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<CorrectedQuery>,
) -> Result<Json<CorrectedReport>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let bench = load_benchmark_authorized(&st, &p, &id).await?;
    let project = bench.project_id.clone();
    let matrix_id = q.matrix.filter(|m| !m.is_empty() && m != "latest");

    let (store, pid, bid, rubric_id) = (
        st.store.clone(),
        project.clone(),
        bench.id.clone(),
        bench.rubric_id.clone(),
    );
    let (matrix, runs, threshold, scores) = spawn_db(move || {
        let scope = || Some(pid.as_str()).into();
        let Some(matrix) = store.get_benchmark_matrix(scope(), &bid, matrix_id.as_deref())? else {
            return Ok(None);
        };
        let runs = store.list_benchmark_runs(scope(), &bid)?;
        let threshold = match &rubric_id {
            Some(rid) => store.get_rubric(scope(), rid)?.map(|r| r.threshold),
            None => None,
        };
        let mut scores = Vec::new();
        for run in &matrix.run_ids {
            scores.push(store.list_run_scores(run, scope(), MAX_RUN_SCORES)?);
        }
        Ok(Some((matrix, runs, threshold, scores)))
    })
    .await?
    .ok_or_else(|| {
        ApiError::not_found(
            "this benchmark has no stored comparison; run `lt-runner bench --spec` first",
        )
    })?;
    let threshold = threshold.unwrap_or(DEFAULT_RUBRIC_THRESHOLD);

    let (labels, labels_truncated) =
        crate::calibrations_compute::human_labels(&st, &project).await?;
    let human = human_calls(&labels, threshold);
    let cells: Vec<TargetCells> = matrix
        .run_ids
        .iter()
        .zip(&scores)
        .map(|(run_id, scores)| TargetCells {
            target: target_of(run_id, &runs),
            run_id: run_id.clone(),
            by_case: cells_of(scores, &human, threshold),
        })
        .collect();
    let targets: Vec<CorrectedEstimate> = cells
        .iter()
        .map(|t| {
            let cells: Vec<Cell> = t.by_case.values().copied().collect();
            corrected_rate(&t.target, &t.run_id, &cells)
        })
        .collect();

    let baseline = match q.baseline.filter(|b| !b.is_empty()) {
        None => None,
        Some(name) => {
            let base = cells.iter().find(|t| t.target == name).ok_or_else(|| {
                let known: Vec<&str> = cells.iter().map(|t| t.target.as_str()).collect();
                ApiError::bad_request(format!(
                    "baseline '{name}' is not a target of this comparison; targets: {}",
                    known.join(", ")
                ))
            })?;
            Some(Baseline {
                target: name.clone(),
                paired: cells
                    .iter()
                    .filter(|t| t.target != name)
                    .map(|t| paired(t, base, &targets))
                    .collect(),
            })
        }
    };

    Ok(Json(CorrectedReport {
        benchmark_id: bench.id,
        matrix_id: matrix.id,
        threshold,
        min_labels: CORRECTED_MIN_LABELS,
        confidence: 0.95,
        targets,
        baseline,
        labels_truncated,
    }))
}
