//! One case of a run: the summary row (verdict, score, dimensions, the human's word, the answer at a
//! glance) and, opened, the input / answer / judge columns.

use maud::{html, Html};
use serde_json::Value;

use super::charts;
use super::drill::{Case, Drill};
use super::fmt::{self, ABSENT};
use super::icons;

const NOT_STORED: &str = "Answer not stored for this run.";

fn verdict(pass: Option<bool>) -> Html {
    match pass {
        Some(true) => html! { span .pf .pf-pass { (icons::check()) "Pass" } },
        Some(false) => html! { span .pf .pf-fail { (icons::cross()) "Fail" } },
        None => html! { span .pf .pf-none { "—" span .sr-only { "no pass/fail" } } },
    }
}

/// The text a stored `input`/`output` holds: a string as itself, a chat message list as its
/// contents, anything else as pretty JSON.
fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(msgs) if msgs.iter().all(|m| m.get("content").is_some()) => msgs
            .iter()
            .map(|m| {
                let role = m.get("role").and_then(Value::as_str).unwrap_or("message");
                let body = m.get("content").map(text_of).unwrap_or_default();
                format!("[{role}]\n{body}")
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// An answer that is a JSON object (structured output) reads as fields; anything else as text.
fn answer_fields(text: &str) -> Option<Vec<(String, String)>> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let obj = v.as_object()?;
    Some(
        obj.iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.as_str().map_or_else(|| v.to_string(), str::to_string),
                )
            })
            .collect(),
    )
}

fn preview(c: &Case) -> Html {
    let Some(out) = c.event.as_ref().and_then(|e| e.output.as_ref()) else {
        return html! { span .muted .prev { "answer not stored" } };
    };
    let text = text_of(out);
    match answer_fields(&text) {
        Some(fields) => html! {
            span .prev {
                @for (k, v) in fields.iter().filter(|(_, v)| v.len() <= 32).take(3) {
                    span .kvchip { span .muted { (k) } " " (v) }
                }
            }
        },
        None => html! { span .prev .prev-text { (text.chars().take(90).collect::<String>()) } },
    }
}

fn human(c: &Case, d: &Drill) -> Html {
    let Some(h) = c.human_value else {
        return html! { span .absent title="No human label" { (ABSENT) } };
    };
    let ok = h >= d.threshold;
    let disagree = c.disagrees(d.threshold) == Some(true);
    html! {
        span .human title=(format!("Human label {}", fmt::score(h))) {
            (icons::person())
            @if ok { span .ok { "pass" } } @else { span .bad { "fail" } }
            @if disagree { span .disagree { "≠ judge" } }
        }
    }
}

/// One case. `expanded` renders it open with its body inline (a `?case=` link, or no JavaScript);
/// otherwise the body is fetched the first time the case is opened, so a 500-case run does not ship
/// 500 inputs to show 500 summary lines.
pub(crate) fn case(c: &Case, d: &Drill, expanded: bool, body_href: &str) -> Html {
    let s = &c.score;
    let idx = s.case_index.unwrap_or(0);
    let dims = s
        .detail
        .as_ref()
        .map(|x| x.dimensions.as_slice())
        .unwrap_or(&[]);
    let disagree = c.disagrees(d.threshold) == Some(true);
    let lazy = (!expanded).then(|| format!("#case-body-{idx}"));
    html! {
        details .case .is-fail[c.failed()] .is-disagree[disagree] id=(format!("case-{idx}")) open[expanded]
            hx-get=[lazy.as_ref().map(|_| body_href)] hx-trigger=[lazy.as_ref().map(|_| "toggle once")]
            hx-target=[lazy.as_deref()] hx-swap=[lazy.as_ref().map(|_| "outerHTML")] {
            summary .case-sum {
                span .case-i .num { "#" (idx) }
                (verdict(s.pass))
                span .case-score {
                    span .num { (fmt::score(s.value)) }
                    (charts::bar(s.value / s.max.max(f64::EPSILON), None, if c.failed() { "s-fail" } else { "s-mean" }, &format!("score {}", fmt::score(s.value))))
                }
                span .case-dims {
                    @for dm in dims {
                        span .dchip .is-low[dm.value < d.threshold] title=(format!("{} {}", dm.key, fmt::score(dm.value))) {
                            span .muted { (dm.key.replace('_', " ")) } " " span .num { (fmt::score(dm.value)) }
                        }
                    }
                }
                (human(c, d))
                (preview(c))
                span .case-lat .num .muted {
                    @if let Some(ms) = c.event.as_ref().and_then(|e| e.latency_ms) { (fmt::ms(ms)) }
                }
                span .case-chev aria-hidden="true" { (icons::chevron()) }
            }
            @if expanded {
                (body(c))
            } @else {
                div .case-body .is-lazy id=(format!("case-body-{idx}")) {
                    @for _ in 0..3 {
                        div .panel { div .skel .skel-line {} div .skel .skel-block {} }
                    }
                    a .lazy-open href=(format!("{body_href}#case-{idx}")) { "Open this case" }
                }
            }
        }
    }
}

/// The opened case: input, candidate answer (with the human label), and the judge's reasoning.
pub(crate) fn body(c: &Case) -> Html {
    let idx = c.score.case_index.unwrap_or(0);
    let dims = c
        .score
        .detail
        .as_ref()
        .map(|x| x.dimensions.as_slice())
        .unwrap_or(&[]);
    html! {
        div .case-body id=(format!("case-body-{idx}")) {
            (input_panel(c))
            (answer_panel(c))
            (judge_panel(c, dims))
        }
    }
}

fn input_panel(c: &Case) -> Html {
    html! {
        section .panel {
            h3 { "Input" }
            @match c.event.as_ref().and_then(|e| e.input.as_ref()) {
                Some(v) => { pre .text { (text_of(v)) } }
                None => { p .muted .notstored { "Input not stored for this run." } }
            }
        }
    }
}

fn answer_panel(c: &Case) -> Html {
    let out = c
        .event
        .as_ref()
        .and_then(|e| e.output.as_ref())
        .map(text_of);
    html! {
        section .panel {
            h3 { "Candidate answer"
                @if let Some(e) = &c.event { span .muted .panel-sub { (e.model) } }
            }
            @match out.as_deref() {
                None => { p .notstored { (icons::info()) (NOT_STORED) } }
                Some(t) => {
                    @match answer_fields(t) {
                        Some(fields) => {
                            dl .answer {
                                @for (k, v) in &fields { dt { (k) } dd { (v) } }
                            }
                        }
                        None => { pre .text { (t) } }
                    }
                }
            }
            @if let Some(l) = &c.label {
                div .label-box {
                    div .label-head { (icons::person()) strong { "Human label" } span .num { (fmt::score(l.value)) } }
                    p .muted { (l.labeler) }
                    @if let Some(n) = &l.note { p .label-note { (n) } }
                }
            }
        }
    }
}

fn judge_panel(c: &Case, dims: &[lighttrack_core::ScoreDim]) -> Html {
    let s = &c.score;
    let notes = s.detail.as_ref().map(|d| d.notes.as_slice()).unwrap_or(&[]);
    html! {
        section .panel {
            h3 { "Judge" span .muted .panel-sub { (s.scored_by) } }
            @if dims.is_empty() {
                p .muted { "No per-dimension breakdown on this verdict." }
            }
            ul .jdims {
                @for dm in dims {
                    li {
                        div .jdim-head {
                            code { (dm.key) }
                            span .muted .num { "×" (dm.weight) }
                            @if dm.floor_hit { span .tag .tag-bad { "below floor" } }
                            span .grow {}
                            span .num { (fmt::score(dm.value)) }
                        }
                        (charts::bar(dm.value, None, "s-mean", &format!("{} {}", dm.key, fmt::score(dm.value))))
                        @for r in &dm.reasoning { p .reasoning { (r) } }
                    }
                }
            }
            @if let Some(r) = &s.reasoning { p .reasoning .overall { (r) } }
            @for n in notes { p .note .muted { (n) } }
            @if let Some(cost) = s.cost_usd {
                p .muted .judge-cost { "Judge call " (fmt::usd(cost)) }
            }
        }
    }
}
