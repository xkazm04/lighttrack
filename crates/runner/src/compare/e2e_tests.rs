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
use crate::runctl::{MatrixOutcome, RunControl};
use crate::targets::ResolvedTarget;

/// The offline benchmark: six graded cases over two HTTP targets served by the stub at `base`.
fn fixture(base: &str) -> (Benchmark, Vec<BenchmarkCase>, Vec<ResolvedTarget>) {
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
    (bench, cases, targets)
}

/// Run the fixture end to end against a fresh stub; returns what was POSTed, and the outcome.
fn run_offline(store_answers: bool, ctl: &RunControl) -> (Posts, Outcome) {
    let posts: Posts = Arc::default();
    let base = serve(posts.clone());
    let outcome = run_against(&base, store_answers, ctl);
    (posts, outcome)
}

/// One run of the fixture against the stub already serving at `base`.
fn run_against(base: &str, store_answers: bool, ctl: &RunControl) -> Outcome {
    let base = base.to_string();
    let cli = Cli::parse_from(["lt-runner", "--base", &base, "serve"]);
    let http = crate::http::client().expect("client");
    let (bench, cases, targets) = fixture(&base);
    let engine = EngineConfig::default();
    compare_matrix(&CompareParams {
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
        ctl,
        store_answers,
    })
    .expect("compare run")
}

fn posted_scores(posts: &Posts) -> Vec<Value> {
    let posted = posts.lock().unwrap();
    posted
        .iter()
        .filter(|(p, _)| p == "/v1/scores")
        .map(|(_, b)| b.clone())
        .collect()
}

#[test]
fn each_compare_cell_score_keeps_the_answer_it_judged() {
    let (posts, _) = run_offline(true, &RunControl::inert());
    let scores = posted_scores(&posts);
    assert_eq!(scores.len(), 12);
    for s in &scores {
        let text = s["detail"]["candidate"]["text"].as_str();
        // The stub's targets answer the reference ("ok") or miss it ("nope"), and a low score must
        // sit beside the miss that earned it.
        let want = if s["value"] == json!(1.0) {
            "ok"
        } else {
            "nope"
        };
        assert_eq!(text, Some(want), "{s}");
        assert!(s["detail"]["candidate"].get("truncated").is_none(), "{s}");
    }
}

fn posted_runs(posts: &Posts) -> Vec<Value> {
    let posted = posts.lock().unwrap();
    posted
        .iter()
        .filter(|(p, _)| p == "/v1/benchmark-runs")
        .map(|(_, b)| b.clone())
        .collect()
}

/// A run with no previous run has no paired test, so nothing to size; the next run of the same
/// benchmark pairs with it and says what drop it could have seen.
#[test]
fn a_paired_run_reports_its_power_and_a_first_run_does_not() {
    let posts: Posts = Arc::default();
    let base = serve(posts.clone());
    let ctl = RunControl::inert();
    run_against(&base, true, &ctl);
    let first = posted_runs(&posts);
    assert_eq!(first.len(), 2);
    for r in &first {
        let sig = &r["report"]["significance"];
        assert!(sig.get("power").is_none(), "no baseline, no power: {sig}");
    }
    run_against(&base, true, &ctl);
    let all = posted_runs(&posts);
    assert_eq!(all.len(), 4);
    for r in &all[2..] {
        let sig = &r["report"]["significance"];
        assert_eq!(sig["method"], json!("paired-z"), "{sig}");
        let power = &sig["power"];
        assert_eq!(power["paired_cases"], json!(6), "{sig}");
        assert_eq!(power["power"], json!(0.8));
        assert_eq!(
            power["alpha_per_comparison"], sig["alpha_per_comparison"],
            "the α the verdict used"
        );
        // The stub's targets answer identically run to run: no spread, so nothing to plan for.
        assert_eq!(power["detectable_drop"], json!(0.0), "{sig}");
        assert!(power.get("cases_for").is_none(), "{sig}");
    }
}

#[test]
fn no_store_answers_omits_the_candidate_from_every_score() {
    let (posts, _) = run_offline(false, &RunControl::inert());
    let scores = posted_scores(&posts);
    assert_eq!(scores.len(), 12);
    for s in &scores {
        assert!(s["detail"].get("candidate").is_none(), "{s}");
    }
}

#[test]
fn run_compare_reaches_the_tier_frontier_and_discrimination_annotators() {
    let ctl = RunControl::inert();
    let (posts, outcome) = run_offline(true, &ctl);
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

    // The matrix-level verdict is POSTed once, after every target's run, and is the same summary the
    // operator was shown — so the frontier and recommendation outlive the console.
    let matrices: Vec<&Value> = posted
        .iter()
        .filter(|(p, _)| p == "/v1/benchmarks/bid/matrices")
        .map(|(_, b)| b)
        .collect();
    assert_eq!(matrices.len(), 1, "one matrix verdict per comparison");
    let m = matrices[0];
    assert_eq!(
        m["summary"], done.summary,
        "stored verbatim, not re-derived"
    );
    assert!(m["summary"]["recommendation"].is_object(), "{m}");
    assert!(m["summary"]["frontier"]["non_dominated"].is_array(), "{m}");
    assert!(m["summary"]["tier_discrimination"].is_object(), "{m}");
    assert_eq!(m["status"], done.status.as_str());
    assert_eq!(m["n_cases"], 6);
    let posted_run_ids: Vec<&Value> = posted
        .iter()
        .filter(|(p, _)| p == "/v1/benchmark-runs")
        .map(|(_, b)| &b["id"])
        .collect();
    let named: Vec<&Value> = m["run_ids"].as_array().unwrap().iter().collect();
    assert_eq!(
        named, posted_run_ids,
        "the matrix names exactly the runs that landed"
    );
    // …and a queued run's job result can name it.
    assert_eq!(
        ctl.matrix(),
        Some(MatrixOutcome::Stored(m["id"].as_str().unwrap().to_string()))
    );
}

#[test]
fn a_matrix_verdict_that_could_not_be_stored_is_reported_not_swallowed() {
    // Nothing listens on the discard port, so the matrix post fails; the persist step is exercised
    // directly because a dead API would fail the whole run long before the summary.
    let dead = Cli::parse_from(["lt-runner", "--base", "http://127.0.0.1:9", "serve"]);
    let http = crate::http::client().expect("client");
    let bench: Benchmark = serde_json::from_value(json!({
        "id": "bid", "project_id": "p", "name": "offline", "rubric": "r", "judge_model": "haiku",
    }))
    .expect("benchmark");
    let ctl = RunControl::inert();
    let engine = EngineConfig::default();
    let p = CompareParams {
        cli: &dead,
        http: &http,
        engine: &engine,
        bench: &bench,
        cases: &[],
        targets: &[],
        samples: 1,
        gen_samples: 1,
        pairwise: false,
        jobs: 1,
        report_extra: None,
        ctl: &ctl,
        store_answers: true,
    };
    let mx = super::matrix::MatrixAcc {
        rows: vec![],
        statuses: vec![],
        per_target: vec![],
        all_price_warnings: Default::default(),
        any_skipped: false,
        ladder: vec![],
        run_ids: vec![],
    };
    super::persist::persist_matrix(&p, "m1", &mx, "passed", &json!({}));
    assert!(
        matches!(ctl.matrix(), Some(MatrixOutcome::NotStored(_))),
        "{:?}",
        ctl.matrix()
    );
}
