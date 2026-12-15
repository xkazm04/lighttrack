use std::collections::{BTreeSet, HashMap};

use lighttrack_core::{Benchmark, BenchmarkCase, ModelPriceRow, Rubric, ScoreDetail};
use lighttrack_engine::{Determinism, EngineConfig};

use super::health::{Admit, Latch, TargetHealth};
use crate::bench::judge_output;
use crate::budget::{metering_of_target, Budget};
use crate::case_spend::GenSpend;
use crate::runctl::RunControl;
use crate::targets::ResolvedTarget;
use crate::util::cost_or_book;

/// One `(target, case)` cell's independent result: the candidate scores/agreements plus this cell's
/// cost/latency/token contributions. Computed in parallel, then folded in case order so the per-target
/// leaderboard, posted scores, and printed log are byte-identical at any `--jobs`.
pub(super) struct Cell {
    pub(super) cand_scores: Vec<f64>,
    pub(super) judge_agrees: Vec<f64>,
    pub(super) cand_passes: u32,
    pub(super) case_dim_sums: HashMap<String, f64>,
    /// One entry per judged candidate: the judge's full provenance for that candidate. Merged (not
    /// discarded) when the cell's mean score is posted.
    pub(super) cand_details: Vec<ScoreDetail>,
    /// The first judged candidate's text, kept for the posted score (`detail.candidate`). With
    /// `--gen-samples > 1` the score is the mean over every draw and this is draw one of them.
    pub(super) answer: Option<String>,
    pub(super) case_judge_cost: f64,
    pub(super) gen_cost: f64,
    pub(super) gen_tokens: u64,
    pub(super) judge_cost: f64,
    pub(super) judge_tokens: u64,
    pub(super) latencies: Vec<u64>,
    /// What this cell's generations spent, per candidate — the per-case record of tokens, the
    /// reasoning share, latency and cost that the sums above fold away.
    pub(super) spend: GenSpend,
    /// Weakest reproducibility stamp across this cell's *generation* calls. `None` when nothing
    /// generated (the cell errored before its first candidate).
    pub(super) gen_determinism: Option<Determinism>,
    /// Models with no price-book entry seen while pricing this cell (cost undercounted).
    pub(super) price_warnings: BTreeSet<String>,
    /// True when the **generation** call specifically had no price. Tracked apart from
    /// `price_warnings`, which also collects the *judge's* unpriced model: an unpriced judge leaves
    /// this target's run cost perfectly known, and letting it exclude the row from the cost–quality
    /// frontier would be a refusal nothing earned.
    pub(super) gen_unpriced: bool,
    /// First generation/judge error hit while sampling this cell (printed in the sequential fold).
    pub(super) error_msg: Option<String>,
    /// True when the cell was never run because the run's dollar ceiling was already reached. A
    /// skipped cell is NOT an errored one: nothing failed, the operator's budget ran out — and the
    /// difference is what keeps a halted run from reading like a run that judged everything badly.
    pub(super) skipped: bool,
    /// True when this cell was never run because the target's breaker was open (implies `skipped`).
    /// Reported apart from a budget skip: "we stopped paying" and "we stopped believing in this
    /// provider" are different facts about a missing row, and a leaderboard that renders them the
    /// same trades the product's own output for latency.
    pub(super) filtered: bool,
    /// True when this cell was attempted *despite* an open breaker, because every target's breaker
    /// was open. Recorded, never silent: an operator watching traffic climb against a provider
    /// their dashboard shows as open needs the line that says the empty-set rule fired.
    pub(super) breaker_override: bool,
    /// Set when this cell's own generation failed with a class that is not health evidence (refused
    /// configuration, spent seat), or when the cell was skipped because an earlier cell latched
    /// the target. Carries the reason either way.
    pub(super) latch: Option<Latch>,
    /// True when the cell was skipped because of [`Cell::latch`] (implies `skipped`).
    pub(super) latched_skip: bool,
    /// True when a targeted re-run (`--cases`) did not ask for this case (implies `skipped`). Kept
    /// apart from the budget's skips for the reason the health filter is: a case nobody asked for is
    /// not a case the money failed to reach.
    pub(super) unselected: bool,
}

impl Cell {
    /// A cell nothing has happened to yet.
    fn blank() -> Self {
        Cell {
            cand_scores: Vec::new(),
            judge_agrees: Vec::new(),
            cand_passes: 0,
            case_dim_sums: HashMap::new(),
            cand_details: Vec::new(),
            answer: None,
            case_judge_cost: 0.0,
            gen_cost: 0.0,
            gen_tokens: 0,
            judge_cost: 0.0,
            judge_tokens: 0,
            latencies: Vec::new(),
            spend: GenSpend::default(),
            gen_determinism: None,
            price_warnings: BTreeSet::new(),
            gen_unpriced: false,
            error_msg: None,
            skipped: false,
            filtered: false,
            breaker_override: false,
            latch: None,
            latched_skip: false,
            unselected: false,
        }
    }

    /// The cell of a case a targeted re-run did not ask for: never run, never charged.
    pub(super) fn unselected() -> Self {
        Cell {
            skipped: true,
            unselected: true,
            ..Self::blank()
        }
    }
}

/// What one cell needs from the run, borrowed: the fixed inputs of every `(target, case)` call.
#[derive(Clone, Copy)]
pub(super) struct CellCtx<'a> {
    pub(super) engine: &'a EngineConfig,
    pub(super) jp: &'a str,
    pub(super) jm: &'a str,
    pub(super) rubric: &'a Option<Rubric>,
    pub(super) bench: &'a Benchmark,
    pub(super) ng: u32,
    pub(super) samples: u32,
    pub(super) prices: &'a [ModelPriceRow],
    pub(super) budget: &'a Budget,
    /// Which providers a subscription seat answers, fixed for the run.
    pub(super) routing: lighttrack_engine::Routing,
    pub(super) ctl: &'a RunControl<'a>,
    pub(super) health: &'a TargetHealth,
    /// Set when the matrix has `agent` targets: what their cells share (track residue).
    pub(super) agents: Option<&'a crate::agent_target::AgentRun>,
}

/// Generate `ng` candidates for one case from one target and judge each; pure (no printing/posting)
/// so it can run concurrently. A generation/judge error stops sampling this cell and is reported back
/// via `error_msg`; whatever candidates already scored are kept (matching the sequential behaviour).
pub(super) fn compute_cell(
    cx: &CellCtx,
    rt: &ResolvedTarget,
    case: &BenchmarkCase,
    ti: usize,
) -> Cell {
    let CellCtx {
        engine,
        jp,
        jm,
        rubric,
        bench,
        ng,
        samples,
        prices,
        budget,
        routing,
        ctl,
        health,
        agents,
    } = *cx;
    let t = &rt.target;
    // A patch reaches its check byte for byte (see `agent_target::patch_rubric`).
    let rubric = match agents.filter(|_| t.kind.is_agent()) {
        Some(a) => a.rubric(),
        None => rubric,
    };
    let mut cell = Cell::blank();
    // Both stop conditions are checked HERE — at a case boundary, before the first paid call of this
    // cell: the operator's dollar ceiling, and an operator-requested cancellation. Neither ever
    // interrupts a call in flight; which cells get skipped depends on scheduling, that the run is
    // partial does not, and that is what's reported.
    if budget.exhausted() || ctl.cancelled() {
        if budget.exhausted() {
            budget.halt();
        }
        cell.skipped = true;
        return cell;
    }
    // A refused or exhausted target is not retried into a breaker: it is reported as what it is.
    if let Some(l) = health.latched(ti) {
        cell.latch = Some(l);
        cell.latched_skip = true;
        cell.skipped = true;
        return cell;
    }
    // The third stop condition, also at a case boundary and also before the first paid call: this
    // target's health. A ten-target, sixty-case run against a dead provider used to spend sixty
    // calls learning it once.
    match health.admit(ti) {
        Admit::Filtered => {
            cell.filtered = true;
            cell.skipped = true;
            return cell;
        }
        Admit::Override => cell.breaker_override = true,
        Admit::Attempt => {}
    }
    // Pin the candidate exactly as the judge is pinned — but only when one candidate per case was
    // asked for. With `--gen-samples > 1` the operator is deliberately drawing a distribution;
    // temperature 0 would collapse every draw onto the same output and silently delete the feature,
    // so we sample and stamp the run `sampled` rather than quietly claiming reproducibility.
    let pin = ng == 1;
    // Only this — the target's own call failing — is evidence about the target's health.
    let mut generation_failed: Option<(lighttrack_engine::FailureClass, String)> = None;
    for _ in 0..ng {
        // The target decides how it generates: a model call with the RESOLVED prompt (not the
        // target's stored literal), a POST to the operator's own endpoint, or a harness run whose
        // patch is the candidate.
        let gen = match crate::agent_target::generate_or(agents, engine, rt, ti, case, pin) {
            Ok(g) => g,
            Err(e) => {
                cell.error_msg = Some(format!("generation error — {e}"));
                generation_failed = Some((e.class(), e.to_string()));
                break;
            }
        };
        // A pinned call reports what the provider actually honoured (`exact` only with a real seed);
        // an unpinned multi-draw is `sampled` regardless of what the provider could have offered.
        let stamp = if pin {
            gen.determinism
        } else {
            Determinism::Sampled
        };
        cell.gen_determinism = Some(match cell.gen_determinism {
            Some(prev) => prev.weakest(stamp),
            None => stamp,
        });
        let (gc, gpriced) = cost_or_book(
            gen.cost_usd,
            prices,
            &t.provider,
            &t.model,
            gen.input_tokens,
            gen.output_tokens,
        );
        if !gpriced {
            cell.gen_unpriced = true;
            cell.price_warnings
                .insert(format!("{}/{}", t.provider, t.model));
        }
        cell.spend.record(&gen, gc, gpriced);
        cell.gen_cost += gc;
        cell.gen_tokens += gen.input_tokens.unwrap_or(0) + gen.output_tokens.unwrap_or(0);
        if let Some(l) = gen.latency_ms {
            cell.latencies.push(l);
        }
        let jr = match judge_output(
            engine,
            jp,
            jm,
            rubric,
            bench,
            case,
            &gen.output,
            samples,
            prices,
        ) {
            Ok(jr) => jr,
            // Unparseable judge output is not a silent 0.0; stop sampling this cell (and skip the case
            // if none scored) rather than aborting the whole comparison.
            Err(e) => {
                cell.error_msg = Some(format!("judge error — {e}"));
                break;
            }
        };
        if !jr.judge_priced {
            cell.price_warnings.insert(format!("{jp}/{jm}"));
        }
        cell.judge_cost += jr.cost;
        cell.judge_tokens += jr.tokens;
        cell.case_judge_cost += jr.cost;
        cell.cand_scores.push(jr.overall);
        cell.judge_agrees.push(jr.agreement);
        cell.cand_details.push(jr.detail);
        if cell.answer.is_none() {
            cell.answer = Some(gen.output);
        }
        if jr.pass {
            cell.cand_passes += 1;
        }
        for (k, v) in &jr.dimensions {
            *cell.case_dim_sums.entry(k.clone()).or_insert(0.0) += v;
        }
    }
    // Charge the run's ledger with what this cell actually cost, including the spend of a cell that
    // errored part-way: those calls were paid for too. A seat's list price is tallied apart; the
    // cell's own cost fields, and the scores posted from them, keep it either way.
    budget.spend(metering_of_target(routing, t), cell.gen_cost);
    budget.spend(routing.metering_of(jp), cell.judge_cost);
    match &generation_failed {
        Some((class, detail)) => {
            cell.latch = Latch::of(class, detail);
            health.record_failure(ti, class, detail);
        }
        None => health.record(ti, false),
    }
    cell
}
