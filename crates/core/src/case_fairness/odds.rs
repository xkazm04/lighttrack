//! The arithmetic behind a fairness verdict's uncertainty: the exact interval on a pass rate, and
//! what a second run of the same trials would probably say.

use super::PassRateInterval;

/// The exact 95% interval on a pass rate, `None` when nothing finished (or the counts are not a
/// rate at all).
pub fn pass_rate_interval(passes: u32, trials: u32) -> Option<PassRateInterval> {
    if trials == 0 || passes > trials {
        return None;
    }
    const TAIL: f64 = 0.025;
    // P(X <= passes) falls as the rate rises, so each end is where one tail crosses 2.5%.
    let lo = match passes {
        0 => 0.0,
        k => bisect(|p| 1.0 - at_most(k - 1, trials, p) < TAIL),
    };
    let hi = if passes == trials {
        1.0
    } else {
        bisect(|p| at_most(passes, trials, p) > TAIL)
    };
    Some(PassRateInterval { lo, hi })
}

/// The rate at which `below` turns false, for a predicate true up to one point of (0, 1).
fn bisect(below: impl Fn(f64) -> bool) -> f64 {
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        if below(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.0
}

/// `P(X <= k)` for `X ~ Binomial(n, p)`, `0 < p < 1`, summed in log space so a large `n` cannot
/// overflow the coefficient.
fn at_most(k: u32, n: u32, p: f64) -> f64 {
    let (ln_p, ln_q) = (p.ln(), (1.0 - p).ln());
    let mut ln_choose = 0.0;
    let mut total = 0.0;
    for i in 0..=k {
        if i > 0 {
            ln_choose += f64::from(n - i + 1).ln() - f64::from(i).ln();
        }
        total += (ln_choose + f64::from(i) * ln_p + f64::from(n - i) * ln_q).exp();
    }
    total
}

/// The distribution of passes in `n` fresh trials after seeing `k` of `n` pass: a beta-binomial with
/// a uniform prior on the rate. Not a binomial at the observed rate, which would call 0 of 8 a
/// certainty. Built from the ratio of neighbouring terms, in log space, then normalised.
pub(super) fn rerun(k: u32, n: u32) -> Vec<f64> {
    let (kf, nf) = (f64::from(k), f64::from(n));
    let mut ln = vec![0.0];
    for i in 0..n {
        let j = f64::from(i);
        let step = (nf - j).ln() - (j + 1.0).ln() + (j + kf + 1.0).ln() - (nf - j + nf - kf).ln();
        ln.push(ln[i as usize] + step);
    }
    let top = ln.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let weights: Vec<f64> = ln.iter().map(|l| (l - top).exp()).collect();
    let total: f64 = weights.iter().sum();
    weights.iter().map(|w| w / total).collect()
}
