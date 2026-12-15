//! Delivery follow-through: a failed delivery is retried, and an alert that reached nobody gives
//! its cooldown back instead of silencing the condition for an hour.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use lighttrack_core::{Alert, AlertChannel, AlertKind, ChannelKind, Severity};
use lighttrack_store::{AlertAdmission, AlertFilter, SqliteStore, Store};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::retry::ALL_FAILED_CHANNEL;
use super::Alerter;

const KEY: &str = "bench-run:b:r1:ok";
const COOLDOWN: Duration = Duration::from_secs(3600);
const NO_WAIT: [Duration; 2] = [Duration::ZERO, Duration::ZERO];

/// A receiver that answers with `codes` in order (the last one repeats) and counts the requests.
async fn receiver(codes: Vec<u16>) -> (String, Arc<Mutex<usize>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}/hook", listener.local_addr().expect("addr"));
    let hits = Arc::new(Mutex::new(0usize));
    let seen = Arc::clone(&hits);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let n = {
                let mut h = seen.lock().expect("hits");
                *h += 1;
                *h
            };
            let code = codes[(n - 1).min(codes.len() - 1)];
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let resp =
                format!("HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });
    (url, hits)
}

fn setup() -> (Arc<Alerter>, Arc<dyn Store + Send + Sync>) {
    let store: Arc<dyn Store + Send + Sync> =
        Arc::new(SqliteStore::open_in_memory().expect("in-memory store"));
    store.init_schema().expect("schema");
    let mut alerter = Alerter::from_env();
    alerter.config.dev_destinations = true;
    alerter.config.cooldown = COOLDOWN;
    alerter.attach_store(Arc::clone(&store));
    (Arc::new(alerter), store)
}

fn channel(target: &str) -> AlertChannel {
    AlertChannel {
        id: "ch1".into(),
        project_id: None,
        kind: ChannelKind::Webhook,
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
    Alert::new(AlertKind::BenchRun, None, KEY.into(), json!({"text": "t"}))
}

fn admitted(store: &Arc<dyn Store + Send + Sync>, a: &Alert) -> AlertAdmission {
    store.insert_alert_dedup(a, COOLDOWN).expect("admit")
}

fn statuses(store: &Arc<dyn Store + Send + Sync>) -> Vec<(String, bool, String)> {
    let rows = store
        .list_alerts(&AlertFilter::default())
        .expect("list alerts");
    rows.iter()
        .flat_map(|a| a.delivered.iter())
        .map(|d| {
            (
                d.channel_id.clone(),
                d.ok,
                d.status.clone().unwrap_or_default(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_transient_failure_is_retried_until_it_lands_and_the_cooldown_stays_held() {
    let (alerter, store) = setup();
    let (url, hits) = receiver(vec![503, 200]).await;
    let (a, ch) = (alert(), channel(&url));
    assert!(alerter.should_send_key(KEY));
    assert_eq!(admitted(&store, &a), AlertAdmission::Admitted);

    let first = alerter.attempt(&a, &[ch], 0).await;
    assert!(
        !first.any_ok && first.retry.len() == 1,
        "a 503 is retryable"
    );
    alerter.retry(&a, first.any_ok, first.retry, &NO_WAIT).await;

    assert_eq!(*hits.lock().unwrap(), 2, "stopped as soon as it landed");
    let s = statuses(&store);
    assert_eq!(s.len(), 2, "{s:?}");
    assert!(!s[0].1 && s[0].2.starts_with("503"), "{s:?}");
    assert!(s[1].1 && s[1].2 == "retry 1: 200", "{s:?}");
    assert!(
        !alerter.should_send_key(KEY),
        "it was delivered: the cooldown holds"
    );
}

#[tokio::test]
async fn an_alert_that_reached_nobody_releases_its_cooldown_and_can_fire_again() {
    let (alerter, store) = setup();
    let (url, hits) = receiver(vec![503]).await;
    let (a, ch) = (alert(), channel(&url));
    assert!(alerter.should_send_key(KEY));
    assert_eq!(admitted(&store, &a), AlertAdmission::Admitted);

    let first = alerter.attempt(&a, &[ch], 0).await;
    alerter.retry(&a, first.any_ok, first.retry, &NO_WAIT).await;

    assert_eq!(*hits.lock().unwrap(), 3, "first attempt + two retries");
    let s = statuses(&store);
    assert!(
        s.iter()
            .any(|(c, ok, why)| c == ALL_FAILED_CHANNEL && !ok && why.contains("undelivered")),
        "the failure to tell anyone is itself recorded: {s:?}"
    );
    assert!(
        alerter.should_send_key(KEY),
        "the in-process cooldown was released"
    );

    // The durable row is still inside its cooldown and would suppress a re-fire...
    let mut again = alert();
    assert!(matches!(
        admitted(&store, &again),
        AlertAdmission::Suppressed { .. }
    ));
    // ...unless the condition is known to be undelivered, which re-keys it past that row.
    alerter.rekey_if_undelivered(&mut again);
    assert_ne!(again.dedup_key, KEY);
    assert_eq!(admitted(&store, &again), AlertAdmission::Admitted);
    // Once, not forever: a third fire is an ordinary repeat again.
    let mut third = alert();
    alerter.rekey_if_undelivered(&mut third);
    assert_eq!(third.dedup_key, KEY);
}

#[tokio::test]
async fn a_permanent_failure_is_recorded_once_not_retried_and_gives_the_cooldown_back() {
    let (alerter, store) = setup();
    let (url, hits) = receiver(vec![401]).await;
    let a = alert();
    assert!(alerter.should_send_key(KEY));
    assert_eq!(admitted(&store, &a), AlertAdmission::Admitted);

    alerter.deliver_with_followup(a, vec![channel(&url)]).await;

    assert_eq!(*hits.lock().unwrap(), 1, "a 401 is not worth a second try");
    assert!(
        alerter.should_send_key(KEY),
        "nobody was told: cooldown freed"
    );
    let s = statuses(&store);
    assert!(
        s.iter().any(|(_, ok, w)| !ok && w.starts_with("401")),
        "{s:?}"
    );
}

#[tokio::test]
async fn a_policy_refusal_is_permanent_but_a_resolver_failure_is_transient() {
    use super::channels::deliver_classified;
    let (alerter, _) = setup();
    let a = alert();
    let refused = channel("https://10.0.0.5/hook");
    assert!(!deliver_classified(&alerter, &refused, &a).await.1);
    let unresolvable = channel("https://no-such-host.invalid/hook");
    let (d, transient) = deliver_classified(&alerter, &unresolvable, &a).await;
    assert!(!d.ok && transient, "{d:?}");
}

#[tokio::test]
async fn an_alert_with_no_matching_channel_is_not_admitted_and_costs_no_cooldown() {
    let (alerter, store) = setup();
    assert!(alerter.should_send_key(KEY), "the pre-filter took the key");

    alerter.fire(vec![alert()]).await;

    assert!(
        store
            .list_alerts(&AlertFilter::default())
            .expect("list")
            .is_empty(),
        "no row: nothing was admitted"
    );
    assert!(
        alerter.should_send_key(KEY),
        "and the cooldown was not consumed"
    );
}

#[test]
fn a_bench_completion_key_carries_the_run_and_the_project() {
    let run = |id: &str| super::compose::BenchRunAlert {
        project_id: Some("p1".into()),
        benchmark: "b".into(),
        run_id: id.into(),
        status: "ok".into(),
        mean: None,
        baseline: None,
    };
    let (one, two) = (
        super::compose::bench_run(&run("r1")),
        super::compose::bench_run(&run("r2")),
    );
    assert_ne!(one.dedup_key, two.dedup_key, "two runs are two facts");
    assert_eq!(one.project_id.as_deref(), Some("p1"));
}
