//! `POST /v1/replays`, `GET /v1/replays[/{id}]` through the wired router (track residue, R4).
//!
//! What these pin: an operate key can register a replay and a read key cannot; the reserved
//! `target.replay` key is this door's and nobody else's to write; a replay reads back as its
//! candidate-arm run with the `replay` block; and a project never sees another project's replays.

use axum::http::StatusCode;
use serde_json::{json, Value};

use lighttrack_core::Scope;
use lighttrack_store::Store;

use crate::redact::Redactor;
use crate::tests_access_probe::{code, scoped_key};
use crate::tests_ingest::setup;
use crate::tests_lab_fixture::{call, ok, ADMIN};

fn start_body() -> Value {
    json!({ "name": "triage", "candidate": "claude/sonnet@low" })
}

/// The block a runner writes on both arms, reduced to what the reads project.
fn block(arm: &str, pair: &str) -> Value {
    json!({
        "arm": arm, "pair_run": pair,
        "window": { "since": "2026-12-01T00:00:00Z", "until": null, "name": "triage",
                    "sampled": 3, "eligible": 3, "of": 5,
                    "ineligible": { "tools": 1, "redaction_hash": 1 } },
        "manifest_sha256": "abc123", "manifest": ["e1", "e2", "e3"],
        "served": { "targets": { "claude/opus": 3 }, "calls": 0 },
        "candidate": { "target": "claude/sonnet@low", "calls": 3,
                       "system_prompt_sha256": null, "cost_usd": 0.0 },
        "scored_by": "judge", "policy": null,
        "judge": { "model": "openai/judge-x", "rubric_id": "rub", "trust": "unknown",
                   "label_source": null, "calls": 6, "reused": 0, "identical": 0 },
        "paired": { "n": 3, "delta": -0.3333, "z": -1.0, "p": 0.3173, "mcnemar_p": null },
        "transitions": { "stable_pass": 2, "stable_fail": 0, "lost": 1, "gained": 0, "void": 0 },
        "flips": { "lost": [{ "event_id": "e2", "input_sha256": "x", "served_score": 1.0,
                              "candidate_score": 0.0 }], "gained": [] },
        "aa_floor": null, "status": "passed", "claim": "fixed-set difference"
    })
}

/// Register with `token`, then record both arms the way `lt-runner replay` does (admin key).
async fn record(app: &axum::Router, token: &str, body: Value) -> Value {
    let started = ok(app, "POST", "/v1/replays", token, body).await;
    let (rid, sid, bid) = (
        started["replay_id"].as_str().expect("replay_id"),
        started["served_run_id"].as_str().expect("served_run_id"),
        started["benchmark_id"].as_str().expect("benchmark_id"),
    );
    for (id, arm, pair, mean) in [(sid, "served", rid, 1.0), (rid, "candidate", sid, 0.6667)] {
        ok(
            app,
            "POST",
            "/v1/benchmark-runs",
            ADMIN,
            json!({ "id": id, "benchmark_id": bid, "n_cases": 3, "mean_score": mean,
                    "pass_rate": mean, "status": "passed",
                    "finished_at": "2026-12-10T10:00:00.000000000Z",
                    "report": { "mode": "replay", "replay": block(arm, pair) } }),
        )
        .await;
    }
    started
}

#[tokio::test]
async fn an_operate_key_registers_a_replay_and_a_read_key_cannot() {
    let (state, store) = setup(Redactor::off());
    let operate = scoped_key(&store, "p-op", vec![Scope::Read, Scope::Operate]);
    let read = scoped_key(&store, "p-read", vec![Scope::Read]);
    let app = crate::build_router(state);

    let (st, body) = call(&app, "POST", "/v1/replays", &read, Some(start_body())).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "forbidden");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("needs 'operate'"),
        "{body}"
    );
    assert!(store.list_benchmarks("p-read").unwrap().is_empty());

    let started = ok(&app, "POST", "/v1/replays", &operate, start_body()).await;
    assert_eq!(started["project_id"], "p-op");
    assert_eq!(started["mode"], "caller");
    assert_ne!(started["replay_id"], started["served_run_id"]);
    let benches = store.list_benchmarks("p-op").unwrap();
    assert_eq!(benches.len(), 1);
    assert_eq!(benches[0].target, json!({ "replay": { "name": "triage" } }));
    assert_eq!(started["benchmark_id"], json!(benches[0].id));

    // A second replay of the same name lands under the same benchmark, with fresh run ids.
    let again = ok(&app, "POST", "/v1/replays", &operate, start_body()).await;
    assert_eq!(again["benchmark_id"], started["benchmark_id"]);
    assert_ne!(again["replay_id"], started["replay_id"]);
    assert_eq!(store.list_benchmarks("p-op").unwrap().len(), 1);

    // An operate key registers in its own project only, and cannot record the runs itself: the
    // run door keeps its `manage` bar, so an agent cannot hand itself a verdict.
    let mut foreign = start_body();
    foreign["project_id"] = json!("p-read");
    let (st, _) = call(&app, "POST", "/v1/replays", &operate, Some(foreign)).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, body) = call(
        &app,
        "POST",
        "/v1/benchmark-runs",
        &operate,
        Some(
            json!({ "id": started["replay_id"], "benchmark_id": started["benchmark_id"],
                     "n_cases": 1, "status": "passed" }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn a_malformed_registration_is_a_400_that_names_the_problem() {
    let (state, store) = setup(Redactor::off());
    let _ = scoped_key(&store, "p1", vec![Scope::Read]);
    let app = crate::build_router(state);
    let bad = |patch: Value| {
        let mut b = start_body();
        b["project_id"] = json!("p1");
        for (k, v) in patch.as_object().expect("object") {
            b[k] = v.clone();
        }
        b
    };
    for (body, needle) in [
        (bad(json!({ "name": "  " })), "name must be"),
        (bad(json!({ "candidate": "" })), "candidate is required"),
        (
            bad(json!({ "mode": "later" })),
            "mode 'later' is not one of 'caller'",
        ),
        // Queue mode is a mode now, and says what it lacks.
        (
            bad(json!({ "mode": "queue" })),
            "since is required in queue mode",
        ),
        (
            bad(json!({ "rubric_id": "nope" })),
            "is not a rubric of project",
        ),
        (start_body(), "project_id is required"),
    ] {
        let (st, v) = call(&app, "POST", "/v1/replays", ADMIN, Some(body)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{needle}: {v}");
        let msg = v["error"]["message"].as_str().unwrap_or("");
        assert!(msg.contains(needle), "wanted '{needle}' in '{msg}'");
    }
    assert!(store.list_benchmarks("p1").unwrap().is_empty());
}

/// The reservation: a benchmark created through the ordinary door may not carry `target.replay`,
/// and the refusal names the door that may write it.
#[tokio::test]
async fn the_replay_key_is_refused_at_the_benchmark_door() {
    let (state, _store) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (st, body) = call(
        &app,
        "POST",
        "/v1/projects/p1/benchmarks",
        ADMIN,
        Some(json!({ "name": "smuggled", "rubric": "x",
                     "target": { "replay": { "name": "triage" } } })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("`replay`") && msg.contains("POST /v1/replays"),
        "{msg}"
    );

    // Nor may a stored matrix carry a `served` target: nothing could generate from it.
    let (st, body) = call(
        &app,
        "POST",
        "/v1/projects/p1/benchmarks",
        ADMIN,
        Some(json!({ "name": "matrix", "rubric": "x",
                     "target": [{ "provider": "served", "model": "recorded",
                                  "kind": { "type": "served" } }] })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
    let msg = body["error"]["message"].as_str().unwrap_or("");
    assert!(msg.contains("served arm of a traffic replay"), "{msg}");
}

#[tokio::test]
async fn a_replay_reads_back_as_its_candidate_arm_with_the_block() {
    let (state, store) = setup(Redactor::off());
    let read = scoped_key(&store, "p-a", vec![Scope::Read]);
    let other = scoped_key(&store, "p-b", vec![Scope::Read]);
    let app = crate::build_router(state);

    let mut body = start_body();
    body["project_id"] = json!("p-a");
    let first = record(&app, ADMIN, body.clone()).await;
    let second = record(&app, ADMIN, body.clone()).await;
    body["name"] = json!("summaries");
    let third = record(&app, ADMIN, body).await;
    let id = first["replay_id"].as_str().unwrap();

    // The list holds one row per replay — the candidate arm — never the served arm's run.
    let (st, list) = call(&app, "GET", "/v1/replays", &read, None).await;
    assert_eq!(st, StatusCode::OK, "{list}");
    let rows = list["replays"].as_array().expect("replays");
    assert_eq!(rows.len(), 3);
    let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    for s in [&first, &second, &third] {
        assert!(ids.contains(&s["replay_id"].as_str().unwrap()));
        assert!(!ids.contains(&s["served_run_id"].as_str().unwrap()));
    }
    let row = rows.iter().find(|r| r["id"] == json!(id)).unwrap();
    assert_eq!(row["served_run_id"], first["served_run_id"]);
    assert_eq!(row["candidate"], "claude/sonnet@low");
    assert_eq!(row["transitions"]["lost"], 1);
    assert_eq!(row["name"], "triage");

    let (_, named) = call(
        &app,
        "GET",
        "/v1/replays?name=summaries&limit=10",
        &read,
        None,
    )
    .await;
    assert_eq!(named["replays"].as_array().unwrap().len(), 1);
    assert_eq!(named["replays"][0]["id"], third["replay_id"]);

    let (st, one) = call(&app, "GET", &format!("/v1/replays/{id}"), &read, None).await;
    assert_eq!(st, StatusCode::OK, "{one}");
    assert_eq!(one["id"], json!(id));
    assert_eq!(one["replay"]["arm"], "candidate");
    assert_eq!(one["replay"]["served"]["calls"], 0);
    assert_eq!(one["replay"]["manifest_sha256"], "abc123");
    assert_eq!(one["replay"]["flips"]["lost"][0]["event_id"], "e2");
    assert!(one["replay"]["aa_floor"].is_null() && one["replay"]["policy"].is_null());
    assert!(one["replay"]["paired"]["mcnemar_p"].is_null());
    assert_eq!(one["served"]["run_id"], first["served_run_id"]);
    assert_eq!(one["served"]["mean_score"], 1.0);
    assert_eq!(one["candidate"]["run_id"], json!(id));

    // The served arm's run id is not a replay id; nor is anything in another project.
    let served = first["served_run_id"].as_str().unwrap();
    let (st, v) = call(&app, "GET", &format!("/v1/replays/{served}"), &read, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{v}");
    let (st, _) = call(&app, "GET", &format!("/v1/replays/{id}"), &other, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, theirs) = call(&app, "GET", "/v1/replays", &other, None).await;
    assert_eq!(theirs["replays"], json!([]));

    // An operator names the project.
    let (st, v) = call(&app, "GET", "/v1/replays", ADMIN, None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, v) = call(&app, "GET", "/v1/replays?project=p-a", ADMIN, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["replays"].as_array().unwrap().len(), 3);
}

/// A replay is two benchmark runs, so the viewer shows it with no page of its own — and a run
/// whose target is `served` (it generated nothing) renders like any other.
#[tokio::test]
async fn the_viewer_renders_a_replay_benchmark_with_a_served_target() {
    let (state, store) = setup(Redactor::off());
    let _ = scoped_key(&store, "p-ui", vec![Scope::Read]);
    let api = crate::build_router(state.clone());
    let ui = crate::ui::router(state);

    let mut body = start_body();
    body["project_id"] = json!("p-ui");
    let started = ok(&api, "POST", "/v1/replays", ADMIN, body).await;
    let (rid, sid, bid) = (
        started["replay_id"].as_str().unwrap(),
        started["served_run_id"].as_str().unwrap(),
        started["benchmark_id"].as_str().unwrap(),
    );
    for (id, arm, pair, target, kind) in [
        (sid, "served", rid, "served", json!({ "type": "served" })),
        (
            rid,
            "candidate",
            sid,
            "claude/sonnet@low",
            json!({ "type": "model" }),
        ),
    ] {
        ok(
            &api,
            "POST",
            "/v1/benchmark-runs",
            ADMIN,
            json!({ "id": id, "benchmark_id": bid, "n_cases": 3, "mean_score": 0.8,
                    "pass_rate": 0.66, "status": "passed",
                    "finished_at": "2026-12-10T10:00:00.000000000Z",
                    "report": { "mode": "replay", "target": target, "target_kind": kind,
                                "judge_model": "openai/judge-x", "rubric_id": "rub",
                                "replay": block(arm, pair) } }),
        )
        .await;
    }
    for page in ["runs", "diff", "judge"] {
        let uri = format!("/ui/{page}?benchmark={bid}");
        let (st, _) = call(&ui, "GET", &uri, ADMIN, None).await;
        assert_eq!(st, StatusCode::OK, "{uri}");
    }
    let (st, _) = call(&ui, "GET", "/ui/", ADMIN, None).await;
    assert_eq!(st, StatusCode::OK);
    // And the served target kind round-trips through the typed target.
    let kind: lighttrack_core::TargetKind =
        serde_json::from_value(json!({ "type": "served" })).expect("served kind");
    assert_eq!(kind, lighttrack_core::TargetKind::Served);
    assert!(!kind.is_model());
}
