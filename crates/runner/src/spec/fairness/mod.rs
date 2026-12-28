//! `lt-runner spec fairness`: is each benchmark case a fair question for the model under test?
//!
//! Every case is asked several times of the **target** and of a stronger **reference**, and the
//! pass counts are read against a band ([`lighttrack_core::case_fairness`] holds the rules). The
//! trials are either drawn here ([`draw`]) or read from a file somebody else wrote ([`recorded`]),
//! which makes no call at all.
//!
//! It reports and nothing else: the spec is never edited, no case is dropped, nothing is posted, and
//! no `difficulty` is suggested, because a grade derived from pass rates cannot then explain them.

mod draw;
mod live;
mod recorded;
mod report;
#[cfg(test)]
mod tests;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

use lighttrack_core::{
    canonicalize, BenchTarget, CaseFairness, CaseTrials, FairnessBand, FairnessVerdict,
};
use lighttrack_engine::{parse_judge_spec, same_family, EngineConfig};

use super::ResolvedSpec;
use crate::cli::Cli;
use crate::gate::EXIT_NO_BASELINE;

pub(crate) struct FairnessArgs<'a> {
    /// Absent with `from_trials`, and only then (the CLI holds both to it).
    pub(crate) spec: Option<&'a str>,
    pub(crate) target: Option<&'a str>,
    pub(crate) reference: Option<&'a str>,
    pub(crate) from_trials: Option<&'a str>,
    pub(crate) band: FairnessBand,
    /// Only these cases; empty means all of them.
    pub(crate) cases: &'a [String],
    pub(crate) report: Option<&'a str>,
    pub(crate) plan: bool,
}

/// The trials of every case, and what is known about how they were made.
struct Measured {
    trials: Vec<CaseTrials>,
    /// What the report names as its source.
    source: Value,
    warnings: Vec<String>,
    /// Spend, crashed trials and why the run stopped. `None` for recorded trials.
    run: Option<draw::RunFacts>,
}

/// Measure, print the report, write it when asked. 0 when every case has a verdict, 4 (unverified)
/// when one is `unmeasured`: the report is written either way and says `partial`.
pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    a: &FairnessArgs,
) -> Result<i32> {
    a.band.validate().map_err(|e| anyhow!(e))?;
    let measured = match (a.from_trials, a.spec, a.target, a.reference) {
        (Some(file), ..) => recorded::read(file, a.cases)?,
        (None, Some(path), Some(target), Some(reference)) => {
            let s = super::load(path)?;
            if a.plan {
                live::plan(cli, engine, &s, (target, reference), a)?;
                return Ok(0);
            }
            live::measure(cli, http, engine, s, (target, reference), a)?
        }
        _ => bail!("give --spec, --target and --reference, or --from-trials"),
    };
    let rows = assess(&a.band, &measured.trials)?;
    print!("{}", report::text(&a.band, &measured, &rows));
    if let Some(f) = a.report {
        let v = report::json(&a.band, &measured, &rows)?;
        std::fs::write(f, serde_json::to_string_pretty(&v)? + "\n")
            .with_context(|| format!("writing fairness report {f}"))?;
    }
    Ok(exit_code(&rows))
}

fn assess(band: &FairnessBand, trials: &[CaseTrials]) -> Result<Vec<CaseFairness>> {
    trials
        .iter()
        .map(|t| band.assess(t).map_err(|e| anyhow!(e)))
        .collect()
}

/// A case without its trials is a report that stops short, however the trials went missing (the
/// ceiling, a crash, a file that holds too few). The same code a partial gated run exits with.
fn exit_code(rows: &[CaseFairness]) -> i32 {
    if is_partial(rows) {
        EXIT_NO_BASELINE
    } else {
        0
    }
}

fn is_partial(rows: &[CaseFairness]) -> bool {
    rows.iter()
        .any(|r| r.verdict == FairnessVerdict::Unmeasured)
}

/// `--target-band MIN-MAX`.
pub(crate) fn parse_band(raw: &str) -> std::result::Result<(u32, u32), String> {
    raw.split_once('-')
        .and_then(|(lo, hi)| Some((lo.trim().parse().ok()?, hi.trim().parse().ok()?)))
        .ok_or_else(|| format!("`{raw}` is not MIN-MAX, such as 1-5"))
}

/// The spec's one target called `name`: its label, else its model or `provider/model`.
fn find<'s>(s: &'s ResolvedSpec, name: &str, flag: &str) -> Result<&'s BenchTarget> {
    let mut hits = s
        .targets
        .iter()
        .filter(|t| crate::try_cmd::label(t) == name || t.display_label() == name);
    let known = || {
        let all: Vec<String> = s.targets.iter().map(BenchTarget::display_label).collect();
        all.join(", ")
    };
    let t = match (hits.next(), hits.next()) {
        (Some(t), None) => t,
        (Some(_), Some(_)) => bail!(
            "{flag} '{name}' names more than one target in the spec; give each a `label` (it has: \
             {})",
            known()
        ),
        _ => bail!(
            "{flag}: no target labelled '{name}' in the spec (it has: {})",
            known()
        ),
    };
    if t.kind.is_agent() {
        bail!("{flag} '{name}' is an `agent` target: it runs a harness in a workspace, which only `bench` does");
    }
    Ok(t)
}

/// What a reader must know before believing the verdicts: a reference that is the target, and a
/// judge that may favour one side.
fn pair_warnings(s: &ResolvedSpec, judge: &str, pair: [&BenchTarget; 2]) -> Vec<String> {
    let mut out = Vec::new();
    let [target, reference] = pair;
    if same_model(target, reference) {
        out.push(format!(
            "target {} and reference {} are the same model: a reference that is not stronger cannot \
             show that a case is answerable",
            target.display_label(),
            reference.display_label()
        ));
    }
    if s.model_judged() {
        let (jp, jm) = parse_judge_spec(judge);
        for (side, t) in [("target", target), ("reference", reference)] {
            if same_family(&jp, &jm, &t.family_provider(), &t.model) {
                out.push(format!(
                    "SELF-PREFERENCE: judge {jp}/{jm} and the {side} {} are the same model family, \
                     so the {side}'s pass count may be too high",
                    t.display_label()
                ));
            }
        }
    }
    out
}

/// The same endpoint, or the same lab's same model however it is reached and at whatever effort.
fn same_model(a: &BenchTarget, b: &BenchTarget) -> bool {
    match (a.http_url(), b.http_url()) {
        (Some(x), Some(y)) => x == y,
        (None, None) => {
            let name = |t: &BenchTarget| canonicalize(&t.provider, t.bare_model()).family;
            name(a) == name(b) && same_family(&a.provider, &a.model, &b.provider, &b.model)
        }
        _ => false,
    }
}
