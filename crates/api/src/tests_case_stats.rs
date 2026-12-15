//! `GET /v1/benchmarks/{id}/case-stats` through the wired router (track residue, R3).
//!
//! The Lab #1 recording is replayed here as what it was — one comparison run, four targets, 36
//! cases — with the judge's verdicts as the run's scores and the maintainers' triage as derived
//! labels on the same events. The classes are therefore the **judge's** view of the suite, and
//! `judge_check` is where the outcome labels say that view is wrong.

use axum::http::StatusCode;
use lighttrack_core::time::Timestamp;
use serde_json::{json, Value};

use lighttrack_core::{new_id, Benchmark};
use lighttrack_store::Store;

use crate::tests_ingest::make_key;
use crate::tests_lab_fixture::{call, fixture, ok, seed_lab, Lab, ADMIN, LAB_RUBRIC};

/// One benchmark, one finished run per target, one `compare_cell` score per (issue, target)
/// carrying the event it judged. Returns the benchmark id.
async fn record_lab_runs(lab: &Lab) -> String {
    let bench = Benchmark {
        id: new_id(),
        project_id: lab.project.clone(),
        name: "issue-triage".into(),
        rubric: "triage".into(),
        judge_model: lab.judge.clone(),
        target: json!([]),
        dataset_ref: None,
        rubric_id: Some(LAB_RUBRIC.into()),
        dataset: Vec::new(),
        baseline_score: None,
        use_case: None,
        created_at: Timestamp::now(),
    };
    lab.store.create_benchmark(&bench).expect("benchmark");

    let (case, rec) = (fixture("case.json"), fixture("recording.json"));
    let items = case["items"].as_array().expect("items");
    let mut run_of: std::collections::BTreeMap<String, String> = Default::default();
    for t in rec["targets"].as_array().expect("targets") {
        let target = t["id"].as_str().expect("target id");
        let run = ok(
            &lab.app,
            "POST",
            "/v1/benchmark-runs",
            ADMIN,
            json!({
                "benchmark_id": bench.id, "n_cases": items.len(), "status": "passed",
                "finished_at": "2026-12-01T10:00:00.000000000Z",
                "report": { "mode": "compare", "target": target, "judge_model": lab.judge,
                            "rubric_id": LAB_RUBRIC, "cases_planned": items.len() },
            }),
        )
        .await;
        run_of.insert(
            target.to_string(),
            run["id"].as_str().expect("run id").to_string(),
        );
    }
    for r in rec["results"].as_array().expect("results") {
        let (item, target) = (
            r["item"].as_str().expect("item"),
            r["target"].as_str().expect("target"),
        );
        let event = lab
            .events
            .iter()
            .find(|e| e.item == item && e.target == target)
            .expect("the seeded event");
        let index = items.iter().position(|i| i["id"] == item).expect("item") + 1;
        ok(
            &lab.app,
            "POST",
            "/v1/scores",
            ADMIN,
            json!({
                "project_id": lab.project, "event_id": event.id, "run_id": run_of[target],
                "case_index": index, "rubric": format!("issue-triage:{target}#case{index}"),
                "rubric_id": LAB_RUBRIC, "kind": "compare_cell",
                "value": r["verdict"]["overall"], "max": 1.0, "pass": r["verdict"]["pass"],
                "scored_by": lab.judge,
            }),
        )
        .await;
    }
    bench.id
}

fn count(v: &Value, key: &str) -> u64 {
    v["counts"][key].as_u64().unwrap_or(u64::MAX)
}

/// The judge calls 22 of the 36 cases saturated. Outcome labels contradict it on 8 of those, so
/// 14 are candidates to retire — and the 8 are exactly the cases a retire-by-judge would have
/// thrown away while the judge was wrong about them.
#[tokio::test]
async fn the_lab_run_is_classed_by_the_judge_and_checked_by_the_outcome_labels() {
    let (lab, _) = seed_lab("triage-stats").await;
    let bench = record_lab_runs(&lab).await;
    let uri = format!("/v1/benchmarks/{bench}/case-stats");

    // The project's default key is ingest + read: a read key is enough.
    let (status, v) = call(&lab.app, "GET", &uri, &lab.key, None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["benchmark_id"], bench.as_str());
    assert_eq!(v["label_source"], "any");
    assert_eq!(v["runs"].as_array().map(Vec::len), Some(4));
    assert_eq!(v["targets"].as_array().map(Vec::len), Some(4));
    assert_eq!(v["cases"].as_array().map(Vec::len), Some(36));
    assert_eq!(
        (
            count(&v, "separating"),
            count(&v, "hard"),
            count(&v, "saturated")
        ),
        (13, 1, 22),
        "{}",
        v["counts"]
    );
    assert_eq!(count(&v, "unclassified"), 0);
    assert_eq!(count(&v, "judge_check"), 19);

    let cases = v["cases"].as_array().expect("cases");
    let saturated_checked = cases
        .iter()
        .filter(|c| c["class"] == "saturated" && c["judge_check"] == true)
        .count();
    assert_eq!(saturated_checked, 8);
    let flagged = cases
        .iter()
        .find(|c| c["judge_check"] == true)
        .expect("one");
    assert_eq!(
        flagged["judge_check_sources"],
        json!(["outcome:github-labels@v1"])
    );

    // Nobody entered a label by hand, so a human-only reading has nothing to contradict with —
    // and the classes, which come from the run alone, do not move.
    let (_, human) = call(
        &lab.app,
        "GET",
        &format!("{uri}?label_source=human"),
        &lab.key,
        None,
    )
    .await;
    assert_eq!(human["label_source"], "human");
    assert_eq!(count(&human, "judge_check"), 0);
    assert_eq!(count(&human, "saturated"), 22);

    let (_, named) = call(
        &lab.app,
        "GET",
        &format!("{uri}?label_source=outcome:github-labels"),
        &lab.key,
        None,
    )
    .await;
    assert_eq!(count(&named, "judge_check"), 19);
}

#[tokio::test]
async fn the_route_is_scoped_and_validates_its_arguments() {
    let (lab, _) = seed_lab("triage-scope").await;
    let bench = record_lab_runs(&lab).await;
    let uri = format!("/v1/benchmarks/{bench}/case-stats");

    // Another tenant's benchmark is not found, never forbidden.
    let stranger = make_key(&lab.store, "someone-else");
    let (status, _) = call(&lab.app, "GET", &uri, &stranger, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    for bad in ["?runs=0", "?runs=51", "?label_source=outcome:"] {
        let (status, v) = call(&lab.app, "GET", &format!("{uri}{bad}"), &lab.key, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {v}");
    }
}

/// A run scored by another judge is not folded, and the response says so instead of quietly
/// answering from fewer runs.
#[tokio::test]
async fn a_run_under_another_instrument_is_counted_as_excluded() {
    let (lab, _) = seed_lab("triage-excluded").await;
    let bench = record_lab_runs(&lab).await;
    ok(
        &lab.app,
        "POST",
        "/v1/benchmark-runs",
        ADMIN,
        json!({
            "benchmark_id": bench, "n_cases": 36, "status": "passed",
            "finished_at": "2026-12-02T10:00:00.000000000Z",
            "report": { "mode": "compare", "target": "claude/opus@low", "judge_model": "someone/else" },
        }),
    )
    .await;
    let (_, v) = call(
        &lab.app,
        "GET",
        &format!("/v1/benchmarks/{bench}/case-stats"),
        &lab.key,
        None,
    )
    .await;
    assert_eq!(v["excluded"]["instrument_moved"], 1, "{v}");
    assert_eq!(v["runs"].as_array().map(Vec::len), Some(4));
    assert_eq!(count(&v, "saturated"), 22);
}
