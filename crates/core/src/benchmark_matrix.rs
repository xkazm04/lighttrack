//! The matrix-level verdict of one comparison: what no single target's run can say.
//!
//! A compare run posts one [`crate::BenchmarkRun`] per target, as each finishes, so a crash
//! mid-matrix still records the targets that completed. The cross-target answer — the cost/quality
//! frontier, the cheapest-sufficient recommendation with its caveats, which difficulty tiers did any
//! work, what a higher effort rung bought — is only knowable once every target is done, and used to
//! exist only in the console of whoever ran it. A queued or scheduled run printed it into a worker's
//! log and returned a status string.
//!
//! One record per comparison, append-only. `summary` is the runner's matrix summary stored verbatim
//! (its keys are the runner's contract, and a stored verdict must read back as it was shown), while
//! the columns that matter for lookup and honesty — which benchmark, which runs, how it ended — are
//! first-class.

use crate::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The largest `summary` a store will accept, in bytes of its JSON. A real summary is a few KiB;
/// this bounds a caller that tries to use the row as a blob store.
pub const MAX_MATRIX_SUMMARY_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BenchmarkMatrix {
    /// Minted by the runner at the start of the comparison, so the job that ran it can name it.
    #[serde(default = "crate::new_id")]
    pub id: String,
    /// Set from the route, never trusted from the body.
    #[serde(default)]
    pub benchmark_id: String,
    /// The benchmark's tenant, stamped by the API from the authorized benchmark.
    #[serde(default)]
    pub project_id: String,
    /// The matrix's honest headline (`passed` | `regressed` | `no_baseline` | `partial` | ...),
    /// the same value the printed summary leads with.
    pub status: String,
    #[serde(default)]
    pub n_cases: u32,
    /// The per-target runs this matrix summarizes, in target order. Only runs whose report-back
    /// landed are listed, so every id here resolves in `GET /v1/benchmarks/{id}/runs`.
    #[serde(default)]
    pub run_ids: Vec<String>,
    /// The matrix summary: `targets`, `best`, `frontier`, `recommendation`, `tier_discrimination`,
    /// the effort curve, spend and partial/cancelled flags — whatever the runner computed.
    #[serde(default)]
    pub summary: Value,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}

impl BenchmarkMatrix {
    /// Why this record must not be stored, or `None`. Shape rules only — authorization is the API's.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() {
            return Err("a matrix needs an id".into());
        }
        if self.status.trim().is_empty() {
            return Err("a matrix needs a status".into());
        }
        if !self.summary.is_object() {
            return Err("summary must be a JSON object".into());
        }
        let bytes = serde_json::to_vec(&self.summary).map_or(usize::MAX, |v| v.len());
        if bytes > MAX_MATRIX_SUMMARY_BYTES {
            return Err(format!(
                "summary is {bytes} bytes; the limit is {MAX_MATRIX_SUMMARY_BYTES}"
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> BenchmarkMatrix {
        serde_json::from_value(json!({
            "status": "passed", "n_cases": 6, "run_ids": ["r1", "r2"],
            "summary": { "recommendation": { "label": "x" } },
        }))
        .expect("matrix from wire")
    }

    #[test]
    fn a_matrix_mints_its_own_id_and_round_trips() {
        let m = sample();
        assert!(!m.id.is_empty());
        let back: BenchmarkMatrix =
            serde_json::from_value(serde_json::to_value(&m).unwrap()).unwrap();
        assert_eq!(back, m);
        assert!(m.validate().is_ok());
    }

    #[test]
    fn validation_refuses_a_non_object_or_oversized_summary() {
        let mut m = sample();
        m.summary = json!([1]);
        assert!(m.validate().is_err());
        m.summary = json!({ "blob": "x".repeat(MAX_MATRIX_SUMMARY_BYTES) });
        assert!(m.validate().unwrap_err().contains("limit"));
        m = sample();
        m.status = " ".into();
        assert!(m.validate().is_err());
    }
}
