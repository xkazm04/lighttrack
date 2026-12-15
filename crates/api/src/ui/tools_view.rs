//! The Tools page's markup: a hero naming the eval run the join read, the production window as
//! links, and one table row per tool with both sides and the reading. Plain links throughout, so the
//! page works without JavaScript; htmx only swaps `#app` in place.

use lighttrack_core::time::Timestamp;
use lighttrack_core::{Reading, ToolReportRow, NO_CALL};
use maud::{html, Html};

use super::cells::ratio_cell;
use super::fmt::{self, ABSENT};
use super::params::Params;
use super::states::command;
use super::tools::{Tools, Window};

pub(crate) fn render(v: &Tools) -> Html {
    let c = &v.ctx;
    let now = Timestamp::now();
    let base = Params::for_bench(&c.project, &c.bench.id);
    let rows = v.report.rows.iter();
    let n = rows.filter(|r| r.tool != NO_CALL).count();
    html! {
        section .hero .hero-slim aria-labelledby="page-title" {
            div .hero-main {
                div .hero-eyebrow {
                    span .mono { (c.project) }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { (c.bench.name) }
                }
                h1 #page-title { "Tools" }
                p .hero-meta {
                    span { (n) @if n == 1 { " tool" } @else { " tools" } }
                    span .dot-sep aria-hidden="true" { "·" }
                    span { "production: " (v.window.label()) }
                    span .dot-sep aria-hidden="true" { "·" }
                    @if let Some(run) = &v.run {
                        @let href = base.with_run(Some(&run.id)).href();
                        span { "eval: run "
                            a .mono href=(format!("{href}#drill")) title=(run.id) { (fmt::short_id(&run.id)) }
                            ", started "
                            time datetime=(fmt::iso(run.started_at)) title=(fmt::when(run.started_at)) { (fmt::ago(run.started_at, now)) }
                        }
                    } @else {
                        span .muted { "no eval run with cases yet" }
                    }
                }
            }
        }
        section #tools .card aria-labelledby="tools-title" {
            header .card-head {
                h2 #tools-title { "Production beside the eval" }
                span .card-sub { "one row per tool · the eval side counts cases by the tool they expect first" }
            }
            (windows(v, &base))
            @if !v.recorded {
                p .notice .notice-neutral role="note" {
                    "This server's store does not record tool calls, so the production side is empty. "
                    "Tool calls are stored on the SQLite and Postgres backends."
                }
            }
            @if v.report.rows.is_empty() {
                (empty())
            } @else {
                (table(v))
            }
        }
    }
}

fn windows(v: &Tools, base: &Params) -> Html {
    html! {
        nav .tabs aria-label="Production window" {
            @for w in Window::ALL {
                @let href = Params { window: Some(w.key().to_string()), ..base.clone() }.href_at("/ui/tools");
                @let on = v.window == w;
                a .tab.is-on[on] href=(href) hx-get=(href) hx-target="#app" hx-swap="outerHTML"
                    hx-push-url="true" aria-current=[on.then_some("true")] {
                    span { (w.key()) }
                }
            }
        }
    }
}

fn empty() -> Html {
    html! {
        div .runs-empty {
            p { "No tool has been called in this window, and no eval run of this benchmark lists tool cases." }
            p .muted {
                "Start the server with " code { "LIGHTTRACK_URL" } " and an ingest " code { "LIGHTTRACK_KEY" }
                " so its tool calls arrive on " code { "POST /v1/traces" } ", and run its tool-use suite:"
            }
            (command("lt-runner bench --spec evals/mcp/lighttrack.yml"))
        }
    }
}

fn table(v: &Tools) -> Html {
    html! {
        div .table-wrap {
            table .mx {
                caption .sr-only { "Each tool's production calls beside its eval cases" }
                thead {
                    tr {
                        th scope="col" { "Tool" }
                        th scope="col" { "Server" }
                        th scope="col" .r { "Calls" }
                        th scope="col" .r { "Errors" }
                        th scope="col" .r { "Error rate" }
                        th scope="col" .r { "p95" }
                        th scope="col" { "Last seen" }
                        th scope="col" .r .gs { "Eval cases" }
                        th scope="col" { "Eval pass" }
                        th scope="col" .gs { "Reading" }
                    }
                }
                tbody {
                    @for r in &v.report.rows { (row(r)) }
                }
            }
        }
    }
}

fn row(r: &ToolReportRow) -> Html {
    let now = Timestamp::now();
    let p = r.production.as_ref();
    let absent = html! { span .absent { (ABSENT) } };
    html! {
        tr data-tool=(r.tool) {
            th scope="row" .mono { (r.tool) }
            td .mono .muted { @if let Some(p) = p { (p.server) } @else { (absent) } }
            td .r .num { @if let Some(p) = p { (p.calls) } @else { (absent) } }
            td .r .num { @if let Some(p) = p { (p.errors) } @else { (absent) } }
            td .r .num { @if let Some(p) = p { (fmt::pct(p.error_rate)) } @else { (absent) } }
            td .r .num { @match p.and_then(|p| p.p95_ms) { Some(ms) => (fmt::ms(ms)), None => (absent) } }
            td .when {
                @if let Some(p) = p {
                    time datetime=(fmt::iso(p.last_seen)) title=(fmt::when(p.last_seen)) { (fmt::ago(p.last_seen, now)) }
                } @else { (absent) }
            }
            td .r .num .gs { @if let Some(e) = &r.eval { (e.passed) " / " (e.cases) } @else { (absent) } }
            td { (ratio_cell(r.eval.as_ref().map(|e| e.pass_rate), false)) }
            td .gs { (reading(r)) }
        }
    }
}

/// The reading as a tag: red where a side fails, quiet where a side is absent.
fn reading(r: &ToolReportRow) -> Html {
    let k = r.reading();
    html! {
        @match k {
            Reading::Clean => span .tag .tag-rec { (k.label()) },
            Reading::ErrorsInProduction | Reading::FailsEval | Reading::FailsBoth => {
                span .tag .tag-bad { (k.label()) }
            }
            Reading::NegativeCases => {
                span .tag title="Cases that expect the model to call no tool" { (k.label()) }
            }
            Reading::NotCalledInProduction | Reading::NoEvalCase => span .tag { (k.label()) },
        }
    }
}
