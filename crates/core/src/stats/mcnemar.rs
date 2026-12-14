//! Exact McNemar test on paired pass/fail verdicts (track residue, M32).
//!
//! Two arms judged on the same cases agree on most of them; the evidence that one arm is worse
//! lives only in the **discordant** pairs — `b` cases that passed before and fail now, `c` that
//! failed before and pass now. Under "the change makes no difference" each discordant pair is a
//! fair coin, so `b ~ Binomial(b + c, ½)` and the two-sided p is the probability of a split at
//! least this lopsided.
//!
//! Exact rather than the χ² approximation because the counts here are small by nature (five
//! flips out of thirty-six requests is a typical replay), which is exactly where the
//! approximation is wrong. It complements the paired z on score deltas and does not replace it:
//! the z reads how far scores moved, this reads only which side of the bar each answer landed.

/// Two-sided exact McNemar p for `b` and `c` discordant pairs.
///
/// `2 · P(X ≤ min(b, c))` for `X ~ Binomial(b + c, ½)`, capped at 1. With no discordant pair
/// there is nothing to test and the p is 1: no evidence of a difference, which is not evidence of
/// none.
pub fn mcnemar_exact_p(b: u32, c: u32) -> f64 {
    let n = b + c;
    if n == 0 {
        return 1.0;
    }
    let k = b.min(c);
    // Sum C(n, i) · ½ⁿ for i in 0..=k, in log space so a large n cannot overflow the coefficient.
    let ln_half_n = f64::from(n) * 0.5_f64.ln();
    let mut ln_choose = 0.0_f64; // ln C(n, 0)
    let mut tail = 0.0_f64;
    for i in 0..=k {
        if i > 0 {
            ln_choose += (f64::from(n - i + 1)).ln() - f64::from(i).ln();
        }
        tail += (ln_choose + ln_half_n).exp();
    }
    (2.0 * tail).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    /// Hand-computed: each value is `2 · Σ C(n, i) / 2ⁿ` over the smaller tail.
    #[test]
    fn matches_hand_computed_binomial_tails() {
        // 5 lost, 0 gained: 2 · (1/32) = 1/16.
        assert!(near(mcnemar_exact_p(5, 0), 0.0625));
        // 1 and 0: 2 · (1/2) = 1 — one flip is no evidence at all.
        assert!(near(mcnemar_exact_p(1, 0), 1.0));
        // 6 and 1: 2 · (C(7,0) + C(7,1)) / 128 = 16/128.
        assert!(near(mcnemar_exact_p(6, 1), 0.125));
        // 10 and 2: 2 · (1 + 12 + 66) / 4096 = 158/4096.
        assert!(near(mcnemar_exact_p(10, 2), 158.0 / 4096.0));
        // 8 and 0: 2 / 256.
        assert!(near(mcnemar_exact_p(8, 0), 2.0 / 256.0));
    }

    #[test]
    fn is_symmetric_capped_and_defined_with_no_discordant_pair() {
        for (b, c) in [(5, 0), (6, 1), (3, 3), (10, 2), (40, 25)] {
            assert!(near(mcnemar_exact_p(b, c), mcnemar_exact_p(c, b)));
            let p = mcnemar_exact_p(b, c);
            assert!((0.0..=1.0).contains(&p), "p({b},{c}) = {p}");
        }
        // An even split is the least surprising outcome there is: the doubled tail exceeds 1.
        assert!(near(mcnemar_exact_p(3, 3), 1.0));
        assert!(near(mcnemar_exact_p(0, 0), 1.0));
    }

    /// The log-space sum stays finite where a factorial would not.
    #[test]
    fn large_counts_do_not_overflow() {
        let p = mcnemar_exact_p(900, 700);
        assert!(p.is_finite() && p > 0.0 && p < 1e-5, "{p}");
    }
}
