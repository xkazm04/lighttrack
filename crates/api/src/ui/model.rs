//! The model matrix as data: one row per target (its latest finished run), the per-dimension means
//! its verdicts carry, cost that is either priced or says it is not, and the sort the URL asked for.

use std::collections::BTreeMap;

use serde_json::Value;

use lighttrack_core::{BenchmarkMatrix, BenchmarkRun, Score};

pub(crate) use super::sort::{sort_rows, Sort, SortKey};

pub(crate) enum Cost {
    /// Sum over the priced cases; `unpriced_cases` were not in it.
    Priced { total: f64, unpriced_cases: u64 },
    /// Nothing in the run carried a price. Rendered as `unpriced`, never `$0`.
    Unpriced,
}

/// The judge's mean and the humans' mean on the same question, when the run report carries both.
pub(crate) struct Agreement {
    pub(crate) dim: String,
    pub(crate) judge: f64,
    pub(crate) human: f64,
    /// Who the humans are, as the report names them: `maintainers`, or plain `people`.
    pub(crate) who: &'static str,
}

impl Agreement {
    pub(crate) fn gap(&self) -> f64 {
        (self.judge - self.human).abs()
    }
}

pub(crate) struct Row {
    pub(crate) run: BenchmarkRun,
    pub(crate) target: String,
    pub(crate) mean: Option<f64>,
    pub(crate) ci: Option<(f64, f64)>,
    pub(crate) pass_rate: Option<f64>,
    pub(crate) dims: BTreeMap<String, f64>,
    /// Report keys ending `_accuracy`: graded against ground truth, not by the judge.
    pub(crate) accuracy: BTreeMap<String, f64>,
    pub(crate) agreement: Option<Agreement>,
    pub(crate) cost: Cost,
    /// `Some(true)` on the stored matrix's frontier, `Some(false)` off it, `None` with no matrix.
    pub(crate) frontier: Option<bool>,
    pub(crate) recommended: bool,
    /// The run this target finished before this one, when there is one: the diff's baseline.
    pub(crate) previous: Option<String>,
}

impl Row {
    pub(crate) fn finished(&self) -> bool {
        self.run.finished_at.is_some()
    }
    pub(crate) fn cost_value(&self) -> Option<f64> {
        match self.cost {
            Cost::Priced { total, .. } => Some(total),
            Cost::Unpriced => None,
        }
    }
}

pub(crate) fn target_of(run: &BenchmarkRun) -> String {
    run.report
        .get("target")
        .and_then(Value::as_str)
        .map_or_else(|| run.id.clone(), str::to_string)
}

/// The latest finished run per target, newest first. A target with no finished run keeps its
/// newest run, so a benchmark mid-flight still shows the row (as running) instead of hiding it.
pub(crate) fn latest_per_target(runs: &[BenchmarkRun]) -> Vec<BenchmarkRun> {
    let mut sorted: Vec<&BenchmarkRun> = runs.iter().collect();
    sorted.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    let mut picked: Vec<(String, &BenchmarkRun)> = Vec::new();
    for run in sorted {
        let t = target_of(run);
        match picked.iter_mut().find(|(k, _)| *k == t) {
            Some(slot) if slot.1.finished_at.is_none() && run.finished_at.is_some() => slot.1 = run,
            Some(_) => {}
            None => picked.push((t, run)),
        }
    }
    picked.into_iter().map(|(_, r)| r.clone()).collect()
}

/// The newest finished run of the same target that started before `run`.
pub(crate) fn previous_of<'a>(
    runs: &'a [BenchmarkRun],
    run: &BenchmarkRun,
) -> Option<&'a BenchmarkRun> {
    let target = target_of(run);
    runs.iter()
        .filter(|x| x.id != run.id && x.finished_at.is_some() && x.started_at < run.started_at)
        // A targeted re-run measured a chosen subset: never what a later run is read against.
        .filter(|x| target_of(x) == target && !lighttrack_core::is_targeted_run(&x.report))
        .max_by_key(|x| x.started_at)
}

fn f(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

pub(crate) fn cost(run: &BenchmarkRun) -> Cost {
    let r = &run.report;
    let flagged = r.get("cost_unpriced").and_then(Value::as_bool);
    // `cost_usd` is a required number on a run, so a run nobody priced stores 0. Only a report
    // that explicitly says it was priced lets a zero through as a real $0.
    if flagged == Some(true) || (run.cost_usd == 0.0 && flagged != Some(false)) {
        return Cost::Unpriced;
    }
    Cost::Priced {
        total: run.cost_usd,
        unpriced_cases: r.get("unpriced_cases").and_then(Value::as_u64).unwrap_or(0),
    }
}

/// `<dim>_judge` beside `<dim>_maintainers` (or `_human`) in the report: the judge-vs-human pair.
fn agreement(report: &Value) -> Option<Agreement> {
    let obj = report.as_object()?;
    obj.iter().find_map(|(k, v)| {
        let dim = k.strip_suffix("_judge")?;
        let (human, who) = [("_maintainers", "maintainers"), ("_human", "people")]
            .iter()
            .find_map(|(s, who)| Some((f(report, &format!("{dim}{s}"))?, *who)))?;
        Some(Agreement {
            dim: dim.to_string(),
            judge: v.as_f64()?,
            human,
            who,
        })
    })
}

pub(crate) fn dim_means(scores: &[Score]) -> BTreeMap<String, f64> {
    let mut acc: BTreeMap<String, (f64, u32)> = BTreeMap::new();
    for d in scores
        .iter()
        .filter_map(|s| s.detail.as_ref())
        .flat_map(|d| &d.dimensions)
    {
        let e = acc.entry(d.key.clone()).or_insert((0.0, 0));
        e.0 += d.value;
        e.1 += 1;
    }
    acc.into_iter()
        .map(|(k, (sum, n))| (k, sum / f64::from(n)))
        .collect()
}

pub(crate) fn rows(
    scored: Vec<(BenchmarkRun, Vec<Score>)>,
    m: Option<&BenchmarkMatrix>,
) -> Vec<Row> {
    let summary = m.map(|m| &m.summary);
    let on_frontier: Option<Vec<&str>> = summary.map(|s| {
        s.pointer("/frontier/non_dominated")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    });
    let pick = summary
        .and_then(|s| s.pointer("/recommendation/label"))
        .and_then(Value::as_str);
    scored
        .into_iter()
        .map(|(run, scores)| {
            let target = target_of(&run);
            let r = &run.report;
            let ci = r
                .get("ci95")
                .and_then(Value::as_array)
                .and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)));
            let accuracy = r
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(k, _)| k.ends_with("_accuracy"))
                .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?)))
                .collect();
            Row {
                mean: run.mean_score.or_else(|| f(r, "mean")),
                ci,
                pass_rate: run.pass_rate,
                dims: dim_means(&scores),
                accuracy,
                agreement: agreement(r),
                cost: cost(&run),
                frontier: on_frontier.as_ref().map(|on| on.contains(&target.as_str())),
                recommended: pick == Some(target.as_str()),
                previous: None,
                target,
                run,
            }
        })
        .collect()
}

/// Columns are the union of what the rows carry, in a stable order.
pub(crate) fn dim_keys(rows: &[Row]) -> Vec<String> {
    let mut keys: Vec<String> = rows.iter().flat_map(|r| r.dims.keys().cloned()).collect();
    keys.sort();
    keys.dedup();
    keys
}

pub(crate) fn accuracy_keys(rows: &[Row]) -> Vec<String> {
    let mut keys: Vec<String> = rows
        .iter()
        .flat_map(|r| r.accuracy.keys().cloned())
        .collect();
    keys.sort();
    keys.dedup();
    keys
}
