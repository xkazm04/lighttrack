//! Reading a judge's trust: the verdict the API gives one (judge, rubric, dimension) key, with the
//! calibration history behind it. The overview, the runs list, the diff and the Judge page all read
//! trust through here, so "trusted", "untrusted" and "uncalibrated" mean the same on every page.

use lighttrack_core::{Benchmark, BenchmarkRun, CalibrationRecord, JudgeTrust, JudgeTrustVerdict};
use serde_json::Value;

use super::data::{Reader, UiResult};
use crate::baseline_view::{BaselineView, TrustAnswer};

pub(crate) struct JudgeCard {
    pub(crate) judge: String,
    pub(crate) rubric_id: Option<String>,
    pub(crate) rubric_name: Option<String>,
    /// The dimension this card's verdict is about; `None` = the overall verdict.
    pub(crate) dimension: Option<String>,
    pub(crate) verdict: JudgeTrustVerdict,
    /// The best rule with no model, on the labels the verdict rests on.
    pub(crate) baseline: Option<BaselineView>,
    /// Every calibration with the same (judge, rubric, dimension) key, oldest first.
    pub(crate) history: Vec<CalibrationRecord>,
}

/// Which dimension a card answers for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DimPick<'a> {
    /// The one this judge was last measured on — what the overview shows.
    Newest,
    Overall,
    Named(&'a str),
}

fn same_key(c: &CalibrationRecord, judge: &str, rubric_id: Option<&str>) -> bool {
    c.judge == judge && c.rubric_id.as_deref() == rubric_id
}

/// The calibrations of one judge on one rubric, newest first (the ledger's order).
pub(crate) fn records<'a>(
    ledger: &'a [CalibrationRecord],
    judge: &'a str,
    rubric_id: Option<&'a str>,
) -> impl Iterator<Item = &'a CalibrationRecord> {
    ledger.iter().filter(move |c| same_key(c, judge, rubric_id))
}

/// `ledger` is the project's calibration ledger, newest first, as `Reader::calibrations` returns it.
pub(crate) async fn card(
    r: &Reader,
    project: &str,
    ledger: &[CalibrationRecord],
    judge: &str,
    rubric_id: Option<&str>,
    pick: DimPick<'_>,
) -> UiResult<JudgeCard> {
    let dimension = match pick {
        DimPick::Newest => records(ledger, judge, rubric_id)
            .next()
            .and_then(|c| c.dimension.clone()),
        DimPick::Overall => None,
        DimPick::Named(d) => Some(d.to_string()),
    };
    let TrustAnswer { verdict, baseline } = r
        .trust(project, judge, rubric_id, dimension.as_deref())
        .await?;
    // M32: the ledger also holds calibrations measured against outcome-derived labels. The series
    // drawn behind a verdict is the series of that verdict's own label source, so an
    // outcome-sourced κ never appears as a point in the human one.
    let source = verdict
        .calibration
        .as_ref()
        .and_then(|c| c.label_source.clone());
    let mut history: Vec<CalibrationRecord> = records(ledger, judge, rubric_id)
        .filter(|c| c.dimension == dimension && c.label_source == source)
        .cloned()
        .collect();
    history.reverse();
    let rubric_name = match rubric_id {
        Some(id) => r.rubric_name(id).await?,
        None => None,
    };
    Ok(JudgeCard {
        judge: judge.to_string(),
        rubric_id: rubric_id.map(str::to_string),
        rubric_name,
        dimension,
        verdict,
        baseline,
        history,
    })
}

fn pinned<'a>(run: &'a BenchmarkRun, key: &str) -> Option<&'a str> {
    run.report.get(key).and_then(Value::as_str)
}

/// The judge that scored a run: the one its report pinned, else the one the benchmark names now.
pub(crate) fn run_judge(run: &BenchmarkRun, bench: &Benchmark) -> String {
    pinned(run, "judge_model").map_or_else(|| bench.judge_model.clone(), str::to_string)
}

/// The rubric a run was scored under, read the same way as [`run_judge`].
pub(crate) fn run_rubric(run: &BenchmarkRun, bench: &Benchmark) -> Option<String> {
    pinned(run, "rubric_id")
        .map(str::to_string)
        .or_else(|| bench.rubric_id.clone())
}

/// The trust of every distinct (judge, rubric) among a benchmark's runs, read once each, so a list
/// of runs scored by two judges shows each run under its own judge's verdict.
pub(crate) struct TrustBook {
    entries: Vec<(String, Option<String>, JudgeTrust)>,
}

impl TrustBook {
    pub(crate) async fn load(
        r: &Reader,
        project: &str,
        bench: &Benchmark,
        runs: &[BenchmarkRun],
    ) -> UiResult<Self> {
        let ledger = r.calibrations(project).await?;
        let mut entries: Vec<(String, Option<String>, JudgeTrust)> = Vec::new();
        let keys = runs
            .iter()
            .map(|run| (run_judge(run, bench), run_rubric(run, bench)))
            .chain(std::iter::once((
                bench.judge_model.clone(),
                bench.rubric_id.clone(),
            )));
        for (judge, rubric) in keys {
            if entries
                .iter()
                .any(|(j, rb, _)| *j == judge && *rb == rubric)
            {
                continue;
            }
            let pick = DimPick::Newest;
            let c = card(r, project, &ledger, &judge, rubric.as_deref(), pick).await?;
            entries.push((judge, rubric, c.verdict.trust));
        }
        Ok(TrustBook { entries })
    }

    pub(crate) fn of(&self, run: &BenchmarkRun, bench: &Benchmark) -> JudgeTrust {
        self.find(&run_judge(run, bench), run_rubric(run, bench).as_deref())
    }

    /// The trust of the judge the benchmark names now.
    pub(crate) fn of_bench(&self, bench: &Benchmark) -> JudgeTrust {
        self.find(&bench.judge_model, bench.rubric_id.as_deref())
    }

    fn find(&self, judge: &str, rubric: Option<&str>) -> JudgeTrust {
        self.entries
            .iter()
            .find(|(j, rb, _)| j == judge && rb.as_deref() == rubric)
            .map_or(JudgeTrust::Unknown, |e| e.2)
    }
}
