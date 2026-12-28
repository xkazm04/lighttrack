//! Which screened traces the paid judge reads. Pure: the same candidates give the same answer in
//! any order, on any worker.
//!
//! The random slice comes first and is chosen by a hash of the trace id over the **whole** window,
//! traces judged by an earlier cycle included. Drawing it from what is left to judge would not be
//! random: earlier cycles took the suspicious traces out, so a failure rate estimated from it would
//! read low.

use std::cmp::Ordering;

use lighttrack_core::AdmittedBy;

use super::window::slice_rank;

/// A trace as admission sees it.
#[derive(Debug, Clone)]
pub(super) struct Candidate {
    pub(super) trace_id: String,
    pub(super) is_error: bool,
    /// The stable sample chose it. False for an error trace taken only by policy, which would tilt
    /// a random slice toward errors.
    pub(super) in_sample: bool,
    /// Already has a verdict that holds, so it costs nothing and needs no place in the budget.
    pub(super) judged: bool,
    /// `None` when its screen failed: it cannot be ranked, only drawn or admitted as an error.
    pub(super) suspicion: Option<f64>,
}

/// The random slice of a window: indexes into `c`, lowest rank first.
pub(super) fn random_slice(c: &[Candidate], budget: Option<usize>, share: f64) -> Vec<usize> {
    let mut pool: Vec<usize> = (0..c.len()).filter(|&i| c[i].in_sample).collect();
    pool.sort_by(|&a, &b| by_rank(c, a, b));
    pool.truncate(slice_size(
        budget.unwrap_or(pool.len()).min(pool.len()),
        share,
    ));
    pool
}

/// At least one whenever a share was asked for: a slice that rounds to nothing would leave every
/// verdict chosen by suspicion, and no rate could be estimated from any of them.
fn slice_size(places: usize, share: f64) -> usize {
    if share <= 0.0 || places == 0 {
        return 0;
    }
    ((places as f64 * share).round() as usize).clamp(1, places)
}

/// The traces to judge, in the order they were admitted, never more than `budget`.
pub(super) fn admit(
    c: &[Candidate],
    slice: &[usize],
    budget: Option<usize>,
    errors_always: bool,
) -> Vec<(usize, AdmittedBy)> {
    let places = budget.unwrap_or(usize::MAX);
    let mut taken = vec![false; c.len()];
    let mut out = Vec::new();
    let mut take = |from: Vec<usize>, by: AdmittedBy| {
        for i in from {
            if out.len() < places && !taken[i] && !c[i].judged {
                taken[i] = true;
                out.push((i, by));
            }
        }
    };
    take(slice.to_vec(), AdmittedBy::Random);
    let mut ranked: Vec<usize> = (0..c.len()).collect();
    ranked.sort_by(|&a, &b| {
        let s = |i: usize| c[i].suspicion.unwrap_or(-1.0);
        s(b).total_cmp(&s(a)).then_with(|| by_rank(c, a, b))
    });
    if errors_always {
        let errors = ranked.iter().copied().filter(|&i| c[i].is_error);
        take(errors.collect(), AdmittedBy::Error);
    }
    ranked.retain(|&i| c[i].suspicion.is_some());
    take(ranked, AdmittedBy::Suspicion);
    out
}

fn by_rank(c: &[Candidate], a: usize, b: usize) -> Ordering {
    let key = |i: usize| (slice_rank(&c[i].trace_id), c[i].trace_id.as_str());
    key(a).cmp(&key(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(n: usize) -> Vec<Candidate> {
        (0..n)
            .map(|i| Candidate {
                trace_id: format!("trace-{i}"),
                is_error: i % 7 == 0,
                in_sample: true,
                judged: false,
                suspicion: Some((i * 37 % 100) as f64 / 100.0),
            })
            .collect()
    }

    /// The admitted ids with their reasons, and how each came to be.
    fn run(
        c: &[Candidate],
        budget: Option<usize>,
        share: f64,
        errors: bool,
    ) -> Vec<(String, AdmittedBy)> {
        admit(c, &random_slice(c, budget, share), budget, errors)
            .into_iter()
            .map(|(i, by)| (c[i].trace_id.clone(), by))
            .collect()
    }

    fn drawn(a: &[(String, AdmittedBy)]) -> Vec<String> {
        a.iter()
            .filter(|(_, by)| *by == AdmittedBy::Random)
            .map(|(id, _)| id.clone())
            .collect()
    }

    #[test]
    fn the_budget_is_never_exceeded_and_no_trace_is_admitted_twice() {
        let c = window(60);
        for budget in 0..70 {
            for share in [0.0, 0.2, 0.5, 1.0] {
                for errors in [false, true] {
                    let a = run(&c, Some(budget), share, errors);
                    assert_eq!(a.len(), budget.min(60), "{budget} {share} {errors}");
                    let mut ids: Vec<_> = a.iter().map(|(id, _)| id).collect();
                    ids.sort();
                    ids.dedup();
                    assert_eq!(ids.len(), a.len());
                }
            }
        }
        assert_eq!(run(&c, None, 0.2, false).len(), 60);
    }

    #[test]
    fn the_order_the_traces_arrived_in_changes_nothing() {
        let c = window(60);
        let expected = run(&c, Some(20), 0.25, true);
        for turn in [1, 13, 59] {
            let mut moved = c.clone();
            moved.rotate_left(turn);
            moved.reverse();
            assert_eq!(run(&moved, Some(20), 0.25, true), expected);
        }
    }

    #[test]
    fn the_random_slice_does_not_depend_on_suspicion_errors_or_earlier_verdicts() {
        let c = window(80);
        let slice = random_slice(&c, Some(20), 0.25);
        assert_eq!(slice.len(), 5);
        let mut other = c.clone();
        for (i, x) in other.iter_mut().enumerate() {
            x.suspicion = (i % 3 > 0).then_some(1.0 - x.suspicion.unwrap_or(0.0));
            x.is_error = !x.is_error;
            x.judged = i % 2 == 0;
        }
        assert_eq!(random_slice(&other, Some(20), 0.25), slice);
    }

    #[test]
    fn places_go_to_the_slice_then_errors_then_the_most_suspicious() {
        let c = window(40);
        let a = run(&c, Some(12), 0.25, true);
        let of = |by| a.iter().filter(|(_, x)| *x == by).count();
        assert_eq!(of(AdmittedBy::Random), 3);
        // Six of the forty are errors; the slice may already hold some of them.
        let errors_drawn = c
            .iter()
            .filter(|x| x.is_error && drawn(&a).contains(&x.trace_id))
            .count();
        assert_eq!(of(AdmittedBy::Error), 6 - errors_drawn);
        let least = a
            .iter()
            .filter(|(_, by)| *by == AdmittedBy::Suspicion)
            .filter_map(|(id, _)| c.iter().find(|x| x.trace_id == *id)?.suspicion)
            .fold(1.0, f64::min);
        for x in &c {
            if !a.iter().any(|(id, _)| *id == x.trace_id) {
                assert!(x.suspicion <= Some(least), "{x:?} left out below {least}");
            }
        }
        // Without the policy an error waits its turn like any other trace.
        assert!(run(&c, Some(12), 0.25, false)
            .iter()
            .all(|(_, by)| *by != AdmittedBy::Error));
    }

    #[test]
    fn a_judged_trace_takes_no_place_and_an_unranked_one_is_only_drawn() {
        let mut c = window(10);
        for x in &mut c {
            x.judged = true;
        }
        assert!(run(&c, Some(5), 0.4, true).is_empty());
        for x in &mut c {
            x.judged = false;
            x.is_error = false;
            x.suspicion = None;
        }
        let a = run(&c, Some(5), 0.4, true);
        assert_eq!((a.len(), drawn(&a).len()), (2, 2));
    }

    /// An error trace taken by policy from outside the sample never enters the slice.
    #[test]
    fn the_slice_is_drawn_from_the_sample_only() {
        let mut c = window(30);
        for (i, x) in c.iter_mut().enumerate() {
            x.in_sample = i % 3 == 0;
        }
        for i in random_slice(&c, None, 1.0) {
            assert!(c[i].in_sample);
        }
        assert_eq!(random_slice(&c, None, 1.0).len(), 10);
        assert_eq!(random_slice(&c, Some(1), 0.2).len(), 1);
        assert!(random_slice(&c, Some(9), 0.0).is_empty());
        assert!(random_slice(&c, Some(0), 0.5).is_empty());
    }

    /// Numbered ids are common in tests and small apps; the slice must not follow the numbers.
    #[test]
    fn the_slice_does_not_follow_numbered_ids() {
        let c = window(400);
        let slice = random_slice(&c, Some(400), 0.25);
        let early = slice.iter().filter(|&&i| i < 200).count();
        assert!(
            (30..=70).contains(&early),
            "{early} of 100 in the first half"
        );
    }
}
