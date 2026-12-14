//! What the overview page loads: the caller's project/benchmark index (the switcher), the selected
//! benchmark (asked for, or the most recently active one), its matrix rows, and its Judge Card.

use chrono::{DateTime, Utc};

use lighttrack_core::{Benchmark, BenchmarkMatrix, BenchmarkRun, CalibrationRecord};
use lighttrack_core::{JudgeTrustVerdict, Score};

use super::data::{Reader, UiError, UiResult};
use super::model::{self, Row, Sort};

pub(crate) struct BenchEntry {
    pub(crate) bench: Benchmark,
    pub(crate) runs: Vec<BenchmarkRun>,
}

impl BenchEntry {
    /// Activity = the newest run's start; a benchmark that never ran is as old as its definition.
    pub(crate) fn last_active(&self) -> DateTime<Utc> {
        self.runs
            .iter()
            .map(|r| r.started_at)
            .max()
            .unwrap_or(self.bench.created_at)
    }
}

pub(crate) struct ProjectEntry {
    pub(crate) id: String,
    pub(crate) benches: Vec<BenchEntry>,
}

/// Which benchmark the URL asked for. Both absent = the most recently active one.
#[derive(Default, Clone)]
pub(crate) struct Pick {
    pub(crate) project: Option<String>,
    pub(crate) benchmark: Option<String>,
}

pub(crate) struct JudgeCard {
    pub(crate) judge: String,
    pub(crate) rubric_id: Option<String>,
    pub(crate) rubric_name: Option<String>,
    /// The dimension the newest calibration of this judge on this rubric measured; `None` = the
    /// overall verdict.
    pub(crate) dimension: Option<String>,
    pub(crate) verdict: JudgeTrustVerdict,
    /// Every calibration with the same (judge, rubric, dimension) key, oldest first.
    pub(crate) history: Vec<CalibrationRecord>,
}

pub(crate) struct Overview {
    pub(crate) index: Vec<ProjectEntry>,
    pub(crate) project: String,
    pub(crate) bench: Benchmark,
    pub(crate) runs_total: usize,
    pub(crate) last_active: DateTime<Utc>,
    pub(crate) rows: Vec<Row>,
    pub(crate) matrix: Option<BenchmarkMatrix>,
    pub(crate) card: JudgeCard,
}

pub(crate) enum Loaded {
    /// Nothing to show yet: no project at all, or a project with no benchmark.
    Empty {
        index: Vec<ProjectEntry>,
        project: Option<String>,
    },
    Ready(Box<Overview>),
}

pub(crate) async fn index(r: &Reader) -> UiResult<Vec<ProjectEntry>> {
    let mut out = Vec::new();
    for id in r.projects().await? {
        let mut benches = Vec::new();
        for bench in r.benchmarks(&id).await? {
            let runs = r.runs(&bench.id).await?;
            benches.push(BenchEntry { bench, runs });
        }
        benches.sort_by_key(|b| std::cmp::Reverse(b.last_active()));
        out.push(ProjectEntry { id, benches });
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.benches.first().map(BenchEntry::last_active)));
    Ok(out)
}

pub(crate) async fn load(r: &Reader, pick: &Pick, sort: &Sort) -> UiResult<Loaded> {
    let index = index(r).await?;
    let chosen = choose(&index, pick);
    let (project, entry) = match chosen {
        Some(found) => found,
        None => return resolve_miss(r, index, pick).await,
    };
    let (project, bench, runs) = (project.to_string(), entry.bench.clone(), entry.runs.clone());
    let last_active = entry.last_active();
    let latest = model::latest_per_target(&runs);
    let mut scored: Vec<(BenchmarkRun, Vec<Score>)> = Vec::with_capacity(latest.len());
    for run in latest {
        let s = r.run_scores(&run.id).await?;
        scored.push((run, s));
    }
    let matrix = r.matrix(&bench.id).await?;
    let mut rows = model::rows(scored, matrix.as_ref());
    model::sort_rows(&mut rows, sort);
    let card = judge_card(r, &project, &bench).await?;
    Ok(Loaded::Ready(Box::new(Overview {
        runs_total: runs.len(),
        index,
        project,
        bench,
        last_active,
        rows,
        matrix,
        card,
    })))
}

fn choose<'a>(index: &'a [ProjectEntry], pick: &Pick) -> Option<(&'a str, &'a BenchEntry)> {
    let all = index
        .iter()
        .flat_map(|p| p.benches.iter().map(move |b| (p.id.as_str(), b)));
    match (&pick.benchmark, &pick.project) {
        (Some(b), _) => all.into_iter().find(|(_, e)| &e.bench.id == b),
        (None, Some(p)) => all.into_iter().find(|(pid, _)| pid == p),
        (None, None) => all.max_by_key(|(_, e)| e.last_active()),
    }
}

/// The URL named something the index does not hold. Ask the API itself, so the page answers with
/// the API's verdict (403 for a foreign project, 404 for a missing benchmark) instead of guessing.
async fn resolve_miss(r: &Reader, index: Vec<ProjectEntry>, pick: &Pick) -> UiResult<Loaded> {
    if let Some(b) = &pick.benchmark {
        r.benchmark(b).await?;
        return Err(UiError::NotFound(format!("benchmark '{b}' not found")));
    }
    if let Some(p) = &pick.project {
        r.benchmarks(p).await?;
    }
    Ok(Loaded::Empty {
        index,
        project: pick.project.clone(),
    })
}

async fn judge_card(r: &Reader, project: &str, bench: &Benchmark) -> UiResult<JudgeCard> {
    let judge = bench.judge_model.clone();
    let rubric_id = bench.rubric_id.clone();
    let ledger = r.calibrations(project).await?;
    let same_judge = |c: &&CalibrationRecord| c.judge == judge && c.rubric_id == rubric_id;
    // Newest first, so the first match names the dimension this judge was last measured on.
    let dimension = ledger
        .iter()
        .find(same_judge)
        .and_then(|c| c.dimension.clone());
    let mut history: Vec<CalibrationRecord> = ledger
        .iter()
        .filter(same_judge)
        .filter(|c| c.dimension == dimension)
        .cloned()
        .collect();
    history.reverse();
    let verdict = r
        .trust(project, &judge, rubric_id.as_deref(), dimension.as_deref())
        .await?;
    let rubric_name = match &rubric_id {
        Some(id) => r.rubric_name(id).await?,
        None => None,
    };
    Ok(JudgeCard {
        judge,
        rubric_id,
        rubric_name,
        dimension,
        verdict,
        history,
    })
}
