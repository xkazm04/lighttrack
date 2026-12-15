//! Golden numbers on the recorded `cases/issue-triage/lab1` run (144 pairs, 36 cases, 4 targets).

use super::*;
use crate::lab_fixture::{LabCell, LabFixture};

fn pair_of(c: &LabCell, judge_pass: bool) -> IntervalPair {
    IntervalPair {
        subject: format!("score:{}:{}", c.item, c.target),
        cluster: format!("issue-triage:{}", c.case_index),
        human_pass: c.human_pass,
        judge_pass,
    }
}

/// Every cell, on the overall verdict at `threshold`.
fn overall(f: &LabFixture, threshold: f64) -> Vec<IntervalPair> {
    f.cells
        .iter()
        .map(|c| pair_of(c, c.overall >= threshold))
        .collect()
}

fn cells(t: &Table) -> [u32; 4] {
    [
        t.pass_pass.round() as u32,
        t.pass_fail.round() as u32,
        t.fail_pass.round() as u32,
        t.fail_fail.round() as u32,
    ]
}

#[test]
fn the_dimension_the_lab_measured_is_not_the_verdict_the_gate_reads() {
    let f = LabFixture::load();
    // Dimension `triage_correct` at 0.5: the Lab's own figure.
    let dim: Vec<IntervalPair> = f
        .cells
        .iter()
        .map(|c| pair_of(c, c.dimensions["triage_correct"] >= 0.5))
        .collect();
    let t = table(&dim, None).expect("table");
    assert_eq!(cells(&t), [98, 21, 2, 23]);
    assert!((t.kappa().unwrap() - 0.5719).abs() < 5e-5);

    // The overall verdict at the rubric's own 0.8: what a gate decides on.
    let all = overall(&f, f.threshold);
    let t = table(&all, None).expect("table");
    assert_eq!(cells(&t), [98, 20, 2, 24]);
    assert!((t.kappa().unwrap() - 0.5934).abs() < 5e-5);
}

#[test]
fn the_interval_resamples_by_case_and_is_the_same_every_time() {
    let f = LabFixture::load();
    let all = overall(&f, f.threshold);
    let (lo, hi) = bootstrap_interval(&all, None).expect("36 clusters");
    assert!((0.33..=0.39).contains(&lo), "lo {lo}");
    assert!((0.76..=0.82).contains(&hi), "hi {hi}");
    // Seeded from the subject ids: no clock, no OS randomness, and no dependence on input order.
    assert_eq!(bootstrap_interval(&all, None), Some((lo, hi)));
    let mut reversed = all.clone();
    reversed.reverse();
    assert_eq!(bootstrap_interval(&reversed, None), Some((lo, hi)));

    // Treating the 144 pairs as independent understates the width: every pair its own cluster.
    let independent: Vec<IntervalPair> = all
        .iter()
        .map(|p| IntervalPair {
            cluster: p.subject.clone(),
            ..p.clone()
        })
        .collect();
    let (ilo, ihi) = bootstrap_interval(&independent, None).expect("144 clusters");
    assert!(
        ihi - ilo < hi - lo,
        "by pair [{ilo}, {ihi}] by case [{lo}, {hi}]"
    );

    // The point κ is below the 0.6 bar and the interval straddles it: undecided, with a forecast.
    let k = kappa(&all, None).unwrap();
    let iv = TrustInterval::new(k, lo, hi, 144, 0.6);
    assert_eq!(iv.decided, Decided::Undecided);
    assert_eq!(iv.method, "bootstrap_by_case");
    assert!(iv.labels_to_decide.is_some_and(|n| n > 1000), "{iv:?}");
}

/// A balanced draw (20 judge-fail, 20 judge-pass) reweighted to the population (26 and 118 of
/// 144) gives the hand-computed κ; the raw κ of the same 40 pairs is a different number.
#[test]
fn a_stratified_draw_is_reweighted_to_the_population() {
    let f = LabFixture::load();
    let all = overall(&f, f.threshold);
    let strata = Strata {
        judge_fail: all.iter().filter(|p| !p.judge_pass).count() as u32,
        judge_pass: all.iter().filter(|p| p.judge_pass).count() as u32,
    };
    assert_eq!(
        strata,
        Strata {
            judge_fail: 26,
            judge_pass: 118
        }
    );
    let draw: Vec<IntervalPair> = all
        .iter()
        .filter(|p| !p.judge_pass)
        .take(20)
        .chain(all.iter().filter(|p| p.judge_pass).take(20))
        .cloned()
        .collect();

    // By hand: each stratum's share of the population over its sample count.
    let (w_fail, w_pass) = (26.0 / 144.0 / 20.0, 118.0 / 144.0 / 20.0);
    let count = |jp: bool, hp: bool| {
        draw.iter()
            .filter(|p| p.judge_pass == jp && p.human_pass == hp)
            .count() as f64
    };
    let (pp, pf) = (count(true, true) * w_pass, count(true, false) * w_pass);
    let (fp, ff) = (count(false, true) * w_fail, count(false, false) * w_fail);
    let observed = pp + ff;
    let expected = (pp + pf) * (pp + fp) + (fp + ff) * (pf + ff);
    let by_hand = (observed - expected) / (1.0 - expected);

    let weighted = kappa(&draw, Some(&strata)).expect("both strata sampled");
    assert!((weighted - by_hand).abs() < 0.01, "{weighted} vs {by_hand}");
    let raw = kappa(&draw, None).expect("raw");
    assert!(
        (raw - weighted).abs() > 0.01,
        "raw {raw} weighted {weighted}"
    );
    // The weighted table has the population's margins.
    let t = table(&draw, Some(&strata)).unwrap();
    assert!((t.pass_pass + t.pass_fail - 118.0).abs() < 1e-9);
    assert!((t.total() - 144.0).abs() < 1e-9);
    // A stratum with cells and no label cannot be weighted: there is no estimate, not a guess.
    let only_pass: Vec<IntervalPair> = draw.iter().filter(|p| p.judge_pass).cloned().collect();
    assert!(table(&only_pass, Some(&strata)).is_none());
    assert!(bootstrap_interval(&only_pass, Some(&strata)).is_none());
}

#[test]
fn decided_needs_the_whole_interval_on_one_side() {
    let above = TrustInterval::new(0.8, 0.65, 0.9, 40, 0.6);
    assert_eq!(above.decided, Decided::Trusted);
    assert_eq!(above.labels_to_decide, None);
    let below = TrustInterval::new(0.3, 0.1, 0.55, 40, 0.6);
    assert_eq!(below.decided, Decided::Untrusted);
    // κ 0.7 over 40 labels, lower bound 0.5: the half-width must halve, so about 4× the labels.
    let near = TrustInterval::new(0.7, 0.5, 0.85, 40, 0.6);
    assert_eq!(near.decided, Decided::Undecided);
    assert_eq!(near.labels_to_decide, Some(120));
    // κ on the bar cannot be decided by any number of labels: no forecast.
    assert_eq!(labels_to_decide(0.6, 0.4, 0.8, 40, 0.6), None);
    // A forecast is capped, never unbounded.
    assert_eq!(
        labels_to_decide(0.6001, 0.2, 0.9, 40, 0.6),
        Some(MAX_LABELS_TO_DECIDE)
    );
    let json = serde_json::to_value(&near).unwrap();
    assert_eq!(json["decided"], "undecided");
    assert!(serde_json::to_value(&above)
        .unwrap()
        .get("labels_to_decide")
        .is_none());
}

#[test]
fn degenerate_inputs_have_no_kappa_and_no_interval() {
    let one_class: Vec<IntervalPair> = (0..10)
        .map(|i| IntervalPair {
            subject: format!("s{i}"),
            cluster: format!("c{i}"),
            human_pass: true,
            judge_pass: i % 2 == 0,
        })
        .collect();
    assert!(kappa(&one_class, None).is_none(), "one human class");
    assert!(bootstrap_interval(&one_class, None).is_none());
    assert!(kappa(&[], None).is_none());
    assert_eq!(resamples_for(100), 2000);
    assert_eq!(resamples_for(4000), 1000);
    assert_eq!(resamples_for(1_000_000), 200);
}
