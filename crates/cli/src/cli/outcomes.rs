//! `lt outcomes` (track residue, M32) — what happened to an answer after it was served.

use clap::Subcommand;

#[derive(Subcommand)]
pub(crate) enum OutcomesCmd {
    /// Report one outcome against an event or a trace. Needs a key that may ingest.
    ///
    /// An outcome is a neutral fact (`merged`, `sent_edited`, `labels_applied`): what it counts as
    /// is a policy's decision, not this command's.
    Add {
        /// `event:<id>` or `trace:<id>`.
        #[arg(long)]
        subject: String,
        /// The fact's name, in your application's own vocabulary (one token).
        #[arg(long)]
        signal: String,
        /// The detail the signal carries. Parsed as JSON when it is JSON (`0.5`, `true`,
        /// `'["bug","p1"]'`), otherwise sent as the string it is.
        #[arg(long)]
        value: Option<String>,
        /// Who or what did it, when known. Provenance only.
        #[arg(long)]
        actor: Option<String>,
        /// RFC3339 instant it happened; defaults to now.
        #[arg(long)]
        observed_at: Option<String>,
        /// Required with an admin key; a project key derives it.
        #[arg(long)]
        project: Option<String>,
        /// `cli` (default) or `connector:<name>` when a script relays another system's facts.
        #[arg(long, default_value = "cli")]
        source: String,
        /// Your own id for this outcome: re-sending it is a replay (the stored row answers), never
        /// a second row; a changed body under the same id is a 409.
        #[arg(long)]
        id: Option<String>,
    },
    /// List recorded outcomes, newest observed first.
    List {
        #[arg(long)]
        project: Option<String>,
        /// Narrow to one subject: `event:<id>` or `trace:<id>`.
        #[arg(long)]
        subject: Option<String>,
        /// Only outcomes carrying exactly this signal.
        #[arg(long)]
        signal: Option<String>,
        /// RFC3339 lower bound on when it was observed (inclusive).
        #[arg(long)]
        since: Option<String>,
        /// RFC3339 upper bound on when it was observed (exclusive).
        #[arg(long)]
        until: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Keyset cursor from a previous page's `next_cursor`. Without it you only ever see page one.
        #[arg(long)]
        cursor: Option<String>,
    },
}
