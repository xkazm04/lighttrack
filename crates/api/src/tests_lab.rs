//! The recorded `cases/issue-triage/lab1` run seeded into a store the way a compare run leaves it: one
//! rubric, one benchmark with its 36 cases, one run per target, one matrix, and 144 compare-cell
//! verdicts that keep the answer they judged. Shared by the calibration-track tests.

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use lighttrack_core::time::{Duration, Timestamp};
use serde_json::{json, Value};
use tower::ServiceExt; // oneshot

use lighttrack_core::lab_fixture::LabFixture;
use lighttrack_core::{
    new_id, Benchmark, BenchmarkMatrix, BenchmarkRun, Label, LabelSubject, Rubric, Score,
};
use lighttrack_store::{SqliteStore, Store};

pub(crate) const PROJECT: &str = "p1";
pub(crate) const ADMIN: &str = "admin-secret";
/// Fixed ids: a label split cuts by `sha256(rubric_id ":" case_key)`, so random ids would cut the
/// recording differently on every run. Each test has its own in-memory store, so they never meet.
pub(crate) const RUBRIC_ID: &str = "lab-rubric";
pub(crate) const BENCHMARK_ID: &str = "lab-benchmark";

pub(crate) struct Lab {
    pub(crate) fixture: LabFixture,
    pub(crate) benchmark_id: String,
    pub(crate) rubric_id: String,
    pub(crate) matrix_id: String,
    /// One verdict id per fixture cell, in `fixture.cells` order.
    pub(crate) score_ids: Vec<String>,
}

impl Lab {
    /// The verdict id of the cell `(case_index, target)`.
    pub(crate) fn score_of(&self, case_index: u32, target: &str) -> &str {
        let i = self
            .fixture
            .cells
            .iter()
            .position(|c| c.case_index == case_index && c.target == target)
            .expect("a fixture cell");
        &self.score_ids[i]
    }

    /// Whether the recorded judge passed a verdict id.
    pub(crate) fn judge_pass(&self, score_id: &str) -> bool {
        let i = self
            .score_ids
            .iter()
            .position(|s| s == score_id)
            .expect("a seeded verdict");
        self.fixture.cells[i].judge_pass
    }

    /// The fixture's human class for a verdict id.
    pub(crate) fn human_pass(&self, score_id: &str) -> bool {
        let i = self
            .score_ids
            .iter()
            .position(|s| s == score_id)
            .expect("a seeded verdict");
        self.fixture.cells[i].human_pass
    }
}

/// Seed the recording into `store` under [`PROJECT`]. `judge_model` is how the benchmark spells
/// its judge; verdicts are always written under the canonical key, as the runner writes them.
pub(crate) fn seed(store: &SqliteStore, judge_model: &str) -> Lab {
    let fixture = LabFixture::load();
    let rubric: Rubric = serde_json::from_value(json!({
        "id": RUBRIC_ID, "project_id": PROJECT, "name": "k8s-issue-triage",
        "threshold": fixture.threshold,
        "dimensions": [{ "key": "triage_correct", "description": "would a maintainer accept it" }],
    }))
    .expect("rubric");
    store.create_rubric(&rubric).expect("rubric row");
    let dataset: Vec<Value> = fixture
        .items
        .iter()
        .map(|id| json!({ "input": format!("Title: issue {id}"), "expected": "see case.json" }))
        .collect();
    let bench: Benchmark = serde_json::from_value(json!({
        "id": BENCHMARK_ID, "project_id": PROJECT, "name": "issue-triage", "rubric": "",
        "rubric_id": rubric.id,
        "judge_model": judge_model, "dataset": dataset,
    }))
    .expect("benchmark");
    store.create_benchmark(&bench).expect("benchmark row");

    let now = Timestamp::now() - Duration::minutes(10);
    let mut run_ids = Vec::new();
    for target in &fixture.targets {
        let cells = fixture.target_cells(target);
        let run: BenchmarkRun = serde_json::from_value(json!({
            "benchmark_id": bench.id, "started_at": now, "finished_at": now,
            "n_cases": cells.len(),
            "mean_score": cells.iter().map(|c| c.overall).sum::<f64>() / cells.len() as f64,
            "pass_rate": cells.iter().filter(|c| c.judge_pass).count() as f64 / cells.len() as f64,
            "status": "no_baseline",
            "report": { "mode": "compare", "target": target, "n": cells.len(),
                        "judge": fixture.judge, "rubric_id": rubric.id },
        }))
        .expect("run");
        store.create_benchmark_run(&run).expect("run row");
        run_ids.push((target.clone(), run.id));
    }
    let matrix: BenchmarkMatrix = serde_json::from_value(json!({
        "benchmark_id": bench.id, "project_id": PROJECT, "status": "no_baseline",
        "n_cases": fixture.items.len(),
        "run_ids": run_ids.iter().map(|(_, id)| id.clone()).collect::<Vec<_>>(),
        "summary": { "targets": fixture.targets },
    }))
    .expect("matrix");
    store.create_benchmark_matrix(&matrix).expect("matrix row");

    let mut score_ids = Vec::new();
    for c in &fixture.cells {
        let run_id = &run_ids.iter().find(|(t, _)| t == &c.target).expect("run").1;
        let dims: Vec<Value> = c
            .dimensions
            .iter()
            .map(|(k, v)| json!({ "key": k, "value": v, "weight": 1.0 }))
            .collect();
        let score: Score = serde_json::from_value(json!({
            "project_id": PROJECT,
            "rubric": format!("issue-triage:{}#case{}", c.target, c.case_index),
            "kind": "compare_cell", "rubric_id": rubric.id, "run_id": run_id,
            "case_index": c.case_index, "value": c.overall, "max": 1.0, "pass": c.judge_pass,
            "reasoning": "the judge's own words, which a blind labeler must not see",
            "detail": { "dimensions": dims, "candidate": { "text": c.output } },
            "scored_by": fixture.judge, "created_at": now,
        }))
        .expect("score");
        store.insert_score(&score).expect("score row");
        score_ids.push(score.id);
    }
    Lab {
        fixture,
        benchmark_id: bench.id,
        rubric_id: rubric.id,
        matrix_id: matrix.id,
        score_ids,
    }
}

/// Label the given verdicts by the fixture's human rule, straight into the store.
pub(crate) fn label(store: &SqliteStore, lab: &Lab, score_ids: &[&str]) {
    for id in score_ids {
        let pass = lab.human_pass(id);
        store
            .insert_label(&Label {
                id: new_id(),
                project_id: PROJECT.into(),
                subject: LabelSubject::Score(id.to_string()),
                rubric_id: Some(lab.rubric_id.clone()),
                value: if pass { 1.0 } else { 0.0 },
                pass: Some(pass),
                dimensions: Vec::new(),
                labeler: "maintainers".into(),
                note: None,
                session_id: None,
                created_at: Timestamp::now(),
            })
            .expect("label row");
    }
}

/// Label every cell of the recording.
pub(crate) fn label_all(store: &SqliteStore, lab: &Lab) {
    let ids: Vec<&str> = lab.score_ids.iter().map(String::as_str).collect();
    label(store, lab, &ids);
}

/// One request against the wired router with `token` (or none).
pub(crate) async fn call(
    app: &Router,
    token: Option<&str>,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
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

/// [`call`] with the admin key.
pub(crate) async fn admin(
    app: &Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(app, Some(ADMIN), method, uri, body).await
}
