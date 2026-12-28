//! The Judge page as data: the Judge Card for one (judge, rubric, dimension) key at page scale, its
//! κ history per dimension, and the cases where this judge and a person disagree.

use lighttrack_core::time::Timestamp;
use lighttrack_core::{CalibrationRecord, Label};
use maud::Html;

use super::data::{Reader, UiResult};
use super::drill::{judge_value, label_for, label_index, label_value, DEFAULT_THRESHOLD};
use super::judge_load::{self, run_judge, run_rubric, DimPick, JudgeCard};
use super::layout::{self, Viewer};
use super::model;
use super::overview::{self, Ctx, Located};
use super::params::Params;
use super::tabs::Page;
use super::{judge_page_view, respond};

/// The `dimension=` value that asks for the overall verdict when the newest record is a dimension.
pub(crate) const OVERALL: &str = "_overall";

/// How many of the benchmark's newest runs the disagreement list reads. Bounded: the page reads
/// every verdict of every run it lists.
pub(crate) const MAX_RUNS: usize = 20;

pub(crate) struct Disagreement {
    pub(crate) run_id: String,
    pub(crate) started_at: Timestamp,
    pub(crate) target: String,
    pub(crate) case: u32,
    pub(crate) judge: f64,
    pub(crate) human: f64,
    pub(crate) label: Label,
}

pub(crate) struct JudgePage {
    pub(crate) ctx: Ctx,
    pub(crate) card: JudgeCard,
    /// One κ series per dimension on record (`None` = overall), each oldest first.
    pub(crate) series: Vec<(Option<String>, Vec<CalibrationRecord>)>,
    pub(crate) threshold: f64,
    pub(crate) disagreements: Vec<Disagreement>,
    pub(crate) runs_read: usize,
    pub(crate) labelled: usize,
    /// The page names a judge or rubric other than the one the benchmark uses now.
    pub(crate) foreign: bool,
}

async fn load(r: &Reader, ctx: Ctx, p: &Params) -> UiResult<JudgePage> {
    let judge = p.judge().unwrap_or(&ctx.bench.judge_model).to_string();
    let rubric = p
        .rubric_id()
        .map(str::to_string)
        .or_else(|| ctx.bench.rubric_id.clone());
    let ledger = r.calibrations(&ctx.project).await?;
    let recs: Vec<&CalibrationRecord> =
        judge_load::records(&ledger, &judge, rubric.as_deref()).collect();
    let mut dims: Vec<Option<String>> = Vec::new();
    for rec in &recs {
        if !dims.contains(&rec.dimension) {
            dims.push(rec.dimension.clone());
        }
    }
    let series = dims
        .into_iter()
        .map(|d| {
            let mut s: Vec<CalibrationRecord> = recs
                .iter()
                .filter(|r| r.dimension == d)
                .map(|r| (*r).clone())
                .collect();
            s.reverse();
            (d, s)
        })
        .collect();
    let pick = match p.dimension() {
        Some(OVERALL) => DimPick::Overall,
        Some(d) => DimPick::Named(d),
        None => DimPick::Newest,
    };
    let card = judge_load::card(r, &ctx.project, &ledger, &judge, rubric.as_deref(), pick).await?;
    let threshold = card
        .verdict
        .calibration
        .as_ref()
        .and_then(|c| c.evidence.as_ref())
        .and_then(|e| e.threshold)
        .unwrap_or(DEFAULT_THRESHOLD);

    let mut disagreements = Vec::new();
    let (mut runs_read, mut labelled) = (0, 0);
    if let Some(rid) = &rubric {
        let idx = label_index(r.labels(&ctx.project, rid).await?);
        let dim = card.dimension.as_deref();
        let judged = ctx.runs.iter().filter(|run| {
            run_judge(run, &ctx.bench) == judge && run_rubric(run, &ctx.bench) == rubric
        });
        for run in judged.take(MAX_RUNS) {
            runs_read += 1;
            if idx.is_empty() {
                continue;
            }
            for s in r.run_scores(&run.id).await? {
                let Some(l) = label_for(&idx, &s) else {
                    continue;
                };
                labelled += 1;
                let (jv, hv) = (judge_value(&s, dim), label_value(l, dim));
                if (jv >= threshold) != (hv >= threshold) {
                    disagreements.push(Disagreement {
                        run_id: run.id.clone(),
                        started_at: run.started_at,
                        target: model::target_of(run),
                        case: s.case_index.unwrap_or(0),
                        judge: jv,
                        human: hv,
                        label: l.clone(),
                    });
                }
            }
        }
    }
    let foreign = judge != ctx.bench.judge_model || rubric != ctx.bench.rubric_id;
    Ok(JudgePage {
        ctx,
        card,
        series,
        threshold,
        disagreements,
        runs_read,
        labelled,
        foreign,
    })
}

pub(crate) async fn page(r: &Reader, p: &Params) -> UiResult<(String, Html)> {
    let viewer = Viewer::Reader(&r.principal);
    let ctx = match overview::locate(r, &p.pick()).await? {
        Located::Found(c) => *c,
        Located::Empty { index, project } => {
            let (t, m) = respond::empty_app(&index, project.as_deref(), viewer, Page::Judge);
            return Ok((t, m));
        }
    };
    let jp = load(r, ctx, p).await?;
    let body = judge_page_view::render(&jp, p);
    let title = format!("Judge {} · {}", jp.card.judge, jp.ctx.bench.name);
    let chrome = jp.ctx.chrome(Page::Judge, viewer);
    Ok((title, layout::app(&chrome, body)))
}
