//! A target's pass rate, restated as what a person would have scored it.
//!
//! A run's pass rate is the judge's. Once some of its cells carry a human label, the judge's error
//! on those cells can be measured and taken out of the rate for all of them.
//!
//! **Estimator.** The target's cells are split by the judge's own verdict. Inside each side, the
//! labelled cells give the share a person passes; the corrected rate is those two shares weighted
//! by how many cells each side has. That is the judged rate plus, per side, its share times the
//! mean of (human − judge) over its labelled cells.
//!
//! **Interval.** Adjusted Wald per side, summed. Each side that is only partly labelled gives a
//! *plus-two* share (one phantom pass and one phantom fail) which sets both the centre and the
//! variance of its part, so ten labels that all agree do not claim zero error and an interval near
//! 0 or 1 leans the way the truth can still be. The variance is the survey one, `p(1-p)/(n-1)`
//! with the *finite-population* factor `1 - n/N`, and the quantile is Student's t on the labels
//! that carry uncertainty. A fully labelled side is known and adds no width; the interval always
//! contains the point estimate and never leaves what the unlabelled cells could still make true,
//! so labelling every cell gives the human rate exactly. The plain form (centred on the raw
//! share, normal quantile) covered 91.5% on one fixture target at 24 labels; this one is held to
//! 95% at 12 and at 24 labels by `corrected_tests.rs`.
//!
//! **It reports before it decides.** Under [`CORRECTED_MIN_LABELS`] labels there is no estimate,
//! and a side that has cells and no label gives none either: the estimator would have to assume
//! the judge is right exactly where nobody checked.

use serde::{Deserialize, Serialize};

use super::summary::Z_95;

/// Fewest labels on a target before a corrected rate is reported.
pub const CORRECTED_MIN_LABELS: usize = 10;
/// The half-width the "more labels" forecast aims for.
pub const TARGET_HALF_WIDTH: f64 = 0.05;

/// One cell of a target: what the judge decided, and what a person said if anyone did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub judge_pass: bool,
    pub human_pass: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectedStatus {
    Ok,
    /// Fewer than [`CORRECTED_MIN_LABELS`] labels on this target.
    InsufficientLabels,
    /// A side of the judge has cells and no label.
    StratumUnlabelled,
}

/// About how many more labels would bring the interval inside `half_width`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MoreLabels {
    pub half_width: f64,
    pub labels: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorrectedEstimate {
    pub target: String,
    pub run_id: String,
    pub n_cells: u32,
    pub n_labels: u32,
    /// The judge's pass rate over the target's cells.
    pub judged_rate: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrected_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lo: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hi: Option<f64>,
    pub status: CorrectedStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more_labels_for: Option<MoreLabels>,
}

/// One side of the judge.
#[derive(Default, Clone, Copy)]
struct Side {
    cells: f64,
    labels: f64,
    human_pass: f64,
}

impl Side {
    fn add(&mut self, c: &Cell) {
        self.cells += 1.0;
        if let Some(h) = c.human_pass {
            self.labels += 1.0;
            self.human_pass += f64::from(u8::from(h));
        }
    }

    fn sampled(&self) -> bool {
        self.labels > 0.0 && self.labels < self.cells
    }

    /// The raw share a person passes on this side, times the side's share of `total` cells.
    fn point(&self, total: f64) -> f64 {
        if self.cells == 0.0 {
            return 0.0;
        }
        self.cells / total * (self.human_pass / self.labels)
    }

    /// Centre and variance of this side's part of the interval.
    fn interval_part(&self, total: f64) -> (f64, f64) {
        if !self.sampled() {
            return (self.point(total), 0.0);
        }
        let w = self.cells / total;
        let p = (self.human_pass + 1.0) / (self.labels + 2.0);
        let fpc = 1.0 - self.labels / self.cells;
        let var = p * (1.0 - p) / (self.labels - 1.0).max(1.0) * fpc;
        (w * p, w * w * var)
    }
}

/// The corrected rate of one target's cells. `target` and `run_id` are carried through.
pub fn corrected_rate(target: &str, run_id: &str, cells: &[Cell]) -> CorrectedEstimate {
    let (mut pass, mut fail) = (Side::default(), Side::default());
    for c in cells {
        if c.judge_pass {
            pass.add(c);
        } else {
            fail.add(c);
        }
    }
    let total = pass.cells + fail.cells;
    let labels = pass.labels + fail.labels;
    let mut out = CorrectedEstimate {
        target: target.to_string(),
        run_id: run_id.to_string(),
        n_cells: total as u32,
        n_labels: labels as u32,
        judged_rate: if total > 0.0 { pass.cells / total } else { 0.0 },
        corrected_rate: None,
        lo: None,
        hi: None,
        status: CorrectedStatus::Ok,
        more_labels_for: None,
    };
    if (labels as usize) < CORRECTED_MIN_LABELS {
        out.status = CorrectedStatus::InsufficientLabels;
        return out;
    }
    if [pass, fail]
        .iter()
        .any(|s| s.cells > 0.0 && s.labels == 0.0)
    {
        out.status = CorrectedStatus::StratumUnlabelled;
        return out;
    }
    let rate = pass.point(total) + fail.point(total);
    let (c_pass, v_pass) = pass.interval_part(total);
    let (c_fail, v_fail) = fail.interval_part(total);
    let df: f64 = [pass, fail]
        .iter()
        .filter(|s| s.sampled())
        .map(|s| s.labels - 1.0)
        .sum();
    let half = t_95(df) * (v_pass + v_fail).sqrt();
    // What the unlabelled cells could still make true bounds the rate from both ends.
    let known = (pass.human_pass + fail.human_pass) / total;
    let open = (total - labels) / total;
    let lo = (c_pass + c_fail - half).max(known).min(rate);
    let hi = (c_pass + c_fail + half).min(known + open).max(rate);
    out.corrected_rate = Some(rate);
    out.lo = Some(lo);
    out.hi = Some(hi);
    out.more_labels_for = more_labels((hi - lo) / 2.0, labels, total - labels);
    out
}

/// Two-sided 95% Student's t quantile. Exact to three decimals up to 30 degrees of freedom, the
/// Cornish-Fisher expansion beyond; never below the normal one.
fn t_95(df: f64) -> f64 {
    const T: [f64; 30] = [
        12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.160,
        2.145, 2.131, 2.120, 2.110, 2.101, 2.093, 2.086, 2.080, 2.074, 2.069, 2.064, 2.060, 2.056,
        2.052, 2.048, 2.045, 2.042,
    ];
    if df < 1.0 {
        return Z_95;
    }
    match T.get(df as usize - 1) {
        Some(t) => *t,
        None => Z_95 + (Z_95.powi(3) + Z_95) / (4.0 * df),
    }
}

/// Width goes with `1/√n`; the finite-population factor only helps, so this is a ceiling, and it
/// never asks for more cells than are left to label.
fn more_labels(half: f64, labels: f64, unlabelled: f64) -> Option<MoreLabels> {
    if half <= TARGET_HALF_WIDTH || unlabelled <= 0.0 {
        return None;
    }
    let needed = (labels * ((half / TARGET_HALF_WIDTH).powi(2) - 1.0)).ceil();
    Some(MoreLabels {
        half_width: TARGET_HALF_WIDTH,
        labels: needed.min(unlabelled).max(1.0) as u32,
    })
}

#[cfg(test)]
#[path = "corrected_tests.rs"]
mod tests;
