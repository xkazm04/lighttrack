//! Per-run spend control for benchmark **compare** runs: a pre-flight estimate printed before the
//! first paid call, and a live ceiling that halts the run at a case boundary.
//!
//! This is an *operator ceiling on one benchmark run*, deliberately separate from the ingest limit
//! engine: the judge/scoring engine stays unbudgeted by repo invariant. Nothing here talks to
//! `limit_rules`, and exceeding the ceiling never blocks ingest — it stops spending on this run and
//! marks the results partial.
//!
//! The ceiling is on **money**. A call that runs on a subscription seat (`claude -p` on OAuth, Codex
//! on a ChatGPT login) still carries a dollar figure, but it is a list price the seat's flat fee
//! already covers, so it is tallied apart and reported, never charged. A matrix judged on a seat
//! used to halt after two targets on list-price dollars nobody spent. Both the estimate and the
//! live ledger keep that figure in its own column. Which is which is
//! [`lighttrack_engine::Routing`]'s call, so it follows the engine's own dispatch (`--bare`
//! included). The routing is read once per run and passed in: nothing here consults the
//! environment.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use lighttrack_core::{BenchTarget, ModelPriceRow};
use lighttrack_engine::{Metering, Routing};

use crate::util::price_gen_cost_checked;

/// Dollars are accumulated as integer micro-dollars so concurrent cells can add to one atomic
/// counter without a lock (and without float races); $1e-6 is far below any per-call cost.
const MICROS: f64 = 1_000_000.0;

/// Nominal tokens per call used by the pre-flight estimate. A benchmark's real prompts are unknown
/// before it runs, so this is an ORDER-OF-MAGNITUDE figure — it exists to catch a matrix that is
/// 100× too expensive, not to predict the invoice. The live [`Budget`] enforces the real number.
const EST_GEN_IN: u64 = 1_000;
const EST_GEN_OUT: u64 = 500;
const EST_JUDGE_IN: u64 = 1_500;
const EST_JUDGE_OUT: u64 = 400;

/// How a target's generations are metered: a model target as the engine routes its provider, an
/// agent target (track residue) as its harness's provider, since the harness is that provider's
/// CLI, and an HTTP target as paid (the operator's own endpoint, whatever provider it names).
pub(crate) fn metering_of_target(routing: Routing, t: &BenchTarget) -> Metering {
    if t.kind.is_model() || t.kind.is_agent() {
        routing.metering_of(&t.provider)
    } else {
        Metering::Paid
    }
}

/// A compare matrix's pre-flight cost estimate.
pub(crate) struct CostEstimate {
    pub(crate) gen_calls: usize,
    pub(crate) judge_calls: usize,
    /// Estimated dollars billed per token: the figure `--max-cost` is compared with.
    pub(crate) usd: f64,
    /// How many of the calls above a subscription seat answers.
    pub(crate) seat_calls: usize,
    /// The list price of the calls a subscription seat runs: reported, not held to `--max-cost`,
    /// and not part of `usd`.
    pub(crate) seat_usd: f64,
    /// Paid models with no price-book entry: their share of the estimate is $0, so `usd` is a
    /// LOWER bound whenever this is non-empty. Reported up front instead of only in a nested array.
    pub(crate) unpriced: BTreeSet<String>,
}

impl CostEstimate {
    /// The dollar figure as it may honestly be printed: a tilde estimate, or a lower bound when a
    /// model in it has no price.
    pub(crate) fn dollars(&self) -> String {
        if self.unpriced.is_empty() {
            format!("~${:.2}", self.usd)
        } else {
            format!("≥${:.2}", self.usd)
        }
    }

    /// One line for the pre-flight log.
    pub(crate) fn line(&self) -> String {
        let excluded = if self.unpriced.is_empty() {
            ""
        } else {
            " (unpriced models excluded)"
        };
        let seat = if self.seat_usd > 0.0 {
            format!(
                " + seat (list price) ~${:.2}, not held to --max-cost",
                self.seat_usd
            )
        } else {
            String::new()
        };
        format!(
            "cost pre-flight: {} generation + {} judge call(s) ⇒ {}{excluded}{seat} at {}{}",
            self.gen_calls,
            self.judge_calls,
            self.dollars(),
            nominal_note(),
            self.seat_note().map_or(String::new(), |n| format!("; {n}")),
        )
    }

    /// How many calls the seat half covers, when there is one: said beside the paid figure, never
    /// added to it.
    pub(crate) fn seat_note(&self) -> Option<String> {
        (self.seat_calls > 0).then(|| {
            format!(
                "{} of those call(s) run on a subscription seat: they bill nothing and do not \
                 count against --max-cost",
                self.seat_calls
            )
        })
    }

    /// Whether the pre-flight refuses to start this matrix under `max_cost` (`0` = no ceiling).
    /// Paid dollars only: a matrix that runs entirely on seats is never refused for its price.
    pub(crate) fn over(&self, max_cost: f64) -> bool {
        max_cost > 0.0 && self.usd > max_cost
    }

    /// Add `calls` calls at `each` dollars to the column their metering belongs in. `unpriced`
    /// names a model the book does not know: on the paid side that makes the total a lower bound
    /// and is reported; on the seat side there was never a bill to undercount.
    fn add(&mut self, metering: Metering, calls: usize, each: f64, unpriced: Option<String>) {
        let dollars = each * calls as f64;
        match metering {
            Metering::Paid => {
                self.usd += dollars;
                self.unpriced.extend(unpriced);
            }
            Metering::Seat => {
                self.seat_calls += calls;
                self.seat_usd += dollars;
            }
        }
    }
}

/// The token counts every estimate assumes, as the phrase a printed estimate ends with.
pub(crate) fn nominal_note() -> String {
    format!(
        "a nominal {EST_GEN_IN}/{EST_GEN_OUT} tokens per generation and \
         {EST_JUDGE_IN}/{EST_JUDGE_OUT} per judge call"
    )
}

/// Estimate a compare run's cost BEFORE the first paid call: every target generates `ng` candidates
/// per case, and each candidate is judged `samples` times — when a model judges it at all.
///
/// `judge` is `None` for a rubric with no `llm` dimension, which is scored mechanically and makes
/// **no** judge call. Before this existed an 810-generation run over such a rubric printed "810
/// judge call(s)" and listed the unused judge as unpriced, a pre-flight describing spend that could
/// not happen.
///
/// `routing` decides which of those calls a subscription seat answers; their list price lands in
/// `seat_usd`, not in `usd`, which is the figure `--max-cost` is held to.
pub(crate) fn estimate_compare(
    routing: Routing,
    prices: &[ModelPriceRow],
    targets: &[BenchTarget],
    n_cases: usize,
    (ng, samples): (u32, u32),
    judge: Option<(&str, &str)>,
) -> CostEstimate {
    let per_target_gen = n_cases * ng.max(1) as usize;
    let judge_calls = if judge.is_some() {
        per_target_gen * targets.len() * samples.max(1) as usize
    } else {
        0
    };
    let mut e = CostEstimate {
        gen_calls: per_target_gen * targets.len(),
        judge_calls,
        usd: 0.0,
        seat_calls: 0,
        seat_usd: 0.0,
        unpriced: BTreeSet::new(),
    };
    for t in targets {
        let (c, priced) = price_gen_cost_checked(
            prices,
            &t.provider,
            &t.model,
            Some(EST_GEN_IN),
            Some(EST_GEN_OUT),
        );
        let who = format!("{}/{}", t.provider, t.model);
        e.add(
            metering_of_target(routing, t),
            per_target_gen,
            c,
            (!priced).then_some(who),
        );
    }
    // A judge that is never called has no price to be missing.
    if let Some((jp, jm)) = judge.filter(|_| judge_calls > 0) {
        let (jc, priced) =
            price_gen_cost_checked(prices, jp, jm, Some(EST_JUDGE_IN), Some(EST_JUDGE_OUT));
        let who = format!("{jp}/{jm}");
        e.add(
            routing.metering_of(jp),
            judge_calls,
            jc,
            (!priced).then_some(who),
        );
    }
    e
}

/// A live per-run dollar ceiling. Cells check [`Budget::exhausted`] at a case boundary *before*
/// making a paid call and record what they spent afterwards, so a run whose real cost outruns the
/// pre-flight estimate stops instead of quietly finishing the invoice.
///
/// Two ledgers, one ceiling: paid dollars are what the limit binds; the list price of seat calls
/// is kept beside them and never checked.
pub(crate) struct Budget {
    limit_micros: Option<u64>,
    spent_micros: AtomicU64,
    /// List price of seat-metered calls: reported beside the spend, never compared to the limit.
    seat_micros: AtomicU64,
    halted: AtomicBool,
}

impl Budget {
    /// `limit_usd <= 0` (or non-finite) disables the ceiling.
    pub(crate) fn new(limit_usd: f64) -> Self {
        let limit_micros =
            (limit_usd.is_finite() && limit_usd > 0.0).then(|| (limit_usd * MICROS).round() as u64);
        Budget {
            limit_micros,
            spent_micros: AtomicU64::new(0),
            seat_micros: AtomicU64::new(0),
            halted: AtomicBool::new(false),
        }
    }

    pub(crate) fn limit_usd(&self) -> Option<f64> {
        self.limit_micros.map(|m| m as f64 / MICROS)
    }

    /// Record what a cell's calls cost, in the ledger their metering belongs to: money counts
    /// toward the ceiling, a seat's list price is only tallied.
    pub(crate) fn spend(&self, metering: Metering, usd: f64) {
        if !usd.is_finite() || usd <= 0.0 {
            return;
        }
        let ledger = match metering {
            Metering::Paid => &self.spent_micros,
            Metering::Seat => &self.seat_micros,
        };
        ledger.fetch_add((usd * MICROS).round() as u64, Ordering::Relaxed);
    }

    /// Paid dollars spent: the figure the ceiling is checked against.
    pub(crate) fn spent_usd(&self) -> f64 {
        self.spent_micros.load(Ordering::Relaxed) as f64 / MICROS
    }

    /// The list price of the run's seat calls. Nothing was billed for them.
    pub(crate) fn seat_usd(&self) -> f64 {
        self.seat_micros.load(Ordering::Relaxed) as f64 / MICROS
    }

    /// True once the paid ceiling has been reached; seat calls never exhaust it. Checked before
    /// starting a unit of work, never mid-call: stopping at a case boundary is the contract.
    pub(crate) fn exhausted(&self) -> bool {
        match self.limit_micros {
            None => false,
            Some(limit) => self.spent_micros.load(Ordering::Relaxed) >= limit,
        }
    }

    /// Mark that at least one unit of work was skipped because the ceiling was hit. This — not the
    /// spend figure — is what makes a run report as PARTIAL.
    pub(crate) fn halt(&self) {
        self.halted.store(true, Ordering::Relaxed);
    }

    pub(crate) fn halted(&self) -> bool {
        self.halted.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_seat;
