//! Reading trace screens and annotations back, end to end (M34): one trace's rows, and the
//! failure-mode counts over all of them.

use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

use crate::redact::Redactor;
use crate::tests_failure_modes::full_key;
use crate::tests_ingest::{ingest, setup};
use crate::tests_lab_fixture::{call, ok, ADMIN};
use crate::tests_trace_tags::{project, screen, tag, SCREENS, SUMMARY, TAGS};

/// The whole path: posted screens and tags to the share. Twenty-nine random traces give no share,
/// the thirtieth does, and suspicion-picked traces and re-reads change neither it nor the trace
/// count beyond one each.
#[tokio::test]
async fn only_the_random_slice_moves_a_share_and_a_trace_counts_once() {
    let (state, store) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (key, list) = project(&app, &store, "p-share", true).await;
    let summary = || async { call(&app, "GET", SUMMARY, &key, None).await.1 };
    let gave_up = |v: &Value| {
        let modes = v["modes"].as_array().expect("modes").clone();
        modes
            .into_iter()
            .find(|m| m["key"] == "gave-up")
            .expect("gave-up")
    };

    let random = |i: usize| {
        (
            format!("r{i}"),
            if i < 6 { vec!["gave-up"] } else { vec![] },
        )
    };
    let (screens, tags): (Vec<Value>, Vec<Value>) = (0..29)
        .map(random)
        .map(|(t, keys)| (screen(&t, Some("random")), tag(&t, &list, "d1", &keys)))
        .unzip();
    ok(&app, "POST", SCREENS, &key, json!(screens)).await;
    ok(&app, "POST", TAGS, &key, json!(tags)).await;
    let v = summary().await;
    assert_eq!(v["random_traces"], 29);
    assert!(gave_up(&v).get("estimated_share").is_none(), "{v}");

    ok(&app, "POST", SCREENS, &key, screen("r29", Some("random"))).await;
    ok(&app, "POST", TAGS, &key, tag("r29", &list, "d1", &[])).await;
    let v = summary().await;
    assert_eq!(gave_up(&v)["estimated_share"], 0.2, "6 of 30");
    assert_eq!((&v["traces_tagged"], &v["clean"]), (&json!(30), &json!(24)));

    let (screens, tags): (Vec<Value>, Vec<Value>) = (0..50)
        .map(|i| format!("s{i}"))
        .map(|t| {
            (
                screen(&t, Some("suspicion")),
                tag(&t, &list, "d1", &["gave-up"]),
            )
        })
        .unzip();
    ok(&app, "POST", SCREENS, &key, json!(screens)).await;
    ok(&app, "POST", TAGS, &key, json!(tags)).await;
    let v = summary().await;
    assert_eq!(gave_up(&v)["tagged"], 56);
    assert_eq!(
        gave_up(&v)["estimated_share"],
        0.2,
        "fifty suspicious traces later"
    );

    // Read again after it changed: the newer answer stands, and the trace is still one trace.
    ok(
        &app,
        "POST",
        TAGS,
        &key,
        tag("s0", &list, "d2", &["wrong-tool"]),
    )
    .await;
    let v = summary().await;
    assert_eq!(v["traces_tagged"], 80);
    assert_eq!(gave_up(&v)["tagged"], 55);
}

/// A backlog tagged tonight keeps the days it happened on.
#[tokio::test]
async fn a_mode_is_dated_by_the_trace_and_not_by_the_tagging_run() {
    let (state, store) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (key, list) = project(&app, &store, "p-when", true).await;
    let at = lighttrack_core::time::Timestamp::now() - lighttrack_core::time::Duration::days(3);
    let (st, v) = ingest(
        &app,
        &key,
        json!({ "provider": "anthropic", "model": "claude-haiku-4-5", "cost_usd": 0.0,
                "usage": { "input": 1, "output": 1 }, "trace_id": "tr-old", "ts": at }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    ok(
        &app,
        "POST",
        TAGS,
        &key,
        tag("tr-old", &list, "d", &["gave-up"]),
    )
    .await;
    let uri = format!("{SUMMARY}?project=p-when");
    let (_, v) = call(&app, "GET", &uri, ADMIN, None).await;
    let day = at.date_naive().to_string();
    assert_eq!(v["modes"][0]["key"], "gave-up");
    assert_eq!(
        v["modes"][0]["buckets"],
        json!([{ "start": day, "count": 1 }])
    );
}

/// An unknown query parameter is ignored, so a filter under the wrong name answers the whole list
/// with a 200, and a runner asking "is this trace done?" pays for it twice. Each test asks the
/// route for one of two traces and expects only that one.
#[tokio::test]
async fn the_screens_trace_id_filter_narrows_to_one_trace() {
    let (state, store) = setup(Redactor::off());
    let key = full_key(&store, "p-one");
    let app = crate::build_router(state);
    let mut later = screen("tr-a", None);
    later["evidence_digest"] = json!("d2");
    let batch = json!([screen("tr-a", None), screen("tr-b", None), later]);
    ok(&app, "POST", SCREENS, &key, batch).await;
    assert_eq!(traces(&app, SCREENS, "screens", &key).await.len(), 3);
    let uri = format!("{SCREENS}?trace_id=tr-a");
    assert_eq!(traces(&app, &uri, "screens", &key).await, ["tr-a", "tr-a"]);
}

#[tokio::test]
async fn the_annotations_trace_id_filter_narrows_to_one_trace() {
    let (state, store) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (key, list) = project(&app, &store, "p-one", true).await;
    let batch = json!([
        tag("tr-a", &list, "d1", &[]),
        tag("tr-b", &list, "d1", &[]),
        tag("tr-a", &list, "d2", &["gave-up"]),
    ]);
    ok(&app, "POST", TAGS, &key, batch).await;
    assert_eq!(traces(&app, TAGS, "annotations", &key).await.len(), 3);
    let uri = format!("{TAGS}?taxonomy={list}&trace_id=tr-a");
    assert_eq!(
        traces(&app, &uri, "annotations", &key).await,
        ["tr-a", "tr-a"]
    );
}

/// The trace ids a listing answers, in order.
async fn traces(app: &Router, uri: &str, wrapper: &str, key: &str) -> Vec<String> {
    let (st, v) = call(app, "GET", uri, key, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let rows = v[wrapper].as_array().expect("the wrapper").iter();
    rows.map(|r| r["trace_id"].as_str().expect("trace_id").to_string())
        .collect()
}
