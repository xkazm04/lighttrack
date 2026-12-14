//! The mined-case keys through the wired router (track residue, R6): a benchmark's inline cases
//! carry `id`, `source_event_id`, `tier`, `ref` and `env` in and out, a two-key case is stored as
//! the two keys it has, and case statistics name a case by its `id`.

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};
use crate::tests_lab_fixture::{call, ok, ADMIN};

fn body(dataset: Value) -> Value {
    json!({ "name": "mined", "rubric": "is it right", "judge_model": "anthropic/claude-haiku-4-5",
            "dataset": dataset })
}

#[tokio::test]
async fn a_benchmark_keeps_the_mined_case_keys_and_case_stats_names_the_case_by_id() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "mined");
    let app = crate::build_router(state);
    let uri = "/v1/projects/mined/benchmarks";
    let mined = json!({
        "input": "issue 7", "expected": "{\"kind\":\"bug\"}", "id": "mined-0a1b2c3d4e5f",
        "source_event_id": "ev-7", "tier": "hard", "ref": "v1.2.0", "env": { "FIXTURE": "small" },
    });
    let created = ok(
        &app,
        "POST",
        uri,
        ADMIN,
        body(json!([{ "input": "2+2?", "expected": "4" }, mined])),
    )
    .await;
    let id = created["id"].as_str().expect("benchmark id");
    let (status, got) = call(&app, "GET", &format!("/v1/benchmarks/{id}"), &key, None).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["dataset"][0],
        json!({ "input": "2+2?", "expected": "4" }),
        "a two-key case is stored as the two keys it has"
    );
    assert_eq!(got["dataset"][1], mined);

    // `tier` has three values. `holdout` is not one: that axis is another key's.
    let (status, refused) = call(
        &app,
        "POST",
        uri,
        ADMIN,
        Some(body(json!([{ "input": "x", "tier": "holdout" }]))),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");

    let run = ok(
        &app,
        "POST",
        "/v1/benchmark-runs",
        ADMIN,
        json!({ "benchmark_id": id, "n_cases": 2, "status": "no_baseline",
                "finished_at": "2026-12-14T10:00:00.000000000Z",
                "report": { "mode": "simple", "judge_model": "anthropic/claude-haiku-4-5",
                            "cases_planned": 2 } }),
    )
    .await;
    for (case, pass) in [(1, true), (2, false)] {
        ok(
            &app,
            "POST",
            "/v1/scores",
            ADMIN,
            json!({ "project_id": "mined", "run_id": run["id"], "case_index": case,
                    "rubric": format!("bench:mined#case{case}"), "kind": "bench_case",
                    "value": if pass { 1.0 } else { 0.0 }, "max": 1.0, "pass": pass,
                    "scored_by": "anthropic/claude-haiku-4-5" }),
        )
        .await;
    }
    let (status, stats) = call(
        &app,
        "GET",
        &format!("/v1/benchmarks/{id}/case-stats"),
        &key,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stats}");
    let cases = stats["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 2, "{stats}");
    assert!(
        cases[0].get("id").is_none(),
        "an authored case has a position only"
    );
    assert_eq!(cases[1]["id"], json!("mined-0a1b2c3d4e5f"));
    assert_eq!(cases[1]["class"], json!("hard"));
}
