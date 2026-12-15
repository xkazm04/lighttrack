//! What a failed generation means for the target's row: refused, exhausted and ill-health are three
//! different facts, and only the last may open the health filter.

use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_core::{Benchmark, BenchmarkCase};
use lighttrack_engine::{EngineConfig, FailureClass, Refusal};

use super::health::{Admit, Latch, TargetHealth, OPEN_AFTER_FAILURES};
use super::params::CompareParams;
use super::run::{compare_matrix, Outcome};
use super::stub::{serve, Posts, SEAT_REFUSAL};
use crate::cli::Cli;
use crate::runctl::RunControl;
use crate::targets::ResolvedTarget;

#[test]
fn refused_and_exhausted_latch_without_striking_the_breaker() {
    let h = TargetHealth::new(2, OPEN_AFTER_FAILURES);
    let refused = FailureClass::Refused(Refusal::EffortUnsupported);
    let spent = FailureClass::Exhausted {
        wait: Some(Duration::from_secs(30)),
    };
    for _ in 0..(OPEN_AFTER_FAILURES * 2) {
        h.record_failure(0, &refused, "no xhigh");
        h.record_failure(1, &spent, "usage limit");
    }
    assert_eq!(
        h.admit(0),
        Admit::Attempt,
        "a refusal is not a breaker strike"
    );
    assert_eq!(h.admit(1), Admit::Attempt);
    assert!(matches!(
        h.latched(0),
        Some(Latch::Refused {
            kind: Refusal::EffortUnsupported,
            ..
        })
    ));
    // First reason wins, and the stated wait survives.
    assert_eq!(
        h.latched(1),
        Some(Latch::Exhausted {
            wait: Some(Duration::from_secs(30)),
            detail: "usage limit".into()
        })
    );
}

#[test]
fn transient_and_terminal_failures_still_strike_the_breaker() {
    let h = TargetHealth::new(2, OPEN_AFTER_FAILURES);
    for _ in 0..OPEN_AFTER_FAILURES {
        h.record_failure(0, &FailureClass::Transient, "timeout");
    }
    assert_eq!(h.admit(0), Admit::Filtered);
    assert!(h.latched(0).is_none());
}

fn report_of<'a>(posts: &'a [(String, Value)], target: &str) -> &'a Value {
    posts
        .iter()
        .filter(|(p, _)| p == "/v1/benchmark-runs")
        .map(|(_, b)| &b["report"])
        .find(|r| r["target"] == target)
        .unwrap_or_else(|| panic!("no run for {target}"))
}

fn run(targets: &[Value]) -> Posts {
    let posts: Posts = Arc::default();
    let base = serve(posts.clone());
    let cli = Cli::parse_from(["lt-runner", "--base", &base, "serve"]);
    let http = crate::http::client().expect("client");
    let bench: Benchmark = serde_json::from_value(json!({
        "id": "bid", "project_id": "p", "name": "classes", "rubric": "r",
        "judge_model": "haiku", "rubric_id": "rub",
    }))
    .expect("benchmark");
    let cases: Vec<BenchmarkCase> = (0..6)
        .map(|i| {
            serde_json::from_value(json!({ "input": format!("easy {i}"), "expected": "ok" }))
                .unwrap()
        })
        .collect();
    let targets: Vec<ResolvedTarget> = targets
        .iter()
        .map(|t| {
            let mut t = t.clone();
            if let Some(path) = t["kind"]["path"].as_str().map(str::to_string) {
                t["kind"] = json!({ "type": "http", "url": format!("{base}{path}") });
            }
            ResolvedTarget::literal(serde_json::from_value(t).expect("target"))
        })
        .collect();
    let ctl = RunControl::inert();
    let engine = EngineConfig::default();
    let out = compare_matrix(&CompareParams {
        cli: &cli,
        http: &http,
        engine: &engine,
        bench: &bench,
        cases: &cases,
        targets: &targets,
        samples: 1,
        gen_samples: 1,
        pairwise: false,
        // Sequential: which cell trips the latch first must not depend on scheduling.
        jobs: 1,
        report_extra: None,
        ctl: &ctl,
        store_answers: true,
    })
    .expect("compare run");
    assert!(matches!(out, Outcome::Done(_)));
    posts
}

fn http(model: &str) -> Value {
    json!({ "provider": "http", "model": model, "kind": { "path": format!("/t/{model}") } })
}

#[test]
fn a_target_with_no_credential_is_refused_on_first_sight_not_health_filtered() {
    let mut env = EnvGuard::lock();
    env.remove("OPENAI_API_KEY");
    let posts = run(&[
        json!({ "provider": "openai", "model": "gpt-5" }),
        http("strong"),
    ]);
    let posts = posts.lock().unwrap();
    let r = report_of(&posts, "openai/gpt-5");
    assert_eq!(r["refused"]["kind"], json!("missing_credential"), "{r}");
    assert_eq!(
        r["errored_cases"],
        json!(1),
        "refused on the FIRST cell, then never retried"
    );
    assert_eq!(r["latched_cases"], json!(5), "{r}");
    assert_eq!(
        r["not_run"],
        json!(0),
        "a configuration that cannot run is not a seat that ran out: {r}"
    );
    assert_eq!(
        r["health_filtered_cases"],
        json!(0),
        "no breaker involved: {r}"
    );
    assert_eq!(r["verdict"], json!("partial"));
    // The healthy target is measured on everything.
    assert_eq!(report_of(&posts, "http/strong")["skipped_cases"], json!(0));
}

#[test]
fn a_spent_seat_is_reported_exhausted_with_the_stated_wait() {
    let posts = run(&[http("limited"), http("strong")]);
    let posts = posts.lock().unwrap();
    let r = report_of(&posts, "http/limited");
    assert_eq!(
        r["exhausted"]["wait_secs"],
        json!(0),
        "the provider's stated wait: {r}"
    );
    assert_eq!(r["health_filtered_cases"], json!(0), "{r}");
    assert_eq!(r["latched_cases"], json!(5), "{r}");
    // Whatever the target's kind: the call that met the limit and the five after it did not run,
    // and none of the six is an errored case or a budget halt.
    assert_eq!(r["not_run"], json!(6), "{r}");
    assert_eq!(r["errored_cases"], json!(0), "{r}");
    assert_eq!(r["skipped_cases"], json!(6), "{r}");
    assert_eq!(r["budget_halted"], json!(false), "{r}");
    assert_eq!(r["verdict"], json!("partial"), "{r}");
    assert!(r.get("refused").is_none());
}

#[test]
fn genuine_ill_health_still_opens_the_health_filter() {
    let posts = run(&[http("garbled"), http("strong")]);
    let posts = posts.lock().unwrap();
    let r = report_of(&posts, "http/garbled");
    assert_eq!(
        r["health_filtered_cases"],
        json!(6 - OPEN_AFTER_FAILURES),
        "{r}"
    );
    assert_eq!(r["latched_cases"], json!(0));
    assert!(r.get("refused").is_none() && r.get("exhausted").is_none());
}

fn hits(posts: &[(String, Value)], model: &str) -> usize {
    let tag = format!("hit /t/{model}");
    posts.iter().filter(|(p, _)| *p == tag).count()
}

/// Lab #1: a seat that will not serve the model was attempted on all 72 cells. It is now refused on
/// the first, and every later cell is counted as latched without a call being made.
#[test]
fn a_seat_refusing_the_model_latches_on_its_first_cell() {
    let posts = run(&[http("unsupported"), http("strong")]);
    let posts = posts.lock().unwrap();
    let r = report_of(&posts, "http/unsupported");
    assert_eq!(r["refused"]["kind"], json!("model_unsupported"), "{r}");
    assert!(
        r["refused"]["detail"]
            .as_str()
            .is_some_and(|d| d.contains(SEAT_REFUSAL)),
        "{r}"
    );
    assert_eq!(r["errored_cases"], json!(1), "{r}");
    assert_eq!(r["latched_cases"], json!(5), "{r}");
    assert_eq!(r["health_filtered_cases"], json!(0), "{r}");
    assert_eq!(hits(&posts, "unsupported"), 1, "one call, not six");
    assert_eq!(hits(&posts, "strong"), 6);
}

/// A single target whose every answer is unparseable opened its breaker, found every breaker open,
/// and was overridden back in on every remaining cell. Terminal failures are not a health
/// hypothesis that more traffic could revise, so the run stops dispatching to it.
#[test]
fn a_lone_target_failing_terminally_is_not_overridden_back_in() {
    let posts = run(&[http("garbled")]);
    let posts = posts.lock().unwrap();
    let r = report_of(&posts, "http/garbled");
    assert_eq!(r["errored_cases"], json!(OPEN_AFTER_FAILURES), "{r}");
    assert_eq!(
        r["health_filtered_cases"],
        json!(6 - OPEN_AFTER_FAILURES),
        "{r}"
    );
    assert_eq!(r["breaker_overrides"], json!(0), "{r}");
    assert_eq!(hits(&posts, "garbled"), OPEN_AFTER_FAILURES as usize);
}

/// The override keeps its purpose for ill health: a lone target whose breaker opened on transient
/// failures is still tried, because only traffic can close a breaker.
#[test]
fn ill_health_on_every_target_still_degrades_to_trying() {
    let h = TargetHealth::new(1, OPEN_AFTER_FAILURES);
    for _ in 0..OPEN_AFTER_FAILURES {
        h.record_failure(0, &FailureClass::Transient, "timeout");
    }
    assert_eq!(h.admit(0), Admit::Override);
    // Terminal from here on: once the streak is all terminal, the override ends.
    for _ in 0..OPEN_AFTER_FAILURES {
        h.record_failure(0, &FailureClass::Terminal, "unparseable");
    }
    assert_eq!(h.admit(0), Admit::Filtered);
    // A success closes the breaker and forgets the streak.
    h.record(0, false);
    assert_eq!(h.admit(0), Admit::Attempt);
}

/// A latched target will never be dispatched again, so it cannot be the "healthy candidate" that
/// filters the only target left that could run.
#[test]
fn a_latched_target_is_not_a_candidate_for_the_empty_set_rule() {
    let h = TargetHealth::new(2, OPEN_AFTER_FAILURES);
    h.record_failure(
        0,
        &FailureClass::Refused(Refusal::ModelUnsupported),
        SEAT_REFUSAL,
    );
    for _ in 0..OPEN_AFTER_FAILURES {
        h.record_failure(1, &FailureClass::Transient, "timeout");
    }
    assert_eq!(h.admit(1), Admit::Override);
}
