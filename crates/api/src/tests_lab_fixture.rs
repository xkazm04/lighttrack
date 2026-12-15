//! The Lab #1 fixture (track residue): the recorded run in `cases/issue-triage/lab1/` loaded into an
//! in-memory server the way it happens in the world — 144 served answers, their judge verdicts,
//! and the maintainers' triage as 144 `labels_applied` **outcomes**. No label is posted.
//!
//! [`seed_lab`] is what later milestones build on (replay, mining, case stats): a wired router
//! over a store holding the events, the verdicts, the outcomes, the policy `github-labels` v1 and
//! the labels derived under it. [`seed_lab_traffic`] stops before the policy.

use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use lighttrack_store::SqliteStore;

use crate::redact::Redactor;
use crate::state::AppState;
use crate::tests_ingest::{make_key, setup};

pub(crate) const ADMIN: &str = "admin-secret";
pub(crate) const LAB_POLICY: &str = "github-labels";
pub(crate) const LAB_RUBRIC: &str = "rb-issue-triage";
pub(crate) const LAB_DIMENSION: &str = "triage_correct";
/// Both sides are 0/1-like on this dimension, so the midpoint binarizes them (as `lt demo` does).
pub(crate) const LAB_THRESHOLD: f64 = 0.5;

/// One served answer of the recorded run.
pub(crate) struct LabEvent {
    pub(crate) id: String,
    pub(crate) item: String,
    pub(crate) target: String,
}

pub(crate) struct Lab {
    pub(crate) app: Router,
    /// The state the router was built from, for a test that needs a second router over the same
    /// store with one setting changed.
    pub(crate) state: AppState,
    pub(crate) store: Arc<SqliteStore>,
    pub(crate) project: String,
    /// The project's default key (ingest + read): what the application ships with.
    pub(crate) key: String,
    /// The recording's judge id, verbatim: the `scored_by` of every verdict.
    pub(crate) judge: String,
    pub(crate) events: Vec<LabEvent>,
}

pub(crate) async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    let req = match body {
        Some(b) => req.body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .expect("request");
    let resp = app.clone().oneshot(req).await.expect("response");
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

pub(crate) async fn ok(app: &Router, method: &str, uri: &str, token: &str, body: Value) -> Value {
    let (st, v) = call(app, method, uri, token, Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{method} {uri}: {v}");
    v
}

pub(crate) fn fixture(name: &str) -> Value {
    let path = format!(
        "{}/../../cases/issue-triage/lab1/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The rule `cases/README.md` states for the maintainers' label, as a policy document.
pub(crate) fn lab_rule() -> Value {
    json!({
        "schema": "lighttrack-outcome-policy/1",
        "signals": { "labels_applied": "reference" },
        "settle_secs": 3600,
        "rubric_id": LAB_RUBRIC,
        "dimension": LAB_DIMENSION,
        "reference": [
            { "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" },
            { "answer_ptr": "/sig", "ref_ptr": "/sigs", "op": "member_of" },
        ],
    })
}

/// The recorded traffic only: 144 events, their 144 judge verdicts, and one `labels_applied`
/// outcome per event carrying the maintainers' triage. No policy, no labels.
pub(crate) async fn seed_lab_traffic(project: &str) -> Lab {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, project);
    let app = crate::build_router(state.clone());
    let (case, rec) = (fixture("case.json"), fixture("recording.json"));
    let judge = rec["judge"].as_str().expect("judge").to_string();
    let targets = rec["targets"].as_array().expect("targets");

    let mut events = Vec::new();
    for r in rec["results"].as_array().expect("results") {
        let (item, target) = (
            r["item"].as_str().expect("item"),
            r["target"].as_str().expect("target"),
        );
        let t = targets
            .iter()
            .find(|t| t["id"] == target)
            .expect("a declared target");
        let slug: String = target
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let id = format!("lab-{item}-{slug}");
        let mut ev = json!({
            "id": id, "provider": t["provider"], "model": t["model"], "name": "issue-triage",
            "operation": "chat", "input": format!("issue {item}"), "output": r["output"],
            "usage": r["usage"], "latency_ms": r["latency_ms"],
            "metadata": { "item": item, "target": target },
        });
        if let Some(c) = r.get("cost_usd") {
            ev["cost_usd"] = c.clone();
        }
        ok(&app, "POST", "/v1/events", &key, ev).await;

        let v = &r["verdict"];
        let dims: Vec<Value> = v["dimensions"]
            .as_object()
            .expect("dimensions")
            .iter()
            .map(|(k, x)| json!({ "key": k, "value": x, "weight": 1.0 }))
            .collect();
        let score = json!({
            "id": format!("{id}-verdict"), "project_id": project, "event_id": id,
            "rubric": "issue-triage", "rubric_id": LAB_RUBRIC, "kind": "compare_cell",
            "value": v["overall"], "max": 1.0, "pass": v["pass"],
            "detail": { "dimensions": dims }, "scored_by": judge,
        });
        ok(&app, "POST", "/v1/scores", ADMIN, score).await;

        let expected = case["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|i| i["id"] == item)
            .expect("the item the result names");
        // What the world did: the maintainers applied these labels, when the issue last changed.
        let outcome = json!({
            "id": format!("{id}-labels"), "subject": format!("event:{id}"),
            "signal": "labels_applied", "value": expected["expected"],
            "actor": "maintainers@kubernetes/kubernetes", "source": "connector:github-labels",
            "observed_at": expected["updated_at"],
        });
        ok(&app, "POST", "/v1/outcomes", &key, outcome).await;
        events.push(LabEvent {
            id,
            item: item.to_string(),
            target: target.to_string(),
        });
    }
    Lab {
        app,
        state,
        store,
        project: project.to_string(),
        key,
        judge,
        events,
    }
}

/// [`seed_lab_traffic`], then the policy `github-labels` v1 and one derive: the ledger now holds
/// the 144 derived labels and nothing a person entered.
pub(crate) async fn seed_lab(project: &str) -> (Lab, Value) {
    let lab = seed_lab_traffic(project).await;
    let base = format!("/v1/projects/{project}/outcome-policies/{LAB_POLICY}");
    let policy = ok(&lab.app, "PUT", &base, ADMIN, lab_rule()).await;
    assert_eq!(policy["version"], 1, "{policy}");
    let derived = ok(
        &lab.app,
        "POST",
        &format!("{base}/derive"),
        ADMIN,
        json!({}),
    )
    .await;
    (lab, derived)
}

pub(crate) fn compute_body(lab: &Lab, label_source: Option<&str>) -> Value {
    let mut b = json!({
        "project_id": lab.project, "judge": lab.judge, "rubric_id": LAB_RUBRIC,
        "dimension": LAB_DIMENSION, "threshold": LAB_THRESHOLD,
    });
    if let Some(s) = label_source {
        b["label_source"] = json!(s);
    }
    b
}
