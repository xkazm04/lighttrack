//! `lt-runner spec check`: mutation-test a spec without running it. Reads the file, never a model —
//! the whole point is that proving a rubric's sensitivity costs nothing, so it can run on every pull
//! request beside the gate. Only `--from-run` reads the API, for the answers a finished run stored.

use anyhow::{Context, Result};
use serde_json::json;

use crate::cli::Cli;
use crate::{mutate, spec};

pub(crate) const SCHEMA: &str = "lighttrack-spec-check/1";

/// Run the check, print the kill table, write the report, and return the exit code.
pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    path: &str,
    from_run: &[String],
    report: Option<&str>,
) -> Result<i32> {
    let s = spec::load(path)?;
    let runs = match from_run {
        [] => None,
        ids => Some(mutate::fetch(cli, http, &s, ids)?),
    };
    let outcome = mutate::check_with(&s, runs)?;
    print!("{}", mutate::kill_table(&outcome));
    let code = mutate::exit_code(&outcome);
    if let Some(f) = report {
        let r = json!({
            "schema": SCHEMA,
            "spec": s.name,
            "spec_digest": spec::spec_digest(&s, &cli.model),
            "exit": code,
            "mutation": mutate::block(&outcome),
        });
        std::fs::write(f, serde_json::to_string_pretty(&r)? + "\n")
            .with_context(|| format!("writing spec-check report {f}"))?;
    }
    Ok(code)
}
