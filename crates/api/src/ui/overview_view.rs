//! The overview body: the benchmark's hero line with three summary figures, then the matrix and
//! the Judge Card side by side, then the drill-in slot.

use lighttrack_core::time::Timestamp;
use maud::{html, Html};

use super::cells::target_name;
use super::drill::Drill;
use super::fmt;
use super::judge_view;
use super::matrix_view::{self, MatrixView};
use super::model::{Sort, SortKey};
use super::overview::Overview;
use super::params::Params;
use super::{drill_view, layout};

pub(crate) fn matrix(o: &Overview, params: &Params, sort: &Sort) -> Html {
    // Pinned here too, so a sort's region render links to this benchmark like the full page does.
    let params = &params.pinned(&o.project, &o.bench.id);
    matrix_view::render(&MatrixView {
        rows: &o.rows,
        matrix: o.matrix.as_ref(),
        trust: o.card.verdict.trust,
        params,
        sort,
        selected: params.run(),
    })
}

pub(crate) fn render(o: &Overview, params: &Params, sort: &Sort, drill: Option<&Drill>) -> Html {
    let pinned = params.pinned(&o.project, &o.bench.id);
    html! {
        (hero(o))
        // The judge comes first: whether these scores can be believed is read before the scores.
        (judge_view::render(&o.card, &o.project))
        (matrix(o, &pinned, sort))
        @match drill {
            Some(d) => { (drill_view::render(d, &pinned)) }
            None => { (drill_view::placeholder()) }
        }
    }
}

fn hero(o: &Overview) -> Html {
    let now = Timestamp::now();
    let leader = o.rows.iter().filter(|r| r.mean.is_some()).max_by(|a, b| {
        SortKey::Mean
            .value(a)
            .partial_cmp(&SortKey::Mean.value(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let cases = o.rows.iter().map(|r| r.run.n_cases).max().unwrap_or(0);
    let cheapest = o
        .rows
        .iter()
        .filter_map(|r| r.cost_value().map(|c| (r, c)))
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let unpriced = o.rows.iter().filter(|r| r.cost_value().is_none()).count();
    let provenance = o
        .rows
        .first()
        .and_then(|r| r.run.report.get("provenance"))
        .and_then(|v| v.as_str());
    html! {
        section .hero aria-labelledby="bench-title" {
            div .hero-main {
                div .hero-eyebrow {
                    span .mono { (o.project) }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { "benchmark" }
                    @if let Some(p) = provenance { span .tag { (p) } }
                }
                h1 #bench-title { (o.bench.name) }
                p .hero-meta {
                    span { "judged by " span .mono { (o.bench.judge_model) } }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { (o.runs_total) " runs" }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { "last run "
                        time datetime=(fmt::iso(o.last_active)) title=(fmt::when(o.last_active)) { (fmt::ago(o.last_active, now)) }
                    }
                }
            }
            dl .stats {
                div .stat {
                    dt { "Highest mean" }
                    dd {
                        @match leader {
                            Some(r) => { span .stat-v .num { (fmt::score(r.mean.unwrap_or(0.0))) } span .stat-sub { (target_name(&r.target)) } }
                            None => { span .stat-v { (fmt::ABSENT) } }
                        }
                    }
                }
                div .stat {
                    dt { "Lowest run cost" }
                    dd {
                        @match cheapest {
                            Some((r, c)) => { span .stat-v .num { (fmt::usd(c)) } span .stat-sub { (target_name(&r.target)) } }
                            None => { span .stat-v { "unpriced" } }
                        }
                    }
                }
                div .stat {
                    dt { "Cases × targets" }
                    dd {
                        span .stat-v .num { (cases) " × " (o.rows.len()) }
                        span .stat-sub {
                            @if unpriced > 0 { (unpriced) " unpriced" } @else { "latest run each" }
                        }
                    }
                }
            }
        }
    }
}

/// The page title and the switcher's "you are here".
pub(crate) fn chrome<'a>(o: &'a Overview, viewer: layout::Viewer<'a>) -> layout::Chrome<'a> {
    layout::Chrome {
        index: &o.index,
        current: Some((&o.project, &o.bench.id, &o.bench.name)),
        viewer,
        page: super::tabs::Page::Overview,
    }
}
