//! Persisting the matrix-level verdict: the part of a comparison no single target's run can hold.
//!
//! The per-target runs are posted as each target finishes, so a crash mid-matrix still records the
//! ones that completed. The frontier, the recommendation with its caveats, the tier discrimination
//! and the effort curve are only knowable once every target is in, and until this existed they were
//! printed and lost - a queued or scheduled run returned a status string and nothing else.

use serde_json::{json, Value};

use super::matrix::MatrixAcc;
use super::params::CompareParams;
use crate::http::post;
use crate::runctl::MatrixOutcome;

/// Post the matrix verdict and tell the run control what happened, so a queued job's result can
/// name the stored record (or say that nothing was stored). A failed post never discards the
/// summary the operator is about to be shown, and never fails a run whose per-target reports have
/// already landed - but it is printed loudly, because a verdict that was not stored is not there for
/// the next reader.
pub(super) fn persist_matrix(
    p: &CompareParams,
    matrix_id: &str,
    mx: &MatrixAcc,
    status: &str,
    summary: &Value,
) {
    let body = json!({
        "id": matrix_id,
        "status": status,
        "n_cases": p.cases.len(),
        "run_ids": mx.run_ids,
        "summary": summary,
    });
    let path = format!("/v1/benchmarks/{}/matrices", p.bench.id);
    match post(p.cli, p.http, &path, &body) {
        Ok(_) => {
            println!("\nmatrix verdict stored: GET {path}/{matrix_id}");
            p.ctl
                .set_matrix(MatrixOutcome::Stored(matrix_id.to_string()));
        }
        Err(e) => {
            eprintln!(
                "\nMATRIX VERDICT NOT STORED ({e}): the per-target runs were recorded, but the \
                 frontier and recommendation above exist only in this output."
            );
            p.ctl.set_matrix(MatrixOutcome::NotStored(e.to_string()));
        }
    }
}
