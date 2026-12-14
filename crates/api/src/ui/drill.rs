//! The drill-in: one run's cases in case order, each joined to the answer it judged (the event) and
//! to the human label on the same question, so "where does the judge disagree with people?" is a
//! filter rather than a spreadsheet.

use std::collections::HashMap;

use lighttrack_core::{BenchmarkRun, Label, LabelSubject, LlmEvent, Score};

use super::data::{Reader, UiError, UiResult};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Filter {
    #[default]
    All,
    Failed,
    Disagree,
}

impl Filter {
    pub(crate) fn parse(s: Option<&str>) -> Self {
        match s {
            Some("failed") => Filter::Failed,
            Some("disagree") => Filter::Disagree,
            _ => Filter::All,
        }
    }
    pub(crate) fn as_param(self) -> &'static str {
        match self {
            Filter::All => "all",
            Filter::Failed => "failed",
            Filter::Disagree => "disagree",
        }
    }
}

pub(crate) struct Case {
    pub(crate) score: Score,
    pub(crate) event: Option<LlmEvent>,
    pub(crate) label: Option<Label>,
    /// The judge's value on the calibrated dimension (or overall), and the human's on the same.
    pub(crate) judge_value: f64,
    pub(crate) human_value: Option<f64>,
}

impl Case {
    pub(crate) fn failed(&self) -> bool {
        self.score.pass == Some(false)
    }
    /// Judge and human on opposite sides of the calibration threshold; `None` without a label.
    pub(crate) fn disagrees(&self, threshold: f64) -> Option<bool> {
        self.human_value
            .map(|h| (self.judge_value >= threshold) != (h >= threshold))
    }
}

pub(crate) struct Drill {
    pub(crate) run: BenchmarkRun,
    pub(crate) target: String,
    /// The dimension the judge was calibrated on; the disagreement filter compares on it.
    pub(crate) dimension: Option<String>,
    pub(crate) threshold: f64,
    pub(crate) cases: Vec<Case>,
    pub(crate) filter: Filter,
}

impl Drill {
    pub(crate) fn has_labels(&self) -> bool {
        self.cases.iter().any(|c| c.human_value.is_some())
    }
    pub(crate) fn count(&self, f: Filter) -> usize {
        self.cases.iter().filter(|c| self.keeps(c, f)).count()
    }
    pub(crate) fn keeps(&self, c: &Case, f: Filter) -> bool {
        match f {
            Filter::All => true,
            Filter::Failed => c.failed(),
            Filter::Disagree => c.disagrees(self.threshold) == Some(true),
        }
    }
    pub(crate) fn visible(&self) -> impl Iterator<Item = &Case> {
        self.cases.iter().filter(|c| self.keeps(c, self.filter))
    }
}

/// The threshold a human label and a judge value are split at when no calibration names one: the
/// same 0.5 the calibration compute uses by default.
const DEFAULT_THRESHOLD: f64 = 0.5;

pub(crate) async fn load(
    r: &Reader,
    bench_id: &str,
    run_id: &str,
    filter: Filter,
) -> UiResult<Drill> {
    let bench = r.benchmark(bench_id).await?;
    let run = r
        .runs(bench_id)
        .await?
        .into_iter()
        .find(|x| x.id == run_id)
        .ok_or_else(|| UiError::NotFound(format!("run '{run_id}' not found on this benchmark")))?;
    let project = bench.project_id.clone();
    let mut scores = r.run_scores(run_id).await?;
    scores.sort_by_key(|s| s.case_index.unwrap_or(u32::MAX));

    let ids: Vec<String> = scores.iter().filter_map(|s| s.event_id.clone()).collect();
    let mut events = r.events(ids).await?;

    let newest = r
        .calibrations(&project)
        .await?
        .into_iter()
        .find(|c| c.judge == bench.judge_model && c.rubric_id == bench.rubric_id);
    let dimension = newest.as_ref().and_then(|c| c.dimension.clone());
    let threshold = newest
        .as_ref()
        .and_then(|c| c.evidence.as_ref())
        .and_then(|e| e.threshold)
        .unwrap_or(DEFAULT_THRESHOLD);

    let labels = match &bench.rubric_id {
        Some(rid) => r.labels(&project, rid).await?,
        None => Vec::new(),
    };
    let mut by_subject: HashMap<String, Label> = HashMap::new();
    for l in labels {
        let key = match &l.subject {
            LabelSubject::Event(id) | LabelSubject::Score(id) => id.clone(),
            LabelSubject::DatasetItem(_) => continue,
        };
        // Newest wins: the ledger is append-only and a re-label supersedes.
        match by_subject.get(&key) {
            Some(prev) if prev.created_at >= l.created_at => {}
            _ => {
                by_subject.insert(key, l);
            }
        }
    }

    let dim = dimension.as_deref();
    let cases = scores
        .into_iter()
        .map(|score| {
            let event = score.event_id.as_ref().and_then(|id| events.remove(id));
            let label = score
                .event_id
                .as_ref()
                .and_then(|id| by_subject.get(id))
                .or_else(|| by_subject.get(&score.id))
                .cloned();
            let judge_value = dim_value(&score, dim).unwrap_or(score.value);
            let human_value = label.as_ref().map(|l| label_value(l, dim));
            Case {
                score,
                event,
                label,
                judge_value,
                human_value,
            }
        })
        .collect();
    let target = run
        .report
        .get("target")
        .and_then(serde_json::Value::as_str)
        .map_or_else(|| run.id.clone(), str::to_string);
    Ok(Drill {
        run,
        target,
        dimension,
        threshold,
        cases,
        filter,
    })
}

fn dim_value(s: &Score, dim: Option<&str>) -> Option<f64> {
    let dim = dim?;
    s.detail
        .as_ref()?
        .dimensions
        .iter()
        .find(|d| d.key == dim)
        .map(|d| d.value)
}

fn label_value(l: &Label, dim: Option<&str>) -> f64 {
    dim.and_then(|k| l.dimensions.iter().find(|d| d.key == k))
        .map_or(l.value, |d| d.value)
}
