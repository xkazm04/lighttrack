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
    /// Where a project's outcomes stand under a policy: arrived, settled, derived, and whether
    /// the judge agrees with them. Ends on how many labels anybody entered by hand.
    Status {
        /// Required with an admin key; a project key derives it.
        #[arg(long)]
        project: Option<String>,
        /// The policy to read under; omit for the project's most recently written one.
        #[arg(long)]
        policy: Option<String>,
        /// That policy's version; omit for the newest.
        #[arg(long)]
        version: Option<u32>,
    },
    /// Turn settled outcomes into labels under one policy version. Needs a `manage` key.
    ///
    /// Idempotent: a label's id is derived from (project, policy, version, event), so running it
    /// again writes only what settled since. A label is never rewritten.
    Derive {
        /// The policy name.
        policy: String,
        #[arg(long)]
        project: String,
        /// The policy version to derive under; omit for the newest.
        #[arg(long)]
        version: Option<u32>,
        /// Count what would be written, and write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Outcome policies: what each signal means.
    Policy {
        #[command(subcommand)]
        action: OutcomePolicyCmd,
    },
}

#[derive(Subcommand)]
pub(crate) enum OutcomePolicyCmd {
    /// Write a policy from a rule file (`lighttrack-outcome-policy/1`). Needs a `manage` key.
    ///
    /// The same rule as the newest stored version answers that version; a changed rule becomes
    /// version n+1. Versions are never edited.
    Set {
        /// The policy name: lowercase letters, digits, `-`, `_`, `.`.
        name: String,
        #[arg(long)]
        project: String,
        /// Path to the rule JSON: `signals` (name -> pass | fail | ignore | reference),
        /// `settle_secs`, and for a reference signal the `reference` comparators.
        #[arg(long)]
        file: String,
    },
    /// Every version of the project's policies, newest first within a name.
    List {
        #[arg(long)]
        project: String,
    },
}
