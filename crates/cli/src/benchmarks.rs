//! `lt benchmarks` — read a comparison run's stored cross-target verdict, and its pass rates
//! restated from human labels.

use anyhow::Result;
use reqwest::Method;

use crate::cli::{BenchmarksCmd, Cli};
use crate::http::call;
use crate::query::Query;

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
        BenchmarksCmd::Corrected {
            id,
            matrix,
            baseline,
        } => {
            let mut q = Query::new(&format!("/v1/benchmarks/{id}/corrected"));
            q.push("matrix", Some(matrix.as_str()));
            q.push("baseline", baseline.as_deref());
            call(
                cli,
                Method::GET,
                &q.finish(),
                None,
                "get_benchmark_corrected",
            )
        }
        BenchmarksCmd::CaseStats {
            id,
            runs,
            label_source,
        } => {
            let mut q: Vec<String> = Vec::new();
            if let Some(n) = runs {
                q.push(format!("runs={n}"));
            }
            if let Some(s) = label_source {
                q.push(format!("label_source={}", crate::query::encode(s)));
            }
            let q = if q.is_empty() {
                String::new()
            } else {
                format!("?{}", q.join("&"))
            };
            call(
                cli,
                Method::GET,
                &format!("/v1/benchmarks/{id}/case-stats{q}"),
                None,
                "get_benchmark_case_stats",
            )
        }
    }
}
