//! One case of a run: the summary row (verdict, score, dimensions, the human's word, the answer at a
//! glance) and, opened, the input / answer / judge columns.

use lighttrack_core::{JudgeTrust, Score};
use maud::{html, Html};

use super::answer;
use super::charts;
use super::drill::{Case, Drill};
use super::fmt::{self, ABSENT};
use super::icons;
use super::judge_context;

/// Pass/fail at a glance. From a judge nobody has shown agrees with people, a pass is not painted
/// green: it is the judge's word, not a fact.
pub(crate) fn verdict(pass: Option<bool>, trust: JudgeTrust) -> Html {
    match pass {
        Some(true) if trust != JudgeTrust::Trusted => html! { span .pf .pf-lead { "Pass" } },
        Some(true) => html! { span .pf .pf-pass { (icons::check()) "Pass" } },
        Some(false) => html! { span .pf .pf-fail { (icons::cross()) "Fail" } },
        None => html! { span .pf .pf-none { "—" span .sr-only { "no pass/fail" } } },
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
                (verdict(s.pass, d.trust))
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
                (answer::preview(c.answer().as_ref()))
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
            (judge_panel(&c.score, dims, c.judge_setup.note()))
            (judge_context::panel(c.judge_setup.context.as_deref()))
        }
    }
}

fn input_panel(c: &Case) -> Html {
    html! {
        section .panel {
            h3 { "Input" }
            @match c.event.as_ref().and_then(|e| e.input.as_ref()) {
                Some(v) => { pre .text { (answer::text_of(v)) } }
                None => { p .muted .notstored { "Input not stored for this run." } }
            }
        }
    }
}

fn answer_panel(c: &Case) -> Html {
    html! {
        section .panel {
            h3 { "Candidate answer"
                @if let Some(e) = &c.event { span .muted .panel-sub { (e.model) } }
            }
            (answer::full(c.answer().as_ref()))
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

/// The judge's side of one verdict: each dimension with its reasoning, then the overall reasoning.
/// `setup` is said first: what the rubric kept from the judge, or nothing.
pub(crate) fn judge_panel(s: &Score, dims: &[lighttrack_core::ScoreDim], setup: Html) -> Html {
    let notes = s.detail.as_ref().map(|d| d.notes.as_slice()).unwrap_or(&[]);
    html! {
        section .panel {
            h3 { "Judge" span .muted .panel-sub { (s.scored_by) } }
            (setup)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_is_green_only_from_a_trusted_judge() {
        let green = |t| verdict(Some(true), t).into_string().contains("pf-pass");
        assert!(green(JudgeTrust::Trusted));
        assert!(!green(JudgeTrust::Untrusted));
        assert!(!green(JudgeTrust::Unknown));
        let fail = verdict(Some(false), JudgeTrust::Untrusted).into_string();
        assert!(
            fail.contains("pf-fail"),
            "a fail stays a fail whoever judged it"
        );
    }
}
