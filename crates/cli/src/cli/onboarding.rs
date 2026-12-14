//! First-run verbs: `init` (wire a project into this directory), `demo` (replay the public
//! issue-triage case with its recorded judge verdicts), `doctor` (check every link a first run
//! depends on, and name the fix for each one that is broken) and `ui` (open the web viewer).

use clap::Args;

#[derive(Args)]
pub(crate) struct InitArgs {
    /// Project id to create or reuse (defaults to the current directory's name, sanitized).
    #[arg(long)]
    pub(crate) project: Option<String>,
    /// Overwrite `.env.lighttrack` / `rubric.example.json` if they already exist.
    #[arg(long)]
    pub(crate) force: bool,
}

#[derive(Args)]
pub(crate) struct DemoArgs {
    /// Project id the demo seeds into.
    #[arg(long, default_value = "demo-triage")]
    pub(crate) project: String,
    /// Delete what a previous demo seeded in that project and seed it again.
    #[arg(long)]
    pub(crate) reset: bool,
    /// GitHub token for fetching issue text (raises the 60/hour unauthenticated limit).
    #[arg(long, env = "GITHUB_TOKEN", hide_env_values = true)]
    pub(crate) github_token: Option<String>,
}

#[derive(Args)]
pub(crate) struct DoctorArgs {
    /// Project id to check a key's scope against.
    #[arg(long, env = "LIGHTTRACK_PROJECT")]
    pub(crate) project: Option<String>,
}

#[derive(Args)]
pub(crate) struct UiArgs {
    /// Print the viewer's URL without opening a browser.
    #[arg(long)]
    pub(crate) no_open: bool,
}
