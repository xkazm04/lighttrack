//! `lt-runner spec explain <case> --benchmark <id>`: one case's story on one screen.
//!
//! Three things a reviewer asks about a case before keeping or cutting it: what it has measured
//! (its class over the folded runs, and each target's record), whether the judge is in doubt on
//! it, and where it came from (the signal that mined it and the proof it was mined with). The
//! first two are the server's case statistics; the last is in the proposal file, because a
//! benchmark stores what a case *is* and not the argument for adding it.

use std::fmt::Write as _;

use anyhow::{bail, Result};

use lighttrack_core::{Benchmark, BenchmarkCaseStats};

use super::propose::Proposal;
use super::{apply, discriminate, propose};
use crate::cli::Cli;
use crate::http::get;

pub(crate) struct ExplainArgs<'a> {
    pub(crate) case: &'a str,
    pub(crate) benchmark: &'a str,
    pub(crate) runs: u32,
    pub(crate) proposal: Option<&'a str>,
}

pub(crate) fn explain(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    args: &ExplainArgs,
) -> Result<()> {
    let bench: Benchmark = get(cli, http, &format!("/v1/benchmarks/{}", args.benchmark))?;
    let stats = discriminate::fetch(cli, http, &bench.id, args.runs)?;
    let proposal = match args.proposal {
        Some(p) => Some(apply::read_proposal(p)?),
        None => {
            let default = propose::default_path(&bench.name);
            std::path::Path::new(&default)
                .exists()
                .then(|| apply::read_proposal(&default))
                .transpose()?
        }
    };
    print!("{}", story(&bench, &stats, proposal.as_ref(), args.case)?);
    Ok(())
}

/// The story as text. `case` is an id, or a 1-based position in the benchmark's case list.
pub(crate) fn story(
    bench: &Benchmark,
    stats: &BenchmarkCaseStats,
    proposal: Option<&Proposal>,
    case: &str,
) -> Result<String> {
    let by_id = bench
        .dataset
        .iter()
        .position(|c| c.id.as_deref() == Some(case));
    let by_position = case
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=bench.dataset.len()).contains(n))
        .map(|n| n - 1);
    let position = by_id.or(by_position);
    let stored = position.map(|i| &bench.dataset[i]);
    let id = stored.and_then(|c| c.id.as_deref()).or(by_id.map(|_| case));
    let proposed = proposal.and_then(|p| {
        p.add
            .iter()
            .find(|e| Some(e.id.as_str()) == id || e.id == case)
    });
    if position.is_none() && proposed.is_none() {
        bail!(
            "benchmark '{}' has no case '{case}' (an id, or a position from 1 to {}), and no \
             proposal on hand proposes one",
            bench.name,
            bench.dataset.len()
        );
    }

    let mut out = String::new();
    let name = id.or(proposed.map(|e| e.id.as_str()));
    let _ = match (position, name) {
        (Some(i), Some(id)) => writeln!(out, "case {} `{id}` of benchmark '{}'", i + 1, bench.name),
        (Some(i), None) => writeln!(out, "case {} of benchmark '{}'", i + 1, bench.name),
        (None, Some(id)) => writeln!(
            out,
            "case `{id}`: proposed for benchmark '{}', not in it yet",
            bench.name
        ),
        (None, None) => Ok(()),
    };
    if let Some(c) = stored {
        if let Some(t) = c.tier {
            let _ = writeln!(out, "  tier when mined: {}", t.as_str());
        }
        if let Some(e) = &c.source_event_id {
            let _ = writeln!(out, "  source event: {e}");
        }
    }
    let stat = position.and_then(|i| stats.stats.cases.iter().find(|s| s.case as usize == i + 1));
    match stat {
        Some(s) => {
            let class = match s.class {
                Some(c) => c.as_str().to_string(),
                None => format!(
                    "unclassified (never judged by: {})",
                    s.unmeasured.join(", ")
                ),
            };
            let _ = writeln!(out, "  class: {class} over {} run(s)", stats.runs.len());
            if s.judge_check {
                let _ = writeln!(
                    out,
                    "  judge check: a label contradicts the judge on it ({})",
                    s.judge_check_sources.join(", ")
                );
            }
            if s.unstable {
                let _ = writeln!(out, "  unstable: one target both passed and failed it");
            }
            for t in &s.targets {
                let _ = writeln!(out, "    {}: passed {} of {}", t.target, t.passes, t.runs);
            }
        }
        None if position.is_some() => {
            let _ = writeln!(
                out,
                "  class: unknown - no finished comparable run has judged it"
            );
        }
        None => {}
    }
    match proposed {
        Some(e) => {
            let _ = write!(out, "  mined: {} at {}", e.mined.signal, e.mined.at);
            if let Some(p) = &e.mined.policy {
                let _ = write!(out, ", policy {p}");
            }
            if let Some(r) = &e.mined.replay {
                let _ = write!(out, ", replay {r}");
            }
            let _ = writeln!(
                out,
                "\n  from event {} (+{} with the same input)",
                e.source.event,
                e.also.len()
            );
            let _ = match &e.proof {
                Some(p) => writeln!(
                    out,
                    "  proof: the served answer {}s it ({} checked) and the reference {}es, \
                     under {}",
                    p.served, p.served_answers, p.reference, p.policy
                ),
                None => writeln!(
                    out,
                    "  proof: none - a judge-only signal; nothing but a judge says the served \
                     answer was wrong"
                ),
            };
        }
        None => {
            let _ = writeln!(
                out,
                "  mined: not recorded here - pass --proposal <file> with the proposal that \
                 added it (an authored case has none)"
            );
        }
    }
    if let (Some(p), Some(i)) = (proposal, position) {
        let n = (i + 1) as u32;
        if let Some(r) = p.retire.iter().find(|r| r.case == n) {
            let _ = writeln!(out, "  proposal: retire ({})", r.reason);
        }
        if let Some(k) = p.keep.iter().find(|k| k.case == n) {
            let _ = writeln!(
                out,
                "  proposal: keep ({}: {})",
                k.reason,
                k.sources.join(", ")
            );
        }
    }
    Ok(out)
}
