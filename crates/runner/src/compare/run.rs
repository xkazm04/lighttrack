use anyhow::Result;
use lighttrack_core::time::Timestamp;
use serde_json::Value;

use lighttrack_core::{
    family_of, BenchTarget, BenchmarkRun, Difficulty, ModelPriceRow, ProviderFamily, Rubric,
};
use lighttrack_engine::{parse_judge_spec, probe_openai_base, same_family, Routing};

use super::acc::TargetAcc;
use super::cell::{compute_cell, Cell, CellCtx};
use super::health::{TargetHealth, OPEN_AFTER_FAILURES};
use super::matrix::MatrixAcc;
use super::params::{CompareParams, RunCtx};
use super::persist::persist_matrix;
use super::summary::build_summary;
use crate::budget::{estimate_compare, Budget};
use crate::http::get;
use crate::util::{join_csv, parallel_map};

/// How a comparison ended: refused before spending, or run to a summary.
pub(super) enum Outcome {
    Aborted,
    Done(Box<Done>),
}

/// A finished comparison: the headline status, the matrix summary an operator is shown, and the
/// judge inputs the optional pairwise phase reuses.
pub(super) struct Done {
    pub(super) status: String,
    pub(super) summary: Value,
    pub(super) rubric: Option<Rubric>,
    pub(super) prices: Vec<ModelPriceRow>,
    pub(super) jp: String,
    pub(super) jm: String,
}

/// Generate and judge the whole `(target, case)` matrix, post one run per target, and build the
/// cross-target summary. Prints the per-target log as it goes; the summary is returned, not printed.
pub(super) fn compare_matrix(p: &CompareParams) -> Result<Outcome> {
    let CompareParams {
        cli,
        http,
        engine,
        bench,
        cases,
        targets,
        samples,
        gen_samples,
        jobs,
        report_extra,
        ctl,
        ..
    } = *p;
    let (jp, jm) = parse_judge_spec(&bench.judge_model);
    let ng = gen_samples.max(1);
    println!(
        "benchmark '{}' COMPARE: {} target(s) × {} case(s), judge={jp}/{jm}, gen_samples={ng}, judge_samples={samples}",
        bench.name,
        targets.len(),
        cases.len(),
    );
    let rubric: Option<Rubric> = match &bench.rubric_id {
        Some(rid) => Some(get(cli, http, &format!("/v1/rubrics/{rid}"))?),
        None => None,
    };
    // Agent targets (track residue): every reason such a run could not be scored is refused here,
    // before the estimate and long before a harness spends seat time on an ungradeable patch.
    let agents = crate::agent_target::preflight(p, rubric.as_ref())?;
    // For providers whose API doesn't return a $ cost (e.g. Gemini/OpenAI), price by tokens from the DB.
    let prices: Vec<ModelPriceRow> = crate::bench::fetch_prices(cli, http);

    // Cost pre-flight, matching pairwise's contract: print the call count and a dollar estimate
    // BEFORE the first paid call, and refuse to start a matrix that blows past `--max-cost`. A
    // compare run costs `targets × cases × gen_samples × (1 generation + judge_samples judge calls)`;
    // until now a fat-fingered `--gen-samples` was discovered only after it had been spent.
    let bench_targets: Vec<BenchTarget> = targets.iter().map(|r| r.target.clone()).collect();
    // A rubric with no `llm` dimension is scored mechanically and never calls the judge, so it must
    // not be estimated — or warned about — as though it did. A freeform rubric (no stored rubric)
    // is always model-judged.
    let model_judged = rubric
        .as_ref()
        .is_none_or(|r| r.dimensions.iter().any(|d| d.kind.is_llm()));
    // Which calls a subscription seat pays for, asked once of the engine that routes them
    // (`--bare` included): their list price is reported beside the estimate and never held to
    // `--max-cost`.
    let routing = Routing::of(engine);
    // A targeted re-run (`--cases`) pays for, and is estimated over, only the cases it names.
    let subset = crate::case_subset::CaseSubset::from_extra(report_extra);
    if let Some(b) = subset.banner(cases.len()) {
        println!("  {b}");
    }
    let estimate = estimate_compare(
        routing,
        &prices,
        &bench_targets,
        subset.count(cases.len()),
        (ng, samples),
        model_judged.then_some((jp.as_str(), jm.as_str())),
    );
    println!("  {}", estimate.line());
    if !estimate.unpriced.is_empty() {
        println!(
            "  warning: no price book entry for {} — the estimate below excludes them. The run's \
             recorded cost is undercounted too, unless the provider returns its own $ (the \
             OpenRouter and HTTP-target adapters do)",
            join_csv(&estimate.unpriced)
        );
    }
    // A queued job may carry its own, lower ceiling (an operate key must state one). The ceiling
    // binds paid dollars only; seat calls carry a list price and no bill.
    let max_cost = ctl.max_cost(cli.max_cost);
    if estimate.over(max_cost) {
        println!(
            "  ABORT (compare): estimated ${:.2} exceeds --max-cost ${:.2}. Re-run with \
             --max-cost {:.2} to proceed, or reduce targets/cases/--gen-samples.",
            estimate.usd,
            max_cost,
            // 10% headroom: the estimate is nominal, so a ceiling set to exactly it would halt the
            // very run the operator just approved.
            (estimate.usd * 1.1).max(0.01),
        );
        return Ok(Outcome::Aborted);
    }
    // The live ceiling. The pre-flight is an estimate over nominal token counts; this is the real
    // money, checked at every case boundary.
    let budget = Budget::new(max_cost);
    let history: Vec<BenchmarkRun> =
        get(cli, http, &format!("/v1/benchmarks/{}/runs", bench.id)).unwrap_or_default();
    let dsv = report_extra
        .and_then(|e| e.get("dataset_version"))
        .and_then(Value::as_u64);
    // Every target is an independent hypothesis test against the same baseline, so the family-wise
    // error rate — not the per-test one — is what an operator actually experiences.
    let m = targets.len().max(1);
    let n_c = cases.len();
    let total_cells = targets.len() * n_c;
    // One breaker per target, consulted at each cell boundary. In-memory and run-scoped on purpose:
    // its whole evidence base is this run's cells, and carrying a streak across runs would open a
    // breaker on yesterday's incident.
    let health = TargetHealth::new(targets.len(), OPEN_AFTER_FAILURES);
    let cell_cx = CellCtx {
        engine,
        jp: &jp,
        jm: &jm,
        rubric: &rubric,
        bench,
        ng,
        samples,
        prices: &prices,
        budget: &budget,
        routing,
        ctl,
        health: &health,
        agents: agents.as_ref(),
    };
    // Generate + judge the WHOLE (target, case) matrix with up to `jobs` concurrency. Cells are
    // folded below in (target, case) order, so aggregation is byte-identical at any `--jobs`; see
    // `cell_matrix_is_order_independent`.
    let cells: Vec<Cell> = parallel_map(total_cells, jobs, |idx| {
        let (ti, ci) = (idx / n_c.max(1), idx % n_c.max(1));
        if !subset.runs(ci + 1) {
            return Cell::unselected();
        }
        let cell = compute_cell(&cell_cx, &targets[ti], &cases[ci], ti);
        // Live progress: the job's status line used to be written once at claim time and never
        // again, so a 500-case run looked identical at second 1 and minute 40.
        ctl.tick(targets.len() * subset.count(n_c));
        cell
    });
    let cancelled = ctl.cancelled();
    let mut cells = cells.into_iter();

    // **What actually answered**, resolved once per run rather than once per row, because it is a
    // property of the endpoint and not of a target. Only asked when `LIGHTTRACK_OPENAI_BASE`
    // re-points the OpenAI-compatible origin AND some target takes that path — otherwise generation
    // goes to the vendor's documented address, whose identity that address already establishes, and
    // nothing is fetched. See `lighttrack_core::endpoint_identity` for why the declared provider is
    // not enough on a re-pointed base.
    let endpoint_identity = bench_targets
        .iter()
        .any(|t| t.kind.is_model() && family_of(&t.provider) == ProviderFamily::OpenAi)
        .then(|| probe_openai_base(&Timestamp::now().date_naive().to_string()))
        .flatten();

    // The corpus's difficulty ladder, indexed by `case id − 1` — the same 1-based identity every
    // logged case and every `CaseScore` carries. `BenchmarkCase::difficulty` reached this function
    // and was dropped on the floor until now, which is how a live 6-target run spent two thirds of
    // its calls on two tiers that separated nothing and could not say so. See `stats::tiers`.
    let case_tiers: Vec<Option<Difficulty>> = cases.iter().map(|c| c.difficulty).collect();

    let cx = RunCtx {
        p,
        jp,
        jm,
        ng,
        budget,
        history,
        dsv,
        m,
        n_c,
        cancelled,
        case_tiers,
        endpoint_identity,
        estimate_usd: estimate.usd,
    };
    let mut mx = MatrixAcc {
        rows: Vec::new(),
        statuses: Vec::new(),
        per_target: Vec::new(),
        all_price_warnings: estimate.unpriced.clone(),
        any_skipped: false,
        ladder: Vec::new(),
        run_ids: Vec::new(),
    };

    for (ti, rt) in targets.iter().enumerate() {
        let t = &rt.target;
        // An agent target is keyed by what it is — harness, config digest, model — not by what the
        // spec called it: this one string is the run's `target`, the score label and the key the
        // previous run is looked up under, so an edited config starts with no baseline to inherit.
        let agent = agents.as_ref().and_then(|a| a.identity(ti));
        let label = agent.map_or_else(|| t.display_label(), |id| id.key.clone());
        match agent {
            Some(_) => println!("\n-- target {label} ({}) --", t.display_label()),
            None => println!("\n-- target {label} --"),
        }
        // One run per target, so the run id is minted per target — before judging, so every case
        // posted is run-scoped even if this target's run post later fails.
        let run_id = lighttrack_core::new_id();
        // Self-preference (BENCHMARK_FRAMEWORK §3, "the four bias controls"): a judge from the same
        // lab as the target it grades tends to favour it. Documented as a control since the
        // framework was written and, until now, enforced by nothing. Warn and RECORD — never fail a
        // run: a same-family pairing is sometimes exactly what the operator wants to measure.
        // `family_provider` is the target's provider for a model and its HOST for an endpoint, so
        // an opaque service can never read as "the judge's own family" on a declared provider id.
        let (jp, jm) = (&cx.jp, &cx.jm);
        let self_preference = same_family(jp, jm, &t.family_provider(), &t.model);
        if self_preference {
            eprintln!(
                "  warning: SELF-PREFERENCE — judge {jp}/{jm} and target {}/{} are the same model \
                 family; this target's scores are biased upward. Judge on a different family (or \
                 use pairwise with a neutral judge) before publishing them.",
                t.provider, t.model
            );
        }

        let mut acc = TargetAcc {
            self_preference,
            agent: agent.map(|id| id.report(t)),
            ..Default::default()
        };
        // This target's slice of the matrix, folded in case order so cost/latency/agreement
        // aggregation is identical to the old sequential path.
        let target_cells: Vec<Cell> = cells.by_ref().take(n_c).collect();
        for (i, cell) in target_cells.into_iter().enumerate() {
            acc.fold_cell(&cx, rt, &label, &run_id, i, cell);
        }
        let verdict = acc.finish(&cx, rt, &label, &mut mx);
        acc.post_run(&cx, rt, &label, &run_id, verdict, &mut mx)?;
        mx.run_ids.push(run_id);
    }

    let (status, summary) = build_summary(&cx, &mx);
    // Minted here, not at the start: an aborted or failed comparison has nothing to name.
    let matrix_id = lighttrack_core::new_id();
    persist_matrix(p, &matrix_id, &mx, &status, &summary);
    Ok(Outcome::Done(Box::new(Done {
        status,
        summary,
        rubric,
        prices,
        jp: cx.jp,
        jm: cx.jm,
    })))
}
