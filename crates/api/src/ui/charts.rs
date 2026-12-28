//! Server-rendered inline SVG marks. Geometry rides in SVG attributes and colour in classes, so the
//! page needs no inline `style` (the CSP forbids it) and no client charting code. Every chart
//! carries a `<title>` with its numbers: the hover tooltip and the screen-reader text are one thing.

use lighttrack_core::time::Timestamp;
use maud::{html, Html};

use super::fmt;

fn n1(v: f64) -> String {
    format!("{v:.1}")
}

/// A 0..1 magnitude bar: track, value, optional 95% CI whisker. `class` picks the fill.
pub(crate) fn bar(value: f64, ci: Option<(f64, f64)>, class: &str, label: &str) -> Html {
    const W: f64 = 60.0;
    let x = |v: f64| v.clamp(0.0, 1.0) * W;
    html! {
        svg class="mbar" viewBox=(format!("0 0 {W} 12")) width=(W) height="12" role="img" aria-label=(label) {
            title { (label) }
            rect class="mbar-track" x="0" y="4" width=(W) height="4" rx="2" {}
            rect class=(format!("mbar-val {class}")) x="0" y="4" width=(n1(x(value).max(2.0))) height="4" rx="2" {}
            @if let Some((lo, hi)) = ci {
                g class="mbar-ci" {
                    line x1=(n1(x(lo))) x2=(n1(x(hi))) y1="6" y2="6" {}
                    line x1=(n1(x(lo))) x2=(n1(x(lo))) y1="2" y2="10" {}
                    line x1=(n1(x(hi))) x2=(n1(x(hi))) y1="2" y2="10" {}
                }
            }
        }
    }
}

/// Judge mean vs human mean on one 0..1 axis: a filled dot (judge), a hollow ring (humans), and the
/// gap between them drawn as the line that joins them.
pub(crate) fn dumbbell(judge: f64, human: f64, label: &str) -> Html {
    const W: f64 = 84.0;
    const PAD: f64 = 6.0;
    let x = |v: f64| PAD + v.clamp(0.0, 1.0) * (W - 2.0 * PAD);
    let (xj, xh) = (x(judge), x(human));
    html! {
        svg class="dumb" viewBox=(format!("0 0 {W} 14")) width=(W) height="14" role="img" aria-label=(label) {
            title { (label) }
            line class="dumb-axis" x1=(PAD) x2=(W - PAD) y1="7" y2="7" {}
            line class="dumb-gap" x1=(n1(xj.min(xh))) x2=(n1(xj.max(xh))) y1="7" y2="7" {}
            circle class="dumb-human" cx=(n1(xh)) cy="7" r="3.6" {}
            circle class="dumb-judge" cx=(n1(xj)) cy="7" r="4" {}
        }
    }
}

/// κ on its 0..1 scale with the trust bar as a dashed reference line and the Landis–Koch bands as
/// faint ticks. A negative κ pins to the left edge and the label says so.
pub(crate) fn kappa_gauge(kappa: Option<f64>, bar: f64, verdict_class: &str) -> Html {
    const W: f64 = 320.0;
    const L: f64 = 8.0;
    const R: f64 = 8.0;
    let x = |v: f64| L + v.clamp(0.0, 1.0) * (W - L - R);
    let label = match kappa {
        Some(k) => format!(
            "Cohen's kappa {} against a trust bar of {:.2}",
            fmt::kappa(k),
            bar
        ),
        None => format!("kappa not measured; trust bar {bar:.2}"),
    };
    html! {
        svg class="kg" viewBox=(format!("0 0 {W} 46")) width="100%" preserveAspectRatio="xMidYMid meet" role="img" aria-label=(label) {
            title { (label) }
            rect class="kg-track" x=(L) y="16" width=(W - L - R) height="8" rx="4" {}
            @if let Some(k) = kappa {
                rect class=(format!("kg-val {verdict_class}")) x=(L) y="16" width=(n1((x(k) - L).max(8.0))) height="8" rx="4" {}
                circle class=(format!("kg-dot {verdict_class}")) cx=(n1(x(k))) cy="20" r="6" {}
            }
            line class="kg-bar" x1=(n1(x(bar))) x2=(n1(x(bar))) y1="9" y2="31" {}
            text class="kg-bar-lbl" x=(n1(x(bar))) y="6" text-anchor="middle" { "bar " (format!("{bar:.2}")) }
            @for t in [0.0_f64, 0.2, 0.4, 0.6, 0.8, 1.0] {
                text class="kg-tick" x=(n1(x(t))) y="43" text-anchor=(tick_anchor(t)) { (format!("{t:.1}")) }
            }
        }
    }
}

fn tick_anchor(t: f64) -> &'static str {
    if t <= 0.0 {
        "start"
    } else if t >= 1.0 {
        "end"
    } else {
        "middle"
    }
}

/// A two-segment 100% bar (pass | fail) with the 2px surface gap between the segments.
pub(crate) fn balance(pass: u32, fail: u32, label: &str) -> Html {
    const W: f64 = 200.0;
    let total = f64::from(pass + fail).max(1.0);
    let wp = W * f64::from(pass) / total;
    let gap = if pass > 0 && fail > 0 { 2.0 } else { 0.0 };
    html! {
        svg class="bal" viewBox=(format!("0 0 {W} 8")) width="100%" height="8" preserveAspectRatio="none" role="img" aria-label=(label) {
            title { (label) }
            @if pass > 0 { rect class="bal-pass" x="0" y="0" width=(n1((wp - gap / 2.0).max(1.0))) height="8" rx="2" {} }
            @if fail > 0 { rect class="bal-fail" x=(n1(wp + gap / 2.0)) y="0" width=(n1((W - wp - gap / 2.0).max(1.0))) height="8" rx="2" {} }
        }
    }
}

/// κ over time for one (judge, rubric, dimension) key, with the trust bar as a dashed line.
pub(crate) fn kappa_history(points: &[(Timestamp, f64)], bar: f64) -> Html {
    const W: f64 = 320.0;
    const H: f64 = 64.0;
    const P: f64 = 8.0;
    let n = points.len().max(2) as f64;
    let x = |i: usize| P + (W - 2.0 * P) * i as f64 / (n - 1.0);
    let y = |k: f64| P + (H - 2.0 * P) * (1.0 - k.clamp(0.0, 1.0));
    let path: String = points
        .iter()
        .enumerate()
        .map(|(i, (_, k))| format!("{}{:.1},{:.1}", if i == 0 { "M" } else { "L" }, x(i), y(*k)))
        .collect();
    html! {
        svg class="hist" viewBox=(format!("0 0 {W} {H}")) width="100%" role="img"
            aria-label=(format!("kappa over {} calibrations", points.len())) {
            line class="hist-bar" x1=(P) x2=(W - P) y1=(n1(y(bar))) y2=(n1(y(bar))) {}
            path class="hist-line" d=(path) {}
            @for (i, (t, k)) in points.iter().enumerate() {
                circle class="hist-dot" cx=(n1(x(i))) cy=(n1(y(*k))) r="4" {
                    title { "κ " (fmt::kappa(*k)) " · " (fmt::when(*t)) }
                }
            }
        }
    }
}
