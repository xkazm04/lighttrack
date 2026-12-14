use super::*;
use crate::calibration::agreement;

/// A balanced, well-sampled set: 20 pass / 20 fail, judge mirrors the human.
fn earned_pairs() -> Vec<(f64, f64)> {
    let mut v = vec![(0.9, 0.9); 20];
    v.extend(vec![(0.2, 0.2); 20]);
    v
}

fn record(kappa_bar: f64) -> CalibrationRecord {
    let a = agreement(&earned_pairs(), 0.7, kappa_bar);
    CalibrationRecord::from_agreement("p", "anthropic/claude-haiku-4-5", Some("rb1"), &a)
        .expect("mixed set has a defined kappa")
}

#[test]
fn an_undefined_kappa_has_no_record() {
    let a = agreement(&[(0.9, 0.9), (0.8, 0.8)], 0.7, 0.6);
    assert!(CalibrationRecord::from_agreement("p", "j", None, &a).is_none());
}

#[test]
fn a_kappa_outside_unit_range_is_refused() {
    let mut r = record(0.6);
    r.kappa = -1.0;
    assert!(
        r.refusal().is_none(),
        "a worse-than-chance judge is a valid record"
    );
    r.kappa = 1.5;
    assert!(r.refusal().is_some());
    r.kappa = -1.5;
    assert!(r.refusal().is_some());
}

#[test]
fn a_record_carries_the_bar_and_the_class_balance_it_was_judged_against() {
    let r = record(0.6);
    assert!(r.trusted);
    assert_eq!(r.kappa_bar, 0.6);
    assert_eq!(r.n, 40);
    let e = r
        .evidence
        .as_ref()
        .expect("from_agreement records the counts");
    assert_eq!((e.human_pass, e.human_fail), (20, 20));
    assert_eq!(e.threshold, Some(0.7));
    assert_eq!(r.trust(), JudgeTrust::Trusted);
    let strict = record(1.5);
    assert!(!strict.trusted);
    assert_eq!(strict.trust(), JudgeTrust::Untrusted);
}

/// The distinction the whole type exists for: no measurement is not a failed measurement.
#[test]
fn absence_is_unknown_and_never_untrusted() {
    let v = JudgeTrustVerdict::from_record(None);
    assert_eq!(v.trust, JudgeTrust::Unknown);
    assert!(v.calibration.is_none() && v.reasons.is_empty());
    assert!(JudgeTrust::Unknown.blocks_under_policy());
    assert!(JudgeTrust::Untrusted.blocks_under_policy());
    assert!(!JudgeTrust::Trusted.blocks_under_policy());
}

#[test]
fn a_caller_cannot_lower_the_bar_to_declare_trust() {
    let mut r = record(0.0);
    r.kappa = 0.2;
    r.recompute_trusted();
    assert!(!r.trusted, "kappa_bar 0 must not certify a kappa of 0.2");
    let mut strict = record(0.8);
    strict.kappa = 0.7;
    strict.recompute_trusted();
    assert!(!strict.trusted, "a stricter caller bar is honoured");
}

#[test]
fn trust_is_recomputed_and_nothing_is_refused_wrongly() {
    let mut r = record(0.6);
    r.kappa = 0.2;
    r.trusted = true; // a lying caller
    r.recompute_trusted();
    assert!(!r.trusted);
    r.kappa = 0.6; // inclusive, like Agreement
    r.recompute_trusted();
    assert!(r.trusted);
    assert!(r.refusal().is_none());
    assert!(!r.low_n());
    r.n = 0;
    assert!(r.refusal().is_some());
    r.recompute_trusted();
    assert!(!r.trusted);
    r.n = 3;
    r.kappa = f64::NAN;
    assert!(r.refusal().is_some());
}

/// The evidence: real calibrations at n=4 and n=33 with three failures came back trusted.
#[test]
fn trust_is_earned_not_claimed() {
    let mut tiny = record(0.6);
    tiny.n = 4;
    tiny.kappa = 0.9;
    tiny.evidence = None;
    tiny.recompute_trusted();
    assert!(!tiny.trusted);
    let why = tiny.trust_reasons();
    assert!(
        why.iter().any(|r| r.starts_with("insufficient_n")),
        "{why:?}"
    );
    assert!(
        why.iter().any(|r| r.starts_with("no_class_counts")),
        "{why:?}"
    );

    let mut skewed = record(0.6);
    skewed.n = 33;
    skewed.kappa = 1.0;
    skewed.evidence = Some(CalibrationEvidence::from_counts(33, 30, 30));
    skewed.recompute_trusted();
    assert!(!skewed.trusted);
}

/// A row stored trusted under the old rule (no counts) reads back untrusted, with its reasons.
#[test]
fn a_legacy_badge_is_not_honoured_on_read() {
    let mut legacy = record(0.6);
    legacy.n = 33;
    legacy.kappa = 1.0;
    legacy.evidence = None;
    legacy.trusted = true;
    let v = JudgeTrustVerdict::from_record(Some(legacy));
    assert_eq!(v.trust, JudgeTrust::Untrusted);
    assert!(v.reasons.iter().any(|r| r.starts_with("no_class_counts")));
    assert!(!v.calibration.expect("record travels").trusted);
}

#[test]
fn a_verdict_carries_the_record_that_decided_it() {
    let v = JudgeTrustVerdict::from_record(Some(record(0.6)));
    assert_eq!(v.trust, JudgeTrust::Trusted);
    assert!(v.reasons.is_empty());
    assert_eq!(v.calibration.expect("record travels with verdict").n, 40);
}

#[test]
fn provenance_defaults_to_client_claimed_on_the_wire() {
    let r: CalibrationRecord = serde_json::from_value(serde_json::json!({
        "judge": "j", "kappa": 0.9, "pearson": 0.9, "mae": 0.1, "rmse": 0.1, "n": 40,
        "kappa_bar": 0.6, "trusted": true
    }))
    .expect("a pre-WP7 body still parses");
    assert_eq!(r.provenance, CalibrationProvenance::ClientClaimed);
    assert!(r.evidence.is_none() && r.dimension.is_none());
}

fn outcome_record(trusted_kappa: bool) -> CalibrationRecord {
    let mut r = record(0.6);
    r.label_source = Some("outcome:github-labels@v1".into());
    if !trusted_kappa {
        r.kappa = 0.572;
        r.recompute_trusted();
    }
    r
}

/// The default (`report`): the outcome-sourced answer rides beside the human one and moves nothing.
#[test]
fn outcome_trust_is_reported_beside_the_human_verdict_and_changes_nothing() {
    let human = JudgeTrustVerdict::from_record(Some(record(0.6)));
    assert_eq!(human.label_source.as_deref(), Some("human"));
    let v = human
        .clone()
        .with_outcome(Some(outcome_record(false)), false);
    assert_eq!(v.trust, JudgeTrust::Trusted);
    assert_eq!(v.label_source.as_deref(), Some("human"));
    let o = v.outcome_trust.expect("reported");
    assert_eq!(o.trust, JudgeTrust::Untrusted);
    assert_eq!(o.label_source, "outcome:github-labels@v1");
    assert!(o.reasons.iter().any(|r| r.starts_with("kappa_below_bar")));

    // No human calibration and the default mode: still unknown, with the outcome answer attached.
    let v = JudgeTrustVerdict::unknown().with_outcome(Some(outcome_record(true)), false);
    assert_eq!(v.trust, JudgeTrust::Unknown);
    assert!(v.label_source.is_none() && v.calibration.is_none());
    assert_eq!(
        v.outcome_trust.expect("reported").trust,
        JudgeTrust::Trusted
    );
}

/// `gate` mode: outcome trust stands in only where no human measurement exists, and says so.
#[test]
fn in_gate_mode_outcome_trust_fills_an_unknown_and_never_overrules_a_human_verdict() {
    let v = JudgeTrustVerdict::unknown().with_outcome(Some(outcome_record(true)), true);
    assert_eq!(v.trust, JudgeTrust::Trusted);
    assert_eq!(v.label_source.as_deref(), Some("outcome:github-labels@v1"));
    assert!(v.calibration.is_some());

    let mut failed = record(0.6);
    failed.kappa = 0.1;
    failed.recompute_trusted();
    let human = JudgeTrustVerdict::from_record(Some(failed));
    let v = human.with_outcome(Some(outcome_record(true)), true);
    assert_eq!(
        v.trust,
        JudgeTrust::Untrusted,
        "a human measurement is never overruled"
    );
    assert_eq!(v.label_source.as_deref(), Some("human"));
}

/// A record with no `label_source` is not an outcome record, whatever the caller thought.
#[test]
fn a_human_record_is_never_attached_as_outcome_trust() {
    let v = JudgeTrustVerdict::unknown().with_outcome(Some(record(0.6)), true);
    assert_eq!(v.trust, JudgeTrust::Unknown);
    assert!(v.outcome_trust.is_none());
    assert!(JudgeTrustVerdict::unknown()
        .with_outcome(None, true)
        .outcome_trust
        .is_none());
}
