//! The diff's cases: one row per case index, A's score beside B's, the change, and whether the
//! verdict flipped. Opening a case reads both answers and both judges' reasoning side by side.

use lighttrack_core::{JudgeTrust, Score};
use maud::{html, Html};

use super::answer::{self, Answer};
use super::case_view::{judge_panel, verdict};
use super::diff::Diff;
use super::fmt::{self, ABSENT};
use super::icons;
use super::params::Params;

pub(crate) struct CasePair {
    pub(crate) idx: u32,
    pub(crate) a: Option<Score>,
    pub(crate) b: Option<Score>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Flip {
    PassToFail,
    FailToPass,
}

impl CasePair {
    pub(crate) fn new(idx: u32) -> Self {
        CasePair {
            idx,
            a: None,
            b: None,
        }
    }
    /// B − A; `None` when the case is in only one run.
    pub(crate) fn delta(&self) -> Option<f64> {
        Some(self.b.as_ref()?.value - self.a.as_ref()?.value)
    }
    pub(crate) fn flip(&self) -> Option<Flip> {
        match (self.a.as_ref()?.pass?, self.b.as_ref()?.pass?) {
            (true, false) => Some(Flip::PassToFail),
            (false, true) => Some(Flip::FailToPass),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum DiffFilter {
    #[default]
    All,
    Flipped,
    Worse,
    Better,
}

impl DiffFilter {
    pub(crate) fn parse(s: Option<&str>) -> Self {
        match s {
            Some("flipped") => DiffFilter::Flipped,
            Some("worse") => DiffFilter::Worse,
            Some("better") => DiffFilter::Better,
            _ => DiffFilter::All,
        }
    }
    fn as_param(self) -> Option<&'static str> {
        match self {
            DiffFilter::All => None,
            DiffFilter::Flipped => Some("flipped"),
            DiffFilter::Worse => Some("worse"),
            DiffFilter::Better => Some("better"),
        }
    }
    pub(crate) fn keeps(self, c: &CasePair) -> bool {
        match self {
            DiffFilter::All => true,
            DiffFilter::Flipped => c.flip().is_some(),
            DiffFilter::Worse => c.delta().is_some_and(|d| d < -1e-9),
            DiffFilter::Better => c.delta().is_some_and(|d| d > 1e-9),
        }
    }
    fn empty_text(self) -> &'static str {
        match self {
            DiffFilter::All => "Neither run has stored verdicts with a case index.",
            DiffFilter::Flipped => "No case changed between pass and fail.",
            DiffFilter::Worse => "No case scored lower in B.",
            DiffFilter::Better => "No case scored higher in B.",
        }
    }
}

/// The `#diff-cases` region. `open` is one case rendered expanded with its body (a `?case=` link,
/// or no JavaScript).
pub(crate) fn render(d: &Diff, open: Option<&(u32, Html)>) -> Html {
    let base = d.params();
    let trust = d.card.verdict.trust;
    let visible: Vec<&CasePair> = d.cases.iter().filter(|c| d.filter.keeps(c)).collect();
    html! {
        section #diff-cases .card .dcases aria-labelledby="dcases-title" {
            header .card-head {
                h2 #dcases-title { "Cases" }
                span .card-sub { "paired by case index · A " (fmt::short_id(&d.a.run.id)) " → B " (fmt::short_id(&d.b.run.id)) }
            }
            nav .tabs aria-label="Filter cases" {
                @for (f, label) in [(DiffFilter::All, "All"), (DiffFilter::Flipped, "Flipped"), (DiffFilter::Worse, "Worse"), (DiffFilter::Better, "Better")] {
                    @let href = Params { filter: f.as_param().map(str::to_string), ..base.clone() }.href_at("/ui/diff");
                    @let on = d.filter == f;
                    a .tab.is-on[on] href=(format!("{href}#diff-cases")) hx-get=(href) hx-target="#diff-cases"
                        hx-swap="outerHTML" hx-push-url="true" aria-current=[on.then_some("true")] {
                        span { (label) }
                        span .tab-n .num { (d.cases.iter().filter(|c| f.keeps(c)).count()) }
                    }
                }
            }
            @if visible.is_empty() {
                p .cases-empty { (d.filter.empty_text()) }
            } @else {
                div .dcase-head aria-hidden="true" {
                    span { "Case" } span { "A" } span {} span { "B" } span { "Δ" } span { "Change" } span { "B's answer" } span {}
                }
                ol .cases {
                    @for c in visible {
                        @let href = Params { filter: d.filter.as_param().map(str::to_string), case: Some(c.idx), ..base.clone() }.href_at("/ui/diff");
                        @let body = open.filter(|(i, _)| *i == c.idx).map(|(_, h)| h);
                        li { (row(c, trust, body, &href)) }
                    }
                }
            }
        }
    }
}

fn score_at(s: Option<&Score>, trust: JudgeTrust) -> Html {
    let Some(s) = s else {
        return html! { span .absent title="Not in this run" { (ABSENT) } };
    };
    html! {
        span .dscore {
            span .num { (fmt::score(s.value)) }
            (pass_mark(s.pass, trust))
        }
    }
}

/// Pass/fail at a glance. From a judge nobody has shown agrees with people, a pass is not painted
/// green: it is the judge's word, not a fact.
fn pass_mark(pass: Option<bool>, trust: JudgeTrust) -> Html {
    match (pass, trust) {
        (Some(true), t) if t != JudgeTrust::Trusted => html! { span .pf .pf-lead { "Pass" } },
        _ => verdict(pass),
    }
}

fn delta(d: Option<f64>) -> Html {
    match d {
        None => html! { span .absent title="The case is in only one run" { (ABSENT) } },
        Some(x) if x.abs() < 1e-9 => html! { span .delta .d-same .num { "0.00" } },
        Some(x) if x > 0.0 => {
            html! { span .delta .d-up .num { (icons::arrow_up()) (fmt::signed(x)) } }
        }
        Some(x) => html! { span .delta .d-down .num { (icons::arrow_down()) (fmt::signed(x)) } },
    }
}

fn flip_mark(c: &CasePair) -> Html {
    match c.flip() {
        Some(Flip::PassToFail) => {
            html! { span .flip .flip-down title="Passed in A, failed in B" { "pass → fail" } }
        }
        Some(Flip::FailToPass) => {
            html! { span .flip .flip-up title="Failed in A, passed in B" { "fail → pass" } }
        }
        None if c.a.is_none() => html! { span .muted .flip-note { "only in B" } },
        None if c.b.is_none() => html! { span .muted .flip-note { "only in A" } },
        None => html! {},
    }
}

fn row(c: &CasePair, trust: JudgeTrust, opened: Option<&Html>, href: &str) -> Html {
    let idx = c.idx;
    let expanded = opened.is_some();
    let lazy = (!expanded).then(|| format!("#dcase-body-{idx}"));
    let b_answer = c.b.as_ref().and_then(|s| answer::resolve(s, None, None));
    html! {
        details .case .dcase .is-flip-down[c.flip() == Some(Flip::PassToFail)] .is-flip-up[c.flip() == Some(Flip::FailToPass)]
            id=(format!("dcase-{idx}")) open[expanded]
            hx-get=[lazy.as_ref().map(|_| href)] hx-trigger=[lazy.as_ref().map(|_| "toggle once")]
            hx-target=[lazy.as_deref()] hx-swap=[lazy.as_ref().map(|_| "outerHTML")] {
            summary .case-sum .dcase-sum {
                span .case-i .num { "#" (idx) }
                (score_at(c.a.as_ref(), trust))
                span .muted aria-hidden="true" { (icons::arrow_right()) }
                (score_at(c.b.as_ref(), trust))
                (delta(c.delta()))
                (flip_mark(c))
                @if c.b.as_ref().is_some_and(|s| s.detail.as_ref().is_some_and(|d| d.candidate.is_some())) {
                    (answer::preview(b_answer.as_ref()))
                } @else {
                    span .prev .muted { "open to read both answers" }
                }
                span .case-chev aria-hidden="true" { (icons::chevron()) }
            }
            @if let Some(b) = opened {
                (b)
            } @else {
                div .dcase-body .is-lazy id=(format!("dcase-body-{idx}")) {
                    @for _ in 0..2 {
                        div .panel { div .skel .skel-line {} div .skel .skel-block {} }
                    }
                    a .lazy-open href=(format!("{href}#dcase-{idx}")) { "Open this case" }
                }
            }
        }
    }
}

/// The opened case: the input once, then A and B as two columns of answer and judge.
pub(crate) fn body(c: &CasePair, input: Option<&str>, answers: &[Option<Answer>; 2]) -> Html {
    html! {
        div .dcase-body id=(format!("dcase-body-{}", c.idx)) {
            section .panel .dinput {
                h3 { "Input" }
                @match input {
                    Some(t) => { pre .text .text-short { (t) } }
                    None => { p .muted .notstored { "Input not stored for this case." } }
                }
            }
            div .dsides {
                @for (i, (label, s)) in [("A · baseline", &c.a), ("B", &c.b)].into_iter().enumerate() {
                    div .dside {
                        div .dside-head { span .ab { (label) } }
                        @match s {
                            None => { p .notstored { (icons::info()) "This case is not in this run." } }
                            Some(s) => {
                                section .panel {
                                    h3 { "Candidate answer" }
                                    (answer::full(answers[i].as_ref()))
                                }
                                @let dims = s.detail.as_ref().map(|x| x.dimensions.as_slice()).unwrap_or(&[]);
                                (judge_panel(s, dims))
                            }
                        }
                    }
                }
            }
        }
    }
}
