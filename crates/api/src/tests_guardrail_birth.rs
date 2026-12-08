//! A margin guardrail is sane at birth: sized on the window and cost basis it is enforced on, never
//! raised for the unattributed bucket, and decided on priced + imputed cost.

use lighttrack_core::{
    new_id, LimitAction, LimitScope, MarginPolicy, PolicyAction, PolicyTrigger, Threshold,
};
use lighttrack_store::Store;

use crate::limits::evaluate_project_limits;
use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};

fn block_policy(min_cost_usd: f64) -> MarginPolicy {
    MarginPolicy {
        id: new_id(),
        project_id: "proj-a".into(),
        trigger: PolicyTrigger::NegativeMargin,
        min_cost_usd,
        action: PolicyAction::Block,
        cooldown_secs: 0,
        expiry_secs: 86_400,
        enabled: true,
    }
}

fn customer_event(
    days_ago: i64,
    cost: Option<f64>,
    customer: Option<&str>,
) -> lighttrack_core::LlmEvent {
    let mut ev = crate::forecast_sweep::tests::event("proj-a", days_ago, cost.unwrap_or(0.0));
    ev.cost_usd = cost;
    if let Some(c) = customer {
        ev.metadata = serde_json::json!({ "customer_id": c });
    }
    ev
}

#[tokio::test]
async fn a_steady_burn_is_not_breached_by_the_guardrail_raised_for_it() {
    let (state, store) = setup(Redactor::off());
    make_key(&store, "proj-a");
    for d in 0..5 {
        store
            .insert_event(&customer_event(4 - d, Some(20.0), Some("cus-sink")))
            .unwrap();
    }
    store.create_margin_policy(&block_policy(10.0)).unwrap();

    crate::forecast_sweep::guardrail_pass(&state, "proj-a")
        .await
        .ok()
        .expect("the guardrail pass succeeds");

    let rules = store.list_limit_rules("proj-a", false).unwrap();
    let rule = rules
        .iter()
        .find(|r| r.scope == Some(LimitScope::Customer("cus-sink".into())))
        .expect("a guardrail for the sink");
    let Threshold::Fixed(thr) = rule.threshold else {
        panic!("expected a fixed threshold");
    };
    assert!(
        thr > 100.0,
        "$100 spent so far in the 30d window; threshold {thr} must clear it"
    );
    let statuses = evaluate_project_limits(&state, "proj-a")
        .await
        .ok()
        .unwrap();
    let st = statuses.iter().find(|s| s.rule_id == rule.id).unwrap();
    assert!(!st.breached, "born breached: {st:?}");
    assert_eq!(rule.action, LimitAction::Block);
}

#[tokio::test]
async fn untagged_traffic_never_gets_a_customer_guardrail() {
    let (state, store) = setup(Redactor::off());
    make_key(&store, "proj-a");
    for d in 0..5 {
        store
            .insert_event(&customer_event(4 - d, Some(20.0), None))
            .unwrap();
    }
    store.create_margin_policy(&block_policy(10.0)).unwrap();
    crate::forecast_sweep::guardrail_pass(&state, "proj-a")
        .await
        .ok()
        .expect("the guardrail pass succeeds");
    assert!(
        store.list_limit_rules("proj-a", false).unwrap().is_empty(),
        "the unattributed bucket is not a customer"
    );
}

/// 2 priced calls ($10 each) + 3 unpriced: the stored floor ($20) is under the $30 minimum, the
/// enforcement basis ($20 + 3 x $10 = $50) is over it.
#[tokio::test]
async fn a_customer_with_unpriced_calls_is_covered_on_the_enforcement_basis() {
    let (state, store) = setup(Redactor::off());
    make_key(&store, "proj-a");
    for d in 0..2 {
        store
            .insert_event(&customer_event(d, Some(10.0), Some("cus-mixed")))
            .unwrap();
    }
    for d in 0..3 {
        store
            .insert_event(&customer_event(d, None, Some("cus-mixed")))
            .unwrap();
    }
    store.create_margin_policy(&block_policy(30.0)).unwrap();
    crate::forecast_sweep::guardrail_pass(&state, "proj-a")
        .await
        .ok()
        .expect("the guardrail pass succeeds");
    let rules = store.list_limit_rules("proj-a", false).unwrap();
    assert_eq!(rules.len(), 1, "fires on priced + imputed cost: {rules:?}");
}
