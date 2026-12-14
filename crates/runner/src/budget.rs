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
//! used to halt after two targets on list-price dollars nobody spent.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use lighttrack_core::{BenchTarget, ModelPriceRow};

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

/// A compare matrix's pre-flight cost estimate.
pub(crate) struct CostEstimate {
    pub(crate) gen_calls: usize,
    pub(crate) judge_calls: usize,
    pub(crate) usd: f64,
    /// The list price of the calls a subscription seat runs: reported, not held to `--max-cost`.
    pub(crate) seat_usd: f64,
    /// Models with no price-book entry: their share of the estimate is $0, so `usd` is a LOWER
    /// bound whenever this is non-empty. Reported up front instead of only in a nested array.
    pub(crate) unpriced: BTreeSet<String>,
}

impl CostEstimate {
    /// One line for the pre-flight log.
    pub(crate) fn line(&self) -> String {
        let dollars = if self.unpriced.is_empty() {
            format!("~${:.2}", self.usd)
        } else {
            format!("≥${:.2} (unpriced models excluded)", self.usd)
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
            "cost pre-flight: {} generation + {} judge call(s) ⇒ {dollars}{seat} at a nominal \
             {EST_GEN_IN}/{EST_GEN_OUT} tokens per generation and {EST_JUDGE_IN}/{EST_JUDGE_OUT} \
             per judge call",
            self.gen_calls, self.judge_calls,
        )
    }
}

/// Whether a target's generations run on a subscription seat, given the engine's verdict per
/// provider. An HTTP target is the operator's own endpoint, whatever provider it names.
pub(crate) fn target_on_seat(t: &BenchTarget, is_seat: &dyn Fn(&str) -> bool) -> bool {
    t.http_url().is_none() && is_seat(&t.provider)
}

/// Estimate a compare run's cost BEFORE the first paid call: every target generates `ng` candidates
/// per case, and each candidate is judged `samples` times — when a model judges it at all.
///
/// `judge` is `None` for a rubric with no `llm` dimension, which is scored mechanically and makes
/// **no** judge call. Before this existed an 810-generation run over such a rubric printed "810
/// judge call(s)" and listed the unused judge as unpriced, a pre-flight describing spend that could
/// not happen.
///
/// `is_seat` says which providers run on a subscription seat (`lighttrack_engine::seat_metered`);
/// their share lands in `seat_usd`, not in `usd`, which is the figure `--max-cost` is held to.
pub(crate) fn estimate_compare(
    prices: &[ModelPriceRow],
    targets: &[BenchTarget],
    n_cases: usize,
    ng: u32,
    samples: u32,
    judge: Option<(&str, &str)>,
    is_seat: &dyn Fn(&str) -> bool,
) -> CostEstimate {
    let per_target_gen = n_cases * ng.max(1) as usize;
    let judge_calls = if judge.is_some() {
        per_target_gen * targets.len() * samples.max(1) as usize
    } else {
        0
    };
    let mut unpriced: BTreeSet<String> = BTreeSet::new();
    let (mut usd, mut seat_usd) = (0.0, 0.0);
    for t in targets {
        let (c, priced) = price_gen_cost_checked(
            prices,
            &t.provider,
            &t.model,
            Some(EST_GEN_IN),
            Some(EST_GEN_OUT),
        );
        if !priced {
            unpriced.insert(format!("{}/{}", t.provider, t.model));
        }
        let share = c * per_target_gen as f64;
        if target_on_seat(t, is_seat) {
            seat_usd += share;
        } else {
            usd += share;
        }
    }
    // A judge that is never called has no price to be missing.
    if let Some((jp, jm)) = judge.filter(|_| judge_calls > 0) {
        let (jc, judge_priced) =
            price_gen_cost_checked(prices, jp, jm, Some(EST_JUDGE_IN), Some(EST_JUDGE_OUT));
        if !judge_priced {
            unpriced.insert(format!("{jp}/{jm}"));
        }
        let share = jc * judge_calls as f64;
        if is_seat(jp) {
            seat_usd += share;
        } else {
            usd += share;
        }
    }
    CostEstimate {
        gen_calls: per_target_gen * targets.len(),
        judge_calls,
        usd,
        seat_usd,
        unpriced,
    }
}

/// A live per-run dollar ceiling. Cells check [`Budget::exhausted`] at a case boundary *before*
/// making a paid call and record what they spent afterwards, so a run whose real cost outruns the
/// pre-flight estimate stops instead of quietly finishing the invoice.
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

    /// Record a cell's actual spend.
    pub(crate) fn spend(&self, usd: f64) {
        add_usd(&self.spent_micros, usd);
    }

    /// Record calls by where they were paid: money counts toward the ceiling, a seat's list price
    /// is only tallied.
    pub(crate) fn charge(&self, usd: f64, on_seat: bool) {
        if on_seat {
            add_usd(&self.seat_micros, usd);
        } else {
            self.spend(usd);
        }
    }

    pub(crate) fn spent_usd(&self) -> f64 {
        self.spent_micros.load(Ordering::Relaxed) as f64 / MICROS
    }

    pub(crate) fn seat_usd(&self) -> f64 {
        self.seat_micros.load(Ordering::Relaxed) as f64 / MICROS
    }

    /// True once the ceiling has been reached. Checked before starting a unit of work, never
    /// mid-call: stopping at a case boundary is the contract.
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

fn add_usd(counter: &AtomicU64, usd: f64) {
    if usd.is_finite() && usd > 0.0 {
        counter.fetch_add((usd * MICROS).round() as u64, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests;
