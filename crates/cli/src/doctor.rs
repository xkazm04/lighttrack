//! `lt doctor` — check every link a first run depends on (API, auth mode, key, project, runner,
//! judge credential, price coverage) and print the exact fix beside each one that is not ok.
//!
//! Exit 1 only on a `fail`: a warning is something to know (dev mode, no judge key yet), and a
//! script gating on `lt doctor` should not go red for it.

mod check;
mod credentials;
pub(crate) mod probe;
mod remote;
mod runner;

use anyhow::Result;

use crate::cli::{Cli, DoctorArgs};
use check::Check;
use credentials::Machine;

pub(crate) fn run(cli: &Cli, args: &DoctorArgs) -> Result<()> {
    let checks = gather(cli, args);
    if cli.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&check::to_json(&checks))?
        );
    } else {
        for c in &checks {
            println!("{}", check::render(c));
        }
    }
    let code = check::exit_code(&checks);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

fn gather(cli: &Cli, args: &DoctorArgs) -> Vec<Check> {
    let api = probe::Api::new(&cli.base);
    let key = cli.key.as_deref();
    let project = args.project.as_deref().filter(|p| !p.is_empty());

    let (api_line, reachable) = remote::api_check(&api);
    let mut out = vec![api_line];
    if reachable {
        let mode = probe::auth_mode(&api);
        out.push(remote::auth_check(&mode));
        out.push(remote::key_check(&api, key, &mode));
        if let Some(p) = project {
            out.push(remote::project_check(&api, key, p));
        }
        out.push(remote::unpriced_check(&api, key, project));
    }
    out.push(runner::check());
    out.push(judge_check_here());
    out
}

fn judge_check_here() -> Check {
    let var = |k: &str| std::env::var(k).ok();
    let exists = |p: &std::path::Path| p.is_file();
    credentials::judge_check(&Machine {
        var: &var,
        exists: &exists,
        windows: cfg!(windows),
        dotenv: std::fs::read_to_string(".env").ok(),
    })
}
