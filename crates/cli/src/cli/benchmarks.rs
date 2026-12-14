//! `lt benchmarks` — a comparison run's stored cross-target verdict, and the per-case statistics.

use clap::Subcommand;

#[derive(Subcommand)]
pub(crate) enum BenchmarksCmd {
    /// A benchmark's comparison-matrix verdicts, newest first.
    Matrices {
        /// Benchmark id.
        id: String,
        /// Most matrices to return (default 20, max 200).
        #[arg(long)]
        limit: Option<usize>,
    },
    /// One comparison's verdict: the cost/quality frontier, the cheapest-sufficient recommendation
    /// with its caveats, tier discrimination and the effort curve.
    Matrix {
        /// Benchmark id.
        id: String,
        /// A matrix id (a queued compare job's result names it), or `latest`.
        #[arg(default_value = "latest")]
        matrix_id: String,
    },
    // Track residue (M32): appended.
    /// Which cases still tell the targets apart: each case's pass record over the newest
    /// comparable runs, classed `separating` | `hard` | `saturated`, with `judge_check` where a
    /// label contradicts the judge.
    CaseStats {
        /// Benchmark id.
        id: String,
        /// Fold the newest N comparable runs of each target (default 5, max 50).
        #[arg(long)]
        runs: Option<u32>,
        /// Which labels may raise `judge_check`: `human`, or `outcome:<policy>[@v<n>]`. Omitted =
        /// any label.
        #[arg(long)]
        label_source: Option<String>,
    },
}
