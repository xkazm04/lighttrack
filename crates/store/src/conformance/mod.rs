//! Backend-agnostic conformance suite: exercises the full [`Store`] trait and asserts round-trips,
//! so SQLite, Postgres, and Firestore can be held to identical behavior.
//!
//! Each backend crate has an integration test that constructs its store and calls [`run`]. The
//! SQLite (in-memory) test runs in CI always; the Postgres / Firestore tests run only when a test
//! env var points at one. Safe against a **non-empty** database: everything is scoped to a fresh
//! unique project + unique ids, and the inherently-global checks (prices, the job claim) are tolerant.
//!
//! ## The manifest drives the run
//!
//! Sections used to opt out of themselves — a `match` on `Err(Unsupported)` that printed "skipping"
//! and returned `Ok`. That is indistinguishable from a section that was never written, which is how
//! forecast, margin, prompts, collective, `update_project` and the maintenance surfaces went years
//! with no coverage at all. [`driver`] instead walks [`Surface::ALL`] against the backend's
//! [`Capabilities`](crate::Capabilities): a declared surface runs its full semantics, an undeclared
//! one must **refuse every one of its methods** with [`StoreError::Unsupported`]
//! ([`refusals`]). There is no third answer, so a silent empty page cannot pass.

mod admission;
mod alerts;
mod benchmark_matrices;
mod calibration_dims;
mod catalog;
mod collective;
mod contributions;
mod dataset_lineage;
mod devices;
mod driver;
mod events;
mod fixtures;
mod forecast;
mod job_leases;
mod job_lifecycle;
mod jobs;
mod judge_forge;
mod label_sessions;
mod labels;
mod maintenance;
mod margin;
mod margin_policy;
mod pricing;
mod projects;
mod prompts;
mod refusals;
mod relay;
mod relay_lease;
mod revenue;
mod revenue_batch;
mod rollup;
mod rubric_context;
mod schedules;
mod scope_family;
mod score_summary;
mod scores;
mod tenancy;
mod tool_calls;
mod trace_paging;
mod traces;
mod unscored;
mod use_case_evidence;
mod use_cases;
// Track residue (M32): appended as one block.
mod outcome_policies;
mod outcomes;
// Failure modes (M34): appended as one block.
mod failure_modes;
mod trace_tags;

use crate::{Result, Store};

pub use admission::{admission_race_probe, RaceOutcome};

/// Run the full conformance suite against `store` (assumed already schema-initialized by its
/// constructor). Panics on a failed assertion; returns `Err` on a backend error.
pub fn run(store: &dyn Store) -> Result<()> {
    driver::run(store)
}
