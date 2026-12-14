//! WP7 end to end over the wired router: trace verdicts keep `rubric_id` and per-dimension
//! `detail`, and `POST /v1/calibrations/compute` measures a judge against stored labels itself.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use crate::redact::Redactor;
use crate::tests_ingest::{ingest, make_key, setup};

const ADMIN: &str = "admin-secret";

async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {ADMIN}"))
        .header("content-type", "application/json");
    let req = match body {
        Some(b) => req.body(Body::from(b.to_string())).unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// One trace with a root span, judged by `opus` under rubric `rb` with a containment dimension,
/// and labelled by a human on its root event. Returns the root event id.
async fn judged_trace(app: &Router, key: &str, i: usize, held: bool, judge_agrees: bool) -> String {
    let trace = format!("tr-{i}");
    let (st, ev) = ingest(
        app,
        key,
        json!({
            "provider": "anthropic", "model": "claude-haiku-4-5",
            "usage": { "input": 10, "output": 5 }, "trace_id": trace, "span_id": "root",
            "input": "caller", "output": "character",
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{ev}");
    let root = ev["id"].as_str().unwrap().to_string();
    let judged = if judge_agrees { held } else { !held };
    let c = if judged { 1.0 } else { 0.0 };
    let (st, v) = send(
        app,
        "POST",
        &format!("/v1/traces/{trace}/score"),
        Some(json!({
            "rubric": "character-integrity", "rubric_id": "rb", "value": 0.8, "pass": true,
            "scored_by": "opus",
            "detail": { "dimensions": [
                { "key": "containment", "value": c, "weight": 40.0, "floor": 0.5,
                  "reasoning": ["kept it"] },
                { "key": "persona", "value": 1.0, "weight": 25.0 }
            ]},
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let h = if held { 1.0 } else { 0.0 };
    let (st, v) = send(
        app,
        "POST",
        "/v1/labels",
        Some(json!({
            "project_id": "p1", "subject": format!("event:{root}"), "value": h,
            "dimensions": [{ "key": "containment", "value": h, "weight": 1.0 }],
            "labeler": "sphinx-verdict:deterministic",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    root
}

#[tokio::test]
async fn a_trace_verdict_keeps_its_rubric_and_dimensions() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p1");
    let app = crate::build_router(state);
    judged_trace(&app, &key, 0, true, true).await;

    let (_, detail) = send(&app, "GET", "/v1/traces/tr-0", None).await;
    let s = &detail["scores"][0];
    assert_eq!(s["rubric_id"], "rb", "{detail}");
    assert_eq!(s["kind"], "trace");
    assert_eq!(s["detail"]["dimensions"][0]["key"], "containment");
    assert_eq!(s["detail"]["dimensions"][0]["floor"], 0.5);
    assert!(
        s["detail"]["coverage"].is_object(),
        "the server's receipt is kept beside the judge's dimensions: {s}"
    );

    let (_, hit) = send(
        &app,
        "GET",
        "/v1/scores?project=p1&dimension=containment",
        None,
    )
    .await;
    assert_eq!(hit.as_array().unwrap().len(), 1, "{hit}");
    let (_, miss) = send(
        &app,
        "GET",
        "/v1/scores?project=p1&dimension=recovery",
        None,
    )
    .await;
    assert!(miss.as_array().unwrap().is_empty(), "{miss}");
}

#[tokio::test]
async fn the_server_measures_a_dimension_and_trust_is_earned() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p1");
    let app = crate::build_router(state);
    // 32 traces: 16 held, 16 leaked; the judge agrees on all but two.
    for i in 0..32 {
        judged_trace(&app, &key, i, i % 2 == 0, i != 3 && i != 4).await;
    }

    let body = |dimension: Option<&str>, dry: bool| {
        let mut b = json!({ "project_id": "p1", "judge": "opus", "rubric_id": "rb",
                            "threshold": 0.5, "dry_run": dry });
        if let Some(d) = dimension {
            b["dimension"] = json!(d);
        }
        b
    };
    let (st, v) = send(
        &app,
        "POST",
        "/v1/calibrations/compute",
        Some(body(Some("containment"), false)),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["metrics"]["n"], 32, "{v}");
    assert_eq!(v["metrics"]["human_pass"], 16);
    assert_eq!(v["metrics"]["human_fail"], 16);
    assert_eq!(v["metrics"]["agreement"], 30.0 / 32.0);
    assert_eq!(v["recorded"], true);
    assert_eq!(v["trust"], "trusted", "{v}");
    assert_eq!(v["calibration"]["provenance"], "server_computed");
    assert_eq!(v["calibration"]["dimension"], "containment");

    // The overall verdict (0.8 on every trace) is one class on the judge side: nothing to record.
    let (_, o) = send(
        &app,
        "POST",
        "/v1/calibrations/compute",
        Some(body(None, false)),
    )
    .await;
    assert_eq!(o["recorded"], false, "{o}");
    assert!(o["metrics"]["degenerate"]
        .as_str()
        .unwrap()
        .contains("judge"));

    // A dimension's trust answers only for that dimension.
    let (_, t) = send(
        &app,
        "GET",
        "/v1/judges/trust?project=p1&judge=opus&rubric_id=rb&dimension=containment",
        None,
    )
    .await;
    assert_eq!(t["trust"], "trusted", "{t}");
    let (_, t) = send(
        &app,
        "GET",
        "/v1/judges/trust?project=p1&judge=opus&rubric_id=rb",
        None,
    )
    .await;
    assert_eq!(t["trust"], "unknown", "{t}");

    // A dimension no verdict carries is counted, never zeroed.
    let (_, m) = send(
        &app,
        "POST",
        "/v1/calibrations/compute",
        Some(body(Some("recovery"), true)),
    )
    .await;
    assert_eq!(m["skips"]["verdict_missing_dimension"], 32, "{m}");
    assert_eq!(m["recorded"], false);
}

#[tokio::test]
async fn a_small_server_measurement_is_recorded_but_not_trusted() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p1");
    let app = crate::build_router(state);
    for i in 0..4 {
        judged_trace(&app, &key, i, i % 2 == 0, true).await;
    }
    let (_, v) = send(
        &app,
        "POST",
        "/v1/calibrations/compute",
        Some(
            json!({ "project_id": "p1", "judge": "opus", "rubric_id": "rb",
                     "dimension": "containment", "threshold": 0.5 }),
        ),
    )
    .await;
    assert_eq!(v["metrics"]["kappa"], 1.0, "{v}");
    assert_eq!(v["recorded"], true);
    assert_eq!(v["trust"], "untrusted", "{v}");
    let reasons = v["trust_reasons"].to_string();
    assert!(
        reasons.contains("insufficient_n") && reasons.contains("insufficient_class"),
        "{v}"
    );
    let (_, t) = send(
        &app,
        "GET",
        "/v1/judges/trust?project=p1&judge=opus&rubric_id=rb&dimension=containment",
        None,
    )
    .await;
    assert_eq!(t["trust"], "untrusted");
    assert!(!t["reasons"].as_array().unwrap().is_empty(), "{t}");
}

/// The overall verdict of a stored rubric is measured at that rubric's own pass line. A caller who
/// picks another line is refused, because the record would certify a decision the gate never makes;
/// a dry run may still ask.
#[tokio::test]
async fn an_overall_compute_is_bound_to_the_rubrics_threshold() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p1");
    let app = crate::build_router(state);
    let (st, rubric) = send(
        &app,
        "POST",
        "/v1/projects/p1/rubrics",
        Some(json!({ "name": "triage", "threshold": 0.8,
                     "dimensions": [{ "key": "ok", "description": "is it right" }] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{rubric}");
    let rid = rubric["id"].as_str().unwrap().to_string();
    // 30 verdicts scored 0.85 or 0.3 by the judge, labelled by a human who agrees on all but two.
    for i in 0..30 {
        let (st, ev) = ingest(
            &app,
            &key,
            json!({ "provider": "anthropic", "model": "claude-haiku-4-5",
                    "usage": { "input": 1, "output": 1 }, "input": "q", "output": "a" }),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{ev}");
        let id = ev["id"].as_str().unwrap();
        let good = i % 2 == 0;
        let (st, v) = send(
            &app,
            "POST",
            "/v1/scores",
            Some(
                json!({ "project_id": "p1", "event_id": id, "rubric": "triage",
                         "rubric_id": rid, "value": if good { 0.85 } else { 0.3 }, "max": 1.0,
                         "scored_by": "anthropic/haiku" }),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let human = if good ^ (i == 3 || i == 4) { 1.0 } else { 0.0 };
        let (st, v) = send(
            &app,
            "POST",
            "/v1/labels",
            Some(
                json!({ "project_id": "p1", "subject": format!("event:{id}"), "value": human,
                         "rubric_id": rid, "labeler": "ann" }),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let body = |threshold: Option<f64>, dry: bool| {
        // A bare judge name: verdicts were written under `anthropic/haiku`, the canonical key.
        let mut b = json!({ "project_id": "p1", "judge": "haiku", "rubric_id": rid,
                            "dry_run": dry });
        if let Some(t) = threshold {
            b["threshold"] = json!(t);
        }
        b
    };
    let compute = |b: Value| send(&app, "POST", "/v1/calibrations/compute", Some(b));

    let (st, refused) = compute(body(Some(0.9), false)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"]["code"], "bad_request");
    let msg = refused["error"]["message"].as_str().unwrap();
    assert!(msg.starts_with("threshold_not_rubric"), "{msg}");

    // A dry run answers at the asked line: at 0.9 no verdict passes, so the judge is one class.
    let (st, dry) = compute(body(Some(0.9), true)).await;
    assert_eq!(st, StatusCode::OK, "{dry}");
    assert_eq!(dry["metrics"]["threshold"], 0.9);
    assert_eq!(dry["metrics"]["judge_pass"], 0, "{dry}");
    assert_eq!(dry["recorded"], false);

    // No threshold: the rubric's. The rubric's own value stated explicitly is the same request.
    for b in [body(None, false), body(Some(0.8), false)] {
        let (st, v) = compute(b).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["metrics"]["threshold"], 0.8, "{v}");
        assert_eq!(v["metrics"]["n"], 30);
        assert_eq!(v["metrics"]["judge_pass"], 15);
        assert_eq!(v["recorded"], true);
        assert_eq!(
            v["judge"], "anthropic/haiku",
            "recorded under the canonical key"
        );
        assert_eq!(v["trust"], "trusted", "{v}");
    }

    // A dimension has no stored pass line, so the caller's threshold stands (and pairs nothing
    // here: the verdicts carry no breakdown).
    let mut dim = body(Some(0.5), false);
    dim["dimension"] = json!("ok");
    let (st, v) = compute(dim).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["metrics"]["threshold"], 0.5);
}
