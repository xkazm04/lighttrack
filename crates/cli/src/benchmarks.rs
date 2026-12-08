//! `lt benchmarks` — read a comparison run's stored cross-target verdict.

use anyhow::Result;
use reqwest::Method;

use crate::cli::{BenchmarksCmd, Cli};
use crate::http::call;

pub(crate) fn run(cli: &Cli, action: &BenchmarksCmd) -> Result<()> {
    match action {
        BenchmarksCmd::Matrices { id, limit } => {
            let q = limit.map(|l| format!("?limit={l}")).unwrap_or_default();
            call(
                cli,
                Method::GET,
                &format!("/v1/benchmarks/{id}/matrices{q}"),
                None,
                "list_benchmark_matrices",
            )
        }
        BenchmarksCmd::Matrix { id, matrix_id } => call(
            cli,
            Method::GET,
            &format!("/v1/benchmarks/{id}/matrices/{matrix_id}"),
            None,
            "get_benchmark_matrix",
        ),
    }
}
