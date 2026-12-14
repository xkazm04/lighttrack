//! `lt-runner spec propose`: mine what a benchmark's own history says about its cases into a
//! proposal file a person reviews (track residue).
//!
//! A proposal never edits anything. It is a file — `lighttrack-spec-proposal/1` — with three lists:
//! cases to `add`, cases to `retire`, and cases to `keep` that a naive reading would have retired.
//! This milestone fills the last two from case statistics; `add` stays empty until proposals are
//! mined from traffic and outcomes.
//!
//! Split by phase: [`discriminate`] reads the statistics and sorts the cases, [`propose`] builds
//! and writes the file, [`render`] is the Markdown a reviewer reads beside it.

mod discriminate;
mod propose;
mod render;

use anyhow::{bail, Context, Result};

use crate::cli::Cli;

/// The evidence a proposal can be mined from. `stats` is the only one built so far.
pub(crate) const SOURCES: [&str; 1] = ["stats"];

pub(crate) struct ProposeArgs<'a> {
    pub(crate) benchmark: &'a str,
    pub(crate) runs: u32,
    pub(crate) from: &'a str,
    pub(crate) out: Option<&'a str>,
    pub(crate) md: Option<&'a str>,
}

pub(crate) fn propose(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    args: &ProposeArgs,
) -> Result<()> {
    check_sources(args.from)?;
    let name = discriminate::benchmark_name(cli, http, args.benchmark)?;
    let stats = discriminate::fetch(cli, http, args.benchmark, args.runs)?;
    if stats.runs.is_empty() {
        // An empty proposal reads as "nothing to retire", which is a claim no run supports.
        bail!(
            "benchmark {} has no finished comparable run to mine{}",
            args.benchmark,
            discriminate::excluded_note(&stats.excluded)
        );
    }
    if stats.labels_truncated {
        eprintln!(
            "warning: the project has more labels than one request reads; only the newest were \
             checked against the judge, so review the retire list before acting on it"
        );
    }
    let proposal = propose::build(&name, &stats, &crate::util::now_ts());
    let out = match args.out {
        Some(p) => p.to_string(),
        None => propose::default_path(&name),
    };
    propose::write(&out, &proposal)?;
    println!(
        "proposal: {} case(s) over {} run(s) - retire {}, keep {} against the judge, add {} -> {out}",
        stats.stats.cases.len(),
        stats.runs.len(),
        proposal.retire.len(),
        proposal.keep.len(),
        proposal.add.len(),
    );
    if let Some(md) = args.md {
        std::fs::write(md, render::markdown(&proposal)).with_context(|| format!("writing {md}"))?;
        println!("proposal: review copy -> {md}");
    }
    Ok(())
}

/// `--from` is a comma list so later sources compose; anything not built yet is refused by name
/// rather than silently producing a proposal from less evidence than was asked for.
fn check_sources(from: &str) -> Result<()> {
    let asked: Vec<&str> = from
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if asked.is_empty() {
        bail!("--from is empty: name a source ({})", SOURCES.join(", "));
    }
    for s in asked {
        if !SOURCES.contains(&s) {
            bail!(
                "--from {s}: this build mines proposals from {} only",
                SOURCES.join(", ")
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cmd, SpecCmd};
    use clap::Parser;

    #[test]
    fn only_the_stats_source_is_accepted_and_the_others_are_named() {
        assert!(check_sources("stats").is_ok());
        assert!(check_sources(" stats , ").is_ok());
        for bad in ["traffic", "stats,outcomes", ""] {
            let e = check_sources(bad).expect_err(bad).to_string();
            assert!(e.contains("stats"), "{e}");
        }
    }

    #[test]
    fn spec_propose_parses_with_five_runs_from_stats_by_default() {
        let cli = Cli::parse_from(["lt-runner", "spec", "propose", "--benchmark", "b1"]);
        let Cmd::Spec {
            action:
                SpecCmd::Propose {
                    benchmark,
                    runs,
                    from,
                    out,
                    md,
                },
        } = &cli.cmd
        else {
            panic!("expected spec propose");
        };
        assert_eq!(
            (benchmark.as_str(), *runs, from.as_str()),
            ("b1", 5, "stats")
        );
        assert!(out.is_none() && md.is_none());
    }
}
