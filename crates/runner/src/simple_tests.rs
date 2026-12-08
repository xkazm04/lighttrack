//! Simple-mode benchmark: one garbage judge verdict must not end the run, and what it cost must
//! reach the run. Driven against a loopback stub standing in for both the API and an OpenAI-shaped
//! judge (the engine's own `LIGHTTRACK_OPENAI_BASE` seam).

use std::sync::Arc;

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_core::{Benchmark, BenchmarkCase};
use lighttrack_engine::EngineConfig;

use crate::bench::run_simple;
use crate::cli::Cli;
use crate::compare::stub::{serve, Posts};
use crate::runctl::RunControl;

fn run(outputs: &[&str]) -> (String, Value) {
    let mut env = EnvGuard::lock();
    let posts: Posts = Arc::default();
    let base = serve(posts.clone());
    env.set("OPENAI_API_KEY", "test-key")
        .set("LIGHTTRACK_OPENAI_BASE", &base);
    let cli = Cli::parse_from(["lt-runner", "--base", &base, "serve"]);
    let http = crate::http::client().expect("client");
    let bench: Benchmark = serde_json::from_value(json!({
        "id": "bid", "project_id": "p", "name": "simple", "rubric": "be correct",
        "judge_model": "openai/judge-x",
    }))
    .expect("benchmark");
    let cases: Vec<BenchmarkCase> = outputs
        .iter()
        .map(|o| serde_json::from_value(json!({ "input": "q", "output": o })).expect("case"))
        .collect();
    let status = run_simple(
        &cli,
        &http,
        &EngineConfig::default(),
        &bench,
        &cases,
        1,
        None,
        &RunControl::inert(),
    )
    .expect("one bad verdict must not end the run");
    let posted = posts.lock().unwrap();
    let run = posted
        .iter()
        .find(|(p, _)| p == "/v1/benchmark-runs")
        .map(|(_, b)| b.clone())
        .expect("the run was posted");
    (status, run)
}

#[test]
fn an_unparseable_verdict_is_counted_and_the_run_continues() {
    let (status, run) = run(&["fine one", "BAD", "fine two"]);
    let report = &run["report"];
    assert_eq!(
        run["n_cases"],
        json!(2),
        "the other two cases are judged: {run}"
    );
    assert_eq!(report["unparseable_cases"], json!(1), "{report}");
    assert_eq!(report["call_failed_cases"], json!(0));
    assert_ne!(status, "cancelled");
}

#[test]
fn the_failed_cases_spend_reaches_the_run_cost() {
    let (_, run) = run(&["fine one", "BAD"]);
    let unscored = &run["report"]["unscored_spend"];
    // $1 per token in the stub's price book: the failed case's calls are a visible dollar figure.
    let tokens =
        unscored["input_tokens"].as_u64().unwrap() + unscored["output_tokens"].as_u64().unwrap();
    assert!(tokens > 0, "the failed case made calls: {unscored}");
    assert_eq!(
        unscored["cost_usd"].as_f64(),
        Some(tokens as f64),
        "{unscored}"
    );
    // 15 tokens for the one good case, plus every token the failed case burned.
    assert_eq!(
        run["cost_usd"].as_f64(),
        Some(15.0 + tokens as f64),
        "{run}"
    );
    assert_eq!(run["total_tokens"].as_u64(), Some(15 + tokens), "{run}");
}

#[test]
fn a_run_where_every_case_lacked_a_verdict_is_not_green() {
    let (status, run) = run(&["BAD", "BAD"]);
    assert_eq!(run["n_cases"], json!(0));
    assert_eq!(run["report"]["unparseable_cases"], json!(2));
    assert!(
        !["passed", "pass"].contains(&status.as_str()),
        "no verdicts at all must never read as a pass: {status}"
    );
}
