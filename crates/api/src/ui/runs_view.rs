//! The runs list: one row per run, newest first, with two radio columns — A (the baseline) and B —
//! inside a plain GET form, so "compare these two" works as a form submit with or without htmx.

use lighttrack_core::time::Timestamp;
use maud::{html, Html};

use super::cells::{self, target_name};
use super::fmt;
use super::icons;
use super::judge_view::verdict_badge;
use super::matrix_view::trust_strip;
use super::params::Params;
use super::runs::{RunRow, Runs};
use super::states::command;
use super::status;

pub(crate) fn render(v: &Runs) -> Html {
    let c = &v.ctx;
    let now = Timestamp::now();
    let judge_href = Params::for_bench(&c.project, &c.bench.id).href_at("/ui/judge");
    html! {
        section .hero .hero-slim aria-labelledby="page-title" {
            div .hero-main {
                div .hero-eyebrow {
                    span .mono { (c.project) }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { (c.bench.name) }
                }
                h1 #page-title { "Runs" }
                p .hero-meta {
                    span { (c.runs.len()) " runs" }
                    @if let Some(last) = c.runs.first() {
                        span .dot-sep aria-hidden="true" { "·" }
                        span { "last started "
                            time datetime=(fmt::iso(last.started_at)) title=(fmt::when(last.started_at)) { (fmt::ago(last.started_at, now)) }
                        }
                    }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { "judged by " span .mono { (c.bench.judge_model) } }
                }
            }
        }
        (trust_strip(v.bench_trust, &judge_href))
        (table(v))
    }
}

/// The `#runs` region: the compare form and its table. While any run is unfinished it re-reads
/// itself every 5 s, quietly, and stops once a render finds every run done.
pub(crate) fn table(v: &Runs) -> Html {
    let c = &v.ctx;
    let base = Params::for_bench(&c.project, &c.bench.id);
    let live = v.live();
    let me = Params {
        a: v.pair.as_ref().map(|p| p.0.clone()),
        b: v.pair.as_ref().map(|p| p.1.clone()),
        ..base.clone()
    }
    .href_at("/ui/runs");
    html! {
        section #runs .card .runs aria-labelledby="runs-title"
            hx-get=[live.then_some(me.as_str())] hx-trigger=[live.then_some("every 5s")]
            hx-target=[live.then_some("this")] hx-swap=[live.then_some("outerHTML")]
            hx-indicator=[live.then_some("#runs .live")] {
            form .runs-form action="/ui/diff" method="get" hx-get="/ui/diff" hx-target="#app"
                hx-swap="outerHTML" hx-push-url="true" {
                input type="hidden" name="project" value=(c.project);
                input type="hidden" name="benchmark" value=(c.bench.id);
                header .card-head {
                    h2 #runs-title { "Every run" }
                    span .card-sub { "newest first · pick A (baseline) and B, then compare" }
                    span .grow {}
                    @if live { span .tag .tag-run .live { span .pulse aria-hidden="true" {} "live · refreshing" } }
                    @if v.rows.len() >= 2 {
                        button .btn.btn-primary type="submit" data-compare { (icons::compare()) "Compare A → B" }
                    }
                }
                @if v.rows.is_empty() {
                    div .runs-empty {
                        p { "This benchmark has not run yet." }
                        (command(&format!("lt-runner bench --benchmark {}", c.bench.id)))
                    }
                } @else {
                    div .table-wrap {
                        table .mx .runs-t {
                            caption .sr-only { "Runs of " (c.bench.name) ", newest first" }
                            thead {
                                tr {
                                    th scope="col" .pick { abbr title="Baseline run" { "A" } }
                                    th scope="col" .pick { abbr title="Run compared against A" { "B" } }
                                    th scope="col" { "Started" }
                                    th scope="col" { "Target" }
                                    th scope="col" { "Status" }
                                    th scope="col" .r { "n" }
                                    th scope="col" .gs { "Mean" }
                                    th scope="col" { "Pass rate" }
                                    th scope="col" .r .gs { "Cost" }
                                    th scope="col" .r { "p50" }
                                    th scope="col" .gs { "Judge" }
                                    th scope="col" { span .sr-only { "Actions" } }
                                }
                            }
                            tbody {
                                @for r in &v.rows { (row(v, r, &base)) }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn row(v: &Runs, r: &RunRow, base: &Params) -> Html {
    let now = Timestamp::now();
    let id = &r.run.id;
    let (a_on, b_on) = match &v.pair {
        Some((a, b)) => (a == id, b == id),
        None => (false, false),
    };
    let cases = base.with_run(Some(id)).href();
    let mean_ci = r
        .run
        .report
        .get("ci95")
        .and_then(|x| x.as_array())
        .and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)));
    html! {
        tr .is-running[r.run.finished_at.is_none()] data-run=(id) {
            td .pick {
                input type="radio" name="a" value=(id) checked[a_on] id=(format!("ra-{id}")) hx-preserve
                    aria-label=(format!("Baseline A: run {}", fmt::short_id(id)));
            }
            td .pick {
                input type="radio" name="b" value=(id) checked[b_on] id=(format!("rb-{id}")) hx-preserve
                    aria-label=(format!("Compare B: run {}", fmt::short_id(id)));
            }
            td .when {
                time datetime=(fmt::iso(r.run.started_at)) title=(fmt::when(r.run.started_at)) {
                    (fmt::ago(r.run.started_at, now))
                }
                span .mono .muted .rid title=(id) { (fmt::short_id(id)) }
            }
            th scope="row" .tgt {
                a .plain href=(format!("{cases}#drill")) title="Read this run's cases" { (target_name(&r.target)) }
            }
            td { (status::badge(r.status, r.trust, &r.run.status)) }
            td .r .num { (r.run.n_cases) }
            td .gs { (cells::score_cell(r.run.mean_score, mean_ci, false, "s-mean")) }
            td { (cells::ratio_cell(r.run.pass_rate, false)) }
            td .r .num .gs { (cells::cost_cell(&r.cost, r.run.n_cases, false)) }
            td .r .num { (cells::latency_cell(r.run.p50_latency_ms, r.run.p95_latency_ms, false)) }
            td .gs .judge-cell {
                span .mono .jname title=(r.judge) { (r.judge) }
                (verdict_badge(r.trust, "xs"))
            }
            td .acts {
                @if let Some(prev) = &r.previous {
                    @let href = Params { a: Some(prev.clone()), b: Some(id.clone()), ..base.clone() }.href_at("/ui/diff");
                    a .btn.btn-ghost.btn-sm href=(href) hx-get=(href) hx-target="#app" hx-swap="outerHTML"
                        hx-push-url="true" title="Compare with the previous run of this target" {
                        (icons::compare()) "vs previous"
                    }
                }
            }
        }
    }
}
