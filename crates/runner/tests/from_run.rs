//! `lt-runner spec check --from-run` as a user runs it: the real binary, the checked-in petstore
//! spec, and a loopback API that serves one finished run in the API's own shapes. No model is ever
//! asked, and a run that is not this spec's is refused.

mod stub;

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{json, Value};

const RUN: &str = "run-7";

/// What a model answered on three petstore cases: one sends an argument no case mentions, one
/// repeats the synthesised answer, one failed.
fn scores() -> Value {
    let score = |case: u32, pass: bool, calls: Value| {
        let text = json!({ "tool_calls": calls, "content": "Here you go." }).to_string();
        json!({
            "id": format!("s{case}"), "project_id": "petstore", "rubric": "petstore-tools:m#case",
            "kind": "compare_cell", "value": 1.0, "max": 1.0, "pass": pass, "run_id": RUN,
            "case_index": case, "scored_by": "none/none", "created_at": "2026-12-15T00:00:00Z",
            "detail": { "candidate": { "text": text } },
        })
    };
    let find = "petstore_find_pets";
    json!([
        score(
            1,
            true,
            json!([{ "name": find, "arguments": { "status": "available", "limit": 50 } }])
        ),
        score(
            2,
            true,
            json!([{ "name": find, "arguments": { "status": "sold" } }])
        ),
        score(3, false, json!([{ "name": find, "arguments": {} }])),
    ])
}

fn api(bench_name: &'static str) -> (String, stub::Log) {
    stub::serve(move |r| {
        let path = r.path.split('?').next().unwrap_or_default();
        match path {
            "/v1/scores" if r.path.ends_with("?run=run-7") => Some(scores()),
            "/v1/scores" => Some(json!([])),
            "/v1/projects/petstore/benchmarks" => Some(json!([{
                "id": "b1", "project_id": "petstore", "name": bench_name, "rubric": "",
                "judge_model": "none", "created_at": "2026-12-14T00:00:00Z", "dataset": [],
            }])),
            "/v1/benchmarks/b1/runs" => Some(json!([{
                "id": RUN, "benchmark_id": "b1", "started_at": "2026-12-15T00:00:00Z",
                "report": { "cases": [
                    { "case": 1, "id": "pet-001" }, { "case": 2, "id": "pet-002" },
                    { "case": 3, "id": "pet-003" },
                ] },
            }])),
            _ => None,
        }
    })
}

fn check(base: &str, run: &str, tag: &str) -> (Output, Value) {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mcp");
    let report = std::env::temp_dir().join(format!("lt-from-run-{tag}-{}", std::process::id()));
    let out = Command::new(env!("CARGO_BIN_EXE_lt-runner"))
        .current_dir(std::env::temp_dir())
        .env_remove("LIGHTTRACK_KEY")
        .env("OPENAI_API_KEY", "test-key-not-real")
        .env("LIGHTTRACK_OPENAI_BASE", base)
        .args(["--base", base, "spec", "check", "--from-run", run, "--spec"])
        .arg(fixtures.join("lighttrack.petstore.yml"))
        .arg("--report")
        .arg(&report)
        .output()
        .expect("spawn lt-runner");
    let r = std::fs::read_to_string(&report)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let _ = std::fs::remove_file(&report);
    (out, r)
}

#[test]
fn a_runs_passing_answers_are_broken_beside_the_synthesised_ones_with_no_model_call() {
    let (base, log) = api("petstore-tools");
    let (out, r) = check(&base, RUN, "ok");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{stderr}");
    let f = &r["mutation"]["from_run"];
    assert_eq!(f["runs"], json!([RUN]));
    assert_eq!(
        (&f["answers"], &f["duplicates"]),
        (&json!(1), &json!(1)),
        "{f}"
    );
    assert_eq!(f["skipped"], json!({ "did not pass in the run": 1 }));
    let unchecked = json!([{ "arg": "petstore_find_pets.limit", "cases": ["pet-001"] }]);
    assert_eq!(f["unchecked"], unchecked, "{f}");
    let swap = &f["by_operator"]["arg_perturb"];
    assert_eq!((&swap["n"], &swap["killed"]), (&json!(1), &json!(1)), "{f}");
    // The synthesised tally is the one a check without the flag reports.
    assert!(r["mutation"]["by_operator"]["tool_swap"]["n"].as_u64() > Some(1));
    assert!(
        stdout.contains("unchecked petstore_find_pets.limit"),
        "{stdout}"
    );
    let log = log.lock().unwrap();
    assert!(
        log.iter()
            .all(|r| r.method == "GET" && r.body.is_null() && r.path.starts_with("/v1/")),
        "only reads of the LightTrack API: {log:?}"
    );
}

#[test]
fn a_run_of_another_benchmark_or_none_at_all_is_refused_by_name() {
    let (base, _) = api("another-suite");
    let (out, _) = check(&base, RUN, "other");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("not a run of 'petstore-tools'"), "{err}");
    let (out, _) = check(&base, "run-nope", "none");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("run run-nope has no case results"), "{err}");
}
