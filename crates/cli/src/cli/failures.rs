//! `lt failures` (M34) — the named ways a project's traces go wrong, and how often each was seen.

use clap::Subcommand;

#[derive(Subcommand)]
pub(crate) enum FailuresCmd {
    /// Every version of the project's failure-mode lists, newest first within a name.
    List {
        #[arg(long)]
        project: Option<String>,
        /// Only `draft` or only `frozen` lists.
        #[arg(long)]
        status: Option<String>,
    },
    /// One list in full: each mode's definition, what does not count, and example traces.
    Show {
        /// The list's id, as `lt failures list` prints it.
        id: String,
    },
    /// Replace a draft's modes from a file. Needs a `manage` key; a frozen list is refused.
    Edit {
        /// The draft's id.
        id: String,
        /// Path to the JSON: `{ "modes": [...] }`, or a whole list as `lt failures show --json`
        /// prints it.
        #[arg(long)]
        file: String,
    },
    /// Freeze a draft so traces can be tagged under it. Needs a `manage` key.
    ///
    /// This cannot be undone, and your key is recorded as the one that approved the names. A
    /// correction afterwards is a new version, counted from zero.
    Freeze {
        /// The draft's id.
        id: String,
    },
    /// How often each mode was seen, since when, and example traces to open.
    ///
    /// The counts come mostly from traces picked for looking suspicious, so they are not rates.
    /// The estimated share is, and it appears once 30 randomly picked traces are tagged.
    Summary {
        /// Required with an admin key; a project key derives it.
        #[arg(long)]
        project: Option<String>,
        /// A list's id; omit for the most recently frozen one.
        #[arg(long)]
        taxonomy: Option<String>,
        /// How counts over time are cut: `day` or `week` (from Monday), in UTC.
        #[arg(long, default_value = "day")]
        bucket: String,
    },
}
