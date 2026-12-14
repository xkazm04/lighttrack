use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::case_key::case_key;
use crate::lab_fixture;

fn fixture_candidates() -> Vec<Candidate> {
    lab_fixture::LabFixture::load()
        .cells
        .iter()
        .enumerate()
        .map(|(i, c)| Candidate {
            score_id: format!("s{i:03}"),
            case_key: case_key("b", c.case_index),
            judge_pass: c.judge_pass,
        })
        .collect()
}

#[test]
fn the_fixture_population_is_26_failed_and_118_passed() {
    assert_eq!(
        strata_of(&fixture_candidates()),
        Strata {
            judge_fail: 26,
            judge_pass: 118
        }
    );
}

#[test]
fn the_queue_takes_half_from_each_side_of_the_judge() {
    let cands = fixture_candidates();
    let pass_of: BTreeMap<&str, bool> = cands
        .iter()
        .map(|c| (c.score_id.as_str(), c.judge_pass))
        .collect();
    let queue = sample(&cands, 40, "session-a");
    assert_eq!(queue.len(), 40);
    let passes = queue
        .iter()
        .filter(|q| pass_of[q.score_id.as_str()])
        .count();
    assert_eq!(passes, 20);
    let unique: BTreeSet<&str> = queue.iter().map(|q| q.score_id.as_str()).collect();
    assert_eq!(unique.len(), 40, "a cell is asked once");
}

/// A smaller stratum gives all it has and the other side is not topped up: the budget is a
/// ceiling, and a queue of 13 + 20 says so.
#[test]
fn a_small_stratum_gives_what_it_has() {
    let cands = fixture_candidates();
    let queue = sample(&cands, 100, "session-a");
    assert_eq!(queue.len(), 26 + 50);
}

#[test]
fn cases_are_spread_before_one_repeats() {
    let cands = fixture_candidates();
    let pass_of: BTreeMap<&str, bool> = cands
        .iter()
        .map(|c| (c.score_id.as_str(), c.judge_pass))
        .collect();
    let queue = sample(&cands, 40, "session-a");
    // 20 judge-pass cells from 36 cases that all have at least one: no case twice.
    let mut seen = BTreeSet::new();
    for q in queue.iter().filter(|q| pass_of[q.score_id.as_str()]) {
        assert!(seen.insert(q.case_key.as_str()), "{} repeats", q.case_key);
    }
}

#[test]
fn the_order_is_pinned_by_the_seed_and_ignores_input_order() {
    let cands = fixture_candidates();
    let mut reversed = cands.clone();
    reversed.reverse();
    assert_eq!(sample(&cands, 40, "s1"), sample(&reversed, 40, "s1"));
    assert_ne!(sample(&cands, 40, "s1"), sample(&cands, 40, "s2"));
}

/// The two halves are shuffled together: the first twenty are not all one side.
#[test]
fn position_does_not_reveal_the_stratum() {
    let cands = fixture_candidates();
    let pass_of: BTreeMap<&str, bool> = cands
        .iter()
        .map(|c| (c.score_id.as_str(), c.judge_pass))
        .collect();
    let queue = sample(&cands, 40, "session-a");
    let first: usize = queue[..20]
        .iter()
        .filter(|q| pass_of[q.score_id.as_str()])
        .count();
    assert!((3..=17).contains(&first), "{first} of the first 20 passed");
}

fn pair(judge_pass: bool, human_pass: bool) -> IntervalPair {
    IntervalPair {
        subject: String::new(),
        cluster: String::new(),
        human_pass,
        judge_pass,
    }
}

/// Hand-computed on the fixture's population (26 / 118), queue 20 + 20. Four judge-pass cells
/// answered "fail", everything else agreeing: pass stratum 16 agree, 4 disagree at weight 5.9;
/// observed 0.8361, expected 0.5993, κ 0.591. Under the 0.6 bar, so four such answers end it.
#[test]
fn four_false_passes_in_twenty_make_the_fixture_judge_futile() {
    let strata = Strata {
        judge_fail: 26,
        judge_pass: 118,
    };
    let unanswered = |fails_left: usize, passes_left: usize| -> Vec<bool> {
        let mut v = vec![false; fails_left];
        v.extend(vec![true; passes_left]);
        v
    };
    let three: Vec<IntervalPair> = (0..3).map(|_| pair(true, false)).collect();
    assert!(!futile(&three, &unanswered(20, 17), &strata, 0.6));
    let four: Vec<IntervalPair> = (0..4).map(|_| pair(true, false)).collect();
    let best = best_case_kappa(&four, &unanswered(20, 16), &strata).expect("defined");
    assert!((best - 0.591).abs() < 0.002, "best case {best}");
    assert!(futile(&four, &unanswered(20, 16), &strata, 0.6));
}

#[test]
fn nothing_is_futile_before_the_first_answer_or_after_the_last() {
    let strata = Strata {
        judge_fail: 2,
        judge_pass: 2,
    };
    assert!(!futile(&[], &[true, false], &strata, 0.6));
    let all = [pair(true, false), pair(false, true)];
    assert!(!futile(&all, &[], &strata, 0.6));
}
