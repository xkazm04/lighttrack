//! "Not reported" is not "zero" at the native ingest door: an absent count (or the SDK's
//! `metadata.lt_usage_unreported` marker) is carried through storage as a marker, an explicit `0`
//! stays a measured zero, a book price over a partial record is `book_partial`, and a client-sent
//! `cost_source` on an unpriced event is stripped.
//!
//! Cap behaviour, stated and pinned here: the stored token columns still hold `0` for an unreported
//! field, so a **token** cap counts it as zero (an undercount) and a **call** cap counts the call as
//! usual. Enforcement semantics are unchanged by this direction.

use axum::http::StatusCode;
use serde_json::json;

use lighttrack_core::{new_id, LimitAction, LimitMetric, LimitRule, LimitWindow, Threshold};
use lighttrack_store::{Scope as TenantScope, Store};

use crate::redact::Redactor;
use crate::tests_ingest::{ingest, make_key, setup};

fn event(id: &str, extra: serde_json::Value) -> serde_json::Value {
    let mut e = json!({ "id": id, "provider": "anthropic", "model": "claude-haiku-4-5" });
    e.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    e
}

#[tokio::test]
async fn absent_counts_are_marked_and_zero_counts_are_not() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);

    for (id, extra) in [
        ("none", json!({})),
        ("one", json!({ "usage": { "output": 1_000_000 } })),
        ("zero", json!({ "usage": { "input": 0, "output": 0 } })),
        (
            "sdk",
            json!({
                "usage": { "output": 5 },
                "metadata": { "lt_usage_unreported": ["input", "bogus"] }
            }),
        ),
        (
            "lie",
            json!({
                "usage": { "input": 9, "output": 5 },
                "metadata": { "lt_usage_unreported": ["input"] }
            }),
        ),
    ] {
        let (status, body) = ingest(&app, &key, event(id, extra)).await;
        assert_eq!(status, StatusCode::OK, "{id}: {body}");
    }
    let get = |id: &str| store.get_event(TenantScope::Operator, id).unwrap().unwrap();
    assert_eq!(
        get("none").metadata["lt_usage_unreported"],
        json!(["input", "output"])
    );
    assert_eq!(get("none").cost_source(), Some("book_partial"));
    assert_eq!(get("one").metadata["lt_usage_unreported"], json!(["input"]));
    assert_eq!(get("one").cost_source(), Some("book_partial"));
    let zero = get("zero");
    assert!(zero.metadata.get("lt_usage_unreported").is_none());
    assert_eq!(
        zero.cost_source(),
        Some("book"),
        "a measured zero is a measurement"
    );
    assert_eq!(get("sdk").metadata["lt_usage_unreported"], json!(["input"]));
    assert!(get("lie").metadata.get("lt_usage_unreported").is_none());
}

#[tokio::test]
async fn a_client_supplied_cost_source_on_an_unpriced_event_is_stripped() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    let app = crate::build_router(state);
    let (status, body) = ingest(
        &app,
        &key,
        json!({
            "id": "u1", "provider": "mistral", "model": "no-such-model",
            "usage": { "input": 1, "output": 1 },
            "metadata": { "cost_source": "book", "keep": 1 }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ev = store
        .get_event(TenantScope::Operator, "u1")
        .unwrap()
        .unwrap();
    assert!(ev.cost_usd.is_none());
    assert!(ev.metadata.get("cost_source").is_none(), "{}", ev.metadata);
    assert_eq!(ev.metadata["keep"], 1);
}

#[tokio::test]
async fn a_token_cap_counts_unreported_usage_as_zero_and_a_call_cap_still_counts_the_call() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "proj-a");
    for (metric, threshold) in [(LimitMetric::Tokens, 5.0), (LimitMetric::Calls, 2.0)] {
        store
            .create_limit_rule(&LimitRule {
                id: new_id(),
                project_id: "proj-a".into(),
                metric,
                window: LimitWindow::Hour,
                threshold: Threshold::Fixed(threshold),
                action: LimitAction::Block,
                enabled: true,
                warn_at: None,
                scope: None,
                escalation: None,
                escalated_until: None,
                origin: None,
                expires_at: None,
            })
            .unwrap();
    }
    let app = crate::build_router(state);
    // Unreported usage contributes 0 tokens: the first call is admitted under a 5-token cap.
    let (s1, b1) = ingest(&app, &key, event("c1", json!({}))).await;
    assert_eq!(s1, StatusCode::OK, "{b1}");
    // The second call reaches the 2-call cap (usage-with-event = 2 >= 2): calls are counted
    // whether or not their tokens were reported.
    let (s2, b2) = ingest(&app, &key, event("c2", json!({}))).await;
    assert_eq!(s2, StatusCode::TOO_MANY_REQUESTS, "{b2}");
}
