//! The run-to-run diff as data: two runs of one benchmark (A the older, the baseline; B the newer),
//! paired case by case, the shared significance test over them, and whether the two were even
//! measured with the same instrument.

use std::collections::{BTreeMap, BTreeSet};

use lighttrack_core::stats::{
    paired_compare, CaseScore, CorrectedEstimate, CorrectedStatus, PairedComparison,
};
use lighttrack_core::{BenchmarkRun, Score};
use maud::Html;
use serde_json::Value;

use super::data::{Reader, UiError, UiResult};
use super::diff_cases::{self, CasePair, DiffFilter};
use super::diff_pick::{pick, Miss};
use super::judge_load::{self, run_judge, run_rubric, DimPick, JudgeCard};
use super::layout::{self, Viewer};
use super::model;
use super::overview::{self, Ctx, Located};
use super::params::Params;
use super::status::RunStatus;
use super::tabs::Page;
use super::{answer, diff_view, respond, states};

pub(crate) struct Side {
    pub(crate) run: BenchmarkRun,
    pub(crate) target: String,
    pub(crate) judge: String,
    pub(crate) status: RunStatus,
    pub(crate) dims: BTreeMap<String, f64>,
    /// This run's pass rate restated from human labels; set only when the labels support one.
    pub(crate) corrected: Option<CorrectedEstimate>,
}

/// Whether the two runs were scored by the same instrument. A pin only one run carries is not a
/// change: absence is not disagreement (the gate's `instrument_moved` reads pins the same way).
pub(crate) enum Comparable {
    Yes,
    /// What moved, as `judge: x → y` / `rubric: x → y` lines.
    Changed(Vec<String>),
}

pub(crate) struct Diff {
    pub(crate) ctx: Ctx,
    pub(crate) a: Side,
    pub(crate) b: Side,
    pub(crate) cmp: PairedComparison,
    pub(crate) comparable: Comparable,
    /// The trust of the judge that scored B: the verdict below is only as strong as it.
    pub(crate) card: JudgeCard,
    pub(crate) cases: Vec<CasePair>,
    pub(crate) filter: DiffFilter,
}

impl Diff {
    pub(crate) fn params(&self) -> Params {
        Params::for_diff(
            &self.ctx.project,
            &self.ctx.bench.id,
            &self.a.run.id,
            &self.b.run.id,
        )
    }
}

fn pin<'a>(run: &'a BenchmarkRun, key: &str) -> Option<&'a str> {
    run.report.get(key).and_then(Value::as_str)
}

pub(crate) fn comparable(a: &BenchmarkRun, b: &BenchmarkRun) -> Comparable {
    let mut moved = Vec::new();
    for (key, what) in [("judge_model", "judge"), ("rubric_id", "rubric")] {
        if let (Some(x), Some(y)) = (pin(a, key), pin(b, key)) {
            if x != y {
                moved.push(format!("{what}: {x} → {y}"));
            }
        }
    }
    if moved.is_empty() {
        Comparable::Yes
    } else {
        Comparable::Changed(moved)
    }
}

fn case_scores(scores: &[Score]) -> Vec<CaseScore> {
    scores
        .iter()
        .filter_map(|s| {
            Some(CaseScore {
                case: s.case_index?,
                score: s.value,
            })
        })
        .collect()
}

/// Cases paired by index, in case order. A case scored more than once in a run (a pairwise game)
/// shows its first verdict; the test itself sees every score and refuses the duplicates.
fn pair_cases(a: Vec<Score>, b: Vec<Score>) -> Vec<CasePair> {
    let mut by: BTreeMap<u32, CasePair> = BTreeMap::new();
    for (side, scores) in [(0, a), (1, b)] {
        for s in scores {
            let Some(idx) = s.case_index else { continue };
            let e = by.entry(idx).or_insert_with(|| CasePair::new(idx));
            let slot = if side == 0 { &mut e.a } else { &mut e.b };
            if slot.is_none() {
                *slot = Some(s);
            }
        }
    }
    by.into_values().collect()
}

fn side(run: &BenchmarkRun, ctx: &Ctx, scores: &[Score], corrected: &[CorrectedEstimate]) -> Side {
    Side {
        corrected: corrected
            .iter()
            .find(|c| c.run_id == run.id && c.status == CorrectedStatus::Ok)
            .cloned(),
        target: model::target_of(run),
        judge: run_judge(run, &ctx.bench),
        status: RunStatus::of(run),
        dims: model::dim_means(scores),
        run: run.clone(),
    }
}

/// `Ok(Err(html))` is a page that has nothing to compare and says why.
async fn load(r: &Reader, ctx: Ctx, p: &Params) -> UiResult<Result<Diff, (Ctx, Html)>> {
    let (a, b) = match pick(&ctx.runs, p.a(), p.b())? {
        Ok((a, b)) => (a.clone(), b.clone()),
        Err(miss) => {
            let html = diff_view::cannot_compare(&ctx, matches!(miss, Miss::Same));
            return Ok(Err((ctx, html)));
        }
    };
    let (sa, sb) = (r.run_scores(&a.id).await?, r.run_scores(&b.id).await?);
    let cmp = paired_compare(&case_scores(&sa), &case_scores(&sb));
    let ledger = r.calibrations(&ctx.project).await?;
    let (judge, rubric) = (run_judge(&b, &ctx.bench), run_rubric(&b, &ctx.bench));
    let pick = DimPick::Newest;
    let corrected = r.corrected(&ctx.bench.id).await?;
    let card = judge_load::card(r, &ctx.project, &ledger, &judge, rubric.as_deref(), pick).await?;
    Ok(Ok(Diff {
        a: side(&a, &ctx, &sa, &corrected),
        b: side(&b, &ctx, &sb, &corrected),
        comparable: comparable(&a, &b),
        cases: pair_cases(sa, sb),
        filter: DiffFilter::parse(p.filter.as_deref()),
        ctx,
        cmp,
        card,
    }))
}

pub(crate) async fn page(r: &Reader, p: &Params) -> UiResult<(String, Html)> {
    let viewer = Viewer::Reader(&r.principal);
    let ctx = match overview::locate(r, &p.pick()).await? {
        Located::Found(c) => *c,
        Located::Empty { index, project } => {
            let (t, m) = respond::empty_app(&index, project.as_deref(), viewer, Page::Diff);
            return Ok((t, m));
        }
    };
    let (ctx, body, title) = match load(r, ctx, p).await? {
        Ok(d) => {
            let title = format!("{} → {} · Diff", d.a.target, d.b.target);
            let opened = match p.case {
                Some(i) if d.cases.iter().any(|c| c.idx == i) => {
                    Some((i, open_case(r, &d.ctx, &d.a.run, &d.b.run, i).await?))
                }
                _ => None,
            };
            let body = diff_view::render(&d, opened.as_ref());
            (d.ctx, body, title)
        }
        Err((ctx, html)) => (ctx, html, "Diff".to_string()),
    };
    let chrome = ctx.chrome(Page::Diff, viewer);
    Ok((title, layout::app(&chrome, body)))
}

pub(crate) async fn cases_region(r: &Reader, p: &Params) -> UiResult<Html> {
    match overview::locate(r, &p.pick()).await? {
        Located::Found(c) => match load(r, *c, p).await? {
            Ok(d) => Ok(diff_cases::render(&d, None)),
            Err((_, html)) => Ok(html),
        },
        Located::Empty { project, .. } => Ok(states::empty(project.as_deref())),
    }
}

/// One case opened: both answers side by side, both judges' reasoning. The events are read only
/// for this case, so opening one does not fetch every answer in both runs.
pub(crate) async fn case_region(r: &Reader, p: &Params, target: &str) -> UiResult<Html> {
    let idx: u32 = target
        .trim_start_matches("dcase-body-")
        .parse()
        .map_err(|_| UiError::NotFound("no such case".into()))?;
    let ctx = match overview::locate(r, &p.pick()).await? {
        Located::Found(c) => *c,
        Located::Empty { .. } => return Err(UiError::NotFound("no such benchmark".into())),
    };
    let Ok((a, b)) = pick(&ctx.runs, p.a(), p.b())? else {
        return Err(UiError::NotFound(
            "pick two different runs to compare".into(),
        ));
    };
    open_case(r, &ctx, a, b, idx).await
}

async fn open_case(
    r: &Reader,
    ctx: &Ctx,
    a: &BenchmarkRun,
    b: &BenchmarkRun,
    idx: u32,
) -> UiResult<Html> {
    let at = |scores: Vec<Score>| scores.into_iter().find(|s| s.case_index == Some(idx));
    let pair = CasePair {
        idx,
        a: at(r.run_scores(&a.id).await?),
        b: at(r.run_scores(&b.id).await?),
    };
    if pair.a.is_none() && pair.b.is_none() {
        return Err(UiError::NotFound(format!("case #{idx} is in neither run")));
    }
    let ids: BTreeSet<String> = [&pair.a, &pair.b]
        .into_iter()
        .flatten()
        .filter_map(|s| s.event_id.clone())
        .collect();
    let events = r.events(ids.into_iter().collect()).await?;
    let dataset_output = answer::dataset_output(&ctx.bench, Some(idx));
    let input = [&pair.a, &pair.b]
        .into_iter()
        .flatten()
        .filter_map(|s| events.get(s.event_id.as_deref()?)?.input.as_ref())
        .map(answer::text_of)
        .next()
        .or_else(|| answer::dataset_input(&ctx.bench, Some(idx)));
    let answers = [&pair.a, &pair.b].map(|s| {
        s.as_ref().and_then(|s| {
            let ev = s.event_id.as_ref().and_then(|id| events.get(id));
            answer::resolve(s, ev, dataset_output.as_deref())
        })
    });
    Ok(diff_cases::body(&pair, input.as_deref(), &answers))
}
