//! An escalation only tightens: refused at validation, ignored at apply time, disclosed while live.

use super::*;

fn rule_with(action: LimitAction, to: LimitAction) -> LimitRule {
    LimitRule {
        id: "r1".into(),
        project_id: "p1".into(),
        metric: LimitMetric::CostUsd,
        window: LimitWindow::Day,
        threshold: Threshold::Fixed(10.0),
        action,
        enabled: true,
        warn_at: None,
        scope: None,
        escalation: Some(Escalation {
            on_eta_days: 3.0,
            to,
            for_hours: 12,
        }),
        escalated_until: None,
        origin: None,
        expires_at: None,
    }
}

#[test]
fn validate_refuses_an_escalation_that_would_loosen_or_repeat_the_action() {
    for (action, to) in [
        (LimitAction::Block, LimitAction::Alert),
        (LimitAction::Block, LimitAction::Throttle),
        (LimitAction::Throttle, LimitAction::Alert),
        (LimitAction::Block, LimitAction::Block),
        (LimitAction::Alert, LimitAction::Alert),
    ] {
        let err = rule_with(action, to).validate().unwrap_err();
        assert!(err.contains("stricter"), "{action:?}->{to:?}: {err}");
    }
    assert!(rule_with(LimitAction::Alert, LimitAction::Throttle)
        .validate()
        .is_ok());
    assert!(rule_with(LimitAction::Alert, LimitAction::Block)
        .validate()
        .is_ok());
    assert!(rule_with(LimitAction::Throttle, LimitAction::Block)
        .validate()
        .is_ok());
}

/// A rule stored before the check existed must not stop enforcing when the sweep fires it.
#[test]
fn a_stored_loosening_escalation_never_weakens_enforcement_at_apply_time() {
    let now = crate::time::Timestamp::now();
    let mut r = rule_with(LimitAction::Block, LimitAction::Alert);
    r.escalated_until = Some(now + crate::time::Duration::hours(1));
    assert_eq!(r.effective_action_at(now), LimitAction::Block);
    assert!(
        r.escalation_disclosure(now).is_none(),
        "nothing changed, nothing to disclose"
    );
    assert!(r
        .evaluate_resolved_at(10.0, 10.0, ThresholdBasis::fixed(), None, now)
        .rejects_ingest());
}

#[test]
fn a_live_escalation_discloses_configured_escalated_and_until() {
    let now = crate::time::Timestamp::now();
    let mut r = rule_with(LimitAction::Alert, LimitAction::Block);
    assert!(r.escalation_disclosure(now).is_none(), "not stamped yet");
    let until = now + crate::time::Duration::hours(1);
    r.escalated_until = Some(until);
    let d = r.escalation_disclosure(now).expect("live escalation");
    assert_eq!(d.configured_action, LimitAction::Alert);
    assert_eq!(d.escalated_action, LimitAction::Block);
    assert_eq!(d.until, until);
    assert!(d.describe().contains("Alert") && d.describe().contains("Block"));
    assert!(
        r.escalation_disclosure(now + crate::time::Duration::hours(2))
            .is_none(),
        "a lapsed escalation discloses nothing"
    );
}
