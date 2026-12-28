//! Trace screens and trace annotations, end to end (M34): what is stored, what is refused, and that
//! no key reaches another project's rows. The counts over them are in `tests_trace_counts`.

use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

use lighttrack_store::SqliteStore;

use crate::redact::Redactor;
use crate::tests_failure_modes::{full_key, list_body};
use crate::tests_ingest::setup;
use crate::tests_lab_fixture::{call, ok};

pub(crate) const SCREENS: &str = "/v1/trace-screens";
pub(crate) const TAGS: &str = "/v1/trace-annotations";
pub(crate) const SUMMARY: &str = "/v1/failure-modes/summary";

pub(crate) fn screen(trace: &str, admitted_by: Option<&str>) -> Value {
    let mut v = json!({ "trace_id": trace, "screener": "rules/1", "suspicion": 0.4,
                        "signals": ["retry"], "evidence_digest": "d1" });
    if let Some(by) = admitted_by {
        v["admitted_by"] = json!(by);
    }
    v
}

pub(crate) fn tag(trace: &str, taxonomy: &str, digest: &str, keys: &[&str]) -> Value {
    let modes: Vec<Value> = keys
        .iter()
        .map(|k| json!({ "key": k, "score": 0.8 }))
        .collect();
    json!({ "trace_id": trace, "taxonomy_id": taxonomy, "modes": modes,
            "annotator": "model:x", "evidence_digest": digest })
}

/// A project with a full key and one list, frozen unless asked otherwise. Returns (key, list id).
pub(crate) async fn project(
    app: &Router,
    store: &SqliteStore,
    name: &str,
    freeze: bool,
) -> (String, String) {
    let key = full_key(store, name);
    let t = ok(
        app,
        "POST",
        "/v1/failure-taxonomies",
        &key,
        list_body("agent"),
    )
    .await;
    let id = t["id"].as_str().expect("id").to_string();
    if freeze {
        let uri = format!("/v1/failure-taxonomies/{id}/freeze");
        ok(app, "POST", &uri, &key, json!({})).await;
    }
    (key, id)
}

fn message(v: &Value) -> &str {
    v["error"]["message"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn a_screen_is_one_object_or_many_and_a_resend_replaces() {
    let (state, store) = setup(Redactor::off());
    let key = full_key(&store, "p-scr");
    let app = crate::build_router(state);

    let one = ok(&app, "POST", SCREENS, &key, screen("tr-1", None)).await;
    let id = one["screens"][0]["id"].as_str().expect("id").to_string();
    assert_eq!(one["screens"][0]["project_id"], "p-scr");
    assert!(one["screens"][0].get("admitted_by").is_none());

    let batch = json!([
        screen("tr-1", Some("random")),
        screen("tr-2", Some("suspicion"))
    ]);
    let two = ok(&app, "POST", SCREENS, &key, batch).await;
    assert_eq!(
        two["screens"][0]["id"],
        json!(id),
        "the same look keeps its id"
    );
    let (_, l) = call(&app, "GET", SCREENS, &key, None).await;
    assert_eq!(l["screens"].as_array().map(Vec::len), Some(2));
    assert!(
        l.get("next_cursor").is_none(),
        "a short page is the last: {l}"
    );
    let (_, l) = call(
        &app,
        "GET",
        &format!("{SCREENS}?admitted_by=random"),
        &key,
        None,
    )
    .await;
    assert_eq!(l["screens"][0]["trace_id"], "tr-1");
    let (_, l) = call(&app, "GET", &format!("{SCREENS}?limit=1"), &key, None).await;
    let cursor = l["next_cursor"].as_str().expect("a full page has more");
    let uri = format!("{SCREENS}?limit=1&cursor={cursor}");
    let (_, next) = call(&app, "GET", &uri, &key, None).await;
    assert_ne!(next["screens"][0]["id"], l["screens"][0]["id"]);

    // A screen is not a verdict: it must not take its trace out of the judge's work list.
    let (_, scores) = call(&app, "GET", "/v1/scores", &key, None).await;
    assert_eq!(scores, json!([]));

    let mut bad = screen("tr-9", None);
    bad["suspicion"] = json!(1.5);
    let (st, v) = call(
        &app,
        "POST",
        SCREENS,
        &key,
        Some(json!([screen("tr-8", None), bad])),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(message(&v).starts_with("item 1: suspicion"), "{v}");
    let (_, l) = call(&app, "GET", &format!("{SCREENS}?trace_id=tr-8"), &key, None).await;
    assert_eq!(
        l["screens"],
        json!([]),
        "a refused batch stores none of itself"
    );
}

#[tokio::test]
async fn a_tag_needs_a_frozen_list_of_its_own_project_and_that_lists_keys() {
    let (state, store) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (key, frozen) = project(&app, &store, "p-tag", true).await;
    let (other, theirs) = project(&app, &store, "p-tag2", true).await;
    let (drafter, draft) = project(&app, &store, "p-tag3", false).await;

    for (key, body, want, says) in [
        (
            &drafter,
            tag("t", &draft, "d", &[]),
            StatusCode::CONFLICT,
            "lt failures freeze",
        ),
        (
            &key,
            tag("t", &theirs, "d", &[]),
            StatusCode::NOT_FOUND,
            "not found",
        ),
        (
            &other,
            tag("t", &frozen, "d", &[]),
            StatusCode::NOT_FOUND,
            "not found",
        ),
        (
            &key,
            tag("t", &frozen, "d", &["made-up"]),
            StatusCode::BAD_REQUEST,
            "made-up",
        ),
        (
            &key,
            tag("t", &frozen, "d", &["gave-up", "gave-up"]),
            StatusCode::BAD_REQUEST,
            "twice",
        ),
    ] {
        let (st, v) = call(&app, "POST", TAGS, key, Some(body)).await;
        assert_eq!(st, want, "{v}");
        assert!(message(&v).contains(says), "{v}");
    }

    let batch = json!([
        tag("t1", &frozen, "d", &["wrong-tool"]),
        tag("t2", &frozen, "d", &["gave-up"]),
    ]);
    ok(&app, "POST", TAGS, &key, batch).await;
    let uri = format!("{TAGS}?taxonomy={frozen}&mode=gave-up");
    let (_, l) = call(&app, "GET", &uri, &key, None).await;
    assert_eq!(l["annotations"].as_array().map(Vec::len), Some(1));
    assert_eq!(l["annotations"][0]["trace_id"], "t2");
    // `%` would match every row if it reached the store.
    let (st, _) = call(&app, "GET", &format!("{TAGS}?mode=%25"), &key, None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

/// Every new route, with another project's key. Nothing of p-mine may be read, changed or added to.
#[tokio::test]
async fn a_project_key_reaches_no_other_projects_rows() {
    let (state, store) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (mine, list) = project(&app, &store, "p-mine", true).await;
    ok(&app, "POST", SCREENS, &mine, screen("tr", Some("random"))).await;
    ok(
        &app,
        "POST",
        TAGS,
        &mine,
        tag("tr", &list, "d", &["gave-up"]),
    )
    .await;
    let draft = ok(
        &app,
        "POST",
        "/v1/failure-taxonomies",
        &mine,
        list_body("agent"),
    )
    .await;
    let draft = format!(
        "/v1/failure-taxonomies/{}",
        draft["id"].as_str().expect("id")
    );
    let foreign = full_key(&store, "p-foreign");

    let named = |mut body: Value| {
        body["project_id"] = json!("p-mine");
        body
    };
    let rows = [
        ("GET", draft.clone(), None, StatusCode::NOT_FOUND),
        (
            "PUT",
            draft.clone(),
            Some(list_body("agent")),
            StatusCode::NOT_FOUND,
        ),
        (
            "POST",
            format!("{draft}/freeze"),
            Some(json!({})),
            StatusCode::NOT_FOUND,
        ),
        (
            "GET",
            format!("{SUMMARY}?taxonomy={list}"),
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            "GET",
            format!("{SUMMARY}?project=p-mine"),
            None,
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            format!("{SCREENS}?project=p-mine"),
            None,
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            format!("{TAGS}?project=p-mine"),
            None,
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            "/v1/failure-taxonomies?project=p-mine".into(),
            None,
            StatusCode::FORBIDDEN,
        ),
        (
            "POST",
            "/v1/failure-taxonomies".into(),
            Some(named(list_body("x"))),
            StatusCode::FORBIDDEN,
        ),
        (
            "POST",
            SCREENS.into(),
            Some(named(screen("tr", None))),
            StatusCode::FORBIDDEN,
        ),
        (
            "POST",
            TAGS.into(),
            Some(named(tag("tr", &list, "d", &[]))),
            StatusCode::FORBIDDEN,
        ),
        (
            "POST",
            TAGS.into(),
            Some(tag("tr", &list, "d", &[])),
            StatusCode::NOT_FOUND,
        ),
    ];
    for (method, uri, body, want) in rows {
        let (st, v) = call(&app, method, &uri, &foreign, body).await;
        assert_eq!(st, want, "{method} {uri}: {v}");
    }
    // The unfiltered lists are the caller's own, and empty.
    for (uri, key) in [
        ("/v1/failure-taxonomies".to_string(), "taxonomies"),
        (SCREENS.to_string(), "screens"),
        (TAGS.to_string(), "annotations"),
        (format!("{TAGS}?taxonomy={list}"), "annotations"),
    ] {
        let (st, v) = call(&app, "GET", &uri, &foreign, None).await;
        assert_eq!((st, &v[key]), (StatusCode::OK, &json!([])), "{uri}");
    }
    let (_, v) = call(&app, "GET", &draft, &mine, None).await;
    assert_eq!(v["status"], "draft", "nothing the other key sent landed");
    let (_, v) = call(&app, "GET", SUMMARY, &mine, None).await;
    assert_eq!(v["traces_tagged"], 1);
}
