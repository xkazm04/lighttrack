//! The endpoint table, split by domain so no one file grows past the repo's size rule.
//!
//! Order matters only for readability: each file is kept in the same order as the corresponding
//! block of `crates/api/src/main.rs::build_router`, so the two read as one list — which is what
//! makes the bijection test's failure message actionable rather than a set difference.

use crate::types::Endpoint;

mod alerts;
mod benchmarks;
mod collective;
mod costs;
mod datasets;
mod jobs;
mod judge_forge;
mod label_sessions;
mod labels;
mod limits;
mod matrices;
mod observability;
mod platform;
mod projects;
mod prompts;
mod relay;
mod revenue;
mod rubrics;
mod scores;
mod tool_calls;
mod use_cases;
// Track residue (M32): appended as one block.
mod outcomes;
mod replays;
// Failure modes (M34): appended as one block.
mod failure_modes;

/// Every group, in router order. A `&[&[Endpoint]]` rather than one flat `const` because a const
/// slice cannot be concatenated at compile time and a 130-row table in one file would break the
/// size rule; [`crate::endpoints`] flattens it for every caller.
pub(crate) const GROUPS: &[&[Endpoint]] = &[
    platform::ENDPOINTS,
    observability::ENDPOINTS,
    tool_calls::ENDPOINTS,
    costs::ENDPOINTS,
    scores::ENDPOINTS,
    datasets::ENDPOINTS,
    labels::ENDPOINTS,
    label_sessions::ENDPOINTS,
    judge_forge::ENDPOINTS,
    rubrics::ENDPOINTS,
    use_cases::ENDPOINTS,
    benchmarks::ENDPOINTS,
    matrices::ENDPOINTS,
    prompts::ENDPOINTS,
    jobs::ENDPOINTS,
    projects::ENDPOINTS,
    limits::ENDPOINTS,
    relay::ENDPOINTS,
    revenue::ENDPOINTS,
    collective::ENDPOINTS,
    alerts::ENDPOINTS,
    // Track residue (M32): appended as one block.
    outcomes::ENDPOINTS,
    replays::ENDPOINTS,
    // Failure modes (M34): appended as one block.
    failure_modes::ENDPOINTS,
];
