//! `lt-runner spec propose | apply | explain`: mine what a project already recorded into changes
//! to a benchmark's case list that a person reviews (track residue).
//!
//! A proposal never edits anything. It is a file — `lighttrack-spec-proposal/1` — with three lists:
//! cases to `add`, cases to `retire`, and cases to `keep` that a naive reading would have retired.
//! `retire` and `keep` come from case statistics; `add` comes from outcomes that contradict the
//! judge, from replays, and from the benchmark's regression dataset. `apply` is the only verb that
//! writes, and it writes a spec file in a working tree, never the server.
//!
//! Split by phase: [`discriminate`] reads the statistics and sorts the cases, [`signals`] and
//! [`signals_recorded`] read the evidence a case is mined from, [`add`] folds it into entries and
//! [`proof`] says what each one proves, [`propose`] builds and writes the file, [`render`] is the Markdown a reviewer reads
//! beside it, [`apply`] edits a spec from a reviewed file and [`explain`] tells one case's story.

mod add;
mod apply;
mod apply_file;
mod discriminate;
mod explain;
mod proof;
mod propose;
mod render;
mod signals;
mod signals_recorded;
#[cfg(test)]
pub(crate) mod tests_api;
#[cfg(test)]
mod tests_apply;
#[cfg(test)]
mod tests_apply_file;
#[cfg(test)]
mod tests_lab;
#[cfg(test)]
mod tests_propose;
#[cfg(test)]
mod tests_verbs;

use anyhow::{bail, Context, Result};

use lighttrack_core::{dataset_lineage::input_fingerprint, Benchmark};

use crate::cli::Cli;
use crate::http::get;

pub(crate) use apply::{apply, ApplyArgs};
pub(crate) use explain::{explain, ExplainArgs};

/// The evidence a proposal can be mined from.
pub(crate) const SOURCES: [&str; 4] = ["stats", "outcomes", "replays", "regression"];
const STATS: &str = "stats";

pub(crate) struct ProposeArgs<'a> {
    pub(crate) benchmark: Option<&'a str>,
    pub(crate) spec: Option<&'a str>,
    pub(crate) runs: u32,
    pub(crate) from: &'a str,
    pub(crate) threshold: Option<f64>,
    pub(crate) out: Option<&'a str>,
    pub(crate) md: Option<&'a str>,
}

pub(crate) fn propose(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    args: &ProposeArgs,
) -> Result<()> {
    let from = sources(args.from)?;
    let wants = |s: &str| from.contains(&s);
    let bench = benchmark(cli, http, args.benchmark, args.spec)?;
    let stats = discriminate::fetch(cli, http, &bench.id, args.runs)?;
    if stats.runs.is_empty() && wants(STATS) {
        if from.len() == 1 {
            // An empty proposal reads as "nothing to retire", which is a claim no run supports.
            bail!(
                "benchmark {} has no finished comparable run to mine{}",
                bench.id,
                discriminate::excluded_note(&stats.excluded)
            );
        }
        eprintln!(
            "note: benchmark {} has no finished comparable run{}, so nothing was folded: the \
             retire and keep lists are empty because nothing was measured, not because every \
             case earned its place",
            bench.id,
            discriminate::excluded_note(&stats.excluded)
        );
    }
    if stats.labels_truncated {
        eprintln!(
            "warning: the project has more labels than one request reads; only the newest were \
             checked against the judge, so review the retire list before acting on it"
        );
    }
    let at = crate::util::now_ts();
    let mut proposal = propose::build(&bench.name, &stats, &at);
    if !wants(STATS) {
        proposal.retire.clear();
        proposal.keep.clear();
    }
    if from.iter().any(|s| *s != STATS) {
        let cx = signals::Ctx {
            cli,
            http,
            bench: &bench,
            threshold: args.threshold,
        };
        let mut mined = signals::Mined::default();
        if wants("outcomes") {
            signals::outcomes(&cx, &mut mined)?;
        }
        if wants("replays") {
            signals_recorded::replays(&cx, &mut mined)?;
        }
        if wants("regression") {
            signals_recorded::regression(&cx, &mut mined)?;
        }
        let mut fetch = |id: &str| event_facts(cli, http, id);
        let known: std::collections::BTreeSet<String> = bench
            .dataset
            .iter()
            .flat_map(|c| [c.id.clone(), c.source_event_id.clone()])
            .flatten()
            .collect();
        let (entries, mut evidence) = add::assemble(mined, &at, &from, &known, &mut fetch);
        if stats.runs.is_empty() && wants(STATS) {
            evidence.notes.push(
                "no finished comparable run was folded, so retire and keep are empty because \
                 nothing was measured"
                    .into(),
            );
        }
        proposal.add = entries;
        proposal.evidence = Some(evidence);
    }
    let out = match args.out {
        Some(p) => p.to_string(),
        None => propose::default_path(&bench.name),
    };
    propose::write(&out, &proposal)?;
    let mined = proposal
        .evidence
        .as_ref()
        .map(|e| e.add)
        .unwrap_or_default();
    println!(
        "proposal: {} case(s) over {} run(s) - retire {}, keep {} against the judge, add {} \
         (from {} mined row(s)) -> {out}",
        stats.stats.cases.len(),
        stats.runs.len(),
        proposal.retire.len(),
        proposal.keep.len(),
        proposal.add.len(),
        mined.rows,
    );
    if let Some(md) = args.md {
        std::fs::write(md, render::markdown(&proposal)).with_context(|| format!("writing {md}"))?;
        println!("proposal: review copy -> {md}");
    }
    Ok(())
}

/// The benchmark a proposal is about: named by id, or the newest one a spec file was upserted as.
fn benchmark(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    id: Option<&str>,
    spec: Option<&str>,
) -> Result<Benchmark> {
    match (id, spec) {
        (Some(id), None) => get(cli, http, &format!("/v1/benchmarks/{id}")),
        (None, Some(path)) => {
            let s = crate::spec::load(path)?;
            let mut named: Vec<Benchmark> =
                get::<Vec<Benchmark>>(cli, http, &format!("/v1/projects/{}/benchmarks", s.project))
                    .context("listing the project's benchmarks")?
                    .into_iter()
                    .filter(|b| b.name == s.name)
                    .collect();
            named.sort_by_key(|b| std::cmp::Reverse(b.created_at));
            named.into_iter().next().ok_or_else(|| {
                anyhow::anyhow!(
                    "no benchmark named '{}' in project '{}': run `lt-runner bench --spec {path}` \
                     once, so there is history to mine",
                    s.name,
                    s.project
                )
            })
        }
        (Some(_), Some(_)) => bail!("--benchmark and --spec are exclusive; give one"),
        (None, None) => bail!("spec propose needs --benchmark <id> or --spec <file>"),
    }
}

/// Hashes of one recorded event's input, and its answer for the proof. `None` when this server
/// cannot supply the event or it has no input.
fn event_facts(cli: &Cli, http: &reqwest::blocking::Client, id: &str) -> Option<add::EventFacts> {
    let ev: serde_json::Value = get(cli, http, &format!("/v1/events/{id}")).ok()?;
    let input = crate::spec::case_input(&ev["input"])?;
    Some(add::EventFacts {
        sha256: crate::spec::sha256_text(&input),
        fingerprint: input_fingerprint(&input),
        output: ev["output"].clone(),
    })
}

/// `--from` is a comma list; an unknown source is refused by name rather than silently producing
/// a proposal from less evidence than was asked for.
fn sources(from: &str) -> Result<Vec<&str>> {
    let mut asked: Vec<&str> = Vec::new();
    for s in from.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !SOURCES.contains(&s) {
            bail!(
                "--from {s}: proposals are mined from {}",
                SOURCES.join(", ")
            );
        }
        if !asked.contains(&s) {
            asked.push(s);
        }
    }
    if asked.is_empty() {
        bail!("--from is empty: name a source ({})", SOURCES.join(", "));
    }
    Ok(asked)
}
