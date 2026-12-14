//! `lt-runner try`: one budgeted look at the dev cases, for an agent tuning tool descriptions.
//!
//! Runs only the cases *not* marked `holdout: true`, scores them locally (generation through the
//! engine; a deterministic rubric makes no judge call), appends one `lighttrack-attempt/1` line per
//! target to the ledger, and prints a compact verdict (< 1,600 characters, so it fits an agent's
//! context). It never writes to the API: a dev-only run in the benchmark's history would become a
//! "previous comparable run" for the CI gate, which runs every case. See [`crate::ledger`] for the
//! claim rule.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use chrono::Utc;
use serde_json::{json, Value};

use lighttrack_core::{BenchTarget, PriceBook, Rubric, TokenUsage};
use lighttrack_engine::{parse_judge_spec, run_rubric_judge, EngineConfig};

use crate::cli::Cli;
use crate::ledger::{self, Attempt};
use crate::report::tools::{self, Row};
use crate::targets::ResolvedTarget;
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
/// A try never calls the API, so a generation the provider did not price is priced by its tokens
/// from the book the source tree ships (the API's own compiled-in fallback).
const PRICING: &str = include_str!("../../../config/pricing.json");

fn label(t: &BenchTarget) -> String {
    t.label.clone().unwrap_or_else(|| t.model.clone())
}

fn ledger_path(spec_name: &str) -> PathBuf {
    let safe: String = spec_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    Path::new(".lighttrack")
        .join("attempts")
        .join(format!("{safe}.jsonl"))
}

/// One target's pass over the dev cases.
struct Pass {
    per_case: BTreeMap<String, u8>,
    facts: Vec<(Value, bool)>,
    failing: Vec<String>,
    errored: usize,
    cost: f64,
    unpriced: usize,
}

fn run_target(
    cli: &Cli,
    engine: &EngineConfig,
    s: &spec::ResolvedSpec,
    rubric: &Rubric,
    dev: &[usize],
    t: &BenchTarget,
    book: &PriceBook,
) -> Pass {
    let rt = ResolvedTarget::literal(t.clone());
    let (jp, jm) = parse_judge_spec(s.judge_or(&cli.model));
    let results = util::parallel_map(dev.len(), cli.jobs, |k| {
        let c = &s.cases[dev[k]];
        let g = rt.generate(engine, &c.input, c.expected.as_deref(), true)?;
        let o = run_rubric_judge(
            engine,
            &jp,
            &jm,
            rubric,
            &c.input,
            c.expected.as_deref(),
            &g.output,
            1,
            1,
        )?;
        Ok::<_, lighttrack_engine::EngineError>((g, o))
    });
    let mut p = Pass {
        per_case: BTreeMap::new(),
        facts: Vec::new(),
        failing: Vec::new(),
        errored: 0,
        cost: 0.0,
        unpriced: 0,
    };
    for (k, r) in results.into_iter().enumerate() {
        let idx = dev[k];
        let id = mutate::case_label(&s.cases[idx], idx);
        match r {
            Err(e) => {
                eprintln!("try: case {id}: {e}");
                p.errored += 1;
            }
            Ok((g, o)) => {
                // An all-deterministic rubric sampled no judge: no call, so nothing unpriced.
                let judged = (o.samples > 0).then_some(o.cost_usd);
                let usage = TokenUsage {
                    input: g.input_tokens.unwrap_or(0),
                    output: g.output_tokens.unwrap_or(0),
                    ..Default::default()
                };
                let gen = g
                    .cost_usd
                    .or_else(|| book.cost_usd(&t.provider, &t.model, &usage));
                for c in [Some(gen), judged].into_iter().flatten() {
                    match c {
                        Some(x) => p.cost += x,
                        None => p.unpriced += 1,
                    }
                }
                p.per_case.insert(id.clone(), u8::from(o.pass));
                if !o.pass {
                    p.failing.push(id);
                }
                if let Some(f) =
                    tools::case_facts(s.cases[idx].expected.as_deref(), Some(&g.output))
                {
                    p.facts.push((f, o.pass));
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
    let rubric: Rubric = serde_json::from_value(json!({
        "name": s.rubric.name.clone().unwrap_or_else(|| s.name.clone()),
        "threshold": s.rubric.threshold,
        "dimensions": s.rubric.dimensions,
    }))
    .context("building the rubric")?;
    let book = PriceBook::from_json_str(PRICING)
        .map_err(|e| anyhow!("the compiled-in price book: {e}"))?;
    let path = a.ledger.map_or_else(|| ledger_path(&s.name), PathBuf::from);
    let history = ledger::read(&path).map_err(|e| anyhow!(e))?;
    let resets = ledger::resets(&history, &family);
    let at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);

    let (mut lines, mut rows_out, mut facts) = (Vec::new(), Vec::new(), Vec::new());
    let (mut failing, mut cost, mut unpriced, mut errored, mut attempt) =
        (Vec::new(), 0.0, 0, 0, 0);
    let mut alpha_used = 0.0;
    for t in &targets {
        let name = label(t);
        let p = run_target(cli, engine, &s, &rubric, &dev, t, &book);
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
        cost += p.cost;
        unpriced += p.unpriced;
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
        "failing": failing, "cost": { "api_usd": (cost * 1e6).round() / 1e6 },
        "next": if attempt > budget {
            "budget spent: claims are refused from here; report the best of k tries to the user"
        } else {
            "holdout not run here; the CI gate runs it"
        },
    });
    if more > 0 {
        v["failing_more"] = json!(more);
    }
    if unpriced > 0 {
        v["cost"]["unpriced_calls"] = json!(unpriced);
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
