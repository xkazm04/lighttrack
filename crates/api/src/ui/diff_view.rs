//! The diff page: the two runs, the verdict the paired test gives (and how far to believe it), the
//! per-dimension means, then the cases. The verdict has four strengths, weakest first: not
//! comparable (no direction at all), unpairable or no significant change (neutral), a lead (the
//! test moved but the judge is unproven), and a verdict (a trusted judge, the only green).

use lighttrack_core::stats::{Direction, PairedComparison};
use lighttrack_core::time::Timestamp;
use lighttrack_core::JudgeTrust;
use maud::{html, Html};

use super::cells::target_name;
use super::diff::{Comparable, Diff, Side};
use super::diff_cases;
use super::fmt::{self, ABSENT};
use super::icons;
use super::judge_view::verdict_badge;
use super::overview::Ctx;
use super::params::Params;
use super::status::{self, GOOD};

pub(crate) fn render(d: &Diff, opened: Option<&(u32, Html)>) -> Html {
    let judge = Params::for_bench(&d.ctx.project, &d.ctx.bench.id).href_at("/ui/judge");
    let trust = d.card.verdict.trust;
    html! {
        section .hero .hero-slim aria-labelledby="page-title" {
            div .hero-main {
                div .hero-eyebrow {
                    span .mono { (d.ctx.project) }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { (d.ctx.bench.name) }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { "run diff" }
                }
                h1 #page-title { "A → B" }
            }
        }
        div .dpair {
            (side_card("A", "baseline", &d.a, trust))
            span .dpair-arrow aria-hidden="true" { (icons::arrow_right()) }
            (side_card("B", "compared", &d.b, trust))
        }
        (verdict(&d.cmp, &d.comparable, trust, &judge))
        (dimensions(d))
        (diff_cases::render(d, opened))
    }
}

fn side_card(letter: &str, role: &str, s: &Side, trust: JudgeTrust) -> Html {
    let now = Timestamp::now();
    html! {
        div .card .dside-card {
            div .dside-top {
                span .ab { (letter) } span .muted { (role) }
                span .grow {}
                (status::badge(s.status, trust, &s.run.status))
            }
            div .dside-target { (target_name(&s.target)) }
            p .drill-meta {
                span .mono title=(s.run.id) { "run " (fmt::short_id(&s.run.id)) }
                span .dot-sep aria-hidden="true" { "·" }
                time datetime=(fmt::iso(s.run.started_at)) title=(fmt::when(s.run.started_at)) { (fmt::ago(s.run.started_at, now)) }
                span .dot-sep aria-hidden="true" { "·" }
                span { (s.run.n_cases) " cases" }
            }
            dl .dside-stats {
                div { dt { "Mean" } dd .num { (s.run.mean_score.map_or(ABSENT.to_string(), fmt::score)) } }
                div { dt { "Pass rate" } dd .num { (s.run.pass_rate.map_or(ABSENT.to_string(), fmt::pct)) } }
                div { dt { "Judge" } dd .mono title=(s.judge) { (s.judge) } }
            }
            @if let Some((c, rate, lo, hi)) = s.corrected.as_ref().and_then(|c| Some((c, c.corrected_rate?, c.lo?, c.hi?))) {
                p .drill-meta title="The pass rate above is the judge's. This one is what the human labels on this run's cases support; no gate reads it." {
                    span { "Corrected by labels " strong .num { (fmt::pct(rate)) } }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { "95% " (fmt::pct(lo)) " to " (fmt::pct(hi)) }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { (c.n_labels) " of " (c.n_cells) " cases labelled" }
                }
            }
        }
    }
}

fn p_text(p: f64) -> String {
    if p < 0.001 {
        "< 0.001".into()
    } else {
        format!("{p:.3}")
    }
}

/// The verdict band. Pure over its inputs, so every direction can be rendered and checked without
/// a store (the shared `paired_compare` decides the direction; this decides how strongly to say it).
pub(crate) fn verdict(
    cmp: &PairedComparison,
    comparable: &Comparable,
    trust: JudgeTrust,
    judge_href: &str,
) -> Html {
    if let Comparable::Changed(moved) = comparable {
        return html! {
            section #verdict .card .dverdict .dv-na aria-labelledby="verdict-title" {
                div .dv-main {
                    span .dv-icon aria-hidden="true" { (icons::warn()) }
                    div {
                        h2 #verdict-title { "Not comparable: the judge or rubric changed" }
                        ul .dv-moved { @for m in moved { li .mono { (m) } } }
                        p .muted { "A difference between these runs could come from the instrument rather than the model, so no direction is given. Compare two runs scored by the same judge on the same rubric." }
                    }
                }
            }
        };
    }
    let moved = matches!(cmp.direction, Direction::Better | Direction::Worse);
    let lead = moved && trust != JudgeTrust::Trusted;
    let (class, icon, head) = match cmp.direction {
        Direction::Better if !lead => (
            format!("dv-good {GOOD}"),
            icons::arrow_up(),
            "B is better than A",
        ),
        Direction::Worse if !lead => (
            "dv-bad".to_string(),
            icons::arrow_down(),
            "B is worse than A",
        ),
        Direction::Better => (
            "dv-lead".to_string(),
            icons::arrow_up(),
            "Lead: B looks better than A",
        ),
        Direction::Worse => (
            "dv-lead".to_string(),
            icons::arrow_down(),
            "Lead: B looks worse than A",
        ),
        Direction::NoSignificantChange => (
            "dv-neutral".to_string(),
            icons::info(),
            "No significant change",
        ),
        Direction::Unpairable => (
            "dv-neutral".to_string(),
            icons::info(),
            "Unpairable: no test could run",
        ),
    };
    html! {
        section #verdict class=(format!("card dverdict {class}")) aria-labelledby="verdict-title" {
            div .dv-main {
                span .dv-icon aria-hidden="true" { (icon) }
                div {
                    h2 #verdict-title { (head) }
                    @if lead {
                        p .dv-why {
                            (verdict_badge(trust, "sm"))
                            span { @if trust == JudgeTrust::Untrusted { "The judge failed calibration against people" } @else { "The judge has never been calibrated against people" }
                                ", so the test found a lead, not a verdict. " }
                            a href=(judge_href) { "Judge" (icons::arrow_right()) }
                        }
                    }
                    @if let Some(r) = &cmp.reason { p .muted .dv-reason { (r) } }
                }
            }
            dl .dv-stats {
                div { dt { "Mean Δ (B − A)" } dd .num { (cmp.mean_delta.map_or(ABSENT.to_string(), fmt::signed)) } }
                div { dt { "p (paired, two-sided)" } dd .num { (cmp.p_value.map_or(ABSENT.to_string(), p_text)) } }
                div { dt { "α" } dd .num { (format!("{:.2}", cmp.alpha)) } }
                div { dt { "Paired cases" } dd .num { (cmp.paired_cases) } }
                div { dt { "Dropped" } dd .num { (cmp.dropped) } }
            }
        }
    }
}

fn dimensions(d: &Diff) -> Html {
    let mut keys: Vec<&String> = d.a.dims.keys().chain(d.b.dims.keys()).collect();
    keys.sort();
    keys.dedup();
    if keys.is_empty() {
        return html! {};
    }
    html! {
        section .card .ddims aria-labelledby="ddims-title" {
            header .card-head {
                h2 #ddims-title { "Dimensions" }
                span .card-sub { "mean per judge dimension, over each run's own verdicts" }
            }
            div .table-wrap {
                table .mx .ddims-t {
                    thead { tr {
                        th scope="col" { "Dimension" }
                        th scope="col" .r { "A" }
                        th scope="col" .r { "B" }
                        th scope="col" .r { "Δ" }
                    } }
                    tbody {
                        @for k in keys {
                            @let (a, b) = (d.a.dims.get(k).copied(), d.b.dims.get(k).copied());
                            tr {
                                th scope="row" { (k.replace('_', " ")) }
                                td .r .num { (a.map_or(ABSENT.to_string(), fmt::score)) }
                                td .r .num { (b.map_or(ABSENT.to_string(), fmt::score)) }
                                td .r .num {
                                    @match (a, b) {
                                        (Some(a), Some(b)) => { span .delta .d-up[b - a > 1e-9] .d-down[a - b > 1e-9] { (fmt::signed(b - a)) } }
                                        _ => { span .absent { (ABSENT) } }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Fewer than two runs, or the same run named twice.
pub(crate) fn cannot_compare(ctx: &Ctx, same: bool) -> Html {
    let runs = Params::for_bench(&ctx.project, &ctx.bench.id).href_at("/ui/runs");
    html! {
        section .state aria-labelledby="state-title" {
            div .state-icon aria-hidden="true" { (icons::compare()) }
            h1 #state-title {
                @if same { "Pick two different runs" } @else { "Two runs are needed to compare" }
            }
            p .state-lede {
                @if same { "A and B name the same run. Choose a baseline and a different run to read against it." }
                @else { (ctx.bench.name) " has " (ctx.runs.len()) " run" @if ctx.runs.len() != 1 { "s" } ". A diff pairs two runs case by case; run the benchmark again to have one." }
            }
            a .btn.btn-primary href=(runs) { "Runs" }
        }
    }
}
