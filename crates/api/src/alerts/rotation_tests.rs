use super::*;
use lighttrack_core::alert_sign::{signature_header, verify};
use lighttrack_core::time::Timestamp;
use lighttrack_core::{AlertChannel, AlertKind, ChannelKind, Severity};
use lighttrack_store::{Scope, SqliteStore, Store};

const BODY: &str = r#"{"event":"limit_breach"}"#;

fn signed_channel(secret: &str) -> AlertChannel {
    AlertChannel {
        id: new_id(),
        project_id: None,
        kind: ChannelKind::Webhook,
        target: "https://receiver.invalid/hook".into(),
        secret_hash: Some(sign::derive_key(secret)),
        prev_secret_hash: None,
        prev_secret_expires_at: None,
        signed: None,
        min_severity: Severity::Info,
        kinds: vec![AlertKind::LimitBreach],
        enabled: true,
        created_at: Timestamp::now(),
    }
}

/// What a delivery would put on the wire for `c` at `now`, exactly as `post_webhook` builds it.
fn header(c: &AlertChannel, now: Timestamp) -> String {
    signature_header(
        c.secret_hash.as_deref(),
        c.live_prev_secret(now),
        now.timestamp(),
        BODY,
    )
    .expect("signed channel")
}

/// The acceptance test: a receiver on the old secret, one on the new, and one after the overlap.
#[test]
fn verification_holds_across_a_rotation_and_stops_for_the_retired_secret_afterwards() {
    let store = SqliteStore::open_in_memory().expect("in-memory store");
    let c = signed_channel("whsec_old");
    store.create_alert_channel(&c).expect("create");

    let now = Timestamp::now();
    let new_secret = mint_secret();
    let until = overlap_until(&RotateReq::default(), now)
        .ok()
        .expect("default overlap");
    let rotated = store
        .rotate_alert_channel_secret(
            Scope::Operator,
            &c.id,
            &sign::derive_key(&new_secret),
            until,
        )
        .expect("rotate")
        .expect("channel exists");

    // Inside the overlap both ends verify the same delivery.
    let h = header(&rotated, now);
    assert_eq!(h.matches("v1=").count(), 2, "both keys sign: {h}");
    assert!(verify(&h, "whsec_old", BODY, now.timestamp(), 300));
    assert!(verify(&h, &new_secret, BODY, now.timestamp(), 300));

    // Past the overlap only the new secret does.
    let later = until + Duration::seconds(1);
    let h = header(&rotated, later);
    assert_eq!(h.matches("v1=").count(), 1, "the retired key is gone: {h}");
    assert!(verify(&h, &new_secret, BODY, later.timestamp(), 300));
    assert!(!verify(&h, "whsec_old", BODY, later.timestamp(), 300));
}

/// An unsigned (pre-existing) channel can be brought under signing by a rotation, and a zero
/// overlap retires the old key at once.
#[test]
fn a_rotation_signs_an_unsigned_channel_and_zero_overlap_retires_immediately() {
    let store = SqliteStore::open_in_memory().expect("in-memory store");
    let mut c = signed_channel("x");
    c.secret_hash = None;
    store.create_alert_channel(&c).expect("create");
    let now = Timestamp::now();
    let secret = mint_secret();
    let ch = store
        .rotate_alert_channel_secret(Scope::Operator, &c.id, &sign::derive_key(&secret), now)
        .expect("rotate")
        .expect("exists");
    assert!(ch.prev_secret_hash.is_none());
    assert!(verify(
        &header(&ch, now),
        &secret,
        BODY,
        now.timestamp(),
        300
    ));

    let again = mint_secret();
    let ch2 = store
        .rotate_alert_channel_secret(Scope::Operator, &c.id, &sign::derive_key(&again), now)
        .expect("rotate")
        .expect("exists");
    let h = header(&ch2, now);
    assert!(
        !verify(&h, &secret, BODY, now.timestamp(), 300),
        "zero overlap"
    );
    assert!(verify(&h, &again, BODY, now.timestamp(), 300));
}

#[test]
fn an_overlap_outside_the_declared_bounds_is_refused() {
    let now = Timestamp::now();
    let req = |s| RotateReq {
        overlap_secs: Some(s),
    };
    assert!(overlap_until(&req(-1), now).is_err());
    assert!(overlap_until(&req(MAX_OVERLAP_SECS + 1), now).is_err());
    assert!(overlap_until(&req(0), now).is_ok());
    assert_eq!(
        overlap_until(&RotateReq::default(), now)
            .ok()
            .expect("default"),
        now + Duration::seconds(DEFAULT_OVERLAP_SECS)
    );
}
