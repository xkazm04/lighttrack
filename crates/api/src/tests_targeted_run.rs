//! A targeted re-run (`cases` on an enqueue) through the wired router, and the three readers that
//! must never take one for a whole run: the gate, the regression diff's default baseline, and the
//! promotion gate's evidence (track residue, R7).

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use lighttrack_core::{targeted_stamp, Benchmark, BenchmarkRun, Scope, Score};
use lighttrack_store::Store;

use crate::benchmarks::decide_gate;
use crate::redact::Redactor;
use crate::tests_access_probe::{scoped_key, send};
use crate::tests_ingest::setup;

async fn post(app: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A benchmark with `n` inline cases and no referenced dataset, so the door can count them.
fn bench(project: &str, n: usize) -> Benchmark {
    let cases: Vec<Value> = (0..n)
        .map(|i| json!({ "input": format!("q{i}") }))
        .collect();
    serde_json::from_value(json!({
        "id": "b-t", "project_id": project, "name": "triage", "rubric": "r",
        "judge_model": "haiku", "baseline_score": 0.8, "dataset": cases,
        "target": [{ "provider": "anthropic", "model": "haiku" }],
    }))
    .expect("benchmark")
}

fn run(id: &str, status: &str, started: &str, report: Value) -> BenchmarkRun {
    serde_json::from_value(json!({
        "id": id, "benchmark_id": "b-t", "n_cases": 8, "mean_score": 0.9, "status": status,
        "started_at": format!("2026-01-{started}T00:00:00.000000000Z"),
        "finished_at": format!("2026-01-{started}T00:01:00.000000000Z"),
        "report": report,
    }))
    .expect("run")
}

fn targeted(id: &str, started: &str) -> BenchmarkRun {
    let mut report = targeted_stamp(&[3, 7]);
    report["judge_model"] = json!("haiku");
    run(id, "partial", started, report)
}

#[tokio::test]
async fn an_enqueue_with_cases_stores_them_on_the_job() {
    let (state, store) = setup(Redactor::off());
    let operate = scoped_key(&store, "p-tr", vec![Scope::Operate]);
    store.create_benchmark(&bench("p-tr", 8)).unwrap();
    let app = crate::build_router(state);
    let body = json!({ "max_cost_usd": 1.0, "cases": [7, 3] });
    let (status, job) = post(&app, "/v1/benchmarks/b-t/enqueue", &operate, body).await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert_eq!(job["type"], "bench_run");
    assert_eq!(job["payload"]["cases"], json!([7, 3]));
    assert_eq!(job["payload"]["max_cost_usd"], 1.0);

    // Without the field nothing is stored: a whole run's payload does not grow a null.
    let (_, whole) = post(
        &app,
        "/v1/benchmarks/b-t/enqueue",
        &operate,
        json!({ "max_cost_usd": 1.0 }),
    )
    .await;
    assert!(whole["payload"].get("cases").is_none(), "{whole}");
}

/// A bad case list is a 400 at the door, never a job a worker claims, fails and dead-letters.
#[tokio::test]
async fn a_bad_case_list_is_refused_at_the_door() {
    let (state, store) = setup(Redactor::off());
    store.create_benchmark(&bench("p-bad", 8)).unwrap();
    let app = crate::build_router(state);
    for (cases, needle) in [
        (json!([]), "at least one case"),
        (json!([0, 2]), "1-based"),
        (json!(["three"]), "bench_run"),
        (json!([1.5]), "bench_run"),
        (json!("3,7"), "bench_run"),
        (json!([-1]), "bench_run"),
        // Past the end of the inline case list — countable here, so refused here.
        (json!([9]), "8 case"),
    ] {
        let body = json!({ "cases": cases.clone() });
        let (status, resp) = post(&app, "/v1/benchmarks/b-t/enqueue", "admin-secret", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{cases}: {resp}");
        let msg = resp["error"]["message"].as_str().unwrap_or_default();
        assert!(msg.contains(needle), "{cases}: {msg}");
    }
    let (status, jobs) = send(&app, "GET", "/v1/jobs", Some("admin-secret")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        jobs.as_array().map(Vec::len),
        Some(0),
        "nothing was queued: {jobs}"
    );
}

/// The gate reads the newest *whole* run. A targeted re-run in front of it neither becomes the
/// verdict nor hides it; a plain partial run still reads `partial`, as it always has.
#[test]
fn the_gate_never_reads_a_targeted_rerun() {
    let b = bench("p", 8);
    // Read as the JSON a caller gets: `(status, run_id)`.
    let gate = |runs: &[BenchmarkRun]| {
        let g = serde_json::to_value(decide_gate(runs, &b, None)).expect("gate json");
        (
            g["status"].as_str().unwrap_or_default().to_string(),
            g["run_id"].as_str().map(str::to_string),
        )
    };
    let read = |status: &str, id: &str| (status.to_string(), Some(id.to_string()));
    let whole = |id: &str, status: &str| run(id, status, "01", json!({ "judge_model": "haiku" }));
    let red = whole("whole-red", "regressed");

    assert_eq!(
        gate(&[targeted("t1", "02"), red.clone()]),
        read("regressed", "whole-red")
    );
    assert_eq!(
        gate(&[targeted("t1", "02"), whole("whole-green", "passed")]),
        read("pass", "whole-green")
    );
    // Only targeted runs: there is no run to read.
    assert_eq!(gate(&[targeted("t1", "02")]), ("no_runs".to_string(), None));
    // The pre-existing partial path is untouched: a budget-halted run in front still gates.
    let halted = run("halted", "partial", "03", json!({ "partial": true }));
    assert_eq!(gate(&[halted, red]), read("partial", "halted"));
}

fn case_score(run_id: &str, value: f64) -> Score {
    serde_json::from_value(json!({
        "project_id": "p-diff", "rubric": "r", "kind": "bench_case",
        "value": value, "max": 1.0, "pass": value >= 0.5, "scored_by": "haiku",
        "run_id": run_id, "case_index": 3,
        "detail": { "dimensions": [{ "key": "safety", "value": value, "weight": 1.0 }] },
    }))
    .expect("score")
}

/// `whole-new` failed case 3; the targeted re-run between it and `whole-old` failed it too. Diffed
/// against the targeted run nothing moved; diffed against the previous whole run the flip shows.
#[tokio::test]
async fn the_regression_diff_does_not_default_to_a_targeted_baseline() {
    let (state, store) = setup(Redactor::off());
    let key = scoped_key(&store, "p-diff", vec![Scope::Read]);
    store.create_benchmark(&bench("p-diff", 8)).unwrap();
    let whole = |id: &str, day: &str| run(id, "passed", day, json!({ "judge_model": "haiku" }));
    for r in [
        whole("whole-old", "01"),
        targeted("t-mid", "02"),
        whole("whole-new", "03"),
    ] {
        store.create_benchmark_run(&r).unwrap();
    }
    for (id, v) in [("whole-old", 0.9), ("t-mid", 0.1), ("whole-new", 0.1)] {
        store.insert_score(&case_score(id, v)).unwrap();
    }
    let app = crate::build_router(state);
    let uri = "/v1/benchmarks/b-t/regression?run=whole-new";
    let (status, diff) = send(&app, "GET", uri, Some(&key)).await;
    assert_eq!(status, StatusCode::OK, "{diff}");
    assert_eq!(diff["flipped"].as_array().map(Vec::len), Some(1), "{diff}");

    // Naming it is still allowed: an operator may look at any pair they ask for.
    let named = format!("{uri}&against=t-mid");
    let (status, diff) = send(&app, "GET", &named, Some(&key)).await;
    assert_eq!(status, StatusCode::OK, "{diff}");
    assert_eq!(diff["flipped"].as_array().map(Vec::len), Some(0), "{diff}");
}

/// The promotion gate already refuses a partial run; it now says which kind it refused.
#[test]
fn promotion_evidence_names_a_targeted_rerun_as_what_it_is() {
    let e = crate::prompts_gate::evidence_of(&targeted("t1", "02"));
    assert_eq!(e.incomplete, Some("a targeted re-run over chosen cases"));
    let halted = run("h", "partial", "02", json!({ "partial": true }));
    let e = crate::prompts_gate::evidence_of(&halted);
    assert_eq!(e.incomplete, Some("halted by the run budget ceiling"));
}
