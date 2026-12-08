use std::sync::atomic::{AtomicU32, Ordering};

use super::claim::r3;
use super::health::{Admit, TargetHealth, OPEN_AFTER_FAILURES};
use crate::util::parallel_map;

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// The (target, case) → flat index mapping the run uses, exercised without live model calls.
fn cell_at(idx: usize, n_c: usize) -> (usize, usize) {
    (idx / n_c, idx % n_c)
}

/// The compare matrix is now scheduled as ONE parallel_map over `n_targets × n_cases` instead of
/// a sequential per-target loop. Aggregation must be unaffected: the same cells, in the same
/// (target, case) order, folded into the same per-target totals at any `--jobs`. This is the
/// compare-mode analogue of the k-sample judging order-independence test.
#[test]
fn cell_matrix_is_order_independent() {
    let (n_t, n_c) = (4, 7);
    // Deterministic stand-in for `compute_cell`: a cell's value depends only on its coordinates.
    let work = |ti: usize, ci: usize| (ti * 31 + ci * 7) as f64 / 10.0;

    let seq: Vec<f64> = parallel_map(n_t * n_c, 1, |i| {
        let (ti, ci) = cell_at(i, n_c);
        work(ti, ci)
    });
    let par: Vec<f64> = parallel_map(n_t * n_c, 16, |i| {
        let (ti, ci) = cell_at(i, n_c);
        work(ti, ci)
    });
    assert_eq!(
        seq, par,
        "the matrix schedule must be byte-identical at any --jobs"
    );

    // Each target's fold — the thing that becomes its leaderboard row — matches the old
    // outer-loop-per-target computation exactly.
    for ti in 0..n_t {
        let old: f64 = (0..n_c).map(|ci| work(ti, ci)).sum();
        let new: f64 = par[ti * n_c..(ti + 1) * n_c].iter().sum();
        assert!(approx(old, new), "target {ti}: {old} != {new}");
    }
    // …and the slice each target consumes is exactly its own cells, in case order.
    let mut it = par.iter();
    for ti in 0..n_t {
        let mine: Vec<f64> = it.by_ref().take(n_c).copied().collect();
        assert_eq!(mine, (0..n_c).map(|ci| work(ti, ci)).collect::<Vec<_>>());
    }
}

/// The widest concurrency one `parallel_map` actually reaches, proven structurally rather than
/// timed: the first `min(jobs, n)` cells hold at a barrier until that many are in flight at once, so
/// the measured peak is the worker count the schedule really has, on any machine at any load.
fn peak_concurrency(n: usize, jobs: usize) -> usize {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Barrier;
    let gate = jobs.min(n);
    let barrier = Barrier::new(gate);
    let in_flight = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    parallel_map(n, jobs, |i| {
        let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(now, Ordering::SeqCst);
        if i < gate {
            barrier.wait();
            peak.fetch_max(in_flight.load(Ordering::SeqCst), Ordering::SeqCst);
        }
        in_flight.fetch_sub(1, Ordering::SeqCst);
    });
    peak.load(Ordering::SeqCst)
}

/// Cross-target parallelism inside the SAME `--jobs` budget: the old shape spent
/// `n_targets × ceil(n_cases / jobs)` rounds because targets were an outer sequential loop, so a
/// matrix with fewer cases than workers left most of the budget idle. Counted, not timed: a round is
/// `ceil(cells / workers)` and the workers are measured, so the claim cannot flake under load.
#[test]
fn cross_target_parallelism_cuts_scheduling_rounds() {
    let (n_t, n_c, jobs) = (3usize, 4usize, 8usize);

    // Old: one parallel_map per target, targets sequential — capped at `n_c` workers each.
    let old_workers = peak_concurrency(n_c, jobs);
    let old_rounds = n_t * n_c.div_ceil(old_workers);
    // New: one parallel_map over the whole matrix — the full job budget.
    let new_workers = peak_concurrency(n_t * n_c, jobs);
    let new_rounds = (n_t * n_c).div_ceil(new_workers);

    assert_eq!(
        old_workers, n_c,
        "a per-target map can use only its own cases"
    );
    assert_eq!(
        new_workers, jobs,
        "the matrix map must use the whole --jobs budget"
    );
    assert_eq!((old_rounds, new_rounds), (3, 2));
    assert!(new_rounds < old_rounds);
}

/// One run of the real dispatch shape — one `parallel_map` over `n_t × n_c` cells, folded in
/// (target, case) order — with the health filter consulted at each cell boundary. `dead` names
/// the targets whose generation call always fails. Returns per-target attempt counts and the
/// filtered/override tallies.
fn matrix(n_t: usize, n_c: usize, jobs: usize, dead: &[usize]) -> (Vec<u32>, u32, u32) {
    let health = TargetHealth::new(n_t, OPEN_AFTER_FAILURES);
    let attempts: Vec<AtomicU32> = (0..n_t).map(|_| AtomicU32::new(0)).collect();
    let (filtered, overrides) = (AtomicU32::new(0), AtomicU32::new(0));
    parallel_map(n_t * n_c, jobs, |idx| {
        let ti = idx / n_c;
        match health.admit(ti) {
            Admit::Filtered => {
                filtered.fetch_add(1, Ordering::Relaxed);
                return;
            }
            Admit::Override => {
                overrides.fetch_add(1, Ordering::Relaxed);
            }
            Admit::Attempt => {}
        }
        attempts[ti].fetch_add(1, Ordering::Relaxed);
        health.record(ti, dead.contains(&ti));
    });
    (
        attempts.iter().map(|a| a.load(Ordering::Relaxed)).collect(),
        filtered.load(Ordering::Relaxed),
        overrides.load(Ordering::Relaxed),
    )
}

/// The measurable: a ten-target, sixty-case matrix in which target 7 fails every call used to
/// spend sixty calls on it, learning the same fact sixty times. It now spends the breaker's
/// threshold and stops — while every healthy target is measured on every case.
#[test]
fn health_filter_prunes_a_dead_target_from_the_matrix() {
    let (attempts, filtered, overrides) = matrix(10, 60, 1, &[7]);
    assert_eq!(
        attempts[7], OPEN_AFTER_FAILURES,
        "the dead target must cost the threshold, not the case count"
    );
    assert_eq!(filtered, 60 - OPEN_AFTER_FAILURES);
    assert_eq!(overrides, 0, "nine healthy targets means no empty-set rule");
    for (ti, n) in attempts.iter().enumerate() {
        if ti != 7 {
            assert_eq!(*n, 60, "target {ti} was healthy and must be fully measured");
        }
    }

    // Under real concurrency the streak is observed by several workers at once, so the bound is
    // threshold + in-flight rather than exactly threshold. What matters is the order of
    // magnitude: still nothing like sixty.
    let (par, _, _) = matrix(10, 60, 8, &[7]);
    assert!(
        par[7] <= OPEN_AFTER_FAILURES + 8,
        "dead target burned {} calls at --jobs 8 — nothing like the sixty it used to",
        par[7]
    );
}

/// The degenerate case, and the rule that is only ever discovered during an incident: when EVERY
/// candidate's breaker is open the filter does not apply — the strategy runs over the full set
/// and the call is attempted. Refusing here would convert a partial outage into a total one, and
/// would remove the only traffic that could ever close a breaker. The paired assertion to
/// `crates/responder/src/breaker.rs:56-57`, which floors its permits at one for the same reason.
#[test]
fn all_open_degrades_to_trying_not_to_refusing() {
    let health = TargetHealth::new(3, OPEN_AFTER_FAILURES);
    // One sick target among healthy ones is pruned.
    for _ in 0..OPEN_AFTER_FAILURES {
        health.record(0, true);
    }
    assert_eq!(health.admit(0), Admit::Filtered);
    assert_eq!(health.admit(1), Admit::Attempt);
    // Once the outage is total, every verdict flips to an attempt — recorded as an override,
    // never as an ordinary attempt and never as a refusal.
    for ti in 1..3 {
        for _ in 0..OPEN_AFTER_FAILURES {
            health.record(ti, true);
        }
    }
    for ti in 0..3 {
        assert_eq!(health.admit(ti), Admit::Override, "target {ti}");
    }
    // One target recovering re-arms the filter for the rest: the hypothesis is revisable, and
    // the traffic that revised it was traffic the override let through.
    health.record(2, false);
    assert_eq!(health.admit(2), Admit::Attempt);
    assert_eq!(health.admit(0), Admit::Filtered);
}

/// The same rule over the whole matrix: a total outage must never produce an empty run.
#[test]
fn a_total_outage_still_runs_cells() {
    let all: Vec<usize> = (0..10).collect();
    let (attempts, filtered, overrides) = matrix(10, 60, 1, &all);
    assert!(
        attempts.iter().all(|n| *n >= OPEN_AFTER_FAILURES),
        "no target may be starved of every attempt: {attempts:?}"
    );
    // Cells are dispatched target-major, so the last target is the one running once every
    // breaker is open — and it is attempted on all sixty, over the top of its own open breaker.
    assert_eq!(attempts[9], 60);
    assert_eq!(overrides, 60 - OPEN_AFTER_FAILURES);
    assert!(filtered > 0 && filtered < 600, "filtered={filtered}");
}

#[test]
fn r3_rounds_to_three_decimals() {
    assert!(approx(r3(0.123456), 0.123));
    assert!(approx(r3(0.123654), 0.124)); // rounds half-away-from-zero at the 4th place
    assert!(approx(r3(1.0), 1.0));
    assert!(approx(r3(0.0), 0.0));
}
