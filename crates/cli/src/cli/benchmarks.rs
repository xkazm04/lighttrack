//! `lt benchmarks` — a comparison run's stored cross-target verdict.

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
}
