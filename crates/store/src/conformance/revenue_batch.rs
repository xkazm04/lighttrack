//! The revenue batch's all-or-nothing contract, held to every backend.

use lighttrack_core::time::Timestamp;

use lighttrack_core::{new_id, RevenueEvent, RevenueKind};

use crate::{Result, Scope, Store};

/// A billing webhook delivery is one batch, and the handler's recovery story ("rolled back, nothing
/// stored, the retry is reprocessed") only holds if a failure mid-batch leaves no prefix behind.
///
/// The poison is a NUL byte in the second record's `customer_id`: Postgres rejects it, so the
/// transaction must roll the good first record back. A backend that stores NUL text (SQLite,
/// Firestore) accepts the whole batch instead — also consistent. What no backend may do is the
/// third outcome the old per-record loop produced: an error AND one record committed.
pub(super) fn revenue_batch_is_all_or_nothing(store: &dyn Store) -> Result<()> {
    let pid = new_id();
    let now = Timestamp::now();
    let mk = |tag: &str, customer: &str| RevenueEvent {
        id: format!("{pid}:{tag}"),
        project_id: pid.clone(),
        source: "stripe".into(),
        external_id: Some(tag.into()),
        customer_id: Some(customer.into()),
        product_id: None,
        amount_usd: 5.0,
        currency: "USD".into(),
        amount_minor: Some(500),
        fx_rate: Some(1.0),
        fx_book_version: Some("conformance-book".into()),
        converted: Some(true),
        kind: RevenueKind::OneTime,
        period_start: None,
        period_end: None,
        ts: now,
    };
    let outcome = store.insert_revenue_events(&[mk("good", "acme"), mk("poison", "bad\0customer")]);
    let stored = store
        .list_revenue_events(
            Scope::Project(&pid),
            now - lighttrack_core::time::Duration::hours(1),
            now + lighttrack_core::time::Duration::hours(1),
        )?
        .len();
    match outcome {
        Err(e) => assert_eq!(
            stored, 0,
            "a revenue batch that failed ({e}) left {stored} record(s) committed"
        ),
        Ok(()) => assert_eq!(stored, 2, "an accepted batch stores every record"),
    }
    Ok(())
}
