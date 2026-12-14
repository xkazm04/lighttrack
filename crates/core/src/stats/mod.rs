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

pub mod cases;
pub mod compare;
pub mod normal;
pub mod paired;
pub mod power;
pub mod summary;

pub use cases::{paired_deltas_by_case, values, CaseScore, PairedByCase, Unpairable};
pub use compare::{paired_compare, Direction, PairedComparison};
pub use paired::{paired_deltas, paired_z, ALPHA};
pub use power::{cases_for, detectable_delta, PowerBlock, PLANNING_DROPS, POWER};
pub use summary::{Summary, EPS, Z_95};
