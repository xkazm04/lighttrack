//! The runs list: every run of one benchmark, newest first, each under its own judge's trust, with
//! the pair the diff would open by default pre-selected.

use lighttrack_core::{BenchmarkRun, JudgeTrust};
use maud::Html;

use super::data::{Reader, UiResult};
use super::judge_load::{run_judge, TrustBook};
use super::layout::{self, Viewer};
use super::model::{self, Cost};
use super::overview::{self, Ctx, Located};
use super::params::Params;
use super::status::RunStatus;
use super::tabs::Page;
use super::{diff_pick, respond, runs_view, states};

pub(crate) struct RunRow {
    pub(crate) run: BenchmarkRun,
    pub(crate) target: String,
    pub(crate) status: RunStatus,
    pub(crate) judge: String,
    pub(crate) trust: JudgeTrust,
    pub(crate) cost: Cost,
    /// The run this target finished before this one: "compare with previous".
    pub(crate) previous: Option<String>,
}

pub(crate) struct Runs {
    pub(crate) ctx: Ctx,
    pub(crate) rows: Vec<RunRow>,
    /// (a, b) the compare form starts with: the URL's, else the diff's default pair.
    pub(crate) pair: Option<(String, String)>,
    /// The trust of the judge the benchmark names now, for the page's one-line strip.
    pub(crate) bench_trust: JudgeTrust,
}

impl Runs {
    pub(crate) fn live(&self) -> bool {
        self.rows.iter().any(|r| r.run.finished_at.is_none())
    }
}

async fn load(r: &Reader, ctx: Ctx, p: &Params) -> UiResult<Runs> {
    let book = TrustBook::load(r, &ctx.project, &ctx.bench, &ctx.runs).await?;
    let rows = ctx
        .runs
        .iter()
        .map(|run| RunRow {
            target: model::target_of(run),
            status: RunStatus::of(run),
            judge: run_judge(run, &ctx.bench),
            trust: book.of(run, &ctx.bench),
            cost: model::cost(run),
            previous: model::previous_of(&ctx.runs, run).map(|x| x.id.clone()),
            run: run.clone(),
        })
        .collect();
    let pair = match (p.a(), p.b()) {
        (Some(a), Some(b)) => Some((a.to_string(), b.to_string())),
        _ => diff_pick::default_pair(&ctx.runs).map(|(a, b)| (a.id.clone(), b.id.clone())),
    };
    let bench_trust = book.of_bench(&ctx.bench);
    Ok(Runs {
        ctx,
        rows,
        pair,
        bench_trust,
    })
}

pub(crate) async fn page(r: &Reader, p: &Params) -> UiResult<(String, Html)> {
    let viewer = Viewer::Reader(&r.principal);
    let ctx = match overview::locate(r, &p.pick()).await? {
        Located::Found(c) => *c,
        Located::Empty { index, project } => {
            return Ok(respond::empty_app(
                &index,
                project.as_deref(),
                viewer,
                Page::Runs,
            ))
        }
    };
    let runs = load(r, ctx, p).await?;
    let body = runs_view::render(&runs);
    let title = format!("Runs · {}", runs.ctx.bench.name);
    let chrome = runs.ctx.chrome(Page::Runs, viewer);
    Ok((title, layout::app(&chrome, body)))
}

pub(crate) async fn region(r: &Reader, p: &Params) -> UiResult<Html> {
    match overview::locate(r, &p.pick()).await? {
        Located::Found(c) => Ok(runs_view::table(&load(r, *c, p).await?)),
        Located::Empty { project, .. } => Ok(states::empty(project.as_deref())),
    }
}
