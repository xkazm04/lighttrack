//! Drawing the trials: each case asked of both models several times and graded with the spec's
//! rubric, through the same [`LocalRun`] `try` and `spec admit` use. Nothing is posted.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use lighttrack_core::{BenchTarget, BenchmarkCase, CaseTrials};
use lighttrack_engine::Metering;

use crate::budget::Budget;
use crate::compare::health::Latch;
use crate::local_run::LocalRun;
use crate::util::parallel_map;

const SIDES: [&str; 2] = ["target", "reference"];

/// What a live run spent and what it did not finish.
pub(super) struct RunFacts {
    pub(super) paid_usd: f64,
    /// List price of the calls a subscription seat answered. Nothing was billed for them.
    pub(super) seat_usd: f64,
    pub(super) unpriced_calls: usize,
    pub(super) max_cost: Option<f64>,
    /// Why the run ended with cases still to ask, when it did.
    pub(super) stopped: Option<String>,
    pub(super) crashed: Vec<Crashed>,
}

/// The trials of one side of one case that produced no verdict, with the first error.
pub(super) struct Crashed {
    pub(super) case: String,
    pub(super) side: &'static str,
    pub(super) trials: u32,
    pub(super) error: String,
}

/// Everything one trial needs, fixed for the run.
pub(super) struct Draws<'a> {
    pub(super) local: &'a LocalRun<'a>,
    /// Target, then reference, as in [`SIDES`].
    pub(super) pair: [&'a BenchTarget; 2],
    pub(super) metering: [Metering; 2],
    pub(super) judge_metering: Metering,
    /// Per side.
    pub(super) trials: u32,
    pub(super) jobs: usize,
    pub(super) max_cost: f64,
}

/// One trial's end.
enum Trial {
    Graded(bool),
    Crashed(String),
    /// Another trial of the case crashed first, so the case is unmeasured whatever this one says.
    Pointless,
    /// The run had already stopped.
    Undrawn,
}

/// Draw `d.trials` per side of every case in `runnable` (a row of `rows`, and its case) and count
/// the finished ones into `rows`. Ordered case by case, so a run the ceiling stops leaves whole
/// cases behind rather than a little of each.
pub(super) fn draw_all(
    d: &Draws,
    runnable: &[(usize, &BenchmarkCase)],
    rows: &mut [CaseTrials],
) -> RunFacts {
    let per_side = d.trials as usize;
    let at = |idx: usize| (idx / (2 * per_side), (idx / per_side) % 2);
    let budget = Budget::new(d.max_cost);
    let lost: Vec<AtomicBool> = runnable.iter().map(|_| AtomicBool::new(false)).collect();
    // A refused model or a spent seat fails every later call the same way, and a case needs both
    // models and the judge: the first one ends the run, or the rest would be paid for and then
    // reported unmeasured.
    let gone: OnceLock<String> = OnceLock::new();
    let results = parallel_map(runnable.len() * 2 * per_side, d.jobs, |idx| {
        let (k, side) = at(idx);
        if lost[k].load(Ordering::Relaxed) {
            return (Trial::Pointless, 0);
        }
        if budget.exhausted() {
            budget.halt();
            return (Trial::Undrawn, 0);
        }
        if gone.get().is_some() {
            return (Trial::Undrawn, 0);
        }
        let draw = d.local.draw(d.pair[side], runnable[k].1, false);
        budget.spend(d.metering[side], draw.generated.usd);
        budget.spend(d.judge_metering, draw.judged.usd);
        let unpriced = draw.generated.unpriced + draw.judged.unpriced;
        let trial = match draw.scored {
            Ok((_, pass)) => Trial::Graded(pass),
            Err(e) => {
                lost[k].store(true, Ordering::Relaxed);
                let error = e.to_string();
                if Latch::of(&e.class(), &error).is_some() {
                    let who = if draw.generation_failed {
                        SIDES[side]
                    } else {
                        "judge"
                    };
                    gone.get_or_init(|| format!("the {who} model cannot be used ({error})"));
                }
                Trial::Crashed(error)
            }
        };
        (trial, unpriced)
    });

    let mut crashed: Vec<Crashed> = Vec::new();
    let (mut unpriced_calls, mut undrawn) = (0, 0);
    for (idx, (trial, unpriced)) in results.into_iter().enumerate() {
        let (k, side) = at(idx);
        let row = &mut rows[runnable[k].0];
        unpriced_calls += unpriced;
        match trial {
            Trial::Pointless => {}
            Trial::Undrawn => undrawn += 1,
            Trial::Graded(pass) => {
                let (passes, trials) = match side {
                    0 => (&mut row.target_passes, &mut row.target_trials),
                    _ => (&mut row.reference_passes, &mut row.reference_trials),
                };
                *passes += u32::from(pass);
                *trials += 1;
            }
            Trial::Crashed(error) => match crashed.last_mut() {
                Some(c) if c.case == row.case && c.side == SIDES[side] => c.trials += 1,
                _ => crashed.push(Crashed {
                    case: row.case.clone(),
                    side: SIDES[side],
                    trials: 1,
                    error,
                }),
            },
        }
    }
    let why = match gone.into_inner() {
        Some(gone) if !budget.halted() => gone,
        _ => format!("the --max-cost ceiling of ${:.2} was reached", d.max_cost),
    };
    RunFacts {
        paid_usd: budget.spent_usd(),
        seat_usd: budget.seat_usd(),
        unpriced_calls,
        max_cost: budget.limit_usd(),
        stopped: (undrawn > 0).then(|| format!("{why}; {undrawn} trial(s) were not drawn")),
        crashed,
    }
}
