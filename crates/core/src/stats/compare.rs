//! Two runs of one benchmark compared case by case: STUB committed by the Director so the viewer
//! package can build against the final signature; the stats package replaces the body.

use serde::Serialize;

/// One case's score, keyed by its 1-based case index (`Score.case_index`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaseScore {
    pub case: u32,
    pub score: f64,
}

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
    /// Mean of `b − a` over the paired cases; `None` when nothing paired.
    pub mean_delta: Option<f64>,
    /// Two-sided p of the paired z; `None` when no test ran.
    pub p_value: Option<f64>,
    pub alpha: f64,
    /// Why no test ran, or the subset caveat when some cases were dropped.
    pub reason: Option<String>,
}

/// Compare run `b` against run `a`, pairing by `case`.
pub fn paired_compare(a: &[CaseScore], b: &[CaseScore]) -> PairedComparison {
    let _ = (a, b);
    PairedComparison {
        direction: Direction::Unpairable,
        paired_cases: 0,
        dropped: 0,
        mean_delta: None,
        p_value: None,
        alpha: 0.05,
        reason: Some("paired_compare is a stub".into()),
    }
}
