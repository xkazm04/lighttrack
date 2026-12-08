//! `run_compare` end to end, offline: one loopback HTTP stub plays the LightTrack API *and* two
//! HTTP-kind targets, so the annotator call sites inside the run are reached by the real code path
//! instead of every test calling `annotate_*` directly.

use std::sync::Arc;

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::{Benchmark, BenchmarkCase};
use lighttrack_engine::EngineConfig;

use super::params::CompareParams;
use super::run::{compare_matrix, Outcome};
use super::stub::{serve, Posts};
use crate::cli::Cli;
use crate::runctl::RunControl;
use crate::targets::ResolvedTarget;

#[test]
fn run_compare_reaches_the_tier_frontier_and_discrimination_annotators() {
    let posts: Posts = Arc::default();
    let base = serve(posts.clone());
    let cli = Cli::parse_from(["lt-runner", "--base", &base, "serve"]);
    let http = crate::http::client().expect("client");
    let bench: Benchmark = serde_json::from_value(json!({
        "id": "bid", "project_id": "p", "name": "offline", "rubric": "r",
        "judge_model": "haiku", "rubric_id": "rub",
    }))
    .expect("benchmark");
    let cases: Vec<BenchmarkCase> = ["easy a", "easy b", "easy c", "hard a", "hard b", "hard c"]
        .iter()
        .map(|i| {
            serde_json::from_value(json!({
                "input": i, "expected": "ok", "difficulty": i.split(' ').next().unwrap(),
            }))
            .expect("case")
        })
        .collect();
    let targets: Vec<ResolvedTarget> = ["strong", "weak"]
        .iter()
        .map(|n| {
            ResolvedTarget::literal(
                serde_json::from_value(json!({
                    "provider": "http", "model": n,
                    "kind": { "type": "http", "url": format!("{base}/t/{n}") },
                }))
                .expect("target"),
            )
        })
        .collect();
    let ctl = RunControl::inert();
    let engine = EngineConfig::default();
    let outcome = compare_matrix(&CompareParams {
        cli: &cli,
        http: &http,
        engine: &engine,
        bench: &bench,
        cases: &cases,
        targets: &targets,
        samples: 1,
        gen_samples: 1,
        pairwise: false,
        jobs: 2,
        report_extra: None,
        ctl: &ctl,
    })
    .expect("compare run");
    let Outcome::Done(done) = outcome else {
        panic!("the run was refused before spending");
    };

    // Cross-target annotators, on the summary the operator is shown.
    let s = &done.summary;
    assert_eq!(s["targets"].as_array().map(Vec::len), Some(2), "{s}");
    assert!(
        s["frontier"]["non_dominated"].as_array().is_some(),
        "the frontier annotation is missing: {s}"
    );
    assert!(s["recommendation"].is_object(), "{s}");
    let tiers = s["tier_discrimination"]["tiers"]
        .as_array()
        .expect("tier_discrimination");
    assert!(tiers.len() >= 2, "easy and hard both reported: {s}");

    // Per-target annotator, on the run reports that were POSTed.
    let posted = posts.lock().unwrap();
    let runs: Vec<&Value> = posted
        .iter()
        .filter(|(p, _)| p == "/v1/benchmark-runs")
        .map(|(_, b)| &b["report"])
        .collect();
    assert_eq!(runs.len(), 2, "one run per target");
    for r in &runs {
        assert!(r["tiers"].as_array().is_some_and(|t| t.len() == 2), "{r}");
    }
    let weak = runs
        .iter()
        .find(|r| r["target"] == "http/weak")
        .expect("weak run");
    let hard = weak["tiers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["tier"] == "hard")
        .unwrap();
    assert_eq!(hard["mean"], json!(0.0), "weak fails the hard tier: {weak}");
    assert_eq!(
        posted.iter().filter(|(p, _)| p == "/v1/scores").count(),
        12,
        "every judged cell posts its verdict"
    );
}
