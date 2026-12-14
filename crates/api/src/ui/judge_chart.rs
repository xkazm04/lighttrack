//! κ over time at page scale: one line per (judge, rubric, dimension) key, the trust bar dashed
//! across it, gridlines every 0.2, the first and last dates under the axis. Records are spaced by
//! order, not by time, so a burst of calibrations on one afternoon stays readable. Each point's
//! `<title>` carries its κ, n, date and verdict: the tooltip and the screen-reader text are one.

use lighttrack_core::{effective_bar, CalibrationRecord};
use maud::{html, Html};

use super::fmt;

const W: f64 = 640.0;
const H: f64 = 172.0;
const L: f64 = 34.0;
const R: f64 = 14.0;
const T: f64 = 14.0;
const B: f64 = 26.0;

fn n1(v: f64) -> String {
    format!("{v:.1}")
}

fn y(k: f64) -> f64 {
    T + (H - T - B) * (1.0 - k.clamp(0.0, 1.0))
}

/// `history` oldest first.
pub(crate) fn kappa_timeline(history: &[&CalibrationRecord]) -> Html {
    let n = history.len();
    let bar = history
        .last()
        .map_or(lighttrack_core::calibration_trust::KAPPA_BAR_FLOOR, |r| {
            effective_bar(r.kappa_bar)
        });
    let x = |i: usize| {
        if n <= 1 {
            L + (W - L - R) / 2.0
        } else {
            L + (W - L - R) * i as f64 / (n - 1) as f64
        }
    };
    let path: String = history
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let cmd = if i == 0 { "M" } else { "L" };
            format!("{cmd}{:.1},{:.1}", x(i), y(r.kappa))
        })
        .collect();
    let label = match (history.first(), history.last()) {
        (Some(f), Some(l)) => format!(
            "kappa over {n} calibrations, from {} on {} to {} on {}, against a bar of {bar:.2}",
            fmt::kappa(f.kappa),
            fmt::when(f.created_at),
            fmt::kappa(l.kappa),
            fmt::when(l.created_at)
        ),
        _ => "no calibrations".to_string(),
    };
    html! {
        svg class="jt" viewBox=(format!("0 0 {W} {H}")) width="100%" role="img" aria-label=(label) {
            title { (label) }
            @for g in [0.0_f64, 0.2, 0.4, 0.6, 0.8, 1.0] {
                line class="jt-grid" x1=(L) x2=(W - R) y1=(n1(y(g))) y2=(n1(y(g))) {}
                text class="jt-tick" x=(L - 8.0) y=(n1(y(g) + 3.5)) text-anchor="end" { (format!("{g:.1}")) }
            }
            line class="jt-bar" x1=(L) x2=(W - R) y1=(n1(y(bar))) y2=(n1(y(bar))) {}
            text class="jt-bar-lbl" x=(W - R) y=(n1(y(bar) - 5.0)) text-anchor="end" { "trust bar " (format!("{bar:.2}")) }
            @if n > 1 { path class="jt-line" d=(path) {} }
            @for (i, r) in history.iter().enumerate() {
                circle class=(if r.trusted { "jt-dot is-trusted" } else { "jt-dot" }) cx=(n1(x(i))) cy=(n1(y(r.kappa))) r="5" {
                    title {
                        "κ " (fmt::kappa(r.kappa)) " on " (r.n) " pairs · " (fmt::when(r.created_at))
                        (if r.trusted { " · trusted when measured" } else { " · not trusted when measured" })
                        @if r.kappa < 0.0 { " (negative κ drawn at 0)" }
                    }
                }
            }
            @if let Some(f) = history.first() {
                text class="jt-date" x=(n1(x(0))) y=(H - 6.0) text-anchor=(if n > 1 { "start" } else { "middle" }) { (fmt::when(f.created_at)) }
            }
            @if n > 1 {
                @if let Some(l) = history.last() {
                    text class="jt-date" x=(n1(x(n - 1))) y=(H - 6.0) text-anchor="end" { (fmt::when(l.created_at)) }
                }
            }
        }
    }
}
