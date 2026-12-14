//! The paired per-case test: per-case differences and the one-sample z on them.
//!
//! Why paired: the same cases are judged in both runs, so the per-case *difference* removes
//! between-case variance entirely. An unpaired comparison of two means over hard-and-easy cases is
//! dominated by how hard the cases are; the paired one measures only what changed. That is
//! typically several times more power at the same sample size, which is the difference between
//! "we cannot tell" and a usable gate.
//!
//! "The same cases" is a claim about **identity**, and it is checked as one — see [`super::cases`].
//! The run verdict built on this (floor test, family-wise correction, report vocabulary) is the
//! runner's; this module is only the arithmetic both the gate and the viewer must agree on.

use super::normal::two_sided_p;
use super::summary::{Summary, EPS};

/// Family-wise significance level: the probability that *any* of a run's comparisons produces a
/// false `regressed`. Fixed rather than configurable — a benchmark tool whose confidence level is a
/// knob invites tuning it until the answer is the desired one.
pub const ALPHA: f64 = 0.05;

/// Per-case differences `run[i] − baseline[i]`, paired **by position**.
///
/// This checks the two vectors are the same non-zero **length**, and nothing else. Equal length is
/// not a matching case set: a compare run's per-case vector is compacted past errored cells, so two
/// targets that each failed a different case arrive here the same length and one position out — and
/// differencing two different cases *adds* between-case variance while the paired stderr still says
/// it was removed. This function cannot detect that, so it is correct **only** for callers whose two
/// vectors are built from one collection and are therefore aligned by construction (the reference
/// case is the runner's `calibrate_batch`, which maps `single` and `batched` out of one vector).
///
/// Anything pairing two independently-collected vectors must use
/// [`super::cases::paired_deltas_by_case`], which aligns on the case id.
pub fn paired_deltas(run: &[f64], baseline: &[f64]) -> Option<Vec<f64>> {
    if run.is_empty() || run.len() != baseline.len() {
        return None;
    }
    Some(run.iter().zip(baseline).map(|(a, b)| a - b).collect())
}

/// One-sample z on the per-case deltas: `(mean(Δ), z, two-sided p)` with `z = mean(Δ) / stderr(Δ)`.
/// `None` when there is no spread to test against (`n < 2`).
///
/// A zero stderr with a non-zero mean (every case moved by the same amount) is a *perfectly*
/// consistent change, so it reports an infinite z and p = 0 rather than being discarded.
pub fn paired_z(deltas: &[f64]) -> Option<(f64, f64, f64)> {
    let s = Summary::of(deltas);
    if s.n < 2 {
        return None;
    }
    let z = if s.stderr > 0.0 {
        s.mean / s.stderr
    } else if s.mean.abs() > EPS {
        f64::INFINITY * s.mean.signum()
    } else {
        0.0
    };
    Some((s.mean, z, two_sided_p(z)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() < tol
    }

    /// The position-pairing form checks **length only**, and this pins that it does — including the
    /// hazard, so nobody reads the guard as more than it is. (Was
    /// `paired_deltas_refuses_mismatched_case_sets`, a name that claimed the check this function has
    /// never performed. Renamed and extended: it now also pins that two vectors from DIFFERENT case
    /// sets pair silently here, which is why every caller that collects its two vectors
    /// independently must use `paired_deltas_by_case` instead.)
    #[test]
    fn paired_deltas_pairs_by_position_and_checks_length_only() {
        assert_eq!(
            paired_deltas(&[0.8, 0.9], &[0.7, 0.7]),
            Some(vec![0.8 - 0.7, 0.9 - 0.7])
        );
        assert!(
            paired_deltas(&[0.8, 0.9], &[0.7]).is_none(),
            "different n → no pairing"
        );
        assert!(paired_deltas(&[], &[]).is_none(), "nothing to pair");
        // The hazard, stated as a test: these are cases 2..4 and cases 1..3 of one ladder, so every
        // real per-case difference is zero — and position pairing reports a flat +0.1 anyway.
        let offset = paired_deltas(&[0.2, 0.3, 0.4], &[0.1, 0.2, 0.3]).expect("same length");
        assert!(
            offset.iter().all(|d| near(*d, 0.1, 1e-12)),
            "length is not identity — the position form reports a gap that is purely the offset, \
             which is exactly what the by-case form exists to prevent: {offset:?}"
        );
    }

    #[test]
    fn paired_z_worked_example() {
        // Deltas −0.10, −0.20, −0.30, −0.20 → mean −0.20; deviations +0.10, 0, −0.10, 0
        // → sample var = (0.01 + 0 + 0.01 + 0)/3 = 1/150 → stdev = 0.0816497
        // → stderr = 0.0816497/2 = 0.0408248 → z = −0.20/0.0408248 = −4.89898.
        let (mean, z, p) = paired_z(&[-0.10, -0.20, -0.30, -0.20]).unwrap();
        assert!(near(mean, -0.20, 1e-12));
        assert!(near(z, -4.898_979_5, 1e-6), "got z={z}");
        // Two-sided p at |z| = 4.9 is ~9.6e-7 — far below any per-comparison α we use.
        assert!(p < 1e-5, "got p={p}");
        // n < 2 has no spread to test.
        assert!(paired_z(&[0.1]).is_none());
        // A perfectly consistent shift has zero stderr: that is maximal evidence, not a discard.
        let (mean, z, p) = paired_z(&[-0.1, -0.1, -0.1]).unwrap();
        assert!(
            near(mean, -0.1, 1e-12) && z < -1e6 && p == 0.0,
            "got z={z} p={p}"
        );
        // …and a perfectly consistent *no* change is z = 0, p = 1.
        let (_, z, p) = paired_z(&[0.0, 0.0, 0.0]).unwrap();
        assert!(z == 0.0 && near(p, 1.0, 1e-6));
    }
}
