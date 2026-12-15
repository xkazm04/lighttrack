//! The viewer end to end over a real in-memory store: the states it answers with, the headers every
//! response carries, and the matrix rules (unpriced is never $0, absent never sorts as zero).

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use lighttrack_core::time::{Duration, Timestamp};
use serde_json::{json, Value};
use tower::ServiceExt;

use lighttrack_core::BenchmarkRun;

use super::model::{self, Cost, Sort, SortKey};
use crate::redact::Redactor;
use crate::tests_ingest::setup;

pub(super) async fn get(
    app: &axum::Router,
    uri: &str,
    key: Option<&str>,
) -> (StatusCode, String, Vec<(String, String)>) {
    let mut req = Request::builder().uri(uri);
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
        .collect();
    let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8_lossy(&body).into_owned(), headers)
}

pub(super) async fn post(app: &axum::Router, uri: &str, body: Value) -> Value {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("authorization", "Bearer admin-secret")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert!(resp.status().is_success(), "{uri}: {}", resp.status());
    let b = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice(&b).unwrap_or(Value::Null)
}

fn header<'a>(h: &'a [(String, String)], k: &str) -> Option<&'a str> {
    h.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

#[tokio::test]
async fn a_keyless_request_to_an_enforced_server_gets_the_key_prompt_not_data() {
    let (state, _s) = setup(Redactor::off());
    let app = super::router(state);
    let (st, body, h) = get(&app, "/ui/", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert!(body.contains("A read key is needed"), "{body}");
    assert!(body.contains("data-auth=\"need\""));
    let csp = header(&h, "content-security-policy").expect("csp");
    assert!(
        csp.contains("script-src 'self'") && !csp.contains("unsafe-inline"),
        "{csp}"
    );
    assert_eq!(header(&h, "x-content-type-options"), Some("nosniff"));
    assert_eq!(header(&h, "cache-control"), Some("no-store"));
}

#[tokio::test]
async fn an_empty_instance_names_the_command_that_fixes_it() {
    let (state, _s) = setup(Redactor::off());
    let app = super::router(state);
    let (st, body, _) = get(&app, "/ui/", Some("admin-secret")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        body.contains("No benchmarks yet") && body.contains("lt demo"),
        "{body}"
    );
}

#[tokio::test]
async fn a_seeded_benchmark_renders_matrix_judge_card_and_drill_in() {
    let (state, _s) = setup(Redactor::off());
    let api = crate::build_router(state.clone());
    let app = super::router(state);
    post(&api, "/v1/projects", json!({ "id": "p1", "name": "p1" })).await;
    let b = post(
        &api,
        "/v1/projects/p1/benchmarks",
        json!({ "name": "triage", "rubric": "r" }),
    )
    .await;
    let bid = b["id"].as_str().unwrap().to_string();
    post(
        &api,
        "/v1/benchmark-runs",
        json!({
            "id": "run-a", "benchmark_id": bid, "started_at": Timestamp::now(), "finished_at": Timestamp::now(),
            "n_cases": 1, "mean_score": 0.8, "pass_rate": 1.0, "cost_usd": 0.0, "status": "ok",
            "report": { "target": "codex/gpt@low", "cost_unpriced": true }
        }),
    )
    .await;
    post(&api, "/v1/scores", json!({
        "project_id": "p1", "rubric": "r", "value": 0.8, "pass": true, "scored_by": "opus@xhigh",
        "run_id": "run-a", "case_index": 1, "reasoning": "clear and correct"
    })).await;

    let (st, body, _) = get(&app, "/ui/", Some("admin-secret")).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(
        body.contains("triage") && body.contains("Model matrix"),
        "{body}"
    );
    assert!(
        body.contains("unpriced"),
        "an unpriced run must not read $0"
    );
    assert!(
        body.contains("Uncalibrated"),
        "no calibration is never shown as trust"
    );

    let uri = format!("/ui/?benchmark={bid}&run=run-a");
    let frag = region(&app, &uri, "drill").await;
    assert!(
        frag.starts_with("<section") && frag.contains("id=\"drill\"") && !frag.contains("<html"),
        "a region request answers the region only"
    );
    assert!(
        frag.contains("case-body-1"),
        "the case summary is there, its body deferred"
    );

    let body = region(&app, &format!("{uri}&case=1"), "case-body-1").await;
    assert!(body.contains("clear and correct"), "{body}");
    assert!(body.contains("Answer not stored for this run"), "{body}");
}

pub(super) async fn region(app: &axum::Router, uri: &str, target: &str) -> String {
    let req = Request::builder()
        .uri(uri)
        .header("authorization", "Bearer admin-secret")
        .header("hx-request", "true")
        .header("hx-target", target)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn assets_are_typed_and_immutable() {
    let (state, _s) = setup(Redactor::off());
    let app = super::router(state);
    let (st, _, h) = get(&app, "/ui/assets/ui.css", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(header(&h, "content-type"), Some("text/css; charset=utf-8"));
    assert!(header(&h, "cache-control")
        .unwrap_or("")
        .contains("immutable"));
    let (st, _, _) = get(&app, "/ui/assets/nope.js", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

fn run(
    id: &str,
    target: &str,
    age_min: i64,
    finished: bool,
    cost: f64,
    report: Value,
) -> BenchmarkRun {
    let mut r = report;
    r["target"] = json!(target);
    serde_json::from_value(json!({
        "id": id, "benchmark_id": "b", "started_at": Timestamp::now() - Duration::minutes(age_min),
        "finished_at": if finished { Some(Timestamp::now()) } else { None }, "n_cases": 3,
        "mean_score": 0.5, "pass_rate": 0.5, "cost_usd": cost, "status": "ok", "report": r,
    }))
    .unwrap()
}

#[test]
fn the_latest_finished_run_wins_and_a_running_target_keeps_its_row() {
    let runs = vec![
        run("new-running", "a", 1, false, 0.0, json!({})),
        run("old-done", "a", 10, true, 0.0, json!({})),
        run("only-running", "b", 2, false, 0.0, json!({})),
    ];
    let picked: Vec<String> = model::latest_per_target(&runs)
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(picked, vec!["old-done", "only-running"]);
}

#[test]
fn zero_cost_without_a_priced_claim_is_unpriced_and_sorts_last() {
    let rows = model::rows(
        vec![
            (run("x", "x", 1, true, 0.0, json!({})), vec![]),
            (
                run("y", "y", 1, true, 0.25, json!({ "cost_unpriced": false })),
                vec![],
            ),
            (
                run("z", "z", 1, true, 0.0, json!({ "cost_unpriced": false })),
                vec![],
            ),
        ],
        None,
    );
    assert!(matches!(rows[0].cost, Cost::Unpriced));
    assert!(matches!(rows[2].cost, Cost::Priced { total, .. } if total == 0.0));
    let mut rows = rows;
    let sort = Sort {
        key: SortKey::Cost,
        desc: false,
    };
    model::sort_rows(&mut rows, &sort);
    let order: Vec<&str> = rows.iter().map(|r| r.target.as_str()).collect();
    assert_eq!(
        order,
        vec!["z", "y", "x"],
        "absent sorts last, never as zero"
    );
}

#[test]
fn the_judge_vs_human_pair_is_read_from_the_report() {
    let rows = model::rows(
        vec![(
            run(
                "x",
                "x",
                1,
                true,
                1.0,
                json!({ "triage_correct_judge": 0.9, "triage_correct_maintainers": 0.7, "kind_accuracy": 1.0 }),
            ),
            vec![],
        )],
        None,
    );
    let a = rows[0].agreement.as_ref().expect("pair");
    assert_eq!(a.dim, "triage_correct");
    assert!((a.gap() - 0.2).abs() < 1e-9);
    assert_eq!(rows[0].accuracy.get("kind_accuracy"), Some(&1.0));
}
