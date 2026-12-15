//! The margin-erosion ETA rests on the days actually observed: a young project's revenue rate is not
//! diluted across a lookback it did not exist for, and too few observed days is a refusal.

use lighttrack_core::time::{Duration, Timestamp};
use lighttrack_core::{new_id, MarginDimension, RevenueEvent, RevenueKind};
use lighttrack_store::Store;

use crate::forecast::compute_forecast;
use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};

fn revenue(customer: &str, amount: f64, days_ago: i64) -> RevenueEvent {
    RevenueEvent {
        id: new_id(),
        project_id: "proj-a".into(),
        source: "manual".into(),
        external_id: None,
        customer_id: Some(customer.into()),
        product_id: None,
        amount_usd: amount,
        currency: "USD".into(),
        kind: RevenueKind::OneTime,
        period_start: None,
        period_end: None,
        ts: Timestamp::now() - Duration::days(days_ago),
        amount_minor: None,
        fx_rate: None,
        fx_book_version: None,
        converted: None,
    }
}

fn seed(store: &lighttrack_store::SqliteStore, observed_days: i64) {
    for d in 0..observed_days {
        let mut ev = crate::forecast_sweep::tests::event("proj-a", observed_days - 1 - d, 5.0);
        ev.metadata = serde_json::json!({ "customer_id": "cus-new" });
        store.insert_event(&ev).unwrap();
    }
}

/// 5 observed days of a 14-day lookback, flat $5/day cost, $50 of revenue inside them: $10/day
/// revenue, so cost never crosses it. Dividing the $50 by 14 made it $3.57/day and the customer an
/// "imminent flip" (ETA 0) that an ErosionEtaDays guardrail would have acted on.
#[tokio::test]
async fn a_young_project_is_not_forecast_to_erode_from_a_diluted_revenue_rate() {
    let (state, store) = setup(Redactor::off());
    make_key(&store, "proj-a");
    seed(&store, 5);
    store
        .insert_revenue_event(&revenue("cus-new", 50.0, 2))
        .unwrap();

    let f = compute_forecast(&state, "proj-a", MarginDimension::Customer, 30, 14)
        .await
        .ok()
        .expect("forecast");
    let m = f
        .margins
        .iter()
        .find(|m| m.key == "cus-new")
        .expect("margin forecast");
    assert_eq!(
        m.observed_days, 5,
        "the days that exist, not the 14 asked for"
    );
    assert!(
        (m.revenue_per_day - 10.0).abs() < 1e-6,
        "revenue/day follows observed days: {}",
        m.revenue_per_day
    );
    assert!(m.eta_unprofitable_days.is_none(), "{m:?}");
    assert!(
        f.alerts.iter().all(|a| a.kind != "margin_erosion"),
        "{:?}",
        f.alerts
    );
}

#[tokio::test]
async fn too_few_observed_days_is_refused_not_forecast() {
    let (state, store) = setup(Redactor::off());
    make_key(&store, "proj-a");
    seed(&store, 3);
    store
        .insert_revenue_event(&revenue("cus-new", 12.0, 1))
        .unwrap();

    let f = compute_forecast(&state, "proj-a", MarginDimension::Customer, 30, 14)
        .await
        .ok()
        .expect("forecast");
    let m = f
        .margins
        .iter()
        .find(|m| m.key == "cus-new")
        .expect("margin forecast");
    assert_eq!(m.observed_days, 3);
    assert!(m.eta_unprofitable_days.is_none());
    assert!(
        f.refused
            .iter()
            .any(|r| r.subject == "cus-new" && r.reason.contains("observed days needed")),
        "the refusal names the missing evidence: {:?}",
        f.refused
    );
}
