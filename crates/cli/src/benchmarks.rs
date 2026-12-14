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
