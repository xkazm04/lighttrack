//! `judge-forge` against a loopback stub that plays the API and an OpenAI-shaped judge.

use std::sync::Arc;

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_engine::EngineConfig;

use super::{run, summary, ForgeArgs};
use crate::cli::Cli;
use crate::compare::stub::{serve_routed, Posts, Requests};

/// The split's API surface and a judge that passes an answer exactly when it says `ZEBRA-OK`.
fn routes(method: &str, path: &str, body: &Value, posts: &Posts) -> Option<Value> {
    let path = path.split('?').next().unwrap_or(path);
    match (method, path) {
        ("GET", "/v1/label-splits/split-1") => Some(json!({
            "split": { "id": "split-1", "judge": "anthropic/stock", "rubric_id": "rub-llm" },
            "trials": [],
        })),
        ("GET", "/v1/label-splits/split-1/items") => Some(json!({
            "split_id": "split-1", "half": "train", "rubric_id": "rub-llm",
            "unservable": { "no_candidate": 0, "no_case": 0 },
            "items": [
                { "score_id": "s1", "case_key": "b:1", "input": "q1", "expected": "e", "candidate": "ZEBRA-OK one" },
                { "score_id": "s2", "case_key": "b:2", "input": "q2", "candidate": "nope" },
                { "score_id": "s3", "case_key": "b:3", "input": "q3", "candidate": "ZEBRA-OK three" },
            ],
        })),
        ("GET", "/v1/rubrics/rub-llm") => Some(json!({
            "id": "rub-llm", "project_id": "p", "name": "forge", "threshold": 0.5,
            "dimensions": [{ "key": "forge_ok", "description": "is the answer acceptable" }],
        })),
        ("POST", "/v1/chat/completions") => {
            let score = if body.to_string().contains("ZEBRA-OK") {
                1.0
            } else {
                0.0
            };
            let content =
                json!({ "forge_ok": { "score": score, "reasoning": "stub" } }).to_string();
            Some(json!({
                "choices": [{ "message": { "content": content }, "finish_reason": "stop" }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 5 },
            }))
        }
        ("POST", "/v1/judge-trials") => {
            posts.lock().unwrap().push((path.to_string(), body.clone()));
            Some(json!({
                "split_id": "split-1", "half": "train", "rubric_threshold": 0.5,
                "stock_on_same": { "threshold": 0.5, "n": 3, "kappa": 0.4 },
                "trials": [{ "id": "trial-1", "kind": "judge_model", "kappa": 1.0, "n": 3 }],
                "skipped": [],
            }))
        }
        _ => None,
    }
}

/// Acceptance: one verdict per train-half item, each the judge's own, and nothing else written.
#[test]
fn it_posts_one_verdict_per_train_item_and_only_that() {
    let mut env = EnvGuard::lock();
    let (posts, log): (Posts, Requests) = (Arc::default(), Arc::default());
    let base = serve_routed(posts.clone(), log.clone(), routes);
    env.set("OPENAI_API_KEY", "test-key")
        .set("LIGHTTRACK_OPENAI_BASE", &base);
    let cli = Cli::parse_from(["lt-runner", "--base", &base, "--jobs", "2", "serve"]);
    let http = crate::http::client().expect("client");
    let args = ForgeArgs {
        split: "split-1",
        judge: "openai/judge-x",
        project: Some("p"),
        samples: 1,
    };
    run(&cli, &http, &EngineConfig::default(), &args).expect("judge-forge");

    let posted = posts.lock().unwrap().clone();
    assert_eq!(posted.len(), 1, "one trial and no other write: {posted:?}");
    let (path, body) = &posted[0];
    assert_eq!(path, "/v1/judge-trials");
    assert_eq!(body["split_id"], "split-1");
    assert_eq!(body["judge"], "openai/judge-x");
    assert_eq!(body["project_id"], "p");
    assert_eq!(
        body["verdicts"],
        json!([
            { "score_id": "s1", "value": 1.0 },
            { "score_id": "s2", "value": 0.0 },
            { "score_id": "s3", "value": 1.0 },
        ]),
        "one verdict per item, in item order, each what the judge said"
    );
    // The stub's price book bills judge-x at $1 a token: 15 tokens a call, three calls.
    assert_eq!(body["cost_usd"], 45.0);
    let seen = log.lock().unwrap().clone();
    let judge_calls = seen
        .iter()
        .filter(|(_, p)| p == "/v1/chat/completions")
        .count();
    assert_eq!(judge_calls, 3, "{seen:?}");
}

#[test]
fn the_summary_puts_the_candidate_beside_the_stock_judge_on_the_same_items() {
    let resp = json!({
        "rubric_threshold": 0.8,
        "stock_on_same": { "kappa": 0.37, "kappa_lo": 0.04, "kappa_hi": 0.7 },
        "trials": [{ "id": "t1", "kappa": 0.512, "kappa_lo": 0.21, "kappa_hi": 0.8, "n": 60 }],
    });
    let out = summary(&resp, "anthropic/stock", "openai/gpt-x");
    assert!(
        out.contains("stock     anthropic/stock: kappa 0.370 (95% 0.04 to 0.70)"),
        "{out}"
    );
    assert!(
        out.contains("candidate openai/gpt-x: kappa 0.512 (95% 0.21 to 0.80)  (+0.142 vs stock)"),
        "{out}"
    );
    assert!(
        out.contains("on 60 item(s), the same for both. trial t1"),
        "{out}"
    );
    assert!(out.contains("never read on the sealed half"), "{out}");

    let none = summary(
        &json!({ "stock_on_same": { "kappa": 0.37 }, "trials": [] }),
        "s",
        "c",
    );
    assert!(none.contains("Nothing was stored"), "{none}");
}
