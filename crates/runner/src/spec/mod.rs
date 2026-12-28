//! `bench --spec`: a benchmark defined in a checked-in YAML file and upserted through the API, so a
//! CI gate is a file in the repository rather than an id somebody once created by hand.
//!
//! Split by phase: [`parse`] (+[`keys`], [`case`]) reads the file, [`digest`] names what it
//! measures, [`sources`] fetches the input of a case that names a recorded event, [`upsert`] lands
//! it in a project, [`baseline`] seeds and exports the history a paired verdict needs.
//!
//! YAML crate: `serde_norway`, the maintained fork of the archived `serde_yaml` (same serde API,
//! one extra dependency). `serde_yml` was rejected for its advisory (RUSTSEC-2025-0068) and
//! `saphyr` has no serde layer of its own; `serde-saphyr` is pure Rust but pulls a much larger
//! graph for a file this small.

mod agent;
mod baseline;
mod case;
mod digest;
// Whole-trace judging and failure modes (M34).
pub(crate) mod fairness;
mod keys;
mod parse;
mod sources;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_agent;
#[cfg(test)]
mod tests_cases;
#[cfg(test)]
mod tests_hide_expected;
mod tools;
#[cfg(test)]
mod tools_tests;
mod upsert;

use lighttrack_core::rubric::RubricDimension;
use lighttrack_core::{BenchTarget, BenchmarkCase};

pub(crate) use baseline::{read_file as read_baseline, seed, write_file as write_baseline};
pub(crate) use case::CaseSource;
pub(crate) use digest::{case_digest, catalog_digest, family_digest, spec_digest};
pub(crate) use parse::load;
pub(crate) use sources::{
    case_input, holds_partial, resolve as resolve_sources, sha256_text, unresolved_extra,
    Unresolved,
};
pub(crate) use tools::{read_catalog, Fix, LoopSettings};
pub(crate) use upsert::{find, upsert};

/// A rubric as the spec gives it: the `POST /v1/projects/:id/rubrics` body.
#[derive(Debug, Clone)]
pub(crate) struct SpecRubric {
    pub(crate) name: Option<String>,
    pub(crate) threshold: f64,
    pub(crate) dimensions: Vec<RubricDimension>,
    pub(crate) hide_expected: bool,
}

impl SpecRubric {
    /// Everything but the name: what is posted, digested and compared. `hide_expected` is a key
    /// only when set, so a spec without it digests exactly as it did before the setting existed.
    pub(crate) fn definition(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "threshold": self.threshold,
            "dimensions": self.dimensions,
        });
        if self.hide_expected {
            v["hide_expected"] = serde_json::json!(true);
        }
        v
    }

    /// The `POST /v1/projects/:id/rubrics` body, named after the spec when the rubric is not.
    pub(crate) fn body(&self, spec_name: &str) -> serde_json::Value {
        let mut v = self.definition();
        v["name"] = serde_json::json!(self.name.as_deref().unwrap_or(spec_name));
        v
    }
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
    /// Cases that name a recorded event instead of carrying their input (track residue). Empty
    /// for a spec that names none, and empty again once [`resolve_sources`] has run.
    pub(crate) sources: Vec<CaseSource>,
    /// Regression cases (`fixes:`), which `spec check` holds to a recorded admission. Provenance,
    /// so never part of the digest.
    pub(crate) fixes: Vec<Fix>,
    pub(crate) baseline_score: Option<f64>,
    /// `attempts:` and `mutants:` — read by `try` and `spec check`, never part of the digest:
    /// neither changes what a run measures.
    pub(crate) loop_settings: LoopSettings,
}

/// Check a raw case list the way a spec's is checked: keys, ids, sources. For an edit that is
/// about to be written.
pub(crate) fn check_cases(raw: &[serde_json::Value]) -> anyhow::Result<()> {
    case::all(raw).map(|_| ())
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
