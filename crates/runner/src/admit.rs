//! `lt-runner spec admit`: prove a regression case by running it on the catalog that failed and on
//! the one that fixed it, and record both in the attempt ledger. The rules are
//! [`crate::admission`]'s; this module makes the calls and prints one verdict.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use lighttrack_core::time::Timestamp;
use serde_json::{json, Value};

use lighttrack_core::{BenchTarget, BenchmarkCase, CandidateCalls, ToolCatalog};
use lighttrack_engine::EngineConfig;

use crate::admission::{self, Admission, Side, Verdict};
use crate::cli::Cli;
use crate::gate::EXIT_NO_BASELINE;
use crate::local_run::{LocalRun, Spent};
use crate::try_cmd::label;
use crate::{ledger, spec, util};

pub(crate) struct AdmitArgs<'a> {
    pub(crate) spec: &'a str,
    pub(crate) case: &'a str,
    /// The catalog as it was when the tool failed.
    pub(crate) before: &'a str,
    pub(crate) target: Option<&'a str>,
    pub(crate) samples: u32,
    pub(crate) ledger: Option<&'a str>,
}

/// Run the case on both catalogs. 0 when it is admitted, 4 (unverified) when it is not.
pub(crate) fn run(cli: &Cli, engine: &EngineConfig, a: &AdmitArgs) -> Result<i32> {
    let s = spec::load(a.spec)?;
    let at = position(&s, a.case)?;
    let case = &s.cases[at];
    let before = spec::read_catalog(Path::new(a.before)).context("--before")?;
    let targets = tool_targets(&s, a.target)?;
    for (t, after) in &targets {
        if spec::catalog_digest(after) == spec::catalog_digest(&before) {
            bail!(
                "--before lists the same tools as `{}`'s tools_file, so there is no fix to prove: \
                 give the catalog as it was when the tool failed",
                label(t)
            );
        }
    }
    let path = a
        .ledger
        .map_or_else(|| ledger::default_path(&s.name), PathBuf::from);
    let recorded = admission::read(&path).map_err(|e| anyhow!(e))?;
    let digest = spec::case_digest(&s, at);
    let fixes = s.fixes.iter().find(|f| f.case == at);
    let now = Timestamp::now().to_rfc3339_opts(lighttrack_core::time::SecondsFormat::Nanos, true);

    let local = LocalRun::new(cli, engine, &s, targets.iter().map(|(t, _)| *t))?;
    let mut spent = Spent::default();
    let mut lines: Vec<Admission> = Vec::new();
    for (t, after) in &targets {
        let mut side = |cat: &ToolCatalog| {
            let (side, cost) = ask(cli, &local, t, cat, case, a.samples);
            spent.add(cost);
            side
        };
        let (before, after) = (side(&before), side(after));
        lines.push(Admission {
            schema: ledger::ADMISSION.into(),
            case: a.case.to_string(),
            case_digest: digest.clone(),
            fixes: fixes.map(|f| f.what.clone()),
            target: label(t),
            verdict: admission::verdict(&before, &after),
            before,
            after,
            at: now.clone(),
        });
    }
    ledger::append(&path, &lines).map_err(|e| anyhow!(e))?;

    let verdicts: Vec<Verdict> = lines.iter().map(|l| l.verdict).collect();
    let admitted = admission::admitted(&verdicts);
    let tries = admission::history(&recorded, a.case, &digest).0 + 1;
    println!(
        "{}",
        json!({
            "case": a.case, "fixes": fixes.map(|f| &f.what), "admitted": admitted, "try": tries,
            "targets": lines.iter().map(target_json).collect::<Vec<_>>(),
            "cost": spent.json(), "next": next(admitted, &verdicts),
        })
    );
    eprintln!("spec admit: recorded in {}", path.display());
    if fixes.is_none() {
        eprintln!(
            "spec admit: the case has no `fixes`, so `spec check` will not ask for this record; add \
             `\"fixes\": \"<tool call id>\"` to the case"
        );
    }
    Ok(if admitted { 0 } else { EXIT_NO_BASELINE })
}

/// Where the named case sits, when it is one this command can prove.
fn position(s: &spec::ResolvedSpec, id: &str) -> Result<usize> {
    let at = s
        .cases
        .iter()
        .position(|c| c.id.as_deref() == Some(id))
        .ok_or_else(|| anyhow!("no case with id `{id}` in the spec"))?;
    if s.cases[at].holdout {
        bail!("case `{id}` is `holdout: true`: a case the fix was written against is not held out");
    }
    if s.sources.iter().any(|c| c.case == at) {
        bail!(
            "case `{id}` names a recorded event, whose input is on the server; write the request \
             into the case to prove it here"
        );
    }
    Ok(at)
}

/// The spec's tool-bearing targets (or the one named), each with its current catalog.
fn tool_targets<'a>(
    s: &'a spec::ResolvedSpec,
    only: Option<&str>,
) -> Result<Vec<(&'a BenchTarget, &'a ToolCatalog)>> {
    let found: Vec<_> = s
        .targets
        .iter()
        .filter(|t| only.is_none_or(|l| label(t) == l))
        .filter_map(|t| Some((t, t.tools.as_ref()?)))
        .collect();
    if found.is_empty() {
        bail!(
            "{} with a `tools_file` in the spec: only a target that is given a catalog can be run on \
             another one (an `http` harness owns its tools)",
            only.map_or("no target".to_string(), |l| format!("no target labelled '{l}'"))
        );
    }
    Ok(found)
}

/// Ask `t` the case's request `samples` times, offering `cat`'s tools.
fn ask(
    cli: &Cli,
    local: &LocalRun,
    t: &BenchTarget,
    cat: &ToolCatalog,
    case: &BenchmarkCase,
    samples: u32,
) -> (Side, Spent) {
    let offered = BenchTarget {
        tools: Some(cat.clone()),
        ..t.clone()
    };
    let mut side = Side {
        catalog: spec::catalog_digest(cat),
        samples,
        ..Side::default()
    };
    let mut spent = Spent::default();
    for r in util::parallel_map(samples as usize, cli.jobs, |_| local.answer(&offered, case)) {
        match r {
            Ok(a) => {
                side.passed += u32::from(a.pass);
                side.called.push(called(&a.output));
                spent.add(a.spent);
            }
            Err(e) => {
                eprintln!("spec admit: {}: {e}", label(t));
                side.errored += 1;
            }
        }
    }
    (side, spent)
}

fn called(output: &str) -> String {
    let calls = CandidateCalls::parse(output).unwrap_or_default().tool_calls;
    let names: Vec<&str> = calls.iter().map(|c| c.name.as_str()).collect();
    if names.is_empty() {
        lighttrack_core::NO_CALL.to_string()
    } else {
        names.join(", ")
    }
}

fn target_json(l: &Admission) -> Value {
    let side = |s: &Side| json!({ "passed": s.passed, "of": s.samples, "called": s.called });
    json!({
        "label": l.target, "before": side(&l.before), "after": side(&l.after),
        "verdict": l.verdict,
    })
}

fn next(admitted: bool, verdicts: &[Verdict]) -> &'static str {
    if admitted {
        "commit the ledger with the case: `spec check` reads the admission from it"
    } else if verdicts.contains(&Verdict::Errored) {
        "a call failed, so one side was not measured: fix that and run it again"
    } else if verdicts.contains(&Verdict::FailsAfter) {
        "the fix does not make this case pass every time: keep editing the description, not the case"
    } else {
        "the case passes on the catalog that failed, so it does not reproduce the failure: write the \
         request the user actually made"
    }
}
