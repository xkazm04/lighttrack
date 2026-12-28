//! Failure-mode lists, end to end through the wired router (M34): who may write one, what freezing
//! means, that a version is taken once, and what the summary answers when there is nothing to count.

use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

use lighttrack_core::Scope;

use crate::redact::Redactor;
use crate::tests_access_probe::{code, scoped_key};
use crate::tests_ingest::setup;
use crate::tests_lab_fixture::{call, ok, ADMIN};

const BASE: &str = "/v1/failure-taxonomies";

pub(crate) fn list_body(name: &str) -> Value {
    json!({
        "name": name,
        "modes": [
            { "key": "wrong-tool", "title": "Wrong tool", "definition": "Calls the wrong tool.",
              "exclusions": ["A slow tool."], "example_trace_ids": ["tr-1"] },
            { "key": "gave-up", "title": "Gave up", "definition": "Stops before the answer." }
        ],
        "traces_read": 60, "last_new_mode_at": 22, "proposed_by": "model:x"
    })
}

pub(crate) fn full_key(store: &lighttrack_store::SqliteStore, project: &str) -> String {
    scoped_key(
        store,
        project,
        vec![Scope::Ingest, Scope::Read, Scope::Manage],
    )
}

async fn get(app: &Router, uri: &str, key: &str) -> (StatusCode, Value) {
    call(app, "GET", uri, key, None).await
}

#[tokio::test]
async fn a_frozen_list_is_final_and_an_edit_is_the_next_version() {
    let (state, store) = setup(Redactor::off());
    let key = full_key(&store, "p-fm");
    let app = crate::build_router(state);

    // The server owns the version, the status and the freezer, whatever the body claims.
    let mut body = list_body("agent");
    body["version"] = json!(9);
    body["status"] = json!("frozen");
    body["frozen_by"] = json!("somebody");
    let v1 = ok(&app, "POST", BASE, &key, body).await;
    assert_eq!(
        (&v1["version"], &v1["status"]),
        (&json!(1), &json!("draft"))
    );
    assert_eq!(v1["project_id"], "p-fm", "derived from the key");
    assert!(v1.get("frozen_by").is_none() && v1.get("frozen_at").is_none());
    let uri = format!("{BASE}/{}", v1["id"].as_str().expect("id"));

    let edit = json!({ "modes": [
        { "key": "wrong-tool", "title": "Wrong tool", "definition": "Sharper." }] });
    let v = ok(&app, "PUT", &uri, &key, edit.clone()).await;
    assert_eq!(v["modes"][0]["definition"], "Sharper.");
    assert_eq!(v["traces_read"], 60, "what the edit left out is kept");
    let (st, v) = call(&app, "PUT", &uri, &key, Some(list_body("renamed"))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");

    let frozen = ok(&app, "POST", &format!("{uri}/freeze"), &key, json!({})).await;
    assert_eq!(frozen["status"], "frozen");
    let by = frozen["frozen_by"].as_str().expect("frozen_by");
    let key_id = store_key_id(&store, "p-fm");
    assert_eq!(by, key_id, "the key that froze it");
    assert!(frozen["frozen_at"].is_string());

    for (method, uri, body) in [
        ("PUT", uri.clone(), edit),
        ("POST", format!("{uri}/freeze"), json!({})),
    ] {
        let (st, v) = call(&app, method, &uri, &key, Some(body)).await;
        assert_eq!((st, code(&v)), (StatusCode::CONFLICT, "conflict"), "{v}");
    }
    let (_, stored) = get(&app, &uri, &key).await;
    assert_eq!(stored, frozen, "neither refusal changed it");

    let v2 = ok(&app, "POST", BASE, &key, list_body("agent")).await;
    assert_eq!(v2["version"], 2);
    let (_, l) = get(&app, &format!("{BASE}?status=frozen"), &key).await;
    assert_eq!(l["taxonomies"], json!([frozen]));
    let (st, _) = get(&app, &format!("{BASE}?status=published"), &key).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

fn store_key_id(store: &lighttrack_store::SqliteStore, project: &str) -> String {
    use lighttrack_store::Store;
    let keys = store.list_api_keys(project).expect("keys");
    keys[0].id.clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_posts_of_one_name_take_different_versions() {
    let (state, store) = setup(Redactor::off());
    let key = full_key(&store, "p-race");
    let app = crate::build_router(state);
    let posts: Vec<_> = (0..4)
        .map(|_| {
            let (app, key) = (app.clone(), key.clone());
            tokio::spawn(async move { ok(&app, "POST", BASE, &key, list_body("agent")).await })
        })
        .collect();
    let mut versions = Vec::new();
    for p in posts {
        versions.push(p.await.expect("post")["version"].as_u64().expect("version"));
    }
    versions.sort_unstable();
    assert_eq!(versions, [1, 2, 3, 4]);
}

#[tokio::test]
async fn a_list_a_reader_could_not_apply_is_refused_with_the_reason() {
    let (state, store) = setup(Redactor::off());
    let key = full_key(&store, "p-bad");
    let app = crate::build_router(state);
    let with = |f: fn(&mut Value)| {
        let mut b = list_body("agent");
        f(&mut b);
        b
    };
    for (body, want) in [
        (with(|b| b["modes"] = json!([])), "1 to 40"),
        (
            with(|b| b["modes"][0]["key"] = json!("Wrong Tool")),
            "kebab",
        ),
        (
            with(|b| b["modes"][1]["key"] = json!("wrong-tool")),
            "twice",
        ),
        (with(|b| b["last_new_mode_at"] = json!(61)), "traces_read"),
    ] {
        let (st, v) = call(&app, "POST", BASE, &key, Some(body)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        let msg = v["error"]["message"].as_str().unwrap_or_default();
        assert!(msg.contains(want), "{want}: {msg}");
    }
    let (_, l) = get(&app, BASE, &key).await;
    assert_eq!(l["taxonomies"], json!([]));
}

/// The API half of "agents under measurement cannot name their own failures"; the tool list's half
/// is in lt-mcp.
#[tokio::test]
async fn an_operate_key_writes_nothing_here_and_a_shipped_key_writes_no_list() {
    let (state, store) = setup(Redactor::off());
    let manage = full_key(&store, "p-op");
    let operate = scoped_key(&store, "p-op2", vec![Scope::Read, Scope::Operate]);
    let shipped = scoped_key(&store, "p-op3", vec![Scope::Ingest, Scope::Read]);
    let app = crate::build_router(state);
    let t = ok(&app, "POST", BASE, &manage, list_body("agent")).await;
    let one = format!("{BASE}/{}", t["id"].as_str().expect("id"));
    let writes = [
        ("POST", BASE.to_string()),
        ("PUT", one.clone()),
        ("POST", format!("{one}/freeze")),
        ("POST", "/v1/trace-screens".to_string()),
        ("POST", "/v1/trace-annotations".to_string()),
    ];
    for (method, uri) in &writes {
        let (st, v) = call(&app, method, uri, &operate, Some(list_body("x"))).await;
        assert_eq!(
            (st, code(&v)),
            (StatusCode::FORBIDDEN, "ground_truth"),
            "{method} {uri}: {v}"
        );
    }
    for (method, uri) in &writes[..3] {
        let (st, v) = call(&app, method, uri, &shipped, Some(list_body("x"))).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{method} {uri}: {v}");
    }
}

#[tokio::test]
async fn nothing_to_count_is_three_different_answers() {
    let (state, store) = setup(Redactor::off());
    let key = full_key(&store, "p-empty");
    let app = crate::build_router(state);
    let uri = "/v1/failure-modes/summary";

    let (st, v) = get(&app, uri, &key).await;
    assert_eq!((st, &v["state"]), (StatusCode::OK, &json!("no_taxonomy")));
    assert!(
        v.get("modes").is_none() && v.get("traces_tagged").is_none(),
        "{v}"
    );

    let t = ok(&app, "POST", BASE, &key, list_body("agent")).await;
    let id = t["id"].as_str().expect("id");
    let (_, v) = get(&app, uri, &key).await;
    assert_eq!(v["state"], "draft_only");
    assert!(v.get("modes").is_none(), "{v}");
    assert!(v["note"]
        .as_str()
        .is_some_and(|n| n.contains(&format!("lt failures freeze {id}"))));

    ok(
        &app,
        "POST",
        &format!("{BASE}/{id}/freeze"),
        &key,
        json!({}),
    )
    .await;
    let (_, v) = get(&app, uri, &key).await;
    assert_eq!(v["state"], "nothing_tagged");
    assert_eq!(
        (&v["traces_tagged"], &v["random_traces"]),
        (&json!(0), &json!(0))
    );
    assert_eq!(v["modes"].as_array().map(Vec::len), Some(2));

    // A newer draft does not displace the list being counted under.
    ok(&app, "POST", BASE, &key, list_body("agent")).await;
    let (_, v) = get(&app, uri, &key).await;
    assert_eq!(v["taxonomy"]["id"], id);

    for (q, want) in [
        ("?taxonomy=nope", StatusCode::NOT_FOUND),
        ("?bucket=month", StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(get(&app, &format!("{uri}{q}"), &key).await.0, want, "{q}");
    }
    let (st, _) = get(&app, uri, ADMIN).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "an admin names the project");
}
