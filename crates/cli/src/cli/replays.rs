//! `lt replays` (track residue, M32) — read traffic replays. Running one is `lt-runner replay`:
//! this CLI has no engine.

use clap::Subcommand;

#[derive(Subcommand)]
pub(crate) enum ReplaysCmd {
    /// List a project's replays, newest first.
    List {
        /// Required with an admin key; a project key derives it.
        #[arg(long)]
        project: Option<String>,
        /// Only replays of this name (the use case or route they were drawn from).
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show one replay: the cohort, both arms, the paired delta, transitions and flips.
    Show {
        /// The replay id (its candidate-arm run id).
        id: String,
        /// Required with an admin key; a project key derives it.
        #[arg(long)]
        project: Option<String>,
    },
}
