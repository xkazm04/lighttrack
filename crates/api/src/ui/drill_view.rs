//! The drill-in: a run's cases, each a native `<details>` (keyboard-operable with no script) whose
//! summary line is the verdict at a glance and whose body is the input, the candidate answer and
//! the judge's reasoning side by side.

use maud::{html, Html};

use super::case_view;
use super::cells::target_name;
use super::drill::{Drill, Filter};
use super::fmt;
use super::icons;
use super::params::Params;

/// The slot the drill-in fills, before a row is chosen. Same box, so opening one does not shift
/// the page above it.
pub(crate) fn placeholder() -> Html {
    html! {
        section #drill .drill .drill-empty aria-label="Run cases" {
            span .drill-empty-ic aria-hidden="true" { (icons::arrow_right()) }
            p { "Select a target in the matrix to read its cases — the input, the answer it gave, and why the judge scored it." }
        }
    }
}

pub(crate) fn render(d: &Drill, params: &Params) -> Html {
    let close = params.with_run(None).href();
    let tokens = d.run.total_tokens;
    html! {
        section #drill .drill .card aria-labelledby="drill-title" tabindex="-1" {
            header .drill-head {
                div .drill-title-wrap {
                    span .eyebrow { "Cases" }
                    h2 #drill-title { (target_name(&d.target)) }
                    p .drill-meta {
                        span .mono title=(d.run.id) { "run " (fmt::short_id(&d.run.id)) }
                        span .dot-sep aria-hidden="true" { "·" }
                        span { (d.run.n_cases) " cases" }
                        @if let Some(t) = tokens { span .dot-sep aria-hidden="true" { "·" } span { (fmt::tokens(t)) " tokens" } }
                        span .dot-sep aria-hidden="true" { "·" }
                        time datetime=(d.run.started_at.to_rfc3339()) { (fmt::when(d.run.started_at)) }
                        @if let Some(p) = d.run.report.get("provenance").and_then(|v| v.as_str()) {
                            span .tag { (p) }
                        }
                    }
                }
                span .grow {}
                a .btn.btn-ghost.btn-icon href=(close) hx-get=(close) hx-target="#drill" hx-swap="outerHTML"
                    hx-push-url="true" aria-label="Close cases" title="Close (Esc)" data-close-drill {
                    (icons::close())
                }
            }
            (tabs(d, params))
            @if d.filter == Filter::Disagree || d.has_labels() {
                p .drill-note .muted {
                    "Disagreement: the judge's "
                    @match &d.dimension { Some(k) => { code { (k) } } None => { "overall score" } }
                    " and the human label fall on opposite sides of "
                    span .num { (format!("{:.2}", d.threshold)) } "."
                }
            }
            @let visible: Vec<_> = d.visible().collect();
            @if visible.is_empty() {
                p .cases-empty { (empty_text(d.filter)) }
            } @else {
                ol .cases {
                    @for c in visible {
                        @let idx = c.score.case_index.unwrap_or(0);
                        li { (case_view::case(c, d, params.case == Some(idx), &params.with_case(Some(idx)).href())) }
                    }
                }
            }
        }
    }
}

fn tabs(d: &Drill, params: &Params) -> Html {
    let mut filters = vec![(Filter::All, "All"), (Filter::Failed, "Failed")];
    if d.has_labels() {
        filters.push((Filter::Disagree, "Judge ≠ people"));
    }
    html! {
        nav .tabs aria-label="Filter cases" {
            @for (f, label) in filters {
                @let href = params.with_filter(f).href();
                @let on = d.filter == f;
                a .tab.is-on[on] href=(format!("{href}#drill")) hx-get=(href) hx-target="#drill" hx-swap="outerHTML"
                    hx-push-url="true" aria-current=[on.then_some("true")] {
                    span { (label) }
                    span .tab-n .num { (d.count(f)) }
                }
            }
            @if !d.has_labels() {
                span .tabs-note .muted title="No human label is stored for these cases' events or verdicts" {
                    "no human labels for this run"
                }
            }
        }
    }
}

fn empty_text(f: Filter) -> &'static str {
    match f {
        Filter::All => "This run has no stored verdicts.",
        Filter::Failed => "No failed cases in this run.",
        Filter::Disagree => "The judge and the people agree on every labelled case in this run.",
    }
}
