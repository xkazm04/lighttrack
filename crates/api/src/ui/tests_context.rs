//! The case drill-in shows the rubric's judge context when the verdict's rubric carries one, says
//! when that rubric hides the expected answer, and shows nothing at all otherwise.

use lighttrack_core::time::Timestamp;
use serde_json::{json, Value};

use super::tests::{post, region};
use crate::redact::Redactor;
use crate::tests_ingest::setup;

const MAP: &str = "sig-node: kubelet <cri>\nsig-network: kube-proxy";

/// A one-case run on a benchmark whose rubric also has `extra`; returns the case-body fragment.
async fn opened_case(extra: Value) -> String {
    let (state, _s) = setup(Redactor::off());
    let api = crate::build_router(state.clone());
    let app = super::router(state);
    post(&api, "/v1/projects", json!({ "id": "p1", "name": "p1" })).await;
    let mut rubric = json!({
        "name": "triage",
        "dimensions": [{ "key": "owner", "description": "right SIG", "weight": 1.0 }]
    });
    for (k, v) in extra.as_object().unwrap() {
        rubric[k] = v.clone();
    }
    let rid = post(&api, "/v1/projects/p1/rubrics", rubric).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let b = post(
        &api,
        "/v1/projects/p1/benchmarks",
        json!({ "name": "triage", "rubric": "r", "rubric_id": rid }),
    )
    .await;
    let bid = b["id"].as_str().unwrap().to_string();
    post(
        &api,
        "/v1/benchmark-runs",
        json!({
            "id": "run-a", "benchmark_id": bid, "started_at": Timestamp::now(), "finished_at": Timestamp::now(),
            "n_cases": 1, "mean_score": 0.8, "pass_rate": 1.0, "cost_usd": 0.0, "status": "ok",
            "report": { "target": "codex/gpt@low" }
        }),
    )
    .await;
    post(&api, "/v1/scores", json!({
        "project_id": "p1", "rubric": "r", "value": 0.8, "pass": true, "scored_by": "opus@xhigh",
        "run_id": "run-a", "case_index": 1, "reasoning": "routed to sig-node"
    }))
    .await;
    let uri = format!("/ui/?benchmark={bid}&run=run-a&case=1");
    region(&app, &uri, "case-body-1").await
}

#[tokio::test]
async fn a_rubric_with_context_shows_it_folded_with_its_size() {
    let body = opened_case(json!({ "context": MAP })).await;
    assert!(body.contains("routed to sig-node"), "{body}");
    assert!(body.contains("<details"), "{body}");
    assert!(body.contains("Judge context · "), "{body}");
    assert!(body.contains("0.1 KB"), "{body}");
    assert!(body.contains("sig-network: kube-proxy"), "{body}");
    assert!(
        body.contains("&lt;cri&gt;") && !body.contains("<cri>"),
        "escaped by maud: {body}"
    );
}

#[tokio::test]
async fn a_rubric_without_context_renders_nothing_for_it() {
    let body = opened_case(json!({})).await;
    assert!(body.contains("routed to sig-node"), "{body}");
    assert!(!body.contains("Judge context"), "{body}");
    assert!(!body.contains("judge-context"), "{body}");
    assert!(!body.contains("hidden from the judge"), "{body}");
}

#[tokio::test]
async fn a_rubric_that_hides_the_expected_answer_says_so_in_the_judge_column() {
    let body = opened_case(json!({ "hide_expected": true })).await;
    let note = body
        .find("Expected answer hidden from the judge")
        .unwrap_or_else(|| panic!("{body}"));
    let judge = body.find("<h3>Judge").expect("the judge column");
    let reasoning = body.find("routed to sig-node").expect("its reasoning");
    assert!(judge < note && note < reasoning, "{body}");
}
