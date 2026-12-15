//! `lt-runner spec check`: mutation-test a spec without running it. Reads the file, never a model —
//! the whole point is that proving a rubric's sensitivity costs nothing, so it can run on every pull
//! request beside the gate. Only `--from-run` reads the API, for the answers a finished run stored.

use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use serde_json::json;

use crate::admission::Standing;
use crate::cli::Cli;
use crate::gate::EXIT_NO_BASELINE;
use crate::{admission, ledger, mutate, spec};

pub(crate) const SCHEMA: &str = "lighttrack-spec-check/1";

/// Run the check, print the kill table, write the report, and return the exit code.
pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    path: &str,
    from_run: &[String],
    ledger_file: Option<&str>,
    report: Option<&str>,
) -> Result<i32> {
    let s = spec::load(path)?;
    let runs = match from_run {
        [] => None,
        ids => Some(mutate::fetch(cli, http, &s, ids)?),
    };
    let outcome = mutate::check_with(&s, runs)?;
    print!("{}", mutate::kill_table(&outcome));
    let standings = if s.fixes.is_empty() {
        Vec::new()
    } else {
        let path = ledger_file.map_or_else(|| ledger::default_path(&s.name), PathBuf::from);
        admission::standings(&s, &admission::read(&path).map_err(|e| anyhow!(e))?)
    };
    let code = admissions(&standings, mutate::exit_code(&outcome));
    if let Some(f) = report {
        let mut r = json!({
            "schema": SCHEMA,
            "spec": s.name,
            "spec_digest": spec::spec_digest(&s, &cli.model),
            "exit": code,
            "mutation": mutate::block(&outcome),
        });
        if !standings.is_empty() {
            r["admissions"] = admission::block(&standings);
        }
        std::fs::write(f, serde_json::to_string_pretty(&r)? + "\n")
            .with_context(|| format!("writing spec-check report {f}"))?;
    }
    Ok(code)
}

/// Print each regression case's standing. One that is not admitted is unproven, so a check that
/// would pass exits 4 instead; a worse code stands.
fn admissions(standings: &[Standing], code: i32) -> i32 {
    for s in standings {
        let mark = if s.admitted { "ok" } else { "NOT ADMITTED" };
        println!("regression {} ({}): {mark}, {}", s.case, s.fixes, s.why);
    }
    let missing = standings.iter().filter(|s| !s.admitted).count();
    if missing == 0 || code != 0 {
        return code;
    }
    println!(
        "spec check: {missing} regression case(s) never proved they catch the failure they name; \
         exit {EXIT_NO_BASELINE}"
    );
    EXIT_NO_BASELINE
}
