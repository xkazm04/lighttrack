//! `POST /v1/replays` in `queue` mode through the wired router (track residue, R5).
//!
//! What these pin: an operate key starts a replay and gets a job back; a read key cannot; the
//! three things that bound an operate-started replay are enforced at the door (a stated ceiling,
//! a capped `n`, no URL candidate); and the id promised at enqueue answers on
//! `GET /v1/replays/{id}` both before the worker has run it and after.

use axum::http::StatusCode;
use serde_json::{json, Value};

use lighttrack_core::{validate_payload, JobKind, Scope};
use lighttrack_store::Store;

use crate::redact::Redactor;
use crate::tests_access_probe::{code, scoped_key};
use crate::tests_ingest::setup;
use crate::tests_lab_fixture::{call, ok, ADMIN};

fn queue_body() -> Value {
    json!({ "name": "triage", "candidate": "claude/sonnet@low", "mode": "queue",
            "since": "7d", "max_cost_usd": 2.5 })
}

fn with(patch: Value) -> Value {
    let mut b = queue_body();
    for (k, v) in patch.as_object().expect("object") {
        b[k] = v.clone();
    }
    b
}

#[tokio::test]
async fn an_operate_key_queues_a_replay_and_reads_it_back_before_and_after_it_runs() {
    let (state, store) = setup(Redactor::off());
    let operate = scoped_key(&store, "p-op", vec![Scope::Read, Scope::Operate]);
    let read = scoped_key(&store, "p-read", vec![Scope::Read]);
    let app = crate::build_router(state);

    // A read key cannot start one, in either mode.
    let (st, body) = call(&app, "POST", "/v1/replays", &read, Some(queue_body())).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "forbidden");
    assert!(store.list_jobs(None.into(), None, 10).unwrap().is_empty());

    let started = ok(&app, "POST", "/v1/replays", &operate, queue_body()).await;
    assert_eq!(started["mode"], "queue");
    assert_eq!(started["project_id"], "p-op");
    let (rid, sid) = (
        started["replay_id"].as_str().expect("replay_id"),
        started["served_run_id"].as_str().expect("served_run_id"),
    );

    // The job: a `replay_run`, owned by the key's project, carrying the registration and the
    // flags exactly as the worker's payload type reads them.
    let job = &started["job"];
    assert_eq!(
        (&job["type"], &job["status"]),
        (&json!("replay_run"), &json!("queued"))
    );
    assert_eq!(job["project_id"], "p-op");
    let p = &job["payload"];
    assert!(validate_payload(JobKind::ReplayRun, p).is_ok(), "{p}");
    assert_eq!(p["project"], "p-op");
    assert_eq!(
        (&p["replay_id"], &p["served_run_id"]),
        (&json!(rid), &json!(sid))
    );
    assert_eq!(p["benchmark_id"], started["benchmark_id"]);
    assert_eq!(
        (&p["name"], &p["candidate"], &p["since"]),
        (&json!("triage"), &json!("claude/sonnet@low"), &json!("7d"))
    );
    assert_eq!(
        (&p["n"], &p["score_by"], &p["max_cost_usd"]),
        (&json!(100), &json!("auto"), &json!(2.5))
    );
    let stored = store.list_jobs(Some("p-op").into(), None, 10).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].kind(), Some(JobKind::ReplayRun));

    // Before a worker has run it: the id answers with the job's standing and no block. The key
    // that started it cannot read the job queue, so this is where it looks.
    let path = format!("/v1/replays/{rid}");
    let pending = ok(&app, "GET", &path, &operate, Value::Null).await;
    assert_eq!(pending["pending"], true);
    assert_eq!(
        (&pending["status"], &pending["name"]),
        (&json!("queued"), &json!("triage"))
    );
    assert_eq!(pending["job"]["id"], job["id"]);
    assert!(pending["replay"].is_null());
    let (st, _) = call(&app, "GET", "/v1/jobs", &operate, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // Another project's key sees nothing of it.
    let (st, _) = call(&app, "GET", &path, &read, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // The worker records both arms under the promised ids (it holds its own key); from then on
    // the same id returns the block.
    let block = |arm: &str, pair: &str| {
        json!({
            "arm": arm, "pair_run": pair, "manifest_sha256": "abc", "manifest": ["e1", "e2"],
            "window": { "since": "2026-12-01T00:00:00Z", "until": null, "name": "triage",
                        "sampled": 2, "eligible": 2, "of": 2, "ineligible": {} },
            "served": { "targets": { "claude/opus": 2 }, "calls": 0 },
            "candidate": { "target": "claude/sonnet@low", "calls": 2,
                           "system_prompt_sha256": null, "cost_usd": 0.01 },
            "scored_by": "outcome_reference", "policy": "github-labels@v1", "judge": null,
            "paired": { "n": 2, "delta": -0.5, "z": -1.0, "p": 0.3173, "mcnemar_p": 1.0,
                        "source": "outcome" },
            "transitions": { "stable_pass": 1, "stable_fail": 0, "lost": 1, "gained": 0,
                             "void": 0 },
            "flips": { "lost": [{ "event_id": "e2", "input_sha256": "x", "served_score": 1.0,
                                  "candidate_score": 0.0 }], "gained": [] },
            "aa_floor": { "run_id": "aa-run", "disagreement": 0.0, "n": 2 }, "aa": false,
            "status": "passed", "claim": "fixed-set difference"
        })
    };
    for (id, arm, pair) in [(sid, "served", rid), (rid, "candidate", sid)] {
        ok(
            &app,
            "POST",
            "/v1/benchmark-runs",
            ADMIN,
            json!({ "id": id, "benchmark_id": started["benchmark_id"], "n_cases": 2,
                    "mean_score": 0.5, "pass_rate": 0.5, "status": "passed",
                    "finished_at": "2026-12-14T10:00:00.000000000Z",
                    "report": { "mode": "replay", "replay": block(arm, pair) } }),
        )
        .await;
    }
    let done = ok(&app, "GET", &path, &operate, Value::Null).await;
    assert!(done.get("pending").is_none(), "{done}");
    let b = &done["replay"];
    assert_eq!(
        (&b["arm"], &b["scored_by"]),
        (&json!("candidate"), &json!("outcome_reference"))
    );
    assert_eq!(b["policy"], "github-labels@v1");
    assert_eq!(b["paired"]["mcnemar_p"], 1.0);
    assert_eq!(b["flips"]["lost"][0]["event_id"], "e2");
    assert_eq!(done["served"]["run_id"], json!(sid));

    // The list carries what a later replay looks an A/A floor up by.
    let list = ok(
        &app,
        "GET",
        "/v1/replays?name=triage",
        &operate,
        Value::Null,
    )
    .await;
    let row = &list["replays"][0];
    assert_eq!((&row["id"], &row["aa"]), (&json!(rid), &json!(false)));
    assert_eq!(row["aa_floor"]["run_id"], "aa-run");
}

/// What bounds a replay an operate key starts: a stated ceiling, a capped `n`, and a candidate
/// that is a model, not somewhere to send the project's recorded requests.
#[tokio::test]
async fn an_operate_started_replay_is_bounded_at_the_door() {
    let (state, store) = setup(Redactor::off());
    let operate = scoped_key(&store, "p-op", vec![Scope::Operate]);
    let app = crate::build_router(state);
    let mut no_ceiling = queue_body();
    no_ceiling.as_object_mut().unwrap().remove("max_cost_usd");
    for (body, needle) in [
        (no_ceiling.clone(), "max_cost_usd is required"),
        (
            with(json!({ "max_cost_usd": 0 })),
            "max_cost_usd must be a positive",
        ),
        (with(json!({ "n": 1001 })), "'n' must be between 1 and 1000"),
        (with(json!({ "n": 0 })), "'n' must be between 1 and 1000"),
        (
            with(json!({ "candidate": "https://example.test/hook" })),
            "only with the admin key",
        ),
        (
            with(json!({ "since": " " })),
            "since is required in queue mode",
        ),
        (with(json!({ "strategy": "newest" })), "'strategy'"),
        (with(json!({ "score_by": "judge" })), "'rubric_id'"),
        (with(json!({ "candidate": "" })), "candidate is required"),
        (with(json!({ "mode": "later" })), "is not one of 'caller'"),
    ] {
        let (st, v) = call(&app, "POST", "/v1/replays", &operate, Some(body)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{needle}: {v}");
        let msg = v["error"]["message"].as_str().unwrap_or("");
        assert!(msg.contains(needle), "wanted '{needle}' in '{msg}'");
    }
    // A refused request leaves nothing behind: no job, and no replay benchmark either.
    assert!(store.list_jobs(None.into(), None, 10).unwrap().is_empty());
    assert!(store.list_benchmarks("p-op").unwrap().is_empty());

    // The operator may omit the ceiling (the worker's own --max-cost still applies) and may
    // point a replay at an endpoint.
    let mut admin = no_ceiling;
    admin["project_id"] = json!("p-op");
    admin["candidate"] = json!("https://example.test/hook");
    let started = ok(&app, "POST", "/v1/replays", ADMIN, admin).await;
    assert!(started["job"]["payload"].get("max_cost_usd").is_none());

    // An A/A replay names no candidate; `all` is the unfiltered window, not a use case.
    let aa = ok(
        &app,
        "POST",
        "/v1/replays",
        &operate,
        json!({ "name": "all", "mode": "queue", "since": "24h", "aa": true,
                "max_cost_usd": 1.0, "n": 25 }),
    )
    .await;
    let p = &aa["job"]["payload"];
    assert_eq!((&p["aa"], &p["n"]), (&json!(true), &json!(25)));
    assert!(
        p.get("name").is_none() && p.get("candidate").is_none(),
        "{p}"
    );
    assert_eq!(aa["name"], "all");
}
