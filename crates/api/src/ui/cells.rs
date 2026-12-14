//! Matrix cells. A best value is marked twice — heavier weight and a "best" word for assistive
//! tech — and an absent one is an em dash, never a zero.

use maud::{html, Html};

use super::charts;
use super::fmt::{self, ABSENT};
use super::model::{Agreement, Cost};

fn best_mark(best: bool) -> Html {
    html! {
        @if best {
            span .best-mark title="Best in column" aria-hidden="true" {}
            span .sr-only { " (best)" }
        }
    }
}

/// `claude/haiku@low` as provider · model · effort, the provider carrying a fixed identity colour.
pub(crate) fn target_name(target: &str) -> Html {
    let (provider, rest) = target.split_once('/').unwrap_or(("", target));
    let (model, effort) = rest.split_once('@').unwrap_or((rest, ""));
    let slot = match provider {
        "claude" | "anthropic" => "p1",
        "codex" | "openai" => "p2",
        "gemini" | "google" | "vertex" => "p3",
        "" => "p0",
        _ => "p4",
    };
    html! {
        span .tname {
            span class=(format!("pdot {slot}")) aria-hidden="true" {}
            @if !provider.is_empty() { span .tprov { (provider) "/" } }
            span .tmodel { (model) }
            @if !effort.is_empty() { span .teff { "@" (effort) } }
        }
    }
}

pub(crate) fn score_cell(
    mean: Option<f64>,
    ci: Option<(f64, f64)>,
    best: bool,
    class: &str,
) -> Html {
    let Some(m) = mean else {
        return html! { span .absent { (ABSENT) } };
    };
    let label = match ci {
        Some((lo, hi)) => format!(
            "mean {} (95% CI {}–{})",
            fmt::score(m),
            fmt::score(lo),
            fmt::score(hi)
        ),
        None => format!("mean {}", fmt::score(m)),
    };
    html! {
        span .vbar {
            span .v .num .is-best[best] { (fmt::score(m)) (best_mark(best)) }
            (charts::bar(m, ci, if best { "best" } else { class }, &label))
        }
        @if let Some((lo, hi)) = ci {
            span .ci .num { "± " (fmt::score((hi - lo) / 2.0)) }
        }
    }
}

pub(crate) fn ratio_cell(v: Option<f64>, best: bool) -> Html {
    let Some(x) = v else {
        return html! { span .absent { (ABSENT) } };
    };
    html! {
        span .vbar {
            span .v .num .is-best[best] { (fmt::pct(x)) (best_mark(best)) }
            (charts::bar(x, None, if best { "best" } else { "s-pass" }, &format!("pass rate {}", fmt::pct(x))))
        }
    }
}

/// A 0..1 value on a quiet sequential tint (ten steps, one hue), so a column reads at a glance.
pub(crate) fn heat_cell(v: Option<f64>, best: bool, as_pct: bool) -> Html {
    let Some(x) = v else {
        return html! { span .absent { (ABSENT) } };
    };
    let q = (x.clamp(0.0, 1.0) * 10.0).round() as u8;
    html! {
        span class=(format!("heat q{q}")) {
            span .num .is-best[best] {
                (if as_pct { fmt::pct(x) } else { fmt::score(x) })
                (best_mark(best))
            }
        }
    }
}

pub(crate) fn agreement_cell(a: Option<&Agreement>, best: bool) -> Html {
    let Some(a) = a else {
        return html! { span .absent { (ABSENT) } };
    };
    let diff = a.judge - a.human;
    let label = format!(
        "judge {} vs maintainers {} on {} ({} {})",
        fmt::score(a.judge),
        fmt::score(a.human),
        a.dim.replace('_', " "),
        fmt::signed(diff),
        if diff > 0.0 {
            "judge more lenient"
        } else if diff < 0.0 {
            "judge stricter"
        } else {
            "same"
        }
    );
    html! {
        span .agree {
            (charts::dumbbell(a.judge, a.human, &label))
            span .num .agree-v { (fmt::score(a.judge)) span .muted { " / " } (fmt::score(a.human)) }
            span .num .gap .is-best[best] .gap-pos[diff > 0.005] .gap-neg[diff < -0.005] {
                (fmt::signed(diff)) (best_mark(best))
            }
        }
    }
}

pub(crate) fn latency_cell(p50: Option<u64>, p95: Option<u64>, best: bool) -> Html {
    let Some(v) = p50 else {
        return html! { span .absent { (ABSENT) } };
    };
    let title = match p95 {
        Some(p) => format!("p50 {} · p95 {}", fmt::ms(v), fmt::ms(p)),
        None => format!("p50 {}", fmt::ms(v)),
    };
    html! { span .is-best[best] title=(title) { (fmt::ms(v)) (best_mark(best)) } }
}

pub(crate) fn cost_cell(c: &Cost, n: u32, best: bool) -> Html {
    match c {
        Cost::Unpriced => html! {
            span .unpriced title="No case in this run carried a price. Not $0 — unmeasured. Add the model to the price book to see it." {
                "unpriced"
            }
        },
        Cost::Priced {
            total,
            unpriced_cases,
        } => {
            let per = if n > 0 {
                Some(total / f64::from(n))
            } else {
                None
            };
            let title = match per {
                Some(p) => format!("{} total · {} per case", fmt::usd(*total), fmt::usd(p)),
                None => fmt::usd(*total),
            };
            html! {
                span .is-best[best] title=(title) { (fmt::usd(*total)) (best_mark(best)) }
                @if *unpriced_cases > 0 {
                    span .partial { "+" (unpriced_cases) " unpriced" }
                }
            }
        }
    }
}
