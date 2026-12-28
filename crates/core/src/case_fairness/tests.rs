use super::FairnessVerdict::*;
use super::*;

fn trials(target: (u32, u32), reference: (u32, u32)) -> CaseTrials {
    CaseTrials {
        case: "c1".into(),
        target_passes: target.0,
        target_trials: target.1,
        reference_passes: reference.0,
        reference_trials: reference.1,
    }
}

fn band(target_min: u32, target_max: u32, reference_min: u32, trials: u32) -> FairnessBand {
    FairnessBand {
        target_min,
        target_max,
        reference_min,
        trials,
    }
}

fn verdict(target: (u32, u32), reference: (u32, u32)) -> FairnessVerdict {
    let v = FairnessBand::default().assess(&trials(target, reference));
    v.expect("the default band fits").verdict
}

fn near(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() < tolerance, "{a} is not {b}");
}

/// Both sides of every edge of the default band (target 1-5 of 8, reference at least 6 of 8).
#[test]
fn every_boundary_of_the_default_band() {
    for (target, reference, want) in [
        (0, 6, OutOfReach),
        (1, 6, Fair),
        (5, 6, Fair),
        (6, 6, TooEasy),
        (8, 8, TooEasy),
        (0, 5, Suspect),
        (3, 5, Suspect),
        (8, 5, Suspect),
        (3, 0, Suspect),
        (3, 8, Fair),
        (0, 8, OutOfReach),
    ] {
        assert_eq!(
            verdict((target, 8), (reference, 8)),
            want,
            "target {target}/8, reference {reference}/8"
        );
    }
}

/// One finished trial short on either side is unmeasured, whatever the finished ones said.
#[test]
fn a_side_that_did_not_finish_is_unmeasured_and_never_a_failure() {
    for (target, reference) in [
        ((3, 7), (8, 8)),
        ((3, 8), (7, 7)),
        ((0, 7), (8, 8)),
        ((7, 7), (8, 8)),
        ((3, 8), (0, 7)),
        ((3, 8), (0, 0)),
        ((0, 0), (8, 8)),
        ((0, 0), (0, 0)),
    ] {
        assert_eq!(
            verdict(target, reference),
            Unmeasured,
            "{target:?} {reference:?}"
        );
    }
    let v = FairnessBand::default()
        .assess(&trials((0, 5), (0, 0)))
        .expect("assessed");
    assert!(
        v.why.contains("5 of 8 target and 0 of 8 reference"),
        "{}",
        v.why
    );
    assert!(v.target_interval.is_some());
    assert_eq!((v.reference_interval, v.flip_chance), (None, None));
    // Absent, never null.
    let json = serde_json::to_value(&v).expect("json");
    assert!(json.get("reference_interval").is_none() && json.get("flip_chance").is_none());
    assert_eq!(json["case"], "c1");
}

#[test]
fn a_band_that_starts_above_one_keeps_a_target_below_it_out_of_reach() {
    let b = band(2, 3, 4, 4);
    let below = b.assess(&trials((1, 4), (4, 4))).expect("assessed");
    assert_eq!(below.verdict, OutOfReach);
    assert!(
        below.why.contains("passed 1 of 4, below 2"),
        "{}",
        below.why
    );
    assert_eq!(
        b.assess(&trials((2, 4), (4, 4))).expect("assessed").verdict,
        Fair
    );
}

#[test]
fn a_band_that_does_not_fit_the_trial_count_is_refused_by_name() {
    for (b, needle) in [
        (band(1, 5, 6, 0), "trial count is 0"),
        (band(0, 5, 6, 8), "band 0-5 starts at 0"),
        (band(5, 1, 6, 8), "band 5-1 is upside down"),
        (band(1, 8, 6, 8), "band 1-8 does not fit 8 trial(s)"),
        (band(1, 5, 6, 4), "band 1-5 does not fit 4 trial(s)"),
        (
            band(1, 5, 9, 8),
            "reference minimum 9 does not fit 8 trial(s)",
        ),
        (band(1, 5, 0, 8), "reference minimum 0 does not fit"),
    ] {
        let e = b.assess(&trials((1, 8), (8, 8))).expect_err(needle);
        assert!(e.contains(needle), "wanted `{needle}` in: {e}");
    }
    assert_eq!(FairnessBand::default().validate(), Ok(()));
    assert_eq!(band(1, 1, 2, 2).validate(), Ok(()));
}

#[test]
fn counts_the_band_cannot_be_read_against_are_refused_by_case() {
    let refuse = |t: CaseTrials, needle: &str| {
        let e = FairnessBand::default().assess(&t).expect_err(needle);
        assert!(e.contains("case `c1`") && e.contains(needle), "{e}");
    };
    refuse(trials((3, 10), (8, 8)), "10 target trials");
    refuse(trials((3, 8), (8, 9)), "9 reference trials");
    refuse(trials((9, 8), (8, 8)), "9 target passes out of 8");
    refuse(trials((3, 8), (3, 2)), "3 reference passes out of 2");
}

#[test]
fn a_suspect_case_admits_what_the_counts_cannot_say() {
    let why = |target, reference| {
        let v = FairnessBand::default().assess(&trials((target, 8), (reference, 8)));
        v.expect("assessed").why
    };
    let both_fail = why(0, 1);
    assert!(
        both_fail.contains("broken or beyond both") && both_fail.contains("cannot say which"),
        "{both_fail}"
    );
    // A target that beats the reference rules "beyond both" out; what is left is still unknown.
    let inverted = why(7, 2);
    assert!(
        !inverted.contains("beyond both") && inverted.contains("cannot say which"),
        "{inverted}"
    );
}

/// Clopper-Pearson ends: `1 - 0.025^(1/n)` at zero passes, and the published table for the rest.
#[test]
fn the_interval_is_the_exact_binomial_one() {
    let at = |k, n| pass_rate_interval(k, n).expect("trials finished");
    let none = at(0, 8);
    assert_eq!(none.lo, 0.0);
    near(none.hi, 1.0 - 0.025_f64.powf(1.0 / 8.0), 1e-9);
    let all = at(8, 8);
    assert_eq!(all.hi, 1.0);
    near(all.lo, 0.025_f64.powf(1.0 / 8.0), 1e-9);
    near(at(3, 10).lo, 0.0667, 1e-4);
    near(at(3, 10).hi, 0.6525, 1e-4);
    near(at(5, 10).lo, 0.1871, 1e-4);
    near(at(5, 10).hi, 0.8129, 1e-4);
    assert_eq!(pass_rate_interval(0, 0), None);
    assert_eq!(pass_rate_interval(3, 2), None);
    let large = at(1500, 3000);
    assert!(large.lo > 0.48 && large.hi < 0.52, "{large:?}");
}

/// One trial per side after one trial per side, by hand: having seen 0 of 1, a uniform prior puts
/// the next pass at 1/3; having seen 1 of 1, at 2/3.
#[test]
fn a_rerun_is_predicted_from_the_counts_not_from_the_observed_rate() {
    let d = rerun(0, 1);
    near(d[0], 2.0 / 3.0, 1e-12);
    near(d[1], 1.0 / 3.0, 1e-12);
    near(rerun(1, 1)[1], 2.0 / 3.0, 1e-12);
    // n = 2, k = 1: B(i + 2, 4 - i) weights 1·(3!·1!), 2·(2!·2!), 1·(1!·3!) = 6, 8, 6.
    let two = rerun(1, 2);
    near(two[0], 0.3, 1e-12);
    near(two[1], 0.4, 1e-12);
    near(rerun(700, 2000).iter().sum::<f64>(), 1.0, 1e-9);
}

#[test]
fn the_flip_chance_is_the_chance_a_rerun_says_something_else() {
    // Two trials per side, target 1-1, reference at least 2. Observed 1 of 2 and 2 of 2:
    // P(target 1 again) = 0.4, P(reference 2 again) = 0.6 (weights 2, 6, 12 of 20).
    let v = band(1, 1, 2, 2)
        .assess(&trials((1, 2), (2, 2)))
        .expect("assessed");
    assert_eq!(v.verdict, Fair);
    near(v.flip_chance.expect("measured"), 1.0 - 0.4 * 0.6, 1e-12);
    // Never certain, even at the extremes; and a mid-band count flips less than one on the edge.
    let flip = |target| {
        let v = FairnessBand::default().assess(&trials((target, 8), (8, 8)));
        v.expect("assessed").flip_chance.expect("measured")
    };
    assert!(flip(0) > 0.05 && flip(8) > 0.0);
    assert!(flip(3) < flip(5) && flip(3) < flip(1));
}
