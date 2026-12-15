//! The Judge page: the Judge Card band, then κ over time per dimension beside the trust rule checked
//! against the newest record, then every case where this judge and a person disagree, each a link
//! into the overview's drill-in at that case.

use lighttrack_core::time::Timestamp;
use lighttrack_core::{effective_bar, CalibrationRecord, JudgeTrust, MIN_CLASS_N, MIN_TRUST_N};
use maud::{html, Html};

use super::cells::target_name;
use super::fmt;
use super::icons;
use super::judge_chart::kappa_timeline;
use super::judge_page::{JudgePage, MAX_RUNS, OVERALL};
use super::judge_view::{self, verdict_badge};
use super::params::Params;

pub(crate) fn render(j: &JudgePage, p: &Params) -> Html {
    let c = &j.card;
    html! {
        section .hero .hero-slim aria-labelledby="page-title" {
            div .hero-main {
                div .hero-eyebrow {
                    span .mono { (j.ctx.project) }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { (j.ctx.bench.name) }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { "judge" }
                }
                h1 #page-title .mono-title { (c.judge) }
                p .hero-meta {
                    (verdict_badge(c.verdict.trust, "sm"))
                    span { "on " @match (&c.rubric_name, &c.rubric_id) {
                        (Some(n), _) => { (n) }
                        (None, Some(id)) => { span .mono { (fmt::short_id(id)) } }
                        _ => { "freeform verdicts (no rubric)" }
                    } }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { @match &c.dimension { Some(d) => { "dimension " code { (d) } } None => { "the overall verdict" } } }
                }
            }
        }
        @if j.foreign {
            p .notice .notice-neutral {
                (icons::info())
                span { "This is not the judge and rubric " (j.ctx.bench.name) " uses now (" span .mono { (j.ctx.bench.judge_model) } ")." }
                a href=(Params::for_bench(&j.ctx.project, &j.ctx.bench.id).href_at("/ui/judge")) { "Current judge" (icons::arrow_right()) }
            }
        }
        (judge_view::render(c, &j.ctx.project))
        div .jgrid {
            (history(j, p))
            (rule(c.verdict.calibration.as_ref(), c.verdict.trust))
        }
        (disagreements(j))
    }
}

fn dim_label(d: &Option<String>) -> String {
    d.as_ref()
        .map_or_else(|| "overall".to_string(), |d| d.replace('_', " "))
}

fn history(j: &JudgePage, p: &Params) -> Html {
    html! {
        section .card .jhist aria-labelledby="jhist-title" {
            header .card-head {
                h2 #jhist-title { "κ over time" }
                span .card-sub { "every calibration of this judge on this rubric, oldest to newest" }
            }
            @if j.series.is_empty() {
                p .jempty .muted { "No calibration on record for this judge and rubric yet." }
            }
            @for (dim, recs) in &j.series {
                @let on = *dim == j.card.dimension;
                @let refs: Vec<&CalibrationRecord> = recs.iter().collect();
                @let href = Params { dimension: Some(dim.clone().unwrap_or_else(|| OVERALL.to_string())), ..p.pinned(&j.ctx.project, &j.ctx.bench.id) }.href_at("/ui/judge");
                div .jseries .is-on[on] {
                    div .jseries-head {
                        @if on || j.series.len() == 1 {
                            strong { (dim_label(dim)) }
                        } @else {
                            a href=(href) hx-get=(href) hx-target="#app" hx-swap="outerHTML" hx-push-url="true"
                                title="Show the Judge Card for this dimension" { (dim_label(dim)) }
                        }
                        span .muted .num { (recs.len()) " on record" }
                        @if let Some(last) = recs.last() {
                            span .grow {}
                            span .muted { "latest κ " strong .num { (fmt::kappa(last.kappa)) } " on " (last.n) " pairs" }
                            span .muted .jflips title="Items whose verdict flipped between identical re-runs (calibrate --repeat)" { "flips " strong .num { (judge_view::flips(Some(last))) } }
                        }
                    }
                    (kappa_timeline(&refs))
                }
            }
        }
    }
}

fn check(ok: bool, text: Html) -> Html {
    html! {
        li .rule-row .is-ok[ok] {
            @if ok { span .rule-ic .ok { (icons::check()) } span .sr-only { "met: " } }
            @else { span .rule-ic .bad { (icons::cross()) } span .sr-only { "not met: " } }
            span { (text) }
        }
    }
}

/// The trust rule, written out and checked against the record the verdict rests on.
fn rule(rec: Option<&CalibrationRecord>, trust: JudgeTrust) -> Html {
    html! {
        section .card .jrule aria-labelledby="jrule-title" {
            header .card-head { h2 #jrule-title { "The trust rule" } }
            div .jrule-body {
                p { "A judge is " strong { "trusted" } " only when its newest calibration on this rubric (and dimension) shows all of:" }
                @match rec {
                    Some(r) => {
                        @let bar = effective_bar(r.kappa_bar);
                        @let ev = r.evidence.as_ref();
                        ul .rule-list {
                            (check(r.kappa >= bar, html! { "Cohen's κ ≥ the bar: " span .num { (fmt::kappa(r.kappa)) " vs " (format!("{bar:.2}")) } }))
                            (check(r.n >= MIN_TRUST_N, html! { "≥ " (MIN_TRUST_N) " judge/human pairs: " span .num { (r.n) } }))
                            @match ev {
                                Some(e) => { (check(e.human_pass.min(e.human_fail) >= MIN_CLASS_N, html! { "≥ " (MIN_CLASS_N) " human labels of each class: " span .num { (e.human_pass) " pass / " (e.human_fail) " fail" } })) }
                                None => { (check(false, html! { "a reported class balance (≥ " (MIN_CLASS_N) " of each): not reported" })) }
                            }
                        }
                        p .muted .rule-note {
                            "The bar is never below 0.60. "
                            @if r.provenance.as_str() == "server_computed" { "This κ was computed by the server from stored verdicts and labels." }
                            @else { "This κ was posted by a client; the server never saw the pairs." }
                        }
                    }
                    None => {
                        ul .rule-list {
                            (check(false, html! { "κ ≥ the bar (at least 0.60)" }))
                            (check(false, html! { "≥ " (MIN_TRUST_N) " judge/human pairs" }))
                            (check(false, html! { "≥ " (MIN_CLASS_N) " human labels of each class" }))
                        }
                        p .rule-note { strong { "Uncalibrated is not trusted." } " Every verdict this judge gives is a lead until people have labelled cases and the server has measured κ." }
                    }
                }
                @if trust != JudgeTrust::Trusted {
                    p .muted .rule-note { "Until then, run and diff verdicts from this judge are shown as leads, never in green." }
                }
            }
        }
    }
}

fn disagreements(j: &JudgePage) -> Html {
    let now = Timestamp::now();
    html! {
        section .card .jdis aria-labelledby="jdis-title" {
            header .card-head {
                h2 #jdis-title { "Where the judge and people disagree" }
                span .card-sub {
                    (j.disagreements.len()) " of " (j.labelled) " labelled cases · newest " (j.runs_read) " runs by this judge"
                    @if j.runs_read >= MAX_RUNS { " (capped)" }
                    " · split at " span .num { (format!("{:.2}", j.threshold)) }
                }
            }
            @if j.card.rubric_id.is_none() {
                p .jempty .muted { "Human labels are kept per rubric; this judge scores freeform verdicts, so there is nothing to pair." }
            } @else if j.labelled == 0 {
                p .jempty .muted { "No human label matches a verdict of this judge in these runs. Label cases (" code { "lt labels" } ") to see where it disagrees with people." }
            } @else if j.disagreements.is_empty() {
                p .jempty .muted { "The judge and the people agree on every labelled case in these runs." }
            } @else {
                div .table-wrap {
                    table .mx .jdis-t {
                        thead { tr {
                            th scope="col" { "Run" }
                            th scope="col" .r { "Case" }
                            th scope="col" .r { "Judge" }
                            th scope="col" .r { "Person" }
                            th scope="col" { "Labeler · note" }
                            th scope="col" { span .sr-only { "Open" } }
                        } }
                        tbody {
                            @for d in &j.disagreements {
                                @let href = Params { case: Some(d.case), ..Params::for_bench(&j.ctx.project, &j.ctx.bench.id).with_run(Some(&d.run_id)) }.href();
                                tr {
                                    th scope="row" .tgt {
                                        (target_name(&d.target))
                                        span .muted .jdis-when { " · " time datetime=(fmt::iso(d.started_at)) title=(fmt::when(d.started_at)) { (fmt::ago(d.started_at, now)) } }
                                    }
                                    td .r .num { "#" (d.case) }
                                    td .r .num { (fmt::score(d.judge)) " " span .muted { (if d.judge >= j.threshold { "pass" } else { "fail" }) } }
                                    td .r .num { (fmt::score(d.human)) " " span .muted { (if d.human >= j.threshold { "pass" } else { "fail" }) } }
                                    td .jdis-note {
                                        span { (d.label.labeler) }
                                        @if let Some(n) = &d.label.note { span .muted { " · " (n) } }
                                    }
                                    td .acts {
                                        a .btn.btn-ghost.btn-sm href=(format!("{href}#case-{}", d.case)) { "Open case" (icons::arrow_right()) }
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
