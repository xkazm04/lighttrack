//! The queue of a label session, and the bound that stops a hopeless one.
//!
//! Pure: the API resolves a comparison's cells into [`Candidate`]s, this picks which to ask about
//! and in what order.
//!
//! **Half from each side of the judge.** The human-fail class lives mostly where the judge failed,
//! and the trust rule needs ten of each class; a uniform sample of 40 from a run that passed 82%
//! of its cells would carry seven judge-fail cells. So the queue takes half its budget from each
//! stratum (all of a stratum that is smaller), and the result is reweighted to the population
//! ([`crate::kappa_interval`]).
//!
//! **Spread across cases.** Four targets answer each case and their verdicts move together, so
//! four cells of one case are worth much less than one cell of four cases. Inside a stratum the
//! queue takes one cell per case before any case gives a second.
//!
//! **An order that says nothing.** The two halves are shuffled together, so position in the queue
//! does not reveal which side of the judge a cell is on. The order is pinned at creation: the
//! generator is seeded from the session id, so a resumed session asks the same questions.

use std::collections::BTreeMap;

use crate::kappa_interval::{kappa, IntervalPair, SplitMix64, Strata};
use crate::label_session::QueueItem;

/// One cell that could be asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub score_id: String,
    pub case_key: String,
    pub judge_pass: bool,
}

/// The eligible population, by the judge's own verdict.
pub fn strata_of(candidates: &[Candidate]) -> Strata {
    let judge_pass = candidates.iter().filter(|c| c.judge_pass).count() as u32;
    Strata {
        judge_pass,
        judge_fail: candidates.len() as u32 - judge_pass,
    }
}

fn shuffle<T>(items: &mut [T], rng: &mut SplitMix64) {
    for i in (1..items.len()).rev() {
        items.swap(i, rng.below(i + 1));
    }
}

/// Up to `quota` cells of one stratum: one per case, in a shuffled case order, before any case
/// repeats.
fn spread<'a>(cells: Vec<&'a Candidate>, quota: usize, rng: &mut SplitMix64) -> Vec<&'a Candidate> {
    let mut by_case: BTreeMap<&str, Vec<&Candidate>> = BTreeMap::new();
    for c in cells {
        by_case.entry(c.case_key.as_str()).or_default().push(c);
    }
    let mut cases: Vec<Vec<&Candidate>> = by_case.into_values().collect();
    for case in &mut cases {
        // Sorted first so the result depends on the seed and the cells, never on input order.
        case.sort_unstable_by(|a, b| a.score_id.cmp(&b.score_id));
        shuffle(case, rng);
    }
    shuffle(&mut cases, rng);
    let mut out = Vec::new();
    let deepest = cases.iter().map(Vec::len).max().unwrap_or(0);
    for round in 0..deepest {
        for case in &cases {
            if out.len() == quota {
                return out;
            }
            if let Some(c) = case.get(round) {
                out.push(*c);
            }
        }
    }
    out.truncate(quota);
    out
}

/// The queue for `budget` labels over `candidates`, seeded by `seed` (the session id).
pub fn sample(candidates: &[Candidate], budget: u32, seed: &str) -> Vec<QueueItem> {
    let mut rng = SplitMix64::seeded([seed]);
    let budget = budget as usize;
    let side = |pass: bool| -> Vec<&Candidate> {
        candidates.iter().filter(|c| c.judge_pass == pass).collect()
    };
    let mut picked = spread(side(false), budget / 2, &mut rng);
    picked.extend(spread(side(true), budget - budget / 2, &mut rng));
    shuffle(&mut picked, &mut rng);
    picked
        .into_iter()
        .map(|c| QueueItem {
            score_id: c.score_id.clone(),
            case_key: c.case_key.clone(),
        })
        .collect()
}

/// κ if every unanswered item of the queue were answered as the judge decided: the most the
/// session can still reach. `None` when that table has one class on a side.
pub fn best_case_kappa(
    answered: &[IntervalPair],
    unanswered_judge_pass: &[bool],
    strata: &Strata,
) -> Option<f64> {
    let mut all: Vec<IntervalPair> = answered.to_vec();
    all.extend(unanswered_judge_pass.iter().map(|&pass| IntervalPair {
        subject: String::new(),
        cluster: String::new(),
        human_pass: pass,
        judge_pass: pass,
    }));
    kappa(&all, Some(strata))
}

/// Whether the session can no longer clear `bar`: agreement on everything still unanswered would
/// not be enough. Never true before the first answer, and never true on an undefined κ, which is
/// a thing more labels can still fix.
pub fn futile(
    answered: &[IntervalPair],
    unanswered_judge_pass: &[bool],
    strata: &Strata,
    bar: f64,
) -> bool {
    !answered.is_empty()
        && !unanswered_judge_pass.is_empty()
        && best_case_kappa(answered, unanswered_judge_pass, strata).is_some_and(|k| k < bar)
}

#[cfg(test)]
#[path = "label_queue_tests.rs"]
mod tests;
