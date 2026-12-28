//! The derive door through the wired router (track residue, R2): an answer the facts do not yet
//! decide is counted — unresolved, pending, superseded — and never guessed into a label.

use axum::http::StatusCode;
use lighttrack_core::time::{Duration, Timestamp};
use serde_json::{json, Value};

use lighttrack_store::{Scope as TenantScope, Store};

use crate::redact::Redactor;
use crate::tests_access_probe::code;
use crate::tests_ingest::{ingest, make_key, setup};
use crate::tests_lab_fixture::{call, ADMIN};

fn verdict_rule(settle_secs: u64) -> Value {
    json!({ "signals": { "accepted": "pass", "rejected": "fail", "viewed": "ignore" },
            "settle_secs": settle_secs })
}

fn policy_uri(project: &str, name: &str) -> String {
    format!("/v1/projects/{project}/outcome-policies/{name}")
}

/// (b) A gateway caller holds only a trace id, and may report the outcome before the event has
/// been ingested. Nothing is derived until the event exists; then the label lands on the trace's
/// successful call, once.
#[tokio::test]
async fn a_trace_outcome_posted_before_its_event_lands_on_the_success_event() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p-gw");
    let app = crate::build_router(state);
    let derive = format!("{}/derive", policy_uri("p-gw", "thumbs"));
    call(
        &app,
        "PUT",
        &policy_uri("p-gw", "thumbs"),
        ADMIN,
        Some(verdict_rule(0)),
    )
    .await;

    let outcome = json!({ "id": "o-early", "subject": "trace:req-7", "signal": "accepted" });
    let (st, o) = call(&app, "POST", "/v1/outcomes", &key, Some(outcome)).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    let (_, d) = call(&app, "POST", &derive, ADMIN, None).await;
    assert_eq!(
        (&d["unresolved"], &d["written"]),
        (&json!(1), &json!(0)),
        "{d}"
    );

    // The gateway records every attempted seat: one failed, one served the answer.
    let seat = |status: &str| {
        json!({ "provider": "anthropic", "model": "claude-haiku-4-5", "trace_id": "req-7",
                "status": status, "usage": { "input": 10, "output": 5 }, "output": "ok" })
    };
    let (st, failed) = ingest(&app, &key, seat("error")).await;
    assert_eq!(st, StatusCode::OK, "{failed}");
    let (st, served) = ingest(&app, &key, seat("success")).await;
    assert_eq!(st, StatusCode::OK, "{served}");
    let served_id = served["id"].as_str().expect("id");

    let (_, d) = call(&app, "POST", &derive, ADMIN, None).await;
    assert_eq!(
        (&d["unresolved"], &d["written"], &d["pass"]),
        (&json!(0), &json!(1), &json!(1)),
        "{d}"
    );
    let (_, labels) = call(&app, "GET", "/v1/labels?project=p-gw", ADMIN, None).await;
    let l = &labels["labels"][0];
    assert_eq!(
        labels["labels"].as_array().map(Vec::len),
        Some(1),
        "{labels}"
    );
    assert_eq!(
        l["subject"],
        json!({ "type": "event", "id": served_id }),
        "on the event, not the trace"
    );
    assert_eq!(l["labeler"], "outcome:thumbs@v1");
    assert_eq!((&l["value"], &l["pass"]), (&json!(1.0), &json!(true)));
    assert!(l["id"].as_str().is_some_and(|id| id.starts_with("ol-")));

    // Deriving again is a replay; a dry run writes nothing either.
    let (_, d) = call(&app, "POST", &derive, ADMIN, None).await;
    assert_eq!(
        (&d["written"], &d["unchanged"]),
        (&json!(0), &json!(1)),
        "{d}"
    );
    let (_, d) = call(
        &app,
        "POST",
        &derive,
        ADMIN,
        Some(json!({ "dry_run": true })),
    )
    .await;
    assert_eq!(
        (&d["written"], &d["unchanged"]),
        (&json!(0), &json!(1)),
        "{d}"
    );
    let count = store
        .list_labels(&lighttrack_core::LabelFilter {
            project: Some("p-gw".into()),
            ..Default::default()
        })
        .expect("labels")
        .len();
    assert_eq!(count, 1);
    assert_eq!(
        store
            .list_events(TenantScope::Project("p-gw"), 10)
            .expect("events")
            .len(),
        2
    );
}

#[tokio::test]
async fn an_unsettled_outcome_is_pending_and_a_late_one_never_rewrites_a_label() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p-settle");
    let app = crate::build_router(state);
    let (_, ev) = ingest(
        &app,
        &key,
        json!({ "provider": "anthropic", "model": "claude-haiku-4-5",
                "usage": { "input": 10, "output": 5 }, "output": "a reply" }),
    )
    .await;
    let subject = format!("event:{}", ev["id"].as_str().expect("id"));
    let post = |id: &str, signal: &str, at: Timestamp| json!({ "id": id, "subject": subject, "signal": signal, "observed_at": at });
    let now = Timestamp::now();
    let o = post("o-1", "accepted", now - Duration::minutes(5));
    call(&app, "POST", "/v1/outcomes", &key, Some(o)).await;
    // Only an ignored signal on a second answer: it is not read at all.
    let (_, other) = ingest(
        &app,
        &key,
        json!({ "provider": "anthropic", "model": "claude-haiku-4-5",
                "usage": { "input": 1, "output": 1 } }),
    )
    .await;
    let viewed = json!({ "subject": format!("event:{}", other["id"].as_str().expect("id")),
                         "signal": "viewed" });
    call(&app, "POST", "/v1/outcomes", &key, Some(viewed)).await;

    // An hour to settle, five minutes old: pending, and no label.
    let slow = format!("{}/derive", policy_uri("p-settle", "slow"));
    call(
        &app,
        "PUT",
        &policy_uri("p-settle", "slow"),
        ADMIN,
        Some(verdict_rule(3600)),
    )
    .await;
    let (_, d) = call(&app, "POST", &slow, ADMIN, None).await;
    assert_eq!(
        (&d["pending"], &d["no_signal"], &d["written"]),
        (&json!(1), &json!(1), &json!(0)),
        "{d}"
    );

    // A minute to settle: decided.
    let fast = format!("{}/derive", policy_uri("p-settle", "fast"));
    call(
        &app,
        "PUT",
        &policy_uri("p-settle", "fast"),
        ADMIN,
        Some(verdict_rule(60)),
    )
    .await;
    let (_, d) = call(&app, "POST", &fast, ADMIN, None).await;
    assert_eq!((&d["written"], &d["pass"]), (&json!(1), &json!(1)), "{d}");

    // The user then rejects the answer. The policy would now say fail, but the stored label was
    // already countable: it stands, and the disagreement is reported.
    let late = post("o-2", "rejected", now - Duration::minutes(2));
    call(&app, "POST", "/v1/outcomes", &key, Some(late)).await;
    let (_, d) = call(&app, "POST", &fast, ADMIN, None).await;
    assert_eq!(
        (&d["fail"], &d["written"], &d["superseded"]),
        (&json!(1), &json!(0), &json!(1)),
        "{d}"
    );
    let (_, labels) = call(
        &app,
        "GET",
        &format!("/v1/labels?project=p-settle&subject={subject}"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(labels["labels"][0]["pass"], true, "{labels}");

    // Coverage before any policy is named reads under the most recently written one.
    let (st, cov) = call(
        &app,
        "GET",
        "/v1/outcomes/coverage?project=p-settle",
        &key,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{cov}");
    assert_eq!(cov["policy"]["name"], "fast", "{cov}");
    assert_eq!(
        (&cov["answers"], &cov["outcomes"]),
        (&json!(2), &json!(3)),
        "{cov}"
    );
    assert_eq!(
        (&cov["settled"], &cov["no_signal"]),
        (&json!(1), &json!(1)),
        "{cov}"
    );
    assert_eq!(cov["derived"]["pass"], 1, "{cov}");
    assert_eq!(cov["policies"], json!(["fast", "slow"]));
    let (st, e) = call(
        &app,
        "GET",
        "/v1/outcomes/coverage?project=p-settle&policy=nope",
        &key,
        None,
    )
    .await;
    assert_eq!((st, code(&e)), (StatusCode::NOT_FOUND, "not_found"), "{e}");
}
