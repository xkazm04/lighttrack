use super::*;
use lighttrack_core::time::{Duration, Timestamp};
use serde_json::json;

fn bench() -> Benchmark {
    serde_json::from_value(json!({
        "id": "b1", "project_id": "p", "name": "b", "rubric": "r", "judge_model": "haiku",
    }))
    .expect("benchmark")
}

fn run(id: &str, age_mins: i64, report: Value) -> BenchmarkRun {
    let mut r: BenchmarkRun =
        serde_json::from_value(json!({ "id": id, "benchmark_id": "b1", "report": report }))
            .expect("run");
    r.finished_at = Some(Timestamp::now() - Duration::minutes(age_mins));
    r
}

fn ids(v: &[&BenchmarkRun]) -> Vec<String> {
    v.iter().map(|r| r.id.clone()).collect()
}

/// `runs=N` is per target: a four-target matrix run twice is eight runs, and asking for the
/// last one must fold four of them, not the single newest row.
#[test]
fn the_newest_n_runs_are_taken_per_target() {
    let cmp = |t: &str| json!({ "mode": "compare", "target": t });
    let runs = vec![
        run("a-old", 30, cmp("a")),
        run("b-old", 29, cmp("b")),
        run("a-new", 2, cmp("a")),
        run("b-new", 1, cmp("b")),
    ];
    let (picked, excluded) = select_runs(&runs, &bench(), 1);
    assert_eq!(ids(&picked), vec!["b-new", "a-new"]);
    assert!(excluded.is_empty());
    assert_eq!(select_runs(&runs, &bench(), 2).0.len(), 4);
}

/// Each exclusion is counted under its own name, and a legacy run that pinned nothing stays.
#[test]
fn a_run_over_another_instrument_or_case_list_is_left_out_by_name() {
    let cmp = |extra: Value| {
        let mut v = json!({ "mode": "compare", "target": "a" });
        for (k, x) in extra.as_object().expect("object") {
            v[k] = x.clone();
        }
        v
    };
    let mut unfinished = run("unfinished", 0, cmp(json!({})));
    unfinished.finished_at = None;
    let runs = vec![
        run(
            "ref",
            1,
            cmp(json!({ "dataset_version": 2, "cases_planned": 10 })),
        ),
        run("other-judge", 2, cmp(json!({ "judge_model": "opus" }))),
        run(
            "old-data",
            3,
            cmp(json!({ "dataset_version": 1, "cases_planned": 10 })),
        ),
        run(
            "resized",
            4,
            cmp(json!({ "dataset_version": 2, "cases_planned": 12 })),
        ),
        run("legacy", 5, cmp(json!({}))),
        run("games", 6, json!({ "mode": "pairwise", "target": "a" })),
        unfinished,
    ];
    let (picked, excluded) = select_runs(&runs, &bench(), 10);
    assert_eq!(ids(&picked), vec!["ref", "legacy"]);
    for why in [
        "unfinished",
        "pairwise",
        "instrument_moved",
        "dataset_version",
        "case_count",
    ] {
        assert_eq!(excluded.get(why), Some(&1), "{why}: {excluded:?}");
    }
}

#[test]
fn a_single_target_run_folds_under_one_named_target() {
    assert_eq!(
        target_of(&run("r", 0, json!({ "mode": "simple" }))),
        SINGLE_TARGET
    );
}

/// A case's `id` reaches the fold from the benchmark's own case list, so a proposal and a run
/// report name it the same way once positions have moved.
#[test]
fn a_cell_is_named_by_its_cases_id_when_the_benchmark_gives_it_one() {
    let bench: Benchmark = serde_json::from_value(json!({
        "id": "b1", "project_id": "p", "name": "b", "rubric": "r", "judge_model": "haiku",
        "dataset": [{ "input": "a" }, { "input": "b", "id": "mined-0a1b" }],
    }))
    .expect("benchmark");
    let cell = |case: u32| CaseObservation {
        case,
        case_id: None,
        target: "t".into(),
        pass: true,
        judge_check: None,
    };
    // Case 3 came from a referenced dataset: it has a position and nothing else.
    let mut cells = vec![cell(1), cell(2), cell(3)];
    name_cases(&mut cells, &bench);
    let ids: Vec<Option<&str>> = cells.iter().map(|c| c.case_id.as_deref()).collect();
    assert_eq!(ids, [None, Some("mined-0a1b"), None]);
    assert_eq!(fold(&cells).cases[1].id.as_deref(), Some("mined-0a1b"));
}
