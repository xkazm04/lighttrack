//! A broadcast alert (webhook / Slack / ntfy / email) must not name the customer or key a scoped
//! rule is about, nor that identity's spend — the same rule the forecast broadcast already follows.
//! The authenticated surfaces (`/v1/limits/usage`, the 429 to the caller) keep the detail.

use std::collections::HashMap;

use lighttrack_core::{Alert, LimitAction, LimitMetric, LimitScope, LimitStatus, LimitWindow};

use super::{attribution, compose};

const WHO: &str = "cust-ACME-7731";
const SPEND: &str = "1234.5678";

fn status(scope: Option<LimitScope>) -> LimitStatus {
    LimitStatus {
        rule_id: "rule-42".into(),
        project_id: "p1".into(),
        metric: LimitMetric::CostUsd,
        window: LimitWindow::Day,
        action: LimitAction::Alert,
        current: 1234.5678,
        threshold: 1000.0,
        breached: true,
        ratio: 1.2345678,
        warn_at: Some(0.8),
        warning: true,
        scope,
        basis: Default::default(),
        cost_evidence: Some(Default::default()),
        shed_fraction: 0.0,
        shedding: false,
    }
}

fn everything(a: &Alert) -> String {
    serde_json::to_string(&a.payload).expect("payload serializes")
}

fn assert_clean(a: &Alert, what: &str) {
    let all = everything(a);
    assert!(!all.contains(WHO), "{what} named the identity: {all}");
    assert!(!all.contains(SPEND), "{what} carried its spend: {all}");
    assert!(!all.contains("1.2345"), "{what} carried its ratio: {all}");
}

fn identity_scopes() -> [LimitScope; 2] {
    [
        LimitScope::Customer(WHO.into()),
        LimitScope::ApiKey(WHO.into()),
    ]
}

#[test]
fn a_breach_broadcast_never_names_the_identity_or_its_spend() {
    for scope in identity_scopes() {
        let s = status(Some(scope.clone()));
        let att = attribution::compose(&[], &[], Some(&scope));
        let a = compose::breach(&s, Some(&7), Some(&att), s.alert_key());
        assert_clean(&a, "breach");
        let all = everything(&a);
        assert!(all.contains("rule-42"), "the rule id is the handle: {all}");
        assert!(
            all.contains("/v1/limits/usage"),
            "points at the read: {all}"
        );
    }
}

#[test]
fn a_warning_broadcast_never_names_the_identity_or_its_spend() {
    for scope in identity_scopes() {
        let s = status(Some(scope));
        let a = compose::warning(&s, s.alert_key());
        assert_clean(&a, "warning");
        assert!(everything(&a).contains("rule-42"));
    }
}

#[test]
fn the_rejection_flush_labels_an_identity_rule_by_kind() {
    let led = crate::rejections::RejectionLedger::new();
    let now = lighttrack_core::time::Timestamp::now();
    for scope in identity_scopes() {
        led.record(
            "p1",
            LimitMetric::CostUsd,
            LimitWindow::Day,
            Some(scope),
            1.0,
            now,
        );
    }
    let mut buckets: HashMap<String, (u64, f64)> = HashMap::new();
    for (_, rule, n, cost) in led.take_deltas(now) {
        let slot = buckets.entry(rule).or_insert((0, 0.0));
        slot.0 += n;
        slot.1 += cost;
    }
    let a = compose::ingest_rejected("p1", &buckets, now);
    assert_clean(&a, "rejection flush");
    assert_eq!(buckets.len(), 2, "customer and api_key stay distinct");
}

#[test]
fn a_non_identity_scope_still_names_its_value() {
    let scope = LimitScope::Model("gpt-4o".into());
    let s = status(Some(scope));
    let a = compose::breach(&s, None, None, s.alert_key());
    let all = everything(&a);
    assert!(all.contains("model=gpt-4o"), "{all}");
    assert!(
        all.contains("1234.5678"),
        "operator vocabulary keeps its figures: {all}"
    );
}

/// The operator-facing side: the full status, with the customer, is still what the authenticated
/// `LimitStatus` carries.
#[test]
fn the_unredacted_status_still_resolves_the_customer() {
    let s = status(Some(LimitScope::Customer(WHO.into())));
    let full = serde_json::to_string(&s).expect("serializes");
    assert!(full.contains(WHO) && full.contains(SPEND), "{full}");
}
