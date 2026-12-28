//! What the overview page loads: the caller's project/benchmark index (the switcher), the selected
//! benchmark (asked for, or the most recently active one), its matrix rows, and its Judge Card.

use lighttrack_core::time::Timestamp;

use lighttrack_core::{Benchmark, BenchmarkMatrix, BenchmarkRun, Score};

use super::data::{Reader, UiError, UiResult};
pub(crate) use super::judge_load::JudgeCard;
use super::judge_load::{self, DimPick};
use super::layout::{Chrome, Viewer};
use super::model::{self, Row, Sort};
use super::tabs::Page;

pub(crate) struct BenchEntry {
    pub(crate) bench: Benchmark,
    pub(crate) runs: Vec<BenchmarkRun>,
}

impl BenchEntry {
    /// Activity = the newest run's start; a benchmark that never ran is as old as its definition.
    pub(crate) fn last_active(&self) -> Timestamp {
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

pub(crate) struct Overview {
    pub(crate) index: Vec<ProjectEntry>,
    pub(crate) project: String,
    pub(crate) bench: Benchmark,
    pub(crate) runs_total: usize,
    pub(crate) last_active: Timestamp,
    pub(crate) rows: Vec<Row>,
    pub(crate) matrix: Option<BenchmarkMatrix>,
    pub(crate) card: JudgeCard,
}

/// One benchmark located for a page, with what every benchmark page needs: the switcher's index,
/// and the benchmark's runs newest first.
pub(crate) struct Ctx {
    pub(crate) index: Vec<ProjectEntry>,
    pub(crate) project: String,
    pub(crate) bench: Benchmark,
    pub(crate) runs: Vec<BenchmarkRun>,
}

impl Ctx {
    /// The chrome for one of this benchmark's views: switcher, tabs, who is reading.
    pub(crate) fn chrome<'a>(&'a self, page: Page, viewer: Viewer<'a>) -> Chrome<'a> {
        Chrome {
            index: &self.index,
            current: Some((&self.project, &self.bench.id, &self.bench.name)),
            viewer,
            page,
        }
    }
}

pub(crate) enum Located {
    Empty {
        index: Vec<ProjectEntry>,
        project: Option<String>,
    },
    Found(Box<Ctx>),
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

/// The benchmark the URL names (or the most recently active one), or why there is none.
pub(crate) async fn locate(r: &Reader, pick: &Pick) -> UiResult<Located> {
    let index = index(r).await?;
    let Some((project, entry)) = choose(&index, pick) else {
        return resolve_miss(r, index, pick).await;
    };
    let (project, bench) = (project.to_string(), entry.bench.clone());
    let mut runs = entry.runs.clone();
    runs.sort_by_key(|x| std::cmp::Reverse(x.started_at));
    Ok(Located::Found(Box::new(Ctx {
        index,
        project,
        bench,
        runs,
    })))
}

pub(crate) async fn load(r: &Reader, pick: &Pick, sort: &Sort) -> UiResult<Loaded> {
    let ctx = match locate(r, pick).await? {
        Located::Found(c) => *c,
        Located::Empty { index, project } => return Ok(Loaded::Empty { index, project }),
    };
    let Ctx {
        index,
        project,
        bench,
        runs,
    } = ctx;
    let last_active = runs
        .iter()
        .map(|x| x.started_at)
        .max()
        .unwrap_or(bench.created_at);
    let latest = model::latest_per_target(&runs);
    let mut scored: Vec<(BenchmarkRun, Vec<Score>)> = Vec::with_capacity(latest.len());
    for run in latest {
        let s = r.run_scores(&run.id).await?;
        scored.push((run, s));
    }
    let matrix = r.matrix(&bench.id).await?;
    let mut rows = model::rows(scored, matrix.as_ref());
    for row in &mut rows {
        row.previous = model::previous_of(&runs, &row.run).map(|p| p.id.clone());
    }
    model::sort_rows(&mut rows, sort);
    let ledger = r.calibrations(&project).await?;
    let card = judge_load::card(
        r,
        &project,
        &ledger,
        &bench.judge_model,
        bench.rubric_id.as_deref(),
        DimPick::Newest,
    )
    .await?;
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
async fn resolve_miss(r: &Reader, index: Vec<ProjectEntry>, pick: &Pick) -> UiResult<Located> {
    if let Some(b) = &pick.benchmark {
        r.benchmark(b).await?;
        return Err(UiError::NotFound(format!("benchmark '{b}' not found")));
    }
    if let Some(p) = &pick.project {
        r.benchmarks(p).await?;
    }
    Ok(Located::Empty {
        index,
        project: pick.project.clone(),
    })
}
