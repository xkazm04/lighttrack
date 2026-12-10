//! Judge↔human calibration: agreement metrics that say whether an LLM-as-judge rubric can be
//! *trusted*. Pure and I/O-free — the runner's `calibrate` command feeds it (human, judge) score
//! pairs from a human-labeled set. See docs/BENCHMARK_FRAMEWORK.md §3 (Calibration & reliability).

use serde::{Deserialize, Serialize};

use crate::calibration_trust::{effective_bar, trust_blockers, CalibrationEvidence};

/// One human-labeled calibration case (read from a JSONL/JSON file). `human_score` is the
/// ground-truth overall quality in 0..1 that the judge is measured against; `output` is the
/// already-produced response being judged (calibration is judge-only — it does not generate).
#[derive(Debug, Clone, Deserialize)]
pub struct CalibrationItem {
    pub input: String,
    pub output: String,
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub expected: Option<String>,
    pub human_score: f64,
    /// Optional short label for the case (shown in the per-item table).
    #[serde(default)]
    pub note: Option<String>,
}

/// Judge↔human agreement computed over a set of paired scores.
#[derive(Debug, Clone, Serialize)]
pub struct Agreement {
    pub n: usize,
    /// Pearson correlation of judge vs human scores. 0 if undefined (n<2 or no variance).
    pub pearson: f64,
    /// Mean absolute error, mean(|judge - human|).
    pub mae: f64,
    /// Root-mean-square error.
    pub rmse: f64,
    /// mean(judge) - mean(human): >0 ⇒ the judge is more generous than the human.
    pub bias: f64,
    /// Cohen's κ on the binarized pass/fail decision at `threshold`. `None` when κ is undefined:
    /// no pairs, or one class on either side (expected agreement is 1, so the formula divides by
    /// zero). Undefined is neither perfect (1.0) nor chance (0.0) — see [`Agreement::degenerate`].
    pub cohen_kappa: Option<f64>,
    /// Why κ could not be measured, when `cohen_kappa` is `None`.
    pub degenerate: Option<String>,
    /// Pairs the human passed / the judge passed, so a reader (and the server) can see the class
    /// balance κ rests on.
    pub human_pass: u32,
    pub judge_pass: u32,
    /// Fraction of items where judge and human agree on pass/fail.
    pub agreement_rate: f64,
    pub human_pass_rate: f64,
    pub judge_pass_rate: f64,
    pub threshold: f64,
    /// The bar actually applied: the caller's bar, never below [`KAPPA_BAR_FLOOR`].
    pub kappa_bar: f64,
    /// The full trust rule (`calibration_trust::trust_blockers`): a defined κ ≥ `kappa_bar` over at
    /// least `MIN_TRUST_N` pairs with at least `MIN_CLASS_N` human labels in each class. Never true
    /// when κ is undefined.
    pub trusted: bool,
}

/// Why a set with `human_pass` / `judge_pass` passes out of `n` cannot yield a κ. One class on
/// either side makes expected agreement 1: κ is undefined, so there is nothing to certify.
pub fn degenerate_reason(n: u32, human_pass: u32, judge_pass: u32) -> Option<String> {
    if n == 0 {
        return Some("no pairs were measured".into());
    }
    let side = |name: &str, pass: u32| {
        (pass == 0 || pass >= n).then(|| {
            format!(
                "every {name} label is {}: Cohen's kappa is undefined with one class",
                if pass == 0 { "fail" } else { "pass" }
            )
        })
    };
    side("human", human_pass).or_else(|| side("judge", judge_pass))
}

/// Compute agreement from `(human, judge)` pairs (both in 0..1), binarizing pass/fail at `threshold`
/// and flagging "trusted" when Cohen's κ clears `kappa_bar`.
pub fn agreement(pairs: &[(f64, f64)], threshold: f64, kappa_bar: f64) -> Agreement {
    let n = pairs.len();
    let kappa_bar = effective_bar(kappa_bar);
    if n == 0 {
        return Agreement {
            n: 0,
            pearson: 0.0,
            mae: 0.0,
            rmse: 0.0,
            bias: 0.0,
            cohen_kappa: None,
            degenerate: degenerate_reason(0, 0, 0),
            human_pass: 0,
            judge_pass: 0,
            agreement_rate: 0.0,
            human_pass_rate: 0.0,
            judge_pass_rate: 0.0,
            threshold,
            kappa_bar,
            trusted: false,
        };
    }
    let nf = n as f64;
    let pass = |s: f64| s >= threshold;

    let (mut abs_sum, mut sq_sum, mut hsum, mut jsum) = (0.0, 0.0, 0.0, 0.0);
    let (mut hp, mut jp, mut both_pass, mut both_fail) = (0u32, 0u32, 0u32, 0u32);
    for &(h, j) in pairs {
        abs_sum += (j - h).abs();
        sq_sum += (j - h).powi(2);
        hsum += h;
        jsum += j;
        let (ph, pj) = (pass(h), pass(j));
        hp += ph as u32;
        jp += pj as u32;
        both_pass += (ph && pj) as u32;
        both_fail += (!ph && !pj) as u32;
    }

    let mae = abs_sum / nf;
    let rmse = (sq_sum / nf).sqrt();
    let (hmean, jmean) = (hsum / nf, jsum / nf);
    let bias = jmean - hmean;

    // Pearson correlation.
    let (mut cov, mut vh, mut vj) = (0.0, 0.0, 0.0);
    for &(h, j) in pairs {
        cov += (h - hmean) * (j - jmean);
        vh += (h - hmean).powi(2);
        vj += (j - jmean).powi(2);
    }
    let pearson = if vh > 0.0 && vj > 0.0 {
        cov / (vh.sqrt() * vj.sqrt())
    } else {
        0.0
    };

    // Cohen's κ on the pass/fail labels.
    let po = (both_pass + both_fail) as f64 / nf;
    let (hpr, jpr) = (hp as f64 / nf, jp as f64 / nf);
    let pe = hpr * jpr + (1.0 - hpr) * (1.0 - jpr);
    // One class on either side means κ cannot be measured. It is reported as undefined rather than
    // as 1.0 ("they agree") or 0.0 ("chance"): an all-pass set would otherwise certify any judge.
    let degenerate = degenerate_reason(n as u32, hp, jp);
    let cohen_kappa = match degenerate {
        Some(_) => None,
        None => Some((po - pe) / (1.0 - pe)),
    };

    Agreement {
        n,
        pearson,
        mae,
        rmse,
        bias,
        cohen_kappa,
        degenerate,
        human_pass: hp,
        judge_pass: jp,
        agreement_rate: po,
        human_pass_rate: hpr,
        judge_pass_rate: jpr,
        threshold,
        kappa_bar,
        trusted: trust_blockers(
            n as u32,
            cohen_kappa,
            kappa_bar,
            Some(&CalibrationEvidence::from_counts(n as u32, hp, jp)),
        )
        .is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn perfect_agreement() {
        // Mixed pass/fail, judge mirrors human exactly.
        let a = agreement(&[(0.9, 0.9), (0.2, 0.2), (0.8, 0.8)], 0.7, 0.6);
        assert!(approx(a.cohen_kappa.expect("defined"), 1.0));
        assert!(approx(a.pearson, 1.0));
        assert!(approx(a.mae, 0.0));
        assert!(approx(a.agreement_rate, 1.0));
        // Perfect κ over three pairs is an interval, not a point: trust is not earned at n=3.
        assert!(!a.trusted);
        let mut big = vec![(0.9, 0.9); 15];
        big.extend(vec![(0.2, 0.2); 15]);
        assert!(agreement(&big, 0.7, 0.6).trusted);
    }

    #[test]
    fn total_disagreement() {
        // Judge inverts the human's pass/fail every time.
        let a = agreement(&[(0.9, 0.2), (0.2, 0.9)], 0.7, 0.6);
        assert!(approx(a.cohen_kappa.expect("defined"), -1.0));
        assert!(approx(a.pearson, -1.0));
        assert!(approx(a.agreement_rate, 0.0));
        assert!(!a.trusted);
    }

    #[test]
    fn bias_and_mae() {
        // Judge is consistently 0.2 more generous than the human.
        let a = agreement(&[(0.5, 0.7), (0.6, 0.8), (0.1, 0.3)], 0.7, 0.6);
        assert!(approx(a.bias, 0.2));
        assert!(approx(a.mae, 0.2));
    }

    #[test]
    fn empty_is_untrusted() {
        let a = agreement(&[], 0.7, 0.6);
        assert_eq!(a.n, 0);
        assert!(!a.trusted);
        assert!(a.cohen_kappa.is_none());
    }

    #[test]
    fn an_all_pass_set_cannot_certify() {
        // Both raters pass everything: pe == 1, kappa is undefined - not 1.0.
        let a = agreement(&[(0.9, 0.9), (0.8, 0.95), (0.99, 0.75)], 0.7, 0.6);
        assert!(a.cohen_kappa.is_none() && !a.trusted);
        assert!(a.degenerate.as_deref().unwrap().contains("human"));
        // A judge that passes everything against a mixed human set is degenerate too.
        let a = agreement(&[(0.9, 0.9), (0.2, 0.8), (0.1, 0.9)], 0.7, 0.6);
        assert!(a.cohen_kappa.is_none() && !a.trusted);
        assert!(a.degenerate.as_deref().unwrap().contains("judge"));
        // All-fail on one side likewise.
        let a = agreement(&[(0.1, 0.9), (0.2, 0.1)], 0.7, 0.6);
        assert!(a.cohen_kappa.is_none());
    }

    #[test]
    fn a_single_pair_cannot_certify() {
        // n=1 is necessarily one class on each side.
        let a = agreement(&[(0.9, 0.9)], 0.7, 0.6);
        assert!(a.cohen_kappa.is_none() && !a.trusted);
    }

    #[test]
    fn the_applied_bar_never_drops_below_the_floor() {
        // Judge matches 3 of 4 (kappa 0.5): a caller bar of 0.1 must not certify it.
        let a = agreement(
            &[(0.9, 0.9), (0.9, 0.9), (0.2, 0.2), (0.2, 0.9), (0.9, 0.9)],
            0.7,
            0.1,
        );
        assert!(a.kappa_bar >= 0.6);
        assert!(!a.trusted);
    }

    #[test]
    fn degenerate_reason_from_counts() {
        assert!(degenerate_reason(5, 5, 2).is_some());
        assert!(degenerate_reason(5, 0, 2).is_some());
        assert!(degenerate_reason(5, 2, 5).is_some());
        assert!(degenerate_reason(5, 2, 3).is_none());
        assert!(degenerate_reason(0, 0, 0).is_some());
    }
}
