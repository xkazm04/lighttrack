//! Two runs of one benchmark compared case by case — the answer the web viewer's diff page prints.
//!
//! It is the CI gate's paired test and nothing else: [`paired_deltas_by_case`] to align on case
//! identity, [`paired_z`] on the deltas, judged at [`ALPHA`] two-sided with a family of one. A
//! viewer that ran its own, softer test would let a run read "no change" on the diff page and
//! "regressed" on the PR comment, and the reader would have no way to know which to believe.

use std::collections::BTreeSet;

use serde::Serialize;

use super::cases::{paired_deltas_by_case, CaseScore, Unpairable};
use super::paired::{paired_z, ALPHA};

/// Which way `b` moved relative to `a`, at α = 0.05 two-sided on the paired per-case deltas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Worse,
    Better,
    NoSignificantChange,
    /// No test could run: fewer than two shared cases, or duplicate case ids. `reason` says which.
    Unpairable,
}

/// The evidence behind a [`Direction`], every field reported so a reader can check it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairedComparison {
    pub direction: Direction,
    /// Cases present in both runs: the n the test ran over.
    pub paired_cases: usize,
    /// Cases present in only one run, left out of the test.
    pub dropped: usize,
    /// Mean of `b − a` over the paired cases; `None` when no test ran.
    pub mean_delta: Option<f64>,
    /// Two-sided p of the paired z; `None` when no test ran.
    pub p_value: Option<f64>,
    pub alpha: f64,
    /// Why no test ran, or the subset caveat when some cases were dropped.
    pub reason: Option<String>,
}

/// Compare run `b` against run `a`, pairing by `case`.
pub fn paired_compare(a: &[CaseScore], b: &[CaseScore]) -> PairedComparison {
    let pairing = match paired_deltas_by_case(b, a) {
        Ok(p) => p,
        Err(why) => return unpairable(a, b, why),
    };
    // `paired_deltas_by_case` only returns Ok with two or more deltas, so the z always exists;
    // the fallback keeps that an invariant of the callee rather than a panic here.
    let Some((mean_delta, _z, p)) = paired_z(&pairing.deltas) else {
        return unpairable(a, b, Unpairable::TooFewShared(pairing.retained));
    };
    let direction = if p < ALPHA && mean_delta < 0.0 {
        Direction::Worse
    } else if p < ALPHA && mean_delta > 0.0 {
        Direction::Better
    } else {
        Direction::NoSignificantChange
    };
    PairedComparison {
        direction,
        paired_cases: pairing.retained,
        dropped: pairing.dropped,
        mean_delta: Some(mean_delta),
        p_value: Some(p),
        alpha: ALPHA,
        reason: pairing.is_subset().then(|| pairing.subset_caveat()),
    }
}

/// The refusal, with the counts that can still be stated honestly. A single shared case gets no
/// `mean_delta`: one difference has no spread, and a lone number beside "unpairable" reads as a
/// direction the test never established. Duplicate ids make "which cases pair" unknowable, so they
/// report nothing as paired or dropped.
fn unpairable(a: &[CaseScore], b: &[CaseScore], why: Unpairable) -> PairedComparison {
    let paired_cases = match why {
        Unpairable::TooFewShared(n) => n,
        _ => 0,
    };
    let dropped = match why {
        Unpairable::DuplicateCaseIds => 0,
        _ => {
            let union: BTreeSet<u32> = a.iter().chain(b).map(|c| c.case).collect();
            union.len().saturating_sub(paired_cases)
        }
    };
    PairedComparison {
        direction: Direction::Unpairable,
        paired_cases,
        dropped,
        mean_delta: None,
        p_value: None,
        alpha: ALPHA,
        reason: Some(why.reason()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(scores: &[f64]) -> Vec<CaseScore> {
        scores
            .iter()
            .enumerate()
            .map(|(i, s)| CaseScore::new(i as u32 + 1, *s))
            .collect()
    }

    fn cs(pairs: &[(u32, f64)]) -> Vec<CaseScore> {
        pairs.iter().map(|&(c, s)| CaseScore::new(c, s)).collect()
    }

    const BASE: [f64; 8] = [0.95, 0.90, 0.55, 0.25, 0.85, 0.60, 0.30, 0.90];

    #[test]
    fn a_consistent_drop_is_worse() {
        let b: Vec<f64> = BASE.iter().map(|x| x - 0.08).collect();
        let c = paired_compare(&seq(&BASE), &seq(&b));
        assert_eq!(c.direction, Direction::Worse);
        assert_eq!((c.paired_cases, c.dropped), (8, 0));
        assert!((c.mean_delta.unwrap() + 0.08).abs() < 1e-9);
        assert!(c.p_value.unwrap() < c.alpha);
        assert_eq!(c.alpha, 0.05);
        assert_eq!(c.reason, None, "nothing dropped, nothing to caveat");
    }

    #[test]
    fn a_noisy_but_real_gain_is_better() {
        let a = [0.50, 0.60, 0.40, 0.70, 0.55, 0.65];
        let b = [0.62, 0.69, 0.55, 0.78, 0.66, 0.79];
        let c = paired_compare(&seq(&a), &seq(&b));
        assert_eq!(c.direction, Direction::Better);
        assert!(c.mean_delta.unwrap() > 0.0 && c.p_value.unwrap() < 0.05);
    }

    #[test]
    fn a_gap_flapping_in_sign_is_no_significant_change() {
        let a = [0.80, 0.70, 0.90, 0.60, 0.85];
        let b = [0.79, 0.72, 0.88, 0.61, 0.84];
        let c = paired_compare(&seq(&a), &seq(&b));
        assert_eq!(c.direction, Direction::NoSignificantChange);
        assert!(c.p_value.unwrap() >= 0.05);
        // An identical rerun is the plainest no-change: z = 0, p = 1.
        let same = paired_compare(&seq(&a), &seq(&a));
        assert_eq!(same.direction, Direction::NoSignificantChange);
        assert_eq!(same.mean_delta, Some(0.0));
    }

    #[test]
    fn fewer_than_two_shared_cases_is_unpairable() {
        let c = paired_compare(&cs(&[(1, 0.9), (2, 0.9)]), &cs(&[(2, 0.1), (3, 0.1)]));
        assert_eq!(c.direction, Direction::Unpairable);
        assert_eq!((c.paired_cases, c.dropped), (1, 2));
        assert_eq!((c.mean_delta, c.p_value), (None, None));
        assert_eq!(c.reason, Some(Unpairable::TooFewShared(1).reason()));
        // One case on each side, and nothing at all, are refusals too — never a direction.
        let one = paired_compare(&seq(&[0.9]), &seq(&[0.1]));
        assert_eq!(one.direction, Direction::Unpairable);
        let none = paired_compare(&[], &seq(&[0.1, 0.2]));
        assert_eq!(none.direction, Direction::Unpairable);
        assert_eq!((none.paired_cases, none.dropped), (0, 2));
        assert_eq!(none.reason, Some(Unpairable::Empty.reason()));
        let disjoint = paired_compare(&cs(&[(1, 0.5), (2, 0.5)]), &cs(&[(8, 0.5), (9, 0.5)]));
        assert_eq!(disjoint.reason, Some(Unpairable::Disjoint.reason()));
        assert_eq!((disjoint.paired_cases, disjoint.dropped), (0, 4));
    }

    #[test]
    fn duplicate_case_ids_are_unpairable() {
        let c = paired_compare(
            &cs(&[(1, 0.9), (2, 0.9), (3, 0.9)]),
            &cs(&[(1, 0.1), (1, 0.2), (2, 0.3), (3, 0.3)]),
        );
        assert_eq!(c.direction, Direction::Unpairable);
        assert_eq!((c.paired_cases, c.dropped), (0, 0));
        assert_eq!(c.reason, Some(Unpairable::DuplicateCaseIds.reason()));
    }

    #[test]
    fn a_partial_overlap_reports_what_it_dropped() {
        // a judged 1..6, b judged 3..8: paired on 3..6, cases 1, 2, 7, 8 left out.
        let a = cs(&[(1, 0.9), (2, 0.9), (3, 0.9), (4, 0.8), (5, 0.7), (6, 0.9)]);
        let b = cs(&[(3, 0.5), (4, 0.4), (5, 0.3), (6, 0.5), (7, 0.1), (8, 0.1)]);
        let c = paired_compare(&a, &b);
        assert_eq!(c.direction, Direction::Worse);
        assert_eq!((c.paired_cases, c.dropped), (4, 4));
        let reason = c.reason.expect("a subset must carry its caveat");
        assert!(
            reason.contains("4 case(s) judged by both"),
            "the caveat names the real n: {reason}"
        );
    }

    #[test]
    fn the_wire_shape_is_snake_case() {
        let c = paired_compare(&seq(&[0.5, 0.6]), &seq(&[0.5, 0.6]));
        let v = serde_json::to_value(&c).expect("serializes");
        assert_eq!(v["direction"], "no_significant_change");
        assert_eq!(v["alpha"], 0.05);
        assert!(v["reason"].is_null());
    }
}
