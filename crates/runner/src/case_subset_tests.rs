//! `bench --cases` end to end against the stub API: what a targeted re-run asks the target, what
//! it records, what `--gate` answers, and that no later run is read against it.

use anyhow::Result;
use serde_json::{json, Value};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_engine::EngineConfig;

use crate::bench_cmd::{run, BenchArgs};
use crate::mine::tests_api::{cli, gate, scratch, spec_text, start};

/// `lt-runner bench --benchmark <id> [--cases <sel>] --gate --report <file>` against the stub.
fn bench_by_id(base: &str, id: &str, cases: Option<&str>, report: &str) -> Result<(i32, Value)> {
    let _env = EnvGuard::lock();
    let cli = cli(base);
    let http = crate::http::client().expect("client");
    let engine = EngineConfig {
        model: cli.model.clone(),
        ..EngineConfig::default()
    };
    let _ = std::fs::remove_file(report);
    let code = run(
        &cli,
        &http,
        &engine,
        &BenchArgs {
            benchmark: Some(id),
            spec: None,
            samples: 1,
            gen_samples: 1,
            batch: 1,
            heal: false,
            gate: true,
            pairwise: false,
            baseline: None,
            write_baseline: None,
            report: Some(report),
            report_md: None,
            project: None,
            store_answers: false,
            cases,
        },
    )?;
    let text = std::fs::read_to_string(report).unwrap_or_else(|_| "null".into());
    Ok((code, serde_json::from_str(&text).expect("report json")))
}

/// A spec of eight cases against the stub's echo target; the third carries an id, so a selector
/// may name it either way.
fn eight_case_spec(base: &str, dir: &std::path::Path) -> String {
    let mut cases = String::from("cases:\n");
    for i in 1..=8 {
        let id = if i == 3 { "id: third, " } else { "" };
        cases.push_str(&format!("  - {{ {id}input: \"q{i}\", expected: a{i} }}\n"));
    }
    let spec = dir.join("lighttrack.yml");
    std::fs::write(&spec, spec_text(base, &cases)).expect("write spec");
    spec.to_str().expect("path").to_string()
}

/// The queued path: `cases` on a `bench_run` job reaches the same run a `--cases` flag does.
#[test]
fn a_queued_job_with_cases_runs_only_those_cases() {
    let (api, base) = start();
    let dir = scratch("cases-queue");
    gate(&base, &eight_case_spec(&base, &dir), None, None);
    let id = api.benchmarks.lock().unwrap()[0]["id"].clone();
    let asked_before = api.asked.lock().unwrap().len();

    let _env = EnvGuard::lock();
    let cli = cli(&base);
    let now = "2026-12-14T00:00:00.000000000Z";
    let job: lighttrack_core::Job = serde_json::from_value(json!({
        "id": "j1", "type": "bench_run", "status": "running", "attempts": 1, "max_attempts": 3,
        "payload": { "benchmark_id": id, "cases": [7, 3] },
        "created_at": now, "updated_at": now,
    }))
    .expect("job");
    let result = crate::dispatch::process_job(
        &cli,
        &crate::http::client().expect("client"),
        &EngineConfig::default(),
        &job,
        &crate::runctl::RunControl::inert(),
    )
    .expect("the job runs");
    assert_eq!(result["status"], json!("partial"), "{result}");
    assert_eq!(result["partial"], json!(true));
    assert_eq!(result["cancelled"], json!(false));

    let asked = api.asked.lock().unwrap().clone();
    assert_eq!(asked[asked_before..], ["q3".to_string(), "q7".to_string()]);
    let run = api
        .runs
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("a run was posted");
    assert_eq!(run["report"]["cases_run"], json!([3, 7]));
    assert_eq!(run["status"], json!("partial"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_targeted_rerun_runs_only_its_cases_is_partial_and_is_never_a_baseline() {
    let (api, base) = start();
    let dir = scratch("cases");
    let spec = eight_case_spec(&base, &dir);
    let report = dir.join("gate.json");
    let report = report.to_str().expect("path");

    // Two whole runs: the first has nothing to pair with, the second pairs with the first.
    gate(&base, &spec, None, None);
    let id = api.benchmarks.lock().unwrap()[0]["id"]
        .as_str()
        .expect("benchmark id")
        .to_string();
    let (code, _) = bench_by_id(&base, &id, None, report).expect("whole run");
    assert_eq!(code, 0, "a whole run against its own history passes");
    let asked_before = api.asked.lock().unwrap().len();
    assert_eq!(asked_before, 16);

    // The targeted re-run: by index and by id, out of order, with a duplicate.
    let (code, r) = bench_by_id(&base, &id, Some("7,third,7"), report).expect("targeted run");
    assert_eq!(code, 4, "a targeted re-run is unverified under --gate: {r}");
    assert_eq!(r["decision"]["verdict"], json!("unverified"), "{r}");
    assert_eq!(r["partial"], json!(true));
    assert_eq!(r["partial_reason"], json!("cases"));
    assert_eq!(r["cases_run"], json!([3, 7]));
    let reason = r["decision"]["reason"].as_str().unwrap_or_default();
    assert!(
        reason.contains("targeted re-run") && reason.contains("never a verdict"),
        "{reason}"
    );

    // Only the two cases were generated — the count of calls the target received.
    let asked = api.asked.lock().unwrap().clone();
    assert_eq!(asked[asked_before..], ["q3".to_string(), "q7".to_string()]);

    let targeted = api
        .runs
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("a run was posted");
    assert_eq!(targeted["status"], json!("partial"), "{targeted}");
    let rep = &targeted["report"];
    assert_eq!(rep["cases_run"], json!([3, 7]));
    assert_eq!(rep["partial_reason"], json!("cases"));
    assert_eq!(rep["partial"], json!(true));
    assert_eq!(rep["unselected_cases"], json!(6));
    assert_eq!(
        rep["cases_planned"],
        json!(8),
        "the case list is still the whole one"
    );
    assert_eq!(rep["budget_halted"], json!(false), "nobody's money ran out");
    assert_eq!(rep["n"], json!(2), "only the two cases were judged: {rep}");
    assert!(
        rep.get("cases_requested").is_none(),
        "the request is not a fact about the run"
    );
    let logged: Vec<u64> = rep["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .filter_map(|c| c["case"].as_u64())
        .collect();
    assert_eq!(
        logged,
        [3, 7],
        "case indexes are the benchmark's, not positions in the subset"
    );

    // The next whole run pairs with the last WHOLE run: all eight cases, none dropped. Had the
    // targeted run been taken as the baseline, the pairing would cover its two.
    let (code, _) = bench_by_id(&base, &id, None, report).expect("whole run after");
    assert_eq!(code, 0);
    let after = api.runs.lock().unwrap().last().cloned().expect("run");
    let sig = &after["report"]["significance"];
    assert_eq!(sig["paired_cases"], json!(8), "{sig}");
    assert_eq!(sig["paired_cases_dropped"], json!(0), "{sig}");
    assert!(after["report"].get("cases_run").is_none());

    // A selector that names no case fails before the target is asked anything.
    let asked_before = api.asked.lock().unwrap().len();
    for (sel, needle) in [
        ("9", "8 case"),
        ("0", "1-based"),
        ("nope", "no case has id"),
    ] {
        let e = bench_by_id(&base, &id, Some(sel), report).expect_err("must refuse");
        assert!(format!("{e:#}").contains(needle), "{sel}: {e:#}");
    }
    assert_eq!(api.asked.lock().unwrap().len(), asked_before);
    std::fs::remove_dir_all(&dir).ok();
}
