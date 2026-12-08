//! The shared-bucket misconfiguration must be visible: forwarded headers arriving at an instance
//! that trusts no proxy surface a warning on `/health` instead of silently locking everyone out.
//! `X-Forwarded-For` is deliberately still NOT trusted for bucketing by default (a client could
//! otherwise choose its own bucket) — that is pinned in `auth_throttle::source` tests.

use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::extract::ConnectInfo;
use axum::http::Request;
use serde_json::Value;
use tower::ServiceExt;

use crate::auth_throttle::AuthThrottle;
use crate::redact::Redactor;
use crate::tests_ingest::setup;

async fn health(app: &axum::Router, xff: Option<&str>) -> Value {
    let mut b = Request::builder().uri("/health");
    if let Some(v) = xff {
        b = b.header("x-forwarded-for", v);
    }
    let mut req = b.body(Body::empty()).unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "10.0.0.1:4000".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let resp = app.clone().oneshot(req).await.unwrap();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn app_with_hops(hops: usize) -> axum::Router {
    let (mut state, _store) = setup(Redactor::off());
    state.auth_throttle = Arc::new(AuthThrottle::new(10, Duration::from_secs(60), 4096, hops));
    crate::build_router(state)
}

#[tokio::test]
async fn forwarded_headers_with_no_trusted_proxy_raise_a_health_warning() {
    let app = app_with_hops(0);
    let before = health(&app, None).await;
    assert_eq!(before["auth_throttle"]["forwarded_headers_seen"], 0);
    assert!(before["auth_throttle"].get("warning").is_none(), "{before}");

    // A request that came through a proxy: the warning appears, and the probe is still green.
    health(&app, Some("198.51.100.7")).await;
    let after = health(&app, None).await;
    assert_eq!(
        after["status"], "ok",
        "a posture warning must not turn probes red"
    );
    assert_eq!(after["auth_throttle"]["forwarded_headers_seen"], 1);
    assert!(
        after["auth_throttle"]["warning"]
            .as_str()
            .unwrap_or_default()
            .contains("LIGHTTRACK_AUTH_TRUSTED_PROXY_HOPS"),
        "{after}"
    );
}

#[tokio::test]
async fn a_configured_proxy_chain_is_not_warned_about() {
    let app = app_with_hops(1);
    health(&app, Some("198.51.100.7")).await;
    let body = health(&app, None).await;
    assert_eq!(body["auth_throttle"]["trusted_proxy_hops"], 1);
    assert!(body["auth_throttle"].get("warning").is_none(), "{body}");
}
