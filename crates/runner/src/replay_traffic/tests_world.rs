//! The offline world `lt-runner replay` runs against in tests. One loopback stub plays the
//! LightTrack API (events, stored verdicts, the rubric, the trust endpoint, the three write doors),
//! the candidate — an `http` target — and an OpenAI-shaped judge, so the whole command runs through
//! its real code path. Split from `tests.rs` for size: this is the instrument, that is the cases.

use std::sync::{Arc, Mutex};

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_engine::EngineConfig;

use super::tests_select::event;
use super::{run, ReplayArgs};
use crate::cli::Cli;
use crate::compare::stub::serve_with;

pub(super) const SYSTEM: &str = "Classify the issue.";

/// What the stub holds and what it saw.
#[derive(Default)]
pub(super) struct World {
    pub(super) events: Mutex<Vec<Value>>,
    pub(super) stored_scores: Mutex<Vec<Value>>,
    pub(super) posts: Mutex<Vec<(String, Value)>>,
    pub(super) candidate_calls: Mutex<Vec<Value>>,
    pub(super) judge_calls: Mutex<u32>,
}

impl World {
    pub(super) fn posted(&self, path: &str) -> Vec<Value> {
        let posts = self.posts.lock().unwrap();
        posts
            .iter()
            .filter(|(p, _)| p == path)
            .map(|(_, b)| b.clone())
            .collect()
    }
}

/// The candidate: wrong on `lose`/`bad`, byte-identical to production on `same`, unreadable on
/// `boom`, otherwise right in its own words.
pub(super) fn candidate_answer(input: &str) -> Value {
    if input.contains("boom") {
        return json!({ "unexpected": true });
    }
    let output = if input.contains("lose") || input.contains("bad") {
        format!("ZZFAIL again: {input}")
    } else if input.contains("same") {
        format!("RIGHT: {input}")
    } else {
        format!("RIGHT (candidate): {input}")
    };
    json!({ "output": output, "cost_usd": 0.002, "latency_ms": 40 })
}

pub(super) fn answer(world: &World, method: &str, path: &str, body: &Value) -> (u16, Value) {
    let route = path.split('?').next().unwrap_or(path);
    let out = match (method, route) {
        ("GET", "/v1/events") => json!(*world.events.lock().unwrap()),
        ("GET", "/v1/scores") => json!(*world.stored_scores.lock().unwrap()),
        ("GET", "/v1/rubrics/rub-llm") => json!({
            "id": "rub-llm", "project_id": "p", "name": "correct",
            "dimensions": [{ "key": "correct", "description": "is the classification right",
                             "kind": "llm" }],
        }),
        ("GET", "/v1/judges/trust") => json!({
            "trust": "untrusted", "reasons": ["kappa_below_bar"],
            "label_source": "outcome:github-labels@v1",
        }),
        ("GET", _) => json!([]),
        ("POST", "/t/cand") => {
            world.candidate_calls.lock().unwrap().push(body.clone());
            candidate_answer(body["input"].as_str().unwrap_or(""))
        }
        // The judge fails an answer carrying the marker and passes every other.
        ("POST", "/v1/chat/completions") => {
            *world.judge_calls.lock().unwrap() += 1;
            let score = if body.to_string().contains("ZZFAIL") {
                0
            } else {
                1
            };
            let verdict = json!({ "correct": { "score": score, "reasoning": "stub" } });
            json!({
                "choices": [{ "message": { "content": verdict.to_string() },
                              "finish_reason": "stop" }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 5 },
            })
        }
        ("POST", "/v1/replays") => {
            world
                .posts
                .lock()
                .unwrap()
                .push((route.to_string(), body.clone()));
            json!({ "replay_id": "rid", "served_run_id": "sid", "benchmark_id": "bid",
                    "project_id": "p", "name": body["name"], "mode": "caller" })
        }
        ("POST", p) => {
            if p == "/v1/events" {
                world.events.lock().unwrap().push(body.clone());
            }
            world
                .posts
                .lock()
                .unwrap()
                .push((p.to_string(), body.clone()));
            json!({})
        }
        _ => Value::Null,
    };
    (200, out)
}

pub(super) fn ev(id: &str, user: &str, served: &str, patch: Value) -> Value {
    let mut patch = patch;
    patch["input"] = json!({ "system": SYSTEM,
                             "messages": [{ "role": "user", "content": user }] });
    patch["output"] = json!(served);
    serde_json::to_value(event(id, patch)).expect("event json")
}

/// Seven replayable requests and two that are not.
pub(super) fn traffic() -> Vec<Value> {
    vec![
        ev("e01", "keep a", "RIGHT: keep a", json!({})),
        ev("e02", "lose b", "RIGHT: lose b", json!({})),
        ev("e03", "gain c", "ZZFAIL: gain c", json!({})),
        ev("e04", "same d", "RIGHT: same d", json!({})),
        ev("e05", "boom e", "RIGHT: boom e", json!({})),
        ev("e06", "lose f", "RIGHT: lose f", json!({})),
        ev(
            "e07",
            "tools g",
            "RIGHT",
            json!({ "metadata": {
            "redaction": { "policy": "none" }, "gateway": { "tools": true } } }),
        ),
        ev(
            "e08",
            "hashed h",
            "RIGHT",
            json!({ "metadata": { "redaction": { "policy": "hash" } } }),
        ),
        ev("e09", "bad i", "ZZFAIL: bad i", json!({})),
    ]
}

/// A verdict online scoring already gave `e06` under this judge and rubric.
pub(super) fn stored_e06() -> Value {
    json!({ "id": "old-e06", "project_id": "p", "event_id": "e06", "rubric": "correct",
            "rubric_id": "rub-llm", "kind": "rubric", "value": 1.0, "max": 1.0, "pass": true,
            "scored_by": "openai/judge-x", "created_at": "2026-12-02T00:00:00.000000000Z" })
}

pub(super) struct Ran {
    pub(super) world: Arc<World>,
    pub(super) result: anyhow::Result<super::Finished>,
    pub(super) report: Value,
}

/// Run `lt-runner replay` against a fresh stub holding `events`.
pub(super) fn replay(events: Vec<Value>, stored: Vec<Value>, tag: &str) -> Ran {
    let world = Arc::new(World::default());
    *world.events.lock().unwrap() = events;
    *world.stored_scores.lock().unwrap() = stored;
    let w = world.clone();
    let base = serve_with(Arc::new(move |m, p, b| answer(&w, m, p, b)));
    let mut env = EnvGuard::lock();
    env.set("OPENAI_API_KEY", "test-key")
        .set("LIGHTTRACK_OPENAI_BASE", &base);
    let cli = Cli::parse_from([
        "lt-runner",
        "--base",
        &base,
        "--model",
        "openai/judge-x",
        "--jobs",
        "2",
        "serve",
    ]);
    let http = crate::http::client().expect("client");
    let engine = EngineConfig {
        model: cli.model.clone(),
        ..EngineConfig::default()
    };
    let out = std::env::temp_dir().join(format!("lt-replay-{tag}-{}.json", std::process::id()));
    let candidate = format!("{base}/t/cand");
    let result = run(
        &cli,
        &http,
        &engine,
        &ReplayArgs {
            project: "p",
            since: "7d",
            until: None,
            name: Some("triage"),
            served: None,
            candidate: Some(&candidate),
            system_prompt_file: None,
            system_prompt: None,
            n: 100,
            strategy: "recent",
            score_by: "auto",
            policy: None,
            rubric: Some("rub-llm"),
            aa: false,
            max_cost: 0.0,
            registered: None,
            report: out.to_str(),
            report_md: None,
            store_answers: true,
        },
    );
    let report = std::fs::read_to_string(&out)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let _ = std::fs::remove_file(&out);
    Ran {
        world,
        result,
        report,
    }
}
