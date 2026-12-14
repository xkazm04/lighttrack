//! What a paired test could have seen: the smallest true drop it detects at a stated power, and how
//! many cases a smaller drop would need.
//!
//! A `passed` verdict without this reads as "nothing regressed". What it means is "nothing dropped
//! by more than the run could see", and at 36 cases that floor is often ten points. The block is
//! computed from the same per-case deltas and the same per-comparison α the verdict used, both
//! passed in: this module never chooses an α, so a correction applied upstream (Bonferroni over
//! targets today) carries through unchanged.
//!
//! The model is the one the verdict already assumes: the mean of `n` paired deltas is normal with
//! standard error `sd / √n`, tested two-sided at α. A true drop `d` is then detected with
//! probability `power` when `d ≥ (z₁₋α/₂ + z_power) · sd / √n`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::normal::z_quantile;
use super::summary::{Summary, EPS};

/// The power every block is stated at. Fixed for the reason [`super::paired::ALPHA`] is: a knob
/// here is a way to make the detectable drop look smaller.
pub const POWER: f64 = 0.8;

/// The drops a reader plans for: "how many cases would detect 5 pts, or 3".
pub const PLANNING_DROPS: [f64; 2] = [0.05, 0.03];

/// The `significance.power` block of a run report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PowerBlock {
    /// Smallest true mean drop, in score units, the paired test detects with probability `power`.
    pub detectable_drop: f64,
    pub power: f64,
    /// The α the verdict tested at, after its family-wise correction.
    pub alpha_per_comparison: f64,
    /// Sample standard deviation of the per-case deltas.
    pub sd_paired: f64,
    /// Cases the paired test ran over.
    pub paired_cases: usize,
    /// Cases needed to detect each planning drop, keyed by the drop (`"0.05"`). Absent when the
    /// deltas have no spread: there is then nothing to plan against.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cases_for: BTreeMap<String, u64>,
}

/// `z₁₋α/₂ + z_power`: the distance, in standard errors, between "no change" and a drop the test
/// catches `power` of the time.
fn z_sum(alpha: f64, power: f64) -> f64 {
    z_quantile(1.0 - alpha / 2.0) + z_quantile(power)
}

/// The smallest true mean drop a paired test over `n` cases with delta spread `sd` detects at
/// two-sided `alpha` with probability `power`. `None` below two cases, where there is no test.
pub fn detectable_delta(sd: f64, n: usize, alpha: f64, power: f64) -> Option<f64> {
    if n < 2 || !sd.is_finite() || sd < 0.0 {
        return None;
    }
    Some(z_sum(alpha, power) * sd / (n as f64).sqrt())
}

/// Cases a paired test needs to detect a true drop of `delta`. `None` when the question has no
/// answer: no spread, or a non-positive drop.
pub fn cases_for(sd: f64, delta: f64, alpha: f64, power: f64) -> Option<u64> {
    if sd <= EPS || delta <= EPS || !sd.is_finite() {
        return None;
    }
    let n = (z_sum(alpha, power) * sd / delta).powi(2).ceil();
    // Two is the smallest n the test exists for, whatever the arithmetic says.
    Some((n as u64).max(2))
}

impl PowerBlock {
    /// The block for a paired test over these per-case deltas at this per-comparison α.
    pub fn of(deltas: &[f64], alpha: f64) -> Option<PowerBlock> {
        Self::from_sd(Summary::of(deltas).stdev, deltas.len(), alpha)
    }

    /// The same block from a spread measured elsewhere: a plan predicts the next run's floor from
    /// the previous run's `sd_paired` and the case count it intends to run.
    pub fn from_sd(sd: f64, n: usize, alpha: f64) -> Option<PowerBlock> {
        let detectable_drop = detectable_delta(sd, n, alpha, POWER)?;
        let cases_for_map = PLANNING_DROPS
            .iter()
            .filter_map(|d| cases_for(sd, *d, alpha, POWER).map(|n| (format!("{d}"), n)))
            .collect();
        Some(PowerBlock {
            detectable_drop,
            power: POWER,
            alpha_per_comparison: alpha,
            sd_paired: sd,
            paired_cases: n,
            cases_for: cases_for_map,
        })
    }

    /// The block as a report stores it: four decimals on the two measured figures.
    pub fn rounded(mut self) -> PowerBlock {
        let r4 = |x: f64| (x * 1e4).round() / 1e4;
        self.detectable_drop = r4(self.detectable_drop);
        self.sd_paired = r4(self.sd_paired);
        self.alpha_per_comparison = (self.alpha_per_comparison * 1e6).round() / 1e6;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab_fixture::LabFixture;
    use crate::stats::ALPHA;

    /// The Lab fixture's 36 paired deltas, opus minus haiku on the overall score.
    fn fixture_deltas() -> Vec<f64> {
        let f = LabFixture::load();
        f.paired_overall("claude/opus@low", "claude/haiku@low")
    }

    #[test]
    fn golden_on_the_lab_fixture() {
        let deltas = fixture_deltas();
        assert_eq!(deltas.len(), 36);
        let b = PowerBlock::of(&deltas, ALPHA).expect("36 deltas");
        assert!((b.sd_paired - 0.2262).abs() < 5e-4, "sd {}", b.sd_paired);
        assert!(
            (b.detectable_drop - 0.1056).abs() < 5e-5,
            "detectable {}",
            b.detectable_drop
        );
        assert_eq!(b.cases_for.get("0.05"), Some(&161));
        // 447 with the unrounded sd; a rounded sd of 0.226 would say 446.
        assert_eq!(b.cases_for.get("0.03"), Some(&447));
        assert_eq!(b.paired_cases, 36);
        assert_eq!(b.power, 0.8);
        assert_eq!(b.rounded().detectable_drop, 0.1056);
    }

    #[test]
    fn no_spread_detects_everything_and_plans_nothing() {
        let b = PowerBlock::of(&[0.0, 0.0, 0.0], ALPHA).expect("three deltas");
        assert_eq!(b.detectable_drop, 0.0);
        assert!(b.cases_for.is_empty());
        let v = serde_json::to_value(&b).expect("json");
        assert_eq!(v["detectable_drop"], serde_json::json!(0.0));
        assert!(v.get("cases_for").is_none(), "no cases_for key: {v}");
    }

    #[test]
    fn alpha_is_an_argument_and_a_stricter_one_sees_less() {
        let deltas = fixture_deltas();
        let one = PowerBlock::of(&deltas, 0.05).expect("block");
        let four = PowerBlock::of(&deltas, 0.05 / 4.0).expect("block");
        assert!(four.detectable_drop > one.detectable_drop);
        assert_eq!(four.alpha_per_comparison, 0.0125);
        // Fewer than two cases is not a test, so there is no block.
        assert!(PowerBlock::of(&[0.1], 0.05).is_none());
        assert!(cases_for(0.2, 0.0, 0.05, POWER).is_none());
        // More cases than the run had are needed for a drop smaller than the one it detects.
        let need = cases_for(one.sd_paired, one.detectable_drop / 2.0, 0.05, POWER).expect("n");
        assert!(need > 36 * 3 && need <= 36 * 4 + 1, "got {need}");
    }
}
