//! Conformance for the evidence reads of the use-case registry: which benchmarks certify a use
//! case, and the newest *finished* run among them.
//!
//! The property worth pinning is the absence: a use case nobody benchmarked, or whose only runs are
//! still in flight, must come back as *no row* so the coverage report can say "no evidence" - never
//! as a stale or foreign row dressed up as coverage.

use lighttrack_core::time::{Duration, Timestamp};
use serde_json::json;

use lighttrack_core::{new_id, Benchmark, BenchmarkRun};

use crate::{Result, Store};

fn bench(pid: &str, name: &str, use_case: Option<&str>) -> Benchmark {
    Benchmark {
        id: new_id(),
        project_id: pid.to_string(),
        name: name.to_string(),
        rubric: "is it right".into(),
        judge_model: "haiku".into(),
        target: json!([{ "provider": "anthropic", "model": "opus", "effort": "xhigh" }]),
        dataset_ref: None,
        rubric_id: None,
        dataset: vec![],
        baseline_score: None,
        use_case: use_case.map(str::to_string),
        created_at: Timestamp::now(),
    }
}

fn run(bench_id: &str, age_days: i64, status: &str) -> BenchmarkRun {
    BenchmarkRun {
        id: new_id(),
        benchmark_id: bench_id.to_string(),
        started_at: Timestamp::now() - Duration::days(age_days),
        finished_at: None,
        n_cases: 3,
        mean_score: Some(0.9),
        pass_rate: Some(1.0),
        cost_usd: 0.0,
        status: status.to_string(),
        p50_latency_ms: None,
        p95_latency_ms: None,
        total_tokens: None,
        report: json!({ "mode": "compare", "provider": "anthropic", "model": "opus", "effort": "xhigh" }),
    }
}

pub(super) fn use_case_evidence(store: &dyn Store, pid: &str) -> Result<()> {
    let tag = &new_id()[..8];
    let (certified, in_flight, bare) = (
        format!("ev.cert.{tag}"),
        format!("ev.fly.{tag}"),
        format!("ev.bare.{tag}"),
    );

    let old = bench(pid, "older", Some(&certified));
    let newer = bench(pid, "newer", Some(&certified));
    let uncertified = bench(pid, "certifies nothing", None);
    let flying = bench(pid, "only in flight", Some(&in_flight));
    for b in [&old, &newer, &uncertified, &flying] {
        store.create_benchmark(b)?;
    }
    assert_eq!(
        store
            .get_benchmark(crate::Scope::Operator, &newer.id)?
            .expect("stored")
            .use_case
            .as_deref(),
        Some(certified.as_str()),
        "a benchmark's use_case must round-trip"
    );
    assert_eq!(
        store
            .get_benchmark(crate::Scope::Operator, &uncertified.id)?
            .expect("stored")
            .use_case,
        None
    );

    let covering: Vec<String> = store
        .list_benchmarks_for_use_case(pid, &certified)?
        .into_iter()
        .map(|b| b.id)
        .collect();
    assert_eq!(covering.len(), 2, "exactly the two covering benchmarks");
    assert!(covering.contains(&old.id) && covering.contains(&newer.id));
    assert!(store.list_benchmarks_for_use_case(pid, &bare)?.is_empty());

    let newest = run(&newer.id, 1, "regressed");
    for r in [
        run(&old.id, 20, "passed"),
        newest.clone(),
        // Newer than everything, but unfinished: certifies nothing.
        run(&newer.id, 0, "running"),
        run(&newer.id, 0, "cancelled"),
        run(&flying.id, 0, "running"),
        run(&uncertified.id, 0, "passed"),
    ] {
        store.create_benchmark_run(&r)?;
    }
    // Another project's newer run under the same key must never read as this project's evidence.
    let other_pid = format!("{pid}-other");
    let foreign = bench(&other_pid, "foreign", Some(&certified));
    store.create_benchmark(&foreign)?;
    store.create_benchmark_run(&run(&foreign.id, 0, "passed"))?;

    let evidence = store.use_case_evidence(pid)?;
    let row = evidence
        .iter()
        .find(|e| e.use_case == certified)
        .expect("a use case with a finished run has evidence");
    assert_eq!(row.run.id, newest.id, "the newest finished run wins");
    assert_eq!(row.benchmark_id, newer.id);
    assert_eq!(row.benchmark_name, "newer");
    assert_eq!(row.run.status, "regressed");
    assert_eq!(
        row.run.report["effort"], "xhigh",
        "the report must come back whole"
    );
    assert!(
        !evidence.iter().any(|e| e.use_case == in_flight),
        "a use case with only in-flight runs has no evidence"
    );
    assert!(!evidence.iter().any(|e| e.use_case == bare));
    assert!(
        evidence.iter().all(|e| e.benchmark_id != foreign.id),
        "no cross-project evidence"
    );
    Ok(())
}
