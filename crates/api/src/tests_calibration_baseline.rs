//! The no-model baseline on a server-side calibration: the recorded Lab #1 run, benchmark cells
//! whose only evidence is the expected value, and label sessions.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use lighttrack_core::time::Timestamp;
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use lighttrack_core::{Benchmark, BenchmarkMatrix, BenchmarkRun, Rubric, Score};
use lighttrack_store::{SqliteStore, Store};

use crate::redact::Redactor;
use crate::tests_ingest::setup;
use crate::tests_lab::{admin, PROJECT};
use crate::tests_lab_fixture::{call, compute_body, fixture, ok, seed_lab, ADMIN, LAB_RUBRIC};

const COMPUTE: &str = "/v1/calibrations/compute";

fn near(v: &Value, want: f64) -> bool {
    v.as_f64().is_some_and(|x| (x - want).abs() < 5e-4)
}

/// Lab #1's judge is ahead of `kind == reference` on the point and not by more than the labels
/// could move. The verdict, its reasons and every metric are what they were without the baseline.
#[tokio::test]
async fn lab_one_reports_the_kind_check_and_changes_no_verdict() {
    let (lab, _) = seed_lab("triage").await;
    let body = compute_body(&lab, Some("outcome:github-labels"));
    let mut dry = body.clone();
    dry["dry_run"] = json!(true);

    // Before the rubric is stored nothing says which dimensions are mechanical: no key at all.
    let before = ok(&lab.app, "POST", COMPUTE, ADMIN, dry.clone()).await;
    assert!(before.get("baseline").is_none(), "{before}");
    assert!(before["calibration"]["evidence"].get("baseline").is_none());

    let mut rubric = fixture("rubric.json");
    (rubric["id"], rubric["project_id"]) = (json!(LAB_RUBRIC), json!("triage"));
    let rubric: Rubric = serde_json::from_value(rubric).expect("rubric");
    lab.store.create_rubric(&rubric).expect("rubric row");

    let dry = ok(&lab.app, "POST", COMPUTE, ADMIN, dry).await;
    let c = ok(&lab.app, "POST", COMPUTE, ADMIN, body).await;
    for v in [&dry, &c] {
        let b = &v["baseline"];
        assert_eq!(b["rule"], "check:kind", "{v}");
        assert!(near(&b["kappa"], 0.536) && near(&b["judge_kappa"], 0.572));
        assert_eq!(
            (&b["n"], &b["standing"]),
            (&json!(144), &json!("not_shown"))
        );
        assert!(b["lo"].as_f64() < Some(0.0) && b["hi"].as_f64() > Some(0.0));
        let m = b["message"].as_str().expect("message");
        assert!(m.starts_with("Not shown to beat a rule yet"), "{m}");
        assert!(m.contains("hide_expected"), "the rubric is stored: {m}");
        let stored = &v["calibration"]["evidence"]["baseline"];
        assert_eq!(stored["rule"], "check:kind", "{v}");
        assert!(stored.get("message").is_none(), "derived on read: {v}");
        for k in ["trust", "trust_reasons", "metrics", "interval"] {
            assert_eq!(v[k], before[k], "{k} moved");
        }
        assert_eq!(v["calibration"]["trusted"], false);
    }

    let uri = format!(
        "/v1/judges/trust?project=triage&judge={}&rubric_id={LAB_RUBRIC}\
         &dimension=triage_correct&source=outcome",
        lab.judge.replace('/', "%2F")
    );
    let (_, t) = call(&lab.app, "GET", &uri, ADMIN, None).await;
    assert_eq!(t["trust"], "untrusted", "{t}");
    assert_eq!(t["baseline"], c["baseline"], "{t}");
    // The human-sourced question has no record, so it has no baseline to borrow either.
    let (_, human) = call(
        &lab.app,
        "GET",
        &uri.replace("&source=outcome", ""),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(human["trust"], "unknown", "{human}");
    assert!(human.get("baseline").is_none(), "{human}");
}

/// One run of `n` cases under a rubric with no mechanical dimension. The answer names the right
/// kind except on every fourth case, the human passes exactly the right ones, and the judge is
/// wrong about every tenth. Case 7's answer was cut when it was stored.
fn seed_cells(store: &SqliteStore, n: u32, expected: bool) -> Vec<(String, bool)> {
    let rubric: Rubric = serde_json::from_value(json!({
        "id": "rb", "project_id": PROJECT, "name": "kind-only-by-judge", "threshold": 0.8,
        "dimensions": [{ "key": "correct", "description": "is the kind right" }],
    }))
    .expect("rubric");
    store.create_rubric(&rubric).expect("rubric row");
    let kind = |case: u32| ["bug", "feature", "docs"][case as usize % 3];
    let dataset: Vec<Value> = (1..=n)
        .map(|i| {
            let mut c = json!({ "input": format!("issue {i}") });
            if expected {
                c["expected"] = json!(kind(i));
            }
            c
        })
        .collect();
    let bench: Benchmark = serde_json::from_value(json!({
        "id": "bench", "project_id": PROJECT, "name": "kinds", "rubric": "", "rubric_id": "rb",
        "judge_model": "anthropic/j", "dataset": dataset,
    }))
    .expect("benchmark");
    store.create_benchmark(&bench).expect("benchmark row");
    let at = Timestamp::now();
    let run: BenchmarkRun = serde_json::from_value(json!({
        "id": "run", "benchmark_id": "bench", "started_at": at, "finished_at": at, "n_cases": n,
        "status": "no_baseline", "report": { "target": "t", "rubric_id": "rb" },
    }))
    .expect("run");
    store.create_benchmark_run(&run).expect("run row");
    let matrix: BenchmarkMatrix = serde_json::from_value(json!({
        "benchmark_id": "bench", "project_id": PROJECT, "status": "no_baseline", "n_cases": n,
        "run_ids": ["run"], "summary": {},
    }))
    .expect("matrix");
    store.create_benchmark_matrix(&matrix).expect("matrix row");
    (1..=n)
        .map(|i| {
            let human = i % 4 != 0;
            let judge = human ^ (i % 10 == 0);
            let said = if human { kind(i) } else { "support" };
            let value = if judge { 0.9 } else { 0.2 };
            let score: Score = serde_json::from_value(json!({
                "id": format!("s{i}"), "project_id": PROJECT, "rubric": "kinds", "rubric_id": "rb",
                "kind": "compare_cell", "run_id": "run", "case_index": i, "value": value,
                "max": 1.0, "pass": judge, "scored_by": "anthropic/j", "created_at": at,
                "detail": {
                    "dimensions": [{ "key": "correct", "value": value, "weight": 1.0 }],
                    "candidate": { "text": format!("{{\"kind\":\"{said}\"}}"), "truncated": i == 7 },
                },
            }))
            .expect("score");
            store.insert_score(&score).expect("score row");
            (score.id, human)
        })
        .collect()
}

async fn label(app: &Router, id: &str, pass: bool, session: Option<&str>) {
    let mut b = json!({ "project_id": PROJECT, "subject": format!("score:{id}"),
                        "value": if pass { 1.0 } else { 0.0 }, "pass": pass, "labeler": "ann" });
    if let Some(s) = session {
        b["session_id"] = json!(s);
    }
    let (st, v) = admin(app, "POST", "/v1/labels", Some(b)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
}

/// Seed `n` cells, label them all, compute. The app, and the compute answer.
async fn computed(n: u32, expected: bool) -> (Router, crate::state::AppState, Value) {
    let (state, store) = setup(Redactor::off());
    let cells = seed_cells(&store, n, expected);
    let app = crate::build_router(state.clone());
    // The viewer lists projects by their rows.
    let project = json!({ "id": PROJECT, "name": PROJECT });
    admin(&app, "POST", "/v1/projects", Some(project)).await;
    for (id, pass) in &cells {
        label(&app, id, *pass, None).await;
    }
    let body = json!({ "project_id": PROJECT, "judge": "anthropic/j", "rubric_id": "rb" });
    let (st, v) = admin(&app, "POST", COMPUTE, Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["metrics"]["n"], n, "{v}");
    (app, state, v)
}

async fn trust(app: &Router) -> Value {
    let uri = format!("/v1/judges/trust?project={PROJECT}&judge=anthropic/j&rubric_id=rb");
    admin(app, "GET", &uri, None).await.1
}

/// No mechanical check anywhere: the expected value comes from the benchmark's case and the answer
/// from the stored verdict. κ is exactly 1 only when each cell met its own case, so an index off by
/// one shows.
#[tokio::test]
async fn a_benchmark_cell_is_read_against_its_own_cases_expected_value() {
    let (app, _, v) = computed(40, true).await;
    let b = &v["baseline"];
    assert_eq!(b["rule"], "expected:json_value", "{v}");
    assert_eq!(b["kappa"], 1.0, "{v}");
    assert_eq!(b["n"], 39, "the truncated answer is left out: {v}");
    assert_eq!(b["standing"], "no_better");
    let m = b["message"].as_str().expect("message");
    assert!(m.starts_with("No better than a rule"), "{m}");

    // A trusted judge stays trusted: the baseline qualifies and decides nothing.
    assert_eq!(
        (&v["trust"], &v["trust_reasons"]),
        (&json!("trusted"), &json!([]))
    );
    let t = trust(&app).await;
    assert_eq!((&t["trust"], &t["baseline"]), (&json!("trusted"), b), "{t}");
    let (_, gate) = admin(&app, "GET", "/v1/benchmarks/bench/gate", None).await;
    assert_eq!(gate["judge_trust"]["trust"], "trusted", "{gate}");
    assert!(gate["judge_trust"].get("baseline").is_none(), "{gate}");
    assert!(gate.get("baseline").is_none_or(Value::is_null), "{gate}");
}

async fn nothing_shown(app: &Router, state: &crate::state::AppState, v: &Value) {
    assert!(v.get("baseline").is_none(), "{v}");
    assert!(
        v["calibration"]["evidence"].get("baseline").is_none(),
        "{v}"
    );
    assert!(trust(app).await.get("baseline").is_none());
    let req = Request::builder()
        .uri("/ui/judge?benchmark=bench")
        .header("authorization", format!("Bearer {ADMIN}"))
        .body(Body::empty())
        .unwrap();
    let resp = crate::ui::router(state.clone()).oneshot(req).await.unwrap();
    let page = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let page = String::from_utf8_lossy(&page);
    assert!(page.contains("Judge Card"), "{page}");
    assert!(!page.contains("class=\"baseline"), "{page}");
}

#[tokio::test]
async fn a_rubric_with_no_check_and_no_expected_value_has_no_baseline_key() {
    let (app, state, v) = computed(40, false).await;
    nothing_shown(&app, &state, &v).await;
}

#[tokio::test]
async fn below_thirty_pairs_nothing_is_said_anywhere() {
    let (app, state, v) = computed(29, true).await;
    nothing_shown(&app, &state, &v).await;
}

/// Open a session of `budget` over `n` cells, answer its whole queue, finish it.
async fn session(n: u32, budget: u32) -> Value {
    let (state, store) = setup(Redactor::off());
    let cells = seed_cells(&store, n, true);
    let app = crate::build_router(state);
    let open = json!({ "project_id": PROJECT, "benchmark_id": "bench", "labeler": "ann",
                       "budget": budget });
    let (st, s) = admin(&app, "POST", "/v1/label-sessions", Some(open)).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    let id = s["id"].as_str().expect("id");
    for q in s["queue"].as_array().expect("queue") {
        let sid = q["score_id"].as_str().expect("score_id");
        let pass = cells.iter().find(|(c, _)| c == sid).expect("a cell").1;
        label(&app, sid, pass, Some(id)).await;
    }
    let uri = format!("/v1/label-sessions/{id}/finish");
    let body = json!({ "project_id": PROJECT });
    let (st, v) = admin(&app, "POST", &uri, Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["recorded"], true, "{v}");
    v
}

/// A session draws half its queue from the cells the judge failed and reweights κ to the population.
/// The comparison carries the same weights, so its judge κ is the record's own, not a second figure
/// that contradicts it.
#[tokio::test]
async fn a_sessions_baseline_is_weighted_like_its_kappa() {
    let whole = session(40, 80).await;
    let b = &whole["calibration"]["evidence"]["baseline"];
    assert_eq!(b["rule"], "expected:json_value", "{whole}");
    assert_eq!(b["n"], 39, "{whole}");

    let drawn = session(120, 60).await;
    let (c, b) = (
        &drawn["calibration"],
        &drawn["calibration"]["evidence"]["baseline"],
    );
    assert!(b["n"].as_u64() >= Some(30), "{drawn}");
    let off = c["kappa"].as_f64().expect("kappa") - b["judge_kappa"].as_f64().expect("judge");
    // One cell has no expected value, so the rule is scored on one pair fewer.
    assert!(off.abs() < 0.05, "{off}: {drawn}");
}
