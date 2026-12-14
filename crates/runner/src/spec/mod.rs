//! `bench --spec`: a benchmark defined in a checked-in YAML file and upserted through the API, so a
//! CI gate is a file in the repository rather than an id somebody once created by hand.
//!
//! Split by phase: [`parse`] (+[`keys`]) reads the file, [`digest`] names what it measures,
//! [`upsert`] lands it in a project, [`baseline`] seeds and exports the history a paired verdict
//! needs.
//!
//! YAML crate: `serde_norway`, the maintained fork of the archived `serde_yaml` (same serde API,
//! one extra dependency). `serde_yml` was rejected for its advisory (RUSTSEC-2025-0068) and
//! `saphyr` has no serde layer of its own; `serde-saphyr` is pure Rust but pulls a much larger
//! graph for a file this small.

mod baseline;
mod digest;
mod keys;
mod parse;
#[cfg(test)]
mod tests;
mod tools;
#[cfg(test)]
mod tools_tests;
mod upsert;

use lighttrack_core::rubric::RubricDimension;
use lighttrack_core::{BenchTarget, BenchmarkCase};

pub(crate) use baseline::{seed, write_file as write_baseline};
pub(crate) use digest::spec_digest;
pub(crate) use parse::load;
pub(crate) use tools::LoopSettings;
pub(crate) use upsert::upsert;

/// A rubric as the spec gives it: the `POST /v1/projects/:id/rubrics` body.
#[derive(Debug, Clone)]
pub(crate) struct SpecRubric {
    pub(crate) name: Option<String>,
    pub(crate) threshold: f64,
    pub(crate) dimensions: Vec<RubricDimension>,
}

/// A spec with every file read and every target mapped onto the API's types.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedSpec {
    pub(crate) name: String,
    pub(crate) project: String,
    pub(crate) judge: Option<String>,
    pub(crate) rubric: SpecRubric,
    pub(crate) targets: Vec<BenchTarget>,
    pub(crate) cases: Vec<BenchmarkCase>,
    pub(crate) baseline_score: Option<f64>,
    /// `attempts:` and `mutants:` — read by `try` and `spec check`, never part of the digest:
    /// neither changes what a run measures.
    #[allow(dead_code)] // read by `spec check` and `try` (the next milestones)
    pub(crate) loop_settings: LoopSettings,
}

impl ResolvedSpec {
    /// Whether a judge model decides any of this rubric's dimensions.
    pub(crate) fn model_judged(&self) -> bool {
        self.rubric
            .dimensions
            .iter()
            .any(|d| d.kind.is_llm() || d.kind.is_grounding())
    }

    /// The judge the benchmark is stored with: the spec's, else the runner's `--model`.
    pub(crate) fn judge_or<'a>(&'a self, default: &'a str) -> &'a str {
        self.judge.as_deref().unwrap_or(default)
    }

    /// The judge as part of the benchmark's *identity*: `None` when no dimension is model-judged,
    /// so a deterministic spec's digest and reuse do not move with an unrelated `--model` default.
    pub(crate) fn identity_judge<'a>(&'a self, default: &'a str) -> Option<&'a str> {
        self.model_judged().then(|| self.judge_or(default))
    }
}
