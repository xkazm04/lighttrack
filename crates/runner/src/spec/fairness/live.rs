//! A live run's set-up: which models, which cases, what it will cost, and whether it may start.
//! [`super::draw`] makes the calls.

use std::collections::BTreeSet;

use anyhow::{bail, Result};
use serde_json::{json, Value};

use lighttrack_core::{BenchTarget, BenchmarkCase, CaseTrials};
use lighttrack_engine::{parse_judge_spec, EngineConfig, Routing};

use super::draw::{draw_all, Draws};
use super::{find, pair_warnings, FairnessArgs, Measured};
use crate::budget::{estimate_compare, metering_of_target, CostEstimate};
use crate::case_subset::{self, CaseSubset};
use crate::cli::Cli;
use crate::local_run::{price_rows, LocalRun};
use crate::mutate;
use crate::spec::{self, ResolvedSpec};
use crate::util::join_csv;

/// `--plan`: what the run would call and cost. Reads the spec, calls nothing.
pub(super) fn plan(
    cli: &Cli,
    engine: &EngineConfig,
    s: &ResolvedSpec,
    names: (&str, &str),
    a: &FairnessArgs,
) -> Result<()> {
    let pair = [
        find(s, names.0, "--target")?,
        find(s, names.1, "--reference")?,
    ];
    let subset = pick(&s.cases, a.cases)?;
    let n = subset.count(s.cases.len());
    println!(
        "spec fairness plan: {} ({n} case(s) x {} trials x 2 models)",
        s.name, a.band.trials
    );
    for w in pair_warnings(s, s.judge_or(&cli.model), pair) {
        println!("warning: {w}");
    }
    let e = estimate(cli, engine, s, pair, n, a.band.trials)?;
    if e.over(cli.max_cost) {
        println!("this run would be refused: {}", over(&e, cli.max_cost));
    }
    Ok(())
}

/// Draw every trial the ceiling allows and count the ones that finished.
pub(super) fn measure(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    mut s: ResolvedSpec,
    names: (&str, &str),
    a: &FairnessArgs,
) -> Result<Measured> {
    let target = find(&s, names.0, "--target")?.clone();
    let reference = find(&s, names.1, "--reference")?.clone();
    let pair = [&target, &reference];
    let judge = s.judge_or(&cli.model).to_string();
    let subset = pick(&s.cases, a.cases)?;
    let asked: Vec<(usize, String)> = s
        .cases
        .iter()
        .enumerate()
        .filter(|(i, _)| subset.runs(i + 1))
        .map(|(i, c)| (i, mutate::case_label(c, i)))
        .collect();
    let mut warnings = pair_warnings(&s, &judge, pair);
    for w in &warnings {
        eprintln!("spec fairness: warning: {w}");
    }
    let digest = spec::spec_digest(&s, &cli.model);
    let e = estimate(cli, engine, &s, pair, asked.len(), a.band.trials)?;
    if e.over(cli.max_cost) {
        bail!("{}", over(&e, cli.max_cost));
    }
    // Before the fetch below, so a missing key is reported before anything is asked of anybody.
    let local = LocalRun::new(cli, engine, &s, pair.into_iter())?;

    // A case that names a recorded event is fetched as `bench --spec` fetches it. One that cannot
    // be stays in the report with no trials: dropping it would read as "every case was looked at".
    s.sources.retain(|c| subset.runs(c.case + 1));
    let unresolved = spec::resolve_sources(cli, http, &mut s);
    for u in &unresolved {
        warnings.push(format!("{} was not run: {}", u.name(), u.why));
    }
    let gone: BTreeSet<usize> = unresolved.iter().map(|u| u.case - 1).collect();
    let present: Vec<(usize, &BenchmarkCase)> = (0..s.cases.len() + gone.len())
        .filter(|i| !gone.contains(i))
        .zip(&s.cases)
        .collect();
    let runnable: Vec<(usize, &BenchmarkCase)> = asked
        .iter()
        .enumerate()
        .filter_map(|(row, (i, _))| {
            let (_, c) = present.iter().find(|(at, _)| at == i)?;
            Some((row, *c))
        })
        .collect();

    let mut trials: Vec<CaseTrials> = asked
        .into_iter()
        .map(|(_, case)| CaseTrials {
            case,
            ..CaseTrials::default()
        })
        .collect();
    let routing = Routing::of(engine);
    let judge_metering = routing.metering_of(&parse_judge_spec(&judge).0);
    let run = draw_all(
        &Draws {
            local: &local,
            pair,
            metering: pair.map(|t| metering_of_target(routing, t)),
            judge_metering,
            trials: a.band.trials,
            jobs: cli.jobs,
            max_cost: cli.max_cost,
        },
        &runnable,
        &mut trials,
    );
    let side = |t: &BenchTarget| json!({ "label": t.display_label(), "model": model_of(t) });
    let mut source = json!({
        "spec": s.name, "spec_digest": digest,
        "target": side(&target), "reference": side(&reference),
    });
    if s.model_judged() {
        source["judge"] = json!(lighttrack_core::canonical_judge_key(&judge));
    }
    Ok(Measured {
        trials,
        source,
        warnings,
        run: Some(run),
    })
}

/// `provider/model[@effort]`, or the endpoint's URL.
fn model_of(t: &BenchTarget) -> Value {
    match t.http_url() {
        Some(url) => json!(url),
        None => json!(format!("{}/{}", t.provider, t.model_spec())),
    }
}

/// `--case`, read the way `bench --cases` reads it: an id or a 1-based index, refused when no case
/// answers to it.
fn pick(cases: &[BenchmarkCase], only: &[String]) -> Result<CaseSubset> {
    if only.is_empty() {
        return Ok(CaseSubset::default());
    }
    let request = case_subset::with_request(None, case_subset::parse_selectors(&only.join(","))?);
    let stamp = case_subset::resolve(Some(&request), cases)?;
    Ok(CaseSubset::from_extra(stamp.as_ref()))
}

/// The pre-flight every paid run prints before its first call.
fn estimate(
    cli: &Cli,
    engine: &EngineConfig,
    s: &ResolvedSpec,
    pair: [&BenchTarget; 2],
    n_cases: usize,
    trials: u32,
) -> Result<CostEstimate> {
    let (jp, jm) = parse_judge_spec(s.judge_or(&cli.model));
    let e = estimate_compare(
        Routing::of(engine),
        &price_rows()?,
        &pair.map(Clone::clone),
        n_cases,
        (trials, 1),
        s.model_judged().then_some((jp.as_str(), jm.as_str())),
    );
    eprintln!("spec fairness: {}", e.line());
    if !e.unpriced.is_empty() {
        eprintln!(
            "spec fairness: warning: no price for {}: --max-cost can only count what the provider \
             itself reports for it",
            join_csv(&e.unpriced)
        );
    }
    Ok(e)
}

fn over(e: &CostEstimate, max_cost: f64) -> String {
    format!(
        "estimated ${:.2} exceeds --max-cost ${max_cost:.2}: raise it, or ask for fewer cases \
         (--case) or trials",
        e.usd
    )
}
