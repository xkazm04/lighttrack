//! `lt-runner try`: one budgeted look at the dev cases, for an agent tuning tool descriptions.
//!
//! Runs only the cases *not* marked `holdout: true`, scores them locally (generation through the
//! engine; a deterministic rubric makes no judge call), appends one `lighttrack-attempt/1` line per
//! target to the ledger, and prints a compact verdict (< 1,600 characters, so it fits an agent's
//! context). It never writes to the API: a dev-only run in the benchmark's history would become a
//! "previous comparable run" for the CI gate, which runs every case. See [`crate::ledger`] for the
//! claim rule.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{anyhow, bail, Result};
use lighttrack_core::time::Timestamp;
use serde_json::{json, Value};

use lighttrack_core::BenchTarget;
use lighttrack_engine::EngineConfig;

use crate::cli::Cli;
use crate::ledger::{self, Attempt};
use crate::local_run::{LocalRun, Spent};
use crate::report::tools::{self, Row};
use crate::{mutate, spec, util};

pub(crate) struct TryArgs<'a> {
    pub(crate) spec: &'a str,
    pub(crate) target: Option<&'a str>,
    /// Print the verdict only (no human hint on stderr).
    pub(crate) json: bool,
    /// The ledger file; default `.lighttrack/attempts/<spec-name>.jsonl` under the current directory.
    pub(crate) ledger: Option<&'a str>,
}

/// Failing case ids printed in the verdict, at most.
const MAX_FAILING: usize = 12;
/// Confusions and argument misses printed, at most.
const MAX_ROWS: usize = 5;
/// A target's label: its own, else its model.
pub(crate) fn label(t: &BenchTarget) -> String {
    t.label.clone().unwrap_or_else(|| t.model.clone())
}

/// One target's pass over the dev cases.
#[derive(Default)]
struct Pass {
    per_case: BTreeMap<String, u8>,
    facts: Vec<(Value, bool)>,
    failing: Vec<String>,
    errored: usize,
    spent: Spent,
}

fn run_target(
    cli: &Cli,
    local: &LocalRun,
    s: &spec::ResolvedSpec,
    dev: &[usize],
    t: &BenchTarget,
) -> Pass {
    let results = util::parallel_map(dev.len(), cli.jobs, |k| local.answer(t, &s.cases[dev[k]]));
    let mut p = Pass::default();
    for (k, r) in results.into_iter().enumerate() {
        let case = &s.cases[dev[k]];
        let id = mutate::case_label(case, dev[k]);
        match r {
            Err(e) => {
                eprintln!("try: case {id}: {e}");
                p.errored += 1;
            }
            Ok(a) => {
                p.spent.add(a.spent);
                p.per_case.insert(id.clone(), u8::from(a.pass));
                if !a.pass {
                    p.failing.push(id);
                }
                if let Some(f) = tools::case_facts(case.expected.as_deref(), Some(&a.output)) {
                    p.facts.push((f, a.pass));
                }
            }
        }
    }
    p
}

pub(crate) fn run(cli: &Cli, engine: &EngineConfig, a: &TryArgs) -> Result<i32> {
    let s = spec::load(a.spec)?;
    let budget = s.loop_settings.attempts;
    let digest = spec::family_digest(&s, &cli.model);
    let family = format!("{}@{}", s.name, &digest[..8]);
    // A case that names a recorded event (track residue) has no input in the file; only a run
    // against the server fetches it, so a local try leaves it to the gate, as it does a holdout.
    let sourced: Vec<usize> = s.sources.iter().map(|c| c.case).collect();
    let dev: Vec<usize> = (0..s.cases.len())
        .filter(|i| !s.cases[*i].holdout && !sourced.contains(i))
        .collect();
    if dev.is_empty() && sourced.is_empty() {
        bail!("every case is `holdout: true`; try runs only dev cases (the gate runs the rest)");
    }
    if dev.is_empty() {
        bail!(
            "no dev case carries its input in the file: try runs locally and cannot fetch an \
             event-sourced case (`source.event`); `bench --spec` against the server runs them"
        );
    }
    if !sourced.is_empty() && !a.json {
        eprintln!(
            "  {} event-sourced case(s) not run here (their input is on the server); the gate \
             runs them",
            sourced.len()
        );
    }
    let targets: Vec<&BenchTarget> = s
        .targets
        .iter()
        .filter(|t| a.target.is_none_or(|l| label(t) == l))
        .collect();
    if targets.is_empty() {
        bail!(
            "no target labelled '{}' in the spec",
            a.target.unwrap_or("")
        );
    }
    let local = LocalRun::new(cli, engine, &s, targets.iter().copied())?;
    let path = a
        .ledger
        .map_or_else(|| ledger::default_path(&s.name), PathBuf::from);
    let history = ledger::read(&path).map_err(|e| anyhow!(e))?;
    let resets = ledger::resets(&history, &family);
    let at = Timestamp::now().to_rfc3339_opts(lighttrack_core::time::SecondsFormat::Nanos, true);

    let (mut lines, mut rows_out, mut facts) = (Vec::new(), Vec::new(), Vec::new());
    let (mut failing, mut spent, mut errored, mut attempt) = (Vec::new(), Spent::default(), 0, 0);
    let mut alpha_used = 0.0;
    for t in &targets {
        let name = label(t);
        let p = run_target(cli, &local, &s, &dev, t);
        let n = p.per_case.len();
        let pass_rate = if n == 0 {
            0.0
        } else {
            p.per_case.values().map(|v| f64::from(*v)).sum::<f64>() / n as f64
        };
        let pass_rate = (pass_rate * 1000.0).round() / 1000.0;
        let (ordinal, prev) = ledger::position(&history, &family, &name);
        let c = ledger::claim(prev.map(|p| &p.per_case), &p.per_case, ordinal, budget);
        attempt = attempt.max(ordinal);
        alpha_used = c.alpha_used;
        rows_out.push(json!({
            "label": name, "pass": pass_rate, "was": prev.map(|p| p.pass_rate),
            "delta": c.delta, "ci95": c.ci95, "verdict": c.verdict,
        }));
        lines.push(Attempt {
            schema: ledger::SCHEMA.into(),
            family: family.clone(),
            ordinal,
            budget,
            variant: name.clone(),
            tier: "dev".into(),
            n,
            per_case: p.per_case,
            pass_rate,
            delta: c.delta,
            ci95: c.ci95,
            alpha_used: c.alpha_used,
            claim: c.claim.into(),
            resets,
            at: at.clone(),
        });
        for id in p.failing {
            if !failing.contains(&id) {
                failing.push(id);
            }
        }
        facts.extend(p.facts.into_iter().map(|(f, pass)| (name.clone(), f, pass)));
        spent.add(p.spent);
        errored += p.errored;
    }
    ledger::append(&path, &lines).map_err(|e| anyhow!(e))?;

    let rows: Vec<Row> = facts
        .iter()
        .map(|(t, f, pass)| Row {
            target: t,
            facts: f,
            pass: *pass,
            holdout: false,
        })
        .collect();
    let block = tools::block(&rows);
    let cut = |v: &Value| -> Vec<Value> {
        v.as_array()
            .into_iter()
            .flatten()
            .take(MAX_ROWS)
            .cloned()
            .collect()
    };
    let more = failing.len().saturating_sub(MAX_FAILING);
    failing.truncate(MAX_FAILING);
    let mut v = json!({
        "attempt": attempt, "budget": budget, "family": family, "resets": resets, "tier": "dev",
        "n": dev.len(), "targets": rows_out, "alpha_used": alpha_used,
        "confusions": cut(&block["confusions"]), "arg_misses": cut(&block["arg_misses"]),
        "failing": failing, "cost": spent.json(),
        "next": if attempt > budget {
            "budget spent: claims are refused from here; report the best of k tries to the user"
        } else {
            "holdout not run here; the CI gate runs it"
        },
    });
    if more > 0 {
        v["failing_more"] = json!(more);
    }
    if errored > 0 {
        v["errored"] = json!(errored);
    }
    println!("{v}");
    if !a.json {
        eprintln!(
            "try: ledger {} ({} line(s) appended)",
            path.display(),
            lines.len()
        );
    }
    Ok(0)
}
