//! The promotion door and `/gate` must agree about when a baseline can be compared against.

use crate::benchmarks::decide_gate;
use crate::prompts_gate::{comparability_refusal, version_scored_run_ref};
use lighttrack_core::{Benchmark, BenchmarkRun};
use serde_json::{json, Value};

fn bench(judge: &str) -> Benchmark {
    serde_json::from_value(json!({
        "name": "b", "rubric": "r", "judge_model": judge, "baseline_score": 0.8,
    }))
    .unwrap()
}

fn run(report: Value) -> BenchmarkRun {
    serde_json::from_value(json!({
        "id": "run-1", "benchmark_id": "b", "started_at": "2026-01-01T00:00:00.000000000Z",
        "finished_at": "2026-01-01T00:01:00.000000000Z",
        "n_cases": 5, "mean_score": 0.95, "status": "passed", "report": report,
    }))
    .unwrap()
}

#[test]
fn promote_refuses_where_gate_says_no_baseline() {
    let cases = [
        (
            json!({"dataset_frozen": false, "dataset_version": 3}),
            "haiku",
            "UNFROZEN",
        ),
        (json!({"judge_model": "opus"}), "haiku", "judge 'opus'"),
    ];
    for (report, judge, needle) in cases {
        let (b, runs) = (bench(judge), vec![run(report)]);
        let g = serde_json::to_value(decide_gate(&runs, &b, None)).unwrap();
        assert_eq!(g["status"], "no_baseline", "{g}");
        let scored = version_scored_run_ref(&runs, "p", 1);
        let why = comparability_refusal(scored, &b, false).expect("promote must not Allow");
        assert!(why.contains(needle), "names the condition: {why}");
        // The same sentence /gate reports, so the two doors cannot describe different conditions.
        assert!(why.contains(g["caveat"].as_str().unwrap()), "{why}");
        assert!(
            comparability_refusal(scored, &b, true).is_none(),
            "force overrides"
        );
    }
}

#[test]
fn promote_allows_where_gate_has_a_verdict() {
    let (b, runs) = (bench("haiku"), vec![run(json!({"dataset_frozen": true}))]);
    let g = serde_json::to_value(decide_gate(&runs, &b, None)).unwrap();
    assert_eq!(g["status"], "pass");
    assert!(comparability_refusal(runs.first(), &b, false).is_none());
}
