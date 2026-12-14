//! Shared significance math: the paired per-case test the CI gate (`lt-runner`) and the web viewer
//! both use, so "this run is worse" means the same thing on a PR comment and on the diff page.
//!
//! Pure transforms only — no I/O, no report vocabulary. What a verdict is *called*, the floor test
//! against `baseline_score`, and the family-wise correction across a run's targets stay in the
//! runner, which composes them from these pieces.
//!
//! - [`summary`] — mean ± stderr, n: the one-vector statistic everything else is built from.
//! - [`normal`] — the standard-normal CDF/quantile and the Bonferroni critical value.
//! - [`cases`] — case identity, and pairing two score vectors by it rather than by position.
//! - [`paired`] — the per-case deltas and the paired z on them.
//! - [`compare`] — two runs compared case by case, as the viewer's diff page prints it.
//! - [`power`] — the smallest drop a paired test could have seen, and the cases a smaller one needs.
//! - [`corrected`] — a pass rate restated from the labels on some of its cells, with an interval.
//! - [`mcnemar`] — the exact test on pass/fail flips (track residue, M32).
//! - [`paired_delta`] — the paired delta anchored to labels or outcomes (track residue, M32).

pub mod cases;
pub mod compare;
pub mod corrected;
pub mod normal;
pub mod paired;
pub mod power;
pub mod summary;
// Track residue (M32): appended as one block.
pub mod mcnemar;
pub mod paired_delta;

pub use cases::{paired_deltas_by_case, values, CaseScore, PairedByCase, Unpairable};
pub use compare::{paired_compare, Direction, PairedComparison};
pub use corrected::{
    corrected_rate, Cell, CorrectedEstimate, CorrectedStatus, MoreLabels, CORRECTED_MIN_LABELS,
};
pub use paired::{paired_deltas, paired_z, ALPHA};
pub use power::{cases_for, detectable_delta, PowerBlock, PLANNING_DROPS, POWER};
pub use summary::{Summary, EPS, Z_95};
// Track residue (M32): appended as one block.
pub use mcnemar::mcnemar_exact_p;
pub use paired_delta::{anchored_paired_delta, AnchorSource, AnchoredDelta};
