//! The model matrix: one row per target, grouped columns (judge score, judge dimensions, against
//! the humans, cost & speed), server-side sort with `aria-sort`, the best value per column marked
//! in weight and words, and the whole row a link into its cases.

use lighttrack_core::{BenchmarkMatrix, JudgeTrust};
use maud::{html, Html};
use serde_json::Value;

use super::cells;
use super::icons;
use super::model::{self, Row, Sort, SortKey};
use super::params::Params;

pub(crate) struct MatrixView<'a> {
    pub(crate) rows: &'a [Row],
    pub(crate) matrix: Option<&'a BenchmarkMatrix>,
    pub(crate) trust: JudgeTrust,
    pub(crate) params: &'a Params,
    pub(crate) sort: &'a Sort,
    pub(crate) selected: Option<&'a str>,
}

pub(crate) fn humanize(key: &str) -> String {
    key.trim_end_matches("_accuracy").replace('_', " ")
}

pub(crate) fn render(v: &MatrixView) -> Html {
    let dims = model::dim_keys(v.rows);
    let accs = model::accuracy_keys(v.rows);
    let agree_dim = v
        .rows
        .iter()
        .find_map(|r| r.agreement.as_ref().map(|a| a.dim.clone()));
    let who = v
        .rows
        .iter()
        .find_map(|r| r.agreement.as_ref().map(|a| a.who))
        .unwrap_or("people");
    let live = v.rows.iter().any(|r| !r.finished());
    let truth_cols = accs.len() + usize::from(agree_dim.is_some());
    html! {
        // While any target is still running the matrix re-reads itself every 5 s (quietly: no
        // progress bar), and stops by itself once a render finds every run finished.
        section #matrix .card .matrix aria-labelledby="matrix-title"
            hx-get=[live.then(|| v.params.href())] hx-trigger=[live.then_some("every 5s")]
            hx-target=[live.then_some("this")] hx-swap=[live.then_some("outerHTML")]
            hx-indicator=[live.then_some("#matrix .live")] {
            header .card-head {
                h2 #matrix-title { "Model matrix" }
                span .card-sub { (v.rows.len()) " targets · latest finished run each · select a row for its cases" }
                span .grow {}
                @if live { span .tag .tag-run .live { span .pulse aria-hidden="true" {} "live · refreshing" } }
                @if agree_dim.is_some() {
                    span .legend {
                        span .lg-judge aria-hidden="true" {} "judge"
                        span .lg-human aria-hidden="true" {} (who)
                    }
                }
            }
            (trust_strip(v.trust, "#judge"))
            (recommendation(v.matrix))
            div .table-wrap {
                table .mx {
                    caption .sr-only { "Model matrix, sorted by " (v.sort.key.as_param()) (if v.sort.desc { " descending" } else { " ascending" }) }
                    colgroup { col .c-target; }
                    thead {
                        tr .grp {
                            th colspan="2" {}
                            th .g colspan="2" scope="colgroup" { "Judge score" }
                            @if !dims.is_empty() { th .g colspan=(dims.len()) scope="colgroup" { "Judge dimensions" } }
                            @if truth_cols > 0 { th .g colspan=(truth_cols) scope="colgroup" { "Against " (who) } }
                            th .g colspan="2" scope="colgroup" { "Cost & speed" }
                        }
                        tr {
                            (th(v, SortKey::Target, "Target", "l"))
                            (th(v, SortKey::N, "n", "r"))
                            (th(v, SortKey::Mean, "Mean", "l gs"))
                            (th(v, SortKey::Pass, "Pass rate", "l"))
                            @for (i, d) in dims.iter().enumerate() {
                                (th(v, SortKey::Dim(d.clone()), &humanize(d), if i == 0 { "r gs" } else { "r" }))
                            }
                            @for (i, a) in accs.iter().enumerate() {
                                (th(v, SortKey::Acc(a.clone()), &format!("{} acc.", humanize(a)), if i == 0 { "r gs" } else { "r" }))
                            }
                            @if let Some(d) = &agree_dim {
                                (th(v, SortKey::Agree, &format!("{} · judge / people", humanize(d)), if accs.is_empty() { "l gs" } else { "l" }))
                            }
                            (th(v, SortKey::P50, "p50", "r gs"))
                            (th(v, SortKey::Cost, "Cost", "r"))
                        }
                    }
                    tbody {
                        @for r in v.rows {
                            (row(v, r, &dims, &accs, agree_dim.is_some()))
                        }
                    }
                }
            }
        }
    }
}

fn th(v: &MatrixView, key: SortKey, label: &str, class: &str) -> Html {
    let active = v.sort.key == key;
    let aria = match (active, v.sort.desc) {
        (false, _) => "none",
        (true, true) => "descending",
        (true, false) => "ascending",
    };
    let href = v.params.with_sort(&key, v.sort).href();
    html! {
        th scope="col" class=(class) aria-sort=(aria) {
            a .sort.is-active[active] href=(href) hx-get=(href) hx-target="#matrix" hx-swap="outerHTML"
                hx-push-url="true" {
                span { (label) }
                @if !active { (icons::sort_idle()) }
                @else if v.sort.desc { (icons::arrow_down()) }
                @else { (icons::arrow_up()) }
            }
        }
    }
}

fn row(v: &MatrixView, r: &Row, dims: &[String], accs: &[String], agree: bool) -> Html {
    let selected = v.selected == Some(r.run.id.as_str());
    let href = v.params.with_run(Some(&r.run.id)).href();
    let best = |k: SortKey| -> bool {
        match (k.best(v.rows), k.value(r)) {
            (Some(b), Some(x)) => (b - x).abs() < 1e-9,
            _ => false,
        }
    };
    html! {
        tr .is-selected[selected] .is-running[!r.finished()] aria-current=[selected.then_some("true")]
            data-run=(r.run.id) {
            th scope="row" .tgt {
                a .row-link href=(format!("{href}#drill")) hx-get=(href) hx-target="#drill"
                    hx-swap="outerHTML" hx-push-url="true" data-row-link {
                    (cells::target_name(&r.target))
                }
                span .tags {
                    @if r.recommended { span .tag .tag-rec title="The stored matrix's cheapest-sufficient pick" { "recommended" } }
                    @if r.frontier == Some(true) { span .tag title="On the stored matrix's cost–quality frontier" { "frontier" } }
                    @if !r.finished() { span .tag .tag-run { span .pulse aria-hidden="true" {} "running" } }
                    @if let (Some(prev), Some(p), Some(b)) = (&r.previous, &v.params.project, &v.params.benchmark) {
                        @let diff = Params::for_diff(p, b, prev, &r.run.id).href_at("/ui/diff");
                        a .tag .tag-link href=(diff) hx-get=(diff) hx-target="#app" hx-swap="outerHTML"
                            hx-push-url="true" title="Compare this run with the previous run of the same target" {
                            (icons::compare()) "vs previous"
                        }
                    }
                }
            }
            td .r .num { (r.run.n_cases) }
            td .gs { (cells::score_cell(r.mean, r.ci, best(SortKey::Mean), "s-mean")) }
            td { (cells::ratio_cell(r.pass_rate, best(SortKey::Pass))) }
            @for (i, d) in dims.iter().enumerate() {
                td .r .gs[i == 0] { (cells::heat_cell(r.dims.get(d).copied(), best(SortKey::Dim(d.clone())), false)) }
            }
            @for (i, a) in accs.iter().enumerate() {
                td .r .gs[i == 0] { (cells::heat_cell(r.accuracy.get(a).copied(), best(SortKey::Acc(a.clone())), true)) }
            }
            @if agree {
                td .gs[accs.is_empty()] { (cells::agreement_cell(r.agreement.as_ref(), best(SortKey::Agree))) }
            }
            td .r .num .gs { (cells::latency_cell(r.run.p50_latency_ms, r.run.p95_latency_ms, best(SortKey::P50))) }
            td .r .num { (cells::cost_cell(&r.cost, r.run.n_cases, best(SortKey::Cost))) }
        }
    }
}

/// A ranking from an unproven judge is a hypothesis. Said once, above the table, linked to why.
pub(crate) fn trust_strip(t: JudgeTrust, card: &str) -> Html {
    let (class, icon, text) = match t {
        JudgeTrust::Trusted => return html! {},
        JudgeTrust::Untrusted => (
            "notice notice-crit",
            icons::shield_x(),
            "These scores come from a judge that failed calibration against people. Read the ranking as indicative, not proven.",
        ),
        JudgeTrust::Unknown => (
            "notice notice-neutral",
            icons::shield_unknown(),
            "This judge has never been calibrated against people, so these scores are unverified.",
        ),
    };
    html! {
        p class=(class) { (icon) span { (text) } a href=(card) { "Judge Card" (icons::arrow_right()) } }
    }
}

fn recommendation(m: Option<&BenchmarkMatrix>) -> Html {
    let Some(m) = m else {
        return html! {
            p .rec .rec-none {
                (icons::info())
                span { "No stored comparison matrix for this benchmark, so no cost–quality frontier or "
                    "recommendation. A multi-target " code { "lt-runner bench" } " run writes one." }
            }
        };
    };
    let rec = m.summary.get("recommendation");
    let label = rec.and_then(|r| r.get("label")).and_then(Value::as_str);
    let note = rec
        .and_then(|r| r.get("note"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let excluded: Vec<String> = m
        .summary
        .pointer("/frontier/excluded")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|e| {
            let s = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("?");
            format!("{} ({})", s("label"), s("reason"))
        })
        .collect();
    html! {
        div .rec {
            span .rec-k { "Recommendation" }
            @match label {
                Some(l) => { strong .rec-pick { (l) } }
                None => { span .muted { "none" } }
            }
            @if !note.is_empty() { span .rec-note { "— " (note) } }
            @if !excluded.is_empty() {
                span .rec-ex { "Off the frontier: " (excluded.join("; ")) }
            }
            span .rec-meta .muted { "matrix " (m.status) " · " (m.n_cases) " cases" }
        }
    }
}
