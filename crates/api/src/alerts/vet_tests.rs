//! A refusal message is stored in `Delivery.status` and listed to read-scope keys, so a webhook
//! URL's bearer token (Slack puts it in the path) must never ride along in one.

use lighttrack_core::{Alert, AlertChannel, AlertKind, ChannelKind, Severity};

use super::{channels, vet, Alerter};

const TOKEN: &str = "SECRETTOKEN-xyz-123";

fn channel(kind: ChannelKind, target: &str) -> AlertChannel {
    AlertChannel {
        id: "c".into(),
        project_id: None,
        kind,
        target: target.into(),
        secret_hash: None,
        prev_secret_hash: None,
        prev_secret_expires_at: None,
        signed: None,
        min_severity: Severity::Info,
        kinds: Vec::new(),
        enabled: true,
        created_at: lighttrack_core::time::Timestamp::now(),
    }
}

fn alert() -> Alert {
    Alert {
        id: "a".into(),
        project_id: None,
        kind: AlertKind::LimitBreach,
        dedup_key: "k".into(),
        severity: Severity::Info,
        payload: serde_json::json!({}),
        fired_at: lighttrack_core::time::Timestamp::now(),
        delivered: Vec::new(),
        acked_at: None,
        acked_by: None,
        resolution: None,
    }
}

/// Every refusal shape: plaintext, wrong scheme, no host, private literal, unresolvable host.
fn token_urls() -> Vec<String> {
    vec![
        format!("http://hooks.example.test/services/T0/B0/{TOKEN}?k={TOKEN}"),
        format!("ftp://hooks.example.test/services/{TOKEN}"),
        TOKEN.to_string(),
        format!("https:///services/{TOKEN}?k={TOKEN}"),
        format!("https://10.0.0.5/services/T0/B0/{TOKEN}?k={TOKEN}"),
        format!("https://user:{TOKEN}@169.254.169.254/latest/{TOKEN}"),
        format!("https://no-such-host.invalid/services/T0/B0/{TOKEN}?k={TOKEN}#{TOKEN}"),
    ]
}

#[tokio::test]
async fn no_refusal_text_contains_the_url_path_query_or_userinfo() {
    for url in token_urls() {
        if let Err(e) = vet::check_scheme(&url, false) {
            assert!(!e.contains(TOKEN), "check_scheme leaked for {url}: {e}");
        }
        let e = vet::check(&url, false)
            .await
            .expect_err("every planted url is refused");
        assert!(!e.contains(TOKEN), "check leaked for {url}: {e}");
    }
}

#[tokio::test]
async fn the_stored_delivery_status_never_carries_the_token() {
    let alerter = Alerter::from_env();
    for kind in [ChannelKind::Webhook, ChannelKind::Ntfy] {
        for url in token_urls() {
            let d = channels::deliver(&alerter, &channel(kind, &url), &alert()).await;
            assert!(!d.ok, "{url} must be refused");
            let status = d.status.unwrap_or_default();
            assert!(
                !status.contains(TOKEN),
                "stored status leaked for {url}: {status}"
            );
        }
    }
}

#[test]
fn the_shown_form_keeps_scheme_and_host_only() {
    assert_eq!(
        vet::shown("https://hooks.slack.com/services/T/B/tok?x=1"),
        "https://hooks.slack.com"
    );
    assert_eq!(vet::shown("https://u:p@h.test:8443/p"), "https://h.test");
    assert_eq!(vet::shown("not a url with secret"), "<not a URL>");
}
