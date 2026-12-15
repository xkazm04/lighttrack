//! `spec_blind` as one more input of the gate's decision (D70): what it changes, and everything it
//! must leave alone.

use crate::gate::{
    decide, decide_with, nothing_judged, unused_baseline, EXIT_ERROR, EXIT_NO_BASELINE,
    EXIT_REGRESSED, TRUST_NOT_APPLICABLE,
};

const BLIND: &[&str] = &["arg_drop", "arg_perturb"];
const STATUSES: [&str; 8] = [
    "passed",
    "regressed",
    "no_baseline",
    "partial",
    "cancelled",
    "aborted",
    "completed",
    "",
];
const TRUSTS: [Option<&str>; 6] = [
    Some("trusted"),
    Some(TRUST_NOT_APPLICABLE),
    Some("untrusted"),
    Some("unknown"),
    Some("weird"),
    None,
];

#[test]
fn a_spec_that_is_not_blind_is_decided_exactly_as_before() {
    for s in STATUSES {
        for t in TRUSTS {
            assert_eq!(decide_with(s, t, &[]), decide(s, t), "{s} {t:?}");
        }
    }
}

#[test]
fn a_pass_on_a_blind_spec_is_unverified_and_names_what_it_would_miss() {
    for t in TRUSTS {
        let d = decide_with("passed", t, BLIND);
        assert_eq!(d.code, EXIT_NO_BASELINE, "{t:?}");
        let r = d.reason.unwrap_or_default();
        assert!(r.starts_with("spec_blind: "), "{r}");
        assert!(r.contains("arg_drop, arg_perturb"), "{r}");
    }
    // The judge's caveat is not lost under the new reason.
    let r = decide_with("passed", Some("unknown"), BLIND).reason;
    assert!(r.is_some_and(|r| r.contains("never been calibrated")));
}

/// Blindness is about mistakes that get through. It never softens one that was caught, and never
/// replaces the explanation of a run that was not verified anyway.
#[test]
fn every_other_outcome_stands_on_a_blind_spec() {
    for s in STATUSES.into_iter().filter(|s| *s != "passed") {
        for t in TRUSTS {
            assert_eq!(decide_with(s, t, BLIND), decide(s, t), "{s} {t:?}");
        }
    }
    let caught = decide_with("regressed", Some(TRUST_NOT_APPLICABLE), BLIND);
    assert_eq!(caught.code, EXIT_REGRESSED);
}

#[test]
fn the_later_folds_still_apply() {
    let blind = decide_with("passed", Some("trusted"), BLIND);
    assert_eq!(nothing_judged(blind.clone(), &[0]).code, EXIT_ERROR);
    assert_eq!(nothing_judged(blind.clone(), &[4]), blind);
    assert_eq!(unused_baseline(blind.clone(), None), blind);
    let unused = unused_baseline(blind, Some("baseline b.json was not used"));
    assert_eq!(unused.code, EXIT_NO_BASELINE);
}
