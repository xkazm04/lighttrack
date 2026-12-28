//! The Judge Card: whether the scores below it can be believed, shown before them. Exactly three
//! verdicts — trusted, untrusted, uncalibrated — each with its own icon, word and colour, so
//! uncalibrated never passes for trust and untrusted always says why.

use lighttrack_core::calibration_trust::KAPPA_BAR_FLOOR;
use lighttrack_core::time::Timestamp;
use lighttrack_core::{
    effective_bar, CalibrationRecord, Decided, JudgeTrust, Repeatability, TrustInterval,
    MIN_CLASS_N, MIN_TRUST_N,
};
use maud::{html, Html};

use super::charts;
use super::fmt;
use super::icons;
use super::judge_baseline;
use super::overview::JudgeCard;
use super::states::command;

pub(crate) fn verdict_class(t: JudgeTrust) -> &'static str {
    match t {
        JudgeTrust::Trusted => "v-trusted",
        JudgeTrust::Untrusted => "v-untrusted",
        JudgeTrust::Unknown => "v-unknown",
    }
}

/// The judge against itself (`calibrate --repeat N`): the share of items whose verdict flipped
/// between identical runs, e.g. `12% (3 runs)`, or `—` when never measured.
pub(crate) fn flips(r: Option<&CalibrationRecord>) -> String {
    match r
        .and_then(|r| r.evidence.as_ref())
        .and_then(|e| e.repeatability)
    {
        Some(Repeatability {
            repeats, flip_rate, ..
        }) => format!("{:.0}% ({repeats} runs)", flip_rate * 100.0),
        None => "\u{2014}".to_string(),
    }
}

pub(crate) fn verdict_badge(t: JudgeTrust, size: &str) -> Html {
    let (icon, word) = match t {
        JudgeTrust::Trusted => (icons::shield_check(), "Trusted"),
        JudgeTrust::Untrusted => (icons::shield_x(), "Untrusted"),
        JudgeTrust::Unknown => (icons::shield_unknown(), "Uncalibrated"),
    };
    html! { span class=(format!("verdict {} {size}", verdict_class(t))) { (icon) span { (word) } } }
}

/// A band of four columns: who the judge is, its κ against the bar (and why it fails), the pairs it
/// was measured on, and the secondary metrics with the κ history.
pub(crate) fn render(c: &JudgeCard, project: &str) -> Html {
    let t = c.verdict.trust;
    let rec = c.verdict.calibration.as_ref();
    html! {
        aside #judge class=(format!("card judge {}", verdict_class(t))) aria-labelledby="judge-title" {
            div .jcol .jcol-id {
                div .judge-head {
                    span .eyebrow { (icons::gavel()) "Judge Card" }
                    (verdict_badge(t, "lg"))
                }
                h2 #judge-title .judge-model title="The judge model, as its verdicts' scored_by reads" { (c.judge) }
                (identity(c, rec))
            }
            @match rec {
                Some(r) => { (measured(c, r)) }
                None => { (uncalibrated(c, project)) }
            }
        }
    }
}

fn identity(c: &JudgeCard, rec: Option<&CalibrationRecord>) -> Html {
    html! {
        dl .kv {
            dt { "Rubric" }
            dd {
                @match (&c.rubric_name, &c.rubric_id) {
                    (Some(n), Some(id)) => { (n) " " span .mono .muted title=(id) { (fmt::short_id(id)) } }
                    (None, Some(id)) => { span .mono title=(id) { (fmt::short_id(id)) } }
                    _ => { span .muted { "freeform (no rubric)" } }
                }
            }
            dt { "Measures" }
            dd { @match &c.dimension { Some(d) => { code { (d) } } None => { "the overall verdict" } } }
            @if let Some(r) = rec {
                dt { "Provenance" }
                dd { (provenance(r)) (label_source_suffix(r)) }
                dt { "Measured" }
                dd { time datetime=(fmt::iso(r.created_at)) title=(fmt::when(r.created_at)) { (fmt::ago(r.created_at, Timestamp::now())) } }
            }
        }
    }
}

/// M32: a record measured against an outcome policy's derived labels says so beside its
/// provenance. Nothing is rendered for a human-sourced record, which is every record unless the
/// server runs with `LIGHTTRACK_OUTCOME_TRUST=gate`.
fn label_source_suffix(r: &CalibrationRecord) -> Html {
    html! {
        @if let Some(src) = &r.label_source {
            " " span .prov .prov-warn title="Measured against labels an outcome policy derived, not labels a person entered" {
                "labels: " code { (src) }
            }
        }
    }
}

fn provenance(r: &CalibrationRecord) -> Html {
    html! {
        @if r.provenance.as_str() == "server_computed" {
            span .prov .prov-ok title="The server paired stored verdicts with stored human labels and computed κ itself" {
                (icons::check()) "server-computed"
            }
        } @else {
            span .prov .prov-warn title="A client computed κ and posted it; the server never saw the pairs" {
                (icons::warn()) "client-claimed"
            }
        }
    }
}

fn measured(c: &JudgeCard, r: &CalibrationRecord) -> Html {
    let t = c.verdict.trust;
    let bar = effective_bar(r.kappa_bar);
    let ev = r.evidence.as_ref();
    html! {
        div .jcol .jcol-kappa {
            div .jcol-title { "Agreement with people" }
            div .kappa-num {
                span .kappa-sym { "κ" }
                span .kappa-v .num { (fmt::kappa(r.kappa)) }
                span .kappa-vs { @if r.kappa >= bar { "≥" } @else { "<" } " bar " span .num { (format!("{bar:.2}")) } }
            }
            (charts::kappa_gauge(Some(r.kappa), bar, verdict_class(t)))
            @if let Some(iv) = &c.verdict.interval { (interval(iv)) }
            (judge_baseline::line(c.baseline.as_ref()))
            @if !c.verdict.reasons.is_empty() {
                ul .reasons aria-label="Why it is not trusted" {
                    @for reason in &c.verdict.reasons {
                        @let (code, text) = reason.split_once(": ").unwrap_or(("", reason.as_str()));
                        li { (icons::cross()) span { (text) } @if !code.is_empty() { code .reason-code { (code) } } }
                    }
                }
            }
        }
        div .jcol .jcol-pairs {
            div .jcol-title { "Measured on" }
            div .pairs-head {
                span .pairs-n .num { (r.n) } span { " judge/human pairs" }
                @if let Some(a) = ev.and_then(|e| e.agreement) {
                    span .grow {}
                    span .muted { "agree on " strong .num { (fmt::pct(a)) } }
                }
            }
            @if let Some(e) = ev {
                (balance_row(icons::person(), "People", e.human_pass, e.human_fail))
                (balance_row(icons::gavel(), "Judge", e.judge_pass, e.judge_fail))
                div .bal-legend { span .sw-pass {} "pass" span .sw-fail {} "fail" }
                @if let Some(b) = e.bias.filter(|b| b.abs() >= 0.005) {
                    p .bias {
                        "Judge scores " strong .num { (fmt::signed(b)) } " "
                        (if b > 0.0 { "above people on average — lenient." } else { "below people on average — strict." })
                    }
                }
            } @else {
                p .muted .bias { "Class balance not reported (a pre-evidence record)." }
            }
        }
        div .jcol .jcol-trend {
            dl .metrics {
                div { dt { "Pearson" } dd .num { (fmt::score(r.pearson)) } }
                div { dt { "MAE" } dd .num { (fmt::score(r.mae)) } }
                div { dt { "RMSE" } dd .num { (fmt::score(r.rmse)) } }
                div title="Items whose verdict flipped between identical re-runs (calibrate --repeat): a κ difference smaller than this is noise" {
                    dt { "Flips" } dd .num { (flips(Some(r))) }
                }
            }
            (history(c, bar))
            @if t != JudgeTrust::Trusted {
                p .rule .muted {
                    "Trusted needs κ ≥ " (format!("{bar:.2}")) " on ≥ " (MIN_TRUST_N) " pairs with ≥ "
                    (MIN_CLASS_N) " of each class."
                }
            }
        }
    }
}

/// The 95% interval on κ, and whether it is entirely on one side of the bar. It qualifies the
/// verdict above it and never replaces it.
fn interval(iv: &TrustInterval) -> Html {
    html! {
        p .bias .kappa-interval title="95% interval on κ, resampled by case. The verdict is decided by the point; the interval says how far the next measurement could move it." {
            "95% interval " span .num { (format!("[{:.2}, {:.2}]", iv.lo, iv.hi)) } " · "
            @match iv.decided {
                Decided::Undecided => {
                    strong { "undecided" }
                    @if let Some(n) = iv.labels_to_decide { ": about " span .num { (n) } " more labels would decide" }
                }
                side => { strong { "decided" } " (" (side.as_str()) ")" }
            }
        }
    }
}

fn balance_row(icon: Html, who: &str, pass: u32, fail: u32) -> Html {
    let label = format!("{who}: {pass} pass, {fail} fail");
    html! {
        div .bal-row {
            span .bal-who { (icon) (who) }
            (charts::balance(pass, fail, &label))
            span .bal-n .num { (pass) span .muted { " / " } (fail) }
        }
    }
}

fn history(c: &JudgeCard, bar: f64) -> Html {
    let pts: Vec<_> = c.history.iter().map(|h| (h.created_at, h.kappa)).collect();
    html! {
        div .hist-wrap {
            div .hist-head { span { "κ history" } span .muted .num { (pts.len()) " on record" } }
            @if pts.len() > 1 {
                (charts::kappa_history(&pts, bar))
            } @else {
                p .muted .hist-none { "One calibration so far — the trend appears after the next." }
            }
        }
    }
}

fn uncalibrated(c: &JudgeCard, project: &str) -> Html {
    let mut cmd = format!(
        "lt judges calibrate --from-labels --judge {} --project {project}",
        c.judge
    );
    if let Some(r) = &c.rubric_id {
        cmd.push_str(&format!(" --rubric-id {r}"));
    }
    html! {
        div .jcol .jcol-kappa {
            div .jcol-title { "Agreement with people" }
            div .kappa-num .kappa-none {
                span .kappa-sym { "κ" }
                span .kappa-v { "not measured" }
            }
            (charts::kappa_gauge(None, KAPPA_BAR_FLOOR, "v-unknown"))
        }
        div .jcol .jcol-wide {
            p .notice .notice-neutral {
                (icons::info())
                span { "Nobody has measured this judge against human labels on this rubric. "
                    strong { "Uncalibrated is not trusted" } ". Label some cases, then have the server compute κ:" }
            }
            (command(&cmd))
        }
    }
}
