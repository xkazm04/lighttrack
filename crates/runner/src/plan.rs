//! `bench --plan`: what a run would call, what it would cost, and the smallest drop its verdict
//! could see, before a single call goes out.
//!
//! A plan reads and prints. It resolves the benchmark the way `bench` does but creates nothing (a
//! spec is looked up, never upserted), calls no provider, writes no run and exits 0.
//!
//! The detectable drop is a prediction, and the plan says what it rests on: the spread of the
//! paired deltas of the run each target would pair against ([`crate::history::previous_run`], the
//! verdict's own selection rule), carried to the planned case count at the α the verdict will test
//! at. A target with nothing to pair against has no floor to predict, and the plan says that too.

mod render;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result};
use serde_json::Value;

use lighttrack_core::stats::normal::bonferroni_alpha;
use lighttrack_core::stats::{PowerBlock, ALPHA};
use lighttrack_core::{BenchTarget, Benchmark, BenchmarkRun, DatasetItem, ModelPriceRow, Rubric};
use lighttrack_engine::{parse_judge_spec, Routing};

use crate::bench_cmd::BenchArgs;
use crate::budget::{estimate_compare, CostEstimate};
use crate::cli::Cli;
use crate::history::{previous_run, Comparable, Instrument};
use crate::http::get;
use crate::stats::CaseScore;
use crate::{bench, spec};

/// What would be run, resolved without writing anything.
pub(crate) struct Definition {
    pub(crate) name: String,
    /// The judge spec the benchmark is (or would be) stored with.
    pub(crate) judge: String,
    /// The rubric the stored benchmark pins. `None` when no stored benchmark was found, which
    /// leaves the instrument check lenient: there is nothing recorded to mismatch.
    pub(crate) rubric_id: Option<String>,
    /// Whether a judge model decides any dimension; a mechanical rubric makes no judge call.
    pub(crate) model_judged: bool,
    pub(crate) targets: Vec<BenchTarget>,
    pub(crate) n_cases: usize,
    /// Where the history a floor is predicted from was read, for the header.
    pub(crate) history_from: String,
}

/// The floor of one target's next verdict.
#[derive(Debug, PartialEq)]
pub(crate) enum Floor {
    /// Predicted from the paired spread of the run the next one would pair against.
    Predicted { power: PowerBlock, from_run: String },
    /// There is a run to pair against, and it recorded no paired spread (it had no baseline of
    /// its own): the next run is the first to measure one.
    FirstPair { from_run: String },
    /// Nothing to pair against: the verdict would be `no_baseline`.
    NoBaseline,
}

pub(crate) struct Row {
    pub(crate) label: String,
    /// This target's generations and the judge calls on them.
    pub(crate) cost: CostEstimate,
    pub(crate) floor: Floor,
}

pub(crate) struct Plan {
    pub(crate) name: String,
    /// Canonical `provider/model` of the judge; `None` when no dimension is model-judged.
    pub(crate) judge: Option<String>,
    pub(crate) n_cases: usize,
    pub(crate) gen_samples: u32,
    pub(crate) samples: u32,
    pub(crate) rows: Vec<Row>,
    pub(crate) total: CostEstimate,
    pub(crate) max_cost: f64,
    /// The per-target α the verdict will test at (family-wise [`ALPHA`] over the targets).
    pub(crate) alpha: f64,
    pub(crate) history_from: String,
}

/// The plan for `def` against `history`, priced from `prices` and metered under `routing`. Pure:
/// every input was read already.
pub(crate) fn build(
    routing: Routing,
    def: &Definition,
    prices: &[ModelPriceRow],
    history: &[BenchmarkRun],
    (gen_samples, samples): (u32, u32),
    max_cost: f64,
) -> Plan {
    let (jp, jm) = parse_judge_spec(&def.judge);
    let cost = |targets: &[BenchTarget]| {
        estimate_compare(
            routing,
            prices,
            targets,
            def.n_cases,
            (gen_samples, samples),
            def.model_judged.then_some((jp.as_str(), jm.as_str())),
        )
    };
    let alpha = bonferroni_alpha(ALPHA, def.targets.len());
    let instrument = Instrument {
        rubric_id: def.rubric_id.clone(),
        ..Instrument::new(&def.judge, None)
    };
    // The planned run's cases, for the one rule that picks a baseline: it must share a case.
    let planned: Vec<CaseScore> = (1..=def.n_cases as u32)
        .map(|c| CaseScore::new(c, 0.0))
        .collect();
    let rows = def
        .targets
        .iter()
        .map(|t| {
            let label = t.display_label();
            let comparable = Comparable {
                target: &label,
                current: &planned,
                dsv: None,
                instrument: &instrument,
            };
            Row {
                cost: cost(std::slice::from_ref(t)),
                floor: floor(history, &comparable, def.n_cases, alpha),
                label,
            }
        })
        .collect();
    Plan {
        name: def.name.clone(),
        judge: def
            .model_judged
            .then(|| lighttrack_core::canonical_judge_key(&def.judge)),
        n_cases: def.n_cases,
        gen_samples: gen_samples.max(1),
        samples: samples.max(1),
        rows,
        total: cost(&def.targets),
        max_cost,
        alpha,
        history_from: def.history_from.clone(),
    }
}

fn floor(history: &[BenchmarkRun], c: &Comparable, n_cases: usize, alpha: f64) -> Floor {
    let Some((run, _)) = previous_run(history, c) else {
        return Floor::NoBaseline;
    };
    let from_run = run.id.clone();
    let sd = run
        .report
        .pointer("/significance/power/sd_paired")
        .and_then(Value::as_f64);
    match sd.and_then(|sd| PowerBlock::from_sd(sd, n_cases, alpha)) {
        Some(power) => Floor::Predicted {
            power: power.rounded(),
            from_run,
        },
        None => Floor::FirstPair { from_run },
    }
}

fn model_judged(dimensions: &[lighttrack_core::rubric::RubricDimension]) -> bool {
    dimensions.iter().any(|d| d.kind.is_llm())
}

fn runs_of(cli: &Cli, http: &reqwest::blocking::Client, id: &str) -> Vec<BenchmarkRun> {
    get(cli, http, &format!("/v1/benchmarks/{id}/runs")).unwrap_or_default()
}

/// Resolve what `bench` would run and the history it would pair against, with GETs only.
pub(crate) fn gather(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    a: &BenchArgs,
) -> Result<(Definition, Vec<BenchmarkRun>)> {
    match (a.spec, a.benchmark) {
        (Some(path), _) => {
            let s = spec::load(path)?;
            let judge = s.judge_or(&cli.model).to_string();
            let found = spec::find(cli, http, &s, a.project, &judge);
            let mut runs = found
                .as_ref()
                .map_or(Vec::new(), |b| runs_of(cli, http, &b.id));
            let mut rubric_id = found.as_ref().map(bench::pinned_rubric_id);
            let mut history_from = match &found {
                Some(b) => format!("benchmark {}", b.id),
                None => "none (this spec is not stored yet)".to_string(),
            };
            // A fresh API has no history; `bench --baseline` would seed it from the file, so the
            // plan reads the same file instead of predicting from nothing.
            if let (false, Some(file)) = (runs.iter().any(|r| r.finished_at.is_some()), a.baseline)
            {
                let digest = spec::spec_digest(&s, &cli.model);
                if let Ok(seeded) = spec::read_baseline(file, &digest) {
                    runs = seeded
                        .into_iter()
                        .filter_map(|r| serde_json::from_value(r).ok())
                        .collect();
                    // The file's runs were scored under another API's rubric id.
                    rubric_id = None;
                    history_from = format!("baseline file {file}");
                }
            }
            let def = Definition {
                name: s.name.clone(),
                judge,
                rubric_id,
                model_judged: model_judged(&s.rubric.dimensions),
                n_cases: s.cases.len(),
                targets: s.targets,
                history_from,
            };
            Ok((def, runs))
        }
        (None, Some(id)) => {
            let b: Benchmark = get(cli, http, &format!("/v1/benchmarks/{id}"))?;
            let mut n_cases = b.dataset.len();
            if let Some(ds) = b.dataset_ref.as_deref() {
                let items: Vec<DatasetItem> = get(cli, http, &format!("/v1/datasets/{ds}/items"))
                    .with_context(|| format!("reading dataset {ds}"))?;
                n_cases += items.len();
            }
            let rubric: Option<Rubric> = match &b.rubric_id {
                Some(rid) => Some(get(cli, http, &format!("/v1/rubrics/{rid}"))?),
                None => None,
            };
            let def = Definition {
                name: b.name.clone(),
                judge: b.judge_model.clone(),
                rubric_id: Some(bench::pinned_rubric_id(&b)),
                // A freeform rubric (no stored one) is always model-judged.
                model_judged: rubric.as_ref().is_none_or(|r| model_judged(&r.dimensions)),
                targets: bench::parse_targets(&b.target)?,
                n_cases,
                history_from: format!("benchmark {}", b.id),
            };
            Ok((def, runs_of(cli, http, &b.id)))
        }
        (None, None) => anyhow::bail!("bench --plan needs --benchmark <id> or --spec <file>"),
    }
}

/// Print the plan and return the exit code, which is always 0: a plan decides nothing.
pub(crate) fn run(cli: &Cli, http: &reqwest::blocking::Client, a: &BenchArgs) -> Result<i32> {
    let (def, history) = gather(cli, http, a)?;
    let prices = bench::fetch_prices(cli, http);
    // `--bare` sends `claude -p` to the key, so it is part of the routing a plan prices by.
    let routing = Routing {
        bare: cli.bare,
        ..Routing::current()
    };
    let plan = build(
        routing,
        &def,
        &prices,
        &history,
        (a.gen_samples, a.samples),
        cli.max_cost,
    );
    print!("{}", render::text(&plan));
    Ok(0)
}
