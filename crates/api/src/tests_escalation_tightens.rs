//! An escalation only tightens, end to end: the rule API refuses a loosening one, and the status
//! surface discloses a live one beside the action in force.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use lighttrack_core::time::{Duration, Timestamp};
use lighttrack_core::{
    new_id, Escalation, LimitAction, LimitMetric, LimitRule, LimitWindow, Threshold,
};
use lighttrack_store::Store;
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};

async fn send(app: &Router, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", "Bearer admin-secret");
    let body = match body {
        Some(b) => {
            req = req.header("content-type", "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn rule_body(action: &str, to: &str) -> Value {
    json!({
        "metric": "cost_usd", "window": "day", "threshold": 10.0, "action": action,
        "escalation": { "on_eta_days": 2.0, "to": to, "for_hours": 6 }
    })
}

#[tokio::test]
async fn the_rule_api_refuses_an_escalation_that_loosens() {
    let (state, store) = setup(Redactor::off());
    make_key(&store, "proj-a");
    let app = crate::build_router(state);

    let (s, v) = send(
        &app,
        "POST",
        "/v1/projects/proj-a/limits",
        Some(rule_body("block", "alert")),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v.to_string().contains("stricter"), "{v}");

    let (s, v) = send(
        &app,
        "POST",
        "/v1/projects/proj-a/limits",
        Some(rule_body("alert", "block")),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn status_discloses_a_live_escalation_with_configured_action_and_lapse() {
    let (state, store) = setup(Redactor::off());
    make_key(&store, "proj-a");
    let until = Timestamp::now() + Duration::hours(3);
    let rule = LimitRule {
        id: new_id(),
        project_id: "proj-a".into(),
        metric: LimitMetric::CostUsd,
        window: LimitWindow::Day,
        threshold: Threshold::Fixed(10.0),
        action: LimitAction::Alert,
        enabled: true,
        warn_at: None,
        scope: None,
        escalation: Some(Escalation {
            on_eta_days: 2.0,
            to: LimitAction::Block,
            for_hours: 6,
        }),
        escalated_until: Some(until),
        origin: None,
        expires_at: None,
    };
    store.create_limit_rule(&rule).unwrap();
    let app = crate::build_router(state);

    let (s, v) = send(&app, "GET", "/v1/limits/status?project=proj-a", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["statuses"][0]["action"], "block", "action in force: {v}");
    let e = &v["escalations"][0];
    assert_eq!(e["rule_id"], rule.id.as_str(), "{v}");
    assert_eq!(e["configured_action"], "alert", "{v}");
    assert_eq!(e["escalated_action"], "block", "{v}");
    assert!(e["until"].is_string(), "{v}");
}
