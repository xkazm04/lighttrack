//! Shared significance math: the paired per-case test the CI gate (`lt-runner`) and the web viewer
//! both use, so "this run is worse" means the same thing on a PR comment and on the diff page.

pub mod compare;

pub use compare::{paired_compare, CaseScore, Direction, PairedComparison};
