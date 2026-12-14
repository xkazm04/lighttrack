//! The outcome door, end to end through the wired router (track residue, R1): an app posts what
//! happened to an answer with the key it already ships, a replay is safe, and the two keys that
//! must not write a fact — the read-only one and the operate one — are refused.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use lighttrack_core::{OutcomeFilter, Scope};
use lighttrack_store::{Scope as TenantScope, Store};

use crate::redact::Redactor;
use crate::tests_access_probe::{code, scoped_key};
use crate::tests_ingest::{ingest, make_key, setup};

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Value,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    let resp = app.clone().oneshot(req).await.expect("response");
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn post(app: &Router, token: &str, body: Value) -> (StatusCode, Value) {
    call(app, "POST", "/v1/outcomes", token, body).await
}

/// (a) The app's own ingest key reports a fact about an event it ingested; the project comes from
/// the key, the source defaults to `sdk`, and the row reads back by subject.
#[tokio::test]
async fn an_ingest_key_posts_an_outcome_against_its_own_event() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p-out");
    let app = crate::build_router(state);

    let (st, _) = ingest(
        &app,
        &key,
        json!({ "provider": "anthropic", "model": "claude-haiku-4-5",
                "usage": { "input": 10, "output": 5 }, "cost_usd": 0.0 }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let events = store
        .list_events(TenantScope::Project("p-out"), 10)
        .unwrap();
    let subject = format!("event:{}", events[0].id);

    let (st, o) = post(
        &app,
        &key,
        json!({ "subject": subject, "signal": "labels_applied",
                "value": ["bug", "p1"], "actor": "maintainer-7" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!(o["project_id"], "p-out", "derived from the key");
    assert_eq!(o["subject"], subject);
    assert_eq!(o["source"], "sdk");
    assert_eq!(o["value"], json!(["bug", "p1"]));
    assert!(o["id"].as_str().is_some_and(|s| !s.is_empty()));

    let uri = format!("/v1/outcomes?subject={subject}");
    let (st, page) = call(&app, "GET", &uri, &key, Value::Null).await;
    assert_eq!(st, StatusCode::OK, "{page}");
    assert_eq!(page["outcomes"].as_array().map(Vec::len), Some(1));
    assert_eq!(page["outcomes"][0]["id"], o["id"]);
    assert!(page["next_cursor"].is_null(), "a short page is the last");
}

/// (c) A client id makes the write replay-safe: the identical body answers 200 with the stored
/// record — whether or not the client dated it — and a changed body under the same id is 409.
#[tokio::test]
async fn an_identical_replay_is_the_stored_outcome_and_a_changed_one_is_409() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p-replay");
    let app = crate::build_router(state);

    // Undated: the server stamps `observed_at`, and the replay cannot know what it was given.
    let undated = json!({ "id": "o-1", "subject": "event:e-1", "signal": "merged" });
    let (st, first) = post(&app, &key, undated.clone()).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    let (st, again) = post(&app, &key, undated.clone()).await;
    assert_eq!(st, StatusCode::OK, "{again}");
    assert_eq!(again, first, "the stored record, timestamps included");

    let dated = json!({ "id": "o-2", "subject": "trace:t-1", "signal": "thumb", "value": 1,
                        "observed_at": "2026-12-01T10:00:00Z", "source": "connector:github" });
    let (st, first) = post(&app, &key, dated.clone()).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    let (st, again) = post(&app, &key, dated.clone()).await;
    assert_eq!(st, StatusCode::OK, "{again}");
    assert_eq!(again, first);

    for (field, value) in [
        ("value", json!(0)),
        ("signal", json!("reverted")),
        ("subject", json!("trace:t-2")),
        ("observed_at", json!("2026-12-02T10:00:00Z")),
    ] {
        let mut changed = dated.clone();
        changed[field] = value;
        let (st, err) = post(&app, &key, changed).await;
        assert_eq!(st, StatusCode::CONFLICT, "changed {field}: {err}");
        assert_eq!(code(&err), "conflict");
    }

    let all = OutcomeFilter {
        project: Some("p-replay".into()),
        ..Default::default()
    };
    assert_eq!(store.list_outcomes(&all).unwrap().len(), 2, "no duplicates");
}

/// (d) Neither a read-only key nor an operate key may write a fact. The operate key is told why in
/// the terms of its own scope: an outcome is ground truth, and it is the thing being measured.
#[tokio::test]
async fn a_read_only_key_and_an_operate_key_are_refused() {
    let (state, store) = setup(Redactor::off());
    let read_only = scoped_key(&store, "p-ro", vec![Scope::Read]);
    let operate = scoped_key(&store, "p-op", vec![Scope::Read, Scope::Operate]);
    let app = crate::build_router(state);
    let body = json!({ "subject": "event:e-1", "signal": "merged" });

    let (st, err) = post(&app, &read_only, body.clone()).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{err}");
    assert_ne!(code(&err), "ground_truth", "a scope refusal, not the guard");

    let (st, err) = post(&app, &operate, body).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{err}");
    assert_eq!(code(&err), "ground_truth");

    assert!(store
        .list_outcomes(&OutcomeFilter::default())
        .unwrap()
        .is_empty());
    // Both may still read the ledger they cannot write.
    for key in [&read_only, &operate] {
        let (st, page) = call(&app, "GET", "/v1/outcomes", key, Value::Null).await;
        assert_eq!(st, StatusCode::OK, "{page}");
    }
}

/// `tool_call:` is a reserved subject kind: refused with a 400 that says so, on the write and on
/// the read filter, rather than a generic "unknown subject". Other bad bodies are plain 400s.
#[tokio::test]
async fn a_reserved_or_malformed_body_is_a_400_that_names_the_problem() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p-bad");
    let app = crate::build_router(state);

    let (st, err) = post(
        &app,
        &key,
        json!({ "subject": "tool_call:tc-1", "signal": "thumb" }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{err}");
    let msg = err["error"]["message"].as_str().unwrap_or("");
    assert!(msg.contains("'tool_call' is reserved"), "{msg}");
    assert!(msg.contains("trace:<id>"), "{msg}");

    let uri = "/v1/outcomes?subject=tool_call:tc-1";
    let (st, err) = call(&app, "GET", uri, &key, Value::Null).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{err}");
    assert!(err["error"]["message"]
        .as_str()
        .is_some_and(|m| m.contains("reserved")));

    for (bad, needle) in [
        (
            json!({ "subject": "score:s-1", "signal": "thumb" }),
            "unknown subject",
        ),
        (
            json!({ "subject": "event:e-1", "signal": "two words" }),
            "signal",
        ),
        (
            json!({ "subject": "event:e-1", "signal": "thumb", "source": "judge" }),
            "source",
        ),
        (
            json!({ "subject": "event:e-1", "signal": "thumb", "id": "  " }),
            "id",
        ),
    ] {
        let (st, err) = post(&app, &key, bad.clone()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}: {err}");
        let msg = err["error"]["message"].as_str().unwrap_or("");
        assert!(msg.contains(needle), "{bad}: {msg}");
    }
    // An admin key belongs to no project, so it has to name one.
    let (st, _) = post(
        &app,
        "admin-secret",
        json!({ "subject": "event:e-1", "signal": "thumb" }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

/// The list pages newest-observed first with a body cursor, narrows by signal and by an
/// `observed_at` window, and a project key never sees another project's rows.
#[tokio::test]
async fn the_ledger_pages_filters_and_stays_inside_the_project() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p-list");
    let other = make_key(&store, "p-other");
    let app = crate::build_router(state);

    for day in 1..=5 {
        let signal = if day % 2 == 0 { "reverted" } else { "merged" };
        let body = json!({ "id": format!("o-{day}"), "subject": "trace:t-1", "signal": signal,
                           "observed_at": format!("2026-12-0{day}T00:00:00Z") });
        assert_eq!(post(&app, &key, body).await.0, StatusCode::OK);
    }
    let foreign = json!({ "subject": "trace:t-1", "signal": "merged" });
    assert_eq!(post(&app, &other, foreign).await.0, StatusCode::OK);

    let ids = |page: &Value| -> Vec<String> {
        page["outcomes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|o| o["id"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let (_, p1) = call(&app, "GET", "/v1/outcomes?limit=2", &key, Value::Null).await;
    assert_eq!(ids(&p1), ["o-5", "o-4"]);
    let cursor = p1["next_cursor"]
        .as_str()
        .expect("a full page carries a cursor");
    let uri = format!("/v1/outcomes?limit=2&cursor={cursor}");
    let (_, p2) = call(&app, "GET", &uri, &key, Value::Null).await;
    assert_eq!(ids(&p2), ["o-3", "o-2"]);
    let cursor = p2["next_cursor"].as_str().expect("cursor");
    let uri = format!("/v1/outcomes?limit=2&cursor={cursor}");
    let (_, p3) = call(&app, "GET", &uri, &key, Value::Null).await;
    assert_eq!(ids(&p3), ["o-1"]);
    assert!(p3["next_cursor"].is_null());

    let (_, merged) = call(&app, "GET", "/v1/outcomes?signal=merged", &key, Value::Null).await;
    assert_eq!(ids(&merged), ["o-5", "o-3", "o-1"]);
    let uri = "/v1/outcomes?since=2026-12-02T00:00:00Z&until=2026-12-04T00:00:00Z";
    let (_, window) = call(&app, "GET", uri, &key, Value::Null).await;
    assert_eq!(
        ids(&window),
        ["o-3", "o-2"],
        "since inclusive, until exclusive"
    );

    let uri = "/v1/outcomes?until=2026-12-01T00:00:00Z&since=2026-12-02T00:00:00Z";
    let (st, _) = call(&app, "GET", uri, &key, Value::Null).await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "a swapped window is not an empty page"
    );
    let (st, _) = call(
        &app,
        "GET",
        "/v1/outcomes?project=p-other",
        &key,
        Value::Null,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

/// (e) `outcome:` is the derive door's signature: a label posted by hand may not wear it, however
/// it is cased, so the outcome partition holds only what a policy derived.
#[tokio::test]
async fn a_hand_posted_label_may_not_claim_the_outcome_prefix() {
    let (state, store) = setup(Redactor::off());
    let manage = scoped_key(&store, "p-res", vec![Scope::Read, Scope::Manage]);
    let app = crate::build_router(state);
    for labeler in [
        "outcome:x@v1",
        "Outcome:github-labels@v3",
        " outcome:anything",
    ] {
        let body = json!({ "subject": "event:e-1", "value": 1.0, "labeler": labeler });
        let (st, e) = call(&app, "POST", "/v1/labels", &manage, body).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{labeler}: {e}");
        assert_eq!(code(&e), "bad_request");
        assert!(
            e["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("reserved")),
            "{e}"
        );
    }
    let ok = json!({ "subject": "event:e-1", "value": 1.0, "labeler": "outcomes-team" });
    let (st, l) = call(&app, "POST", "/v1/labels", &manage, ok).await;
    assert_eq!(
        st,
        StatusCode::OK,
        "a name that merely starts alike is a person: {l}"
    );
}
