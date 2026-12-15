//! The Lab #1 world for the outcome-scored replay tests: the real issue-triage recording served
//! as traffic, the maintainers' labels as outcomes, and one loopback stub playing the LightTrack
//! API, the candidate endpoints and (for the side-by-side test) an OpenAI-shaped judge.
//!
//! Nothing here is invented: the served answers and the candidate's are rows of
//! `cases/issue-triage/lab1/recording.json`, and the outcomes are `case.json`'s `expected` labels.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_engine::EngineConfig;

use super::tests_select::event;
use super::{Finished, ReplayArgs};
use crate::cli::Cli;
use crate::compare::stub::serve_with;

pub(super) const OPUS: &str = "claude/opus@low";
pub(super) const SONNET: &str = "claude/sonnet@low";
/// The five issues opus triaged as the maintainers did and sonnet did not.
pub(super) const LOST: [&str; 5] = ["135245", "136255", "141198", "141434", "143043"];
/// The request the A/A endpoint answers differently from production.
pub(super) const AA_FLIP: &str = "141434";

fn fixture(name: &str) -> Value {
    let path = format!(
        "{}/../../cases/issue-triage/lab1/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).expect("lab fixture")).expect("json")
}

pub(super) fn event_id(item: &str) -> String {
    format!("lab-{item}")
}

/// What the stub holds and what it saw.
#[derive(Default)]
pub(super) struct World {
    pub(super) events: Mutex<Vec<Value>>,
    /// Event id → the outcomes reported against it.
    pub(super) outcomes: Mutex<BTreeMap<String, Vec<Value>>>,
    /// `target id` → item → the recorded answer.
    answers: BTreeMap<String, BTreeMap<String, String>>,
    pub(super) posts: Mutex<Vec<(String, Value)>>,
    pub(super) candidate_calls: Mutex<u32>,
    pub(super) judge_calls: Mutex<u32>,
    registered: Mutex<u32>,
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

    fn recorded(&self, target: &str, input: &str) -> String {
        let item = input.trim_start_matches("issue ");
        self.answers[target][item].clone()
    }

    /// `GET /v1/replays`, as the API projects it from the candidate-arm runs: newest first.
    fn replays(&self) -> Value {
        let mut rows: Vec<Value> = self
            .posted("/v1/benchmark-runs")
            .iter()
            .filter(|r| r["report"]["replay"]["arm"] == "candidate")
            .map(|r| {
                let b = &r["report"]["replay"];
                json!({ "id": r["id"], "scored_by": b["scored_by"], "aa": b["aa"],
                        "aa_floor": b["aa_floor"], "served_targets": b["served"]["targets"] })
            })
            .collect();
        rows.reverse();
        json!({ "replays": rows })
    }
}

fn policy() -> Value {
    json!({ "policies": [{
        "project_id": "p", "name": "github-labels", "version": 1,
        "created_at": "2026-12-01T00:00:00Z",
        "rule": {
            "schema": "lighttrack-outcome-policy/1",
            "signals": { "labels_applied": "reference" }, "settle_secs": 3600,
            "rubric_id": "rb-issue-triage", "dimension": "triage_correct",
            "reference": [
                { "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" },
                { "answer_ptr": "/sig", "ref_ptr": "/sigs", "op": "member_of" },
            ],
        },
    }] })
}

fn query(path: &str, key: &str) -> Option<String> {
    let q = path.split_once('?')?.1;
    q.split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.replace("%3A", ":"))
}

fn answer(world: &World, method: &str, path: &str, body: &Value) -> (u16, Value) {
    let route = path.split('?').next().unwrap_or(path);
    let out = match (method, route) {
        ("GET", "/v1/events") => json!(*world.events.lock().unwrap()),
        ("GET", "/v1/projects/p/outcome-policies") => policy(),
        ("GET", "/v1/outcomes") => {
            let subject = query(path, "subject").unwrap_or_default();
            let id = subject.trim_start_matches("event:");
            let rows = world.outcomes.lock().unwrap().get(id).cloned();
            json!({ "outcomes": rows.unwrap_or_default(), "next_cursor": null })
        }
        ("GET", "/v1/replays") => world.replays(),
        ("GET", "/v1/rubrics/rub-llm") => json!({
            "id": "rub-llm", "project_id": "p", "name": "plausible",
            "dimensions": [{ "key": "plausible", "description": "is the triage plausible",
                             "kind": "llm" }],
        }),
        ("GET", "/v1/judges/trust") => json!({ "trust": "unknown", "reasons": [] }),
        ("GET", _) => json!([]),
        ("POST", "/t/sonnet") | ("POST", "/t/opus") | ("POST", "/t/aa") => {
            *world.candidate_calls.lock().unwrap() += 1;
            let input = body["input"].as_str().unwrap_or("");
            let target = match route {
                "/t/sonnet" => SONNET,
                // The served configuration asked again: the same answer, except once.
                "/t/aa" if input == format!("issue {AA_FLIP}") => SONNET,
                _ => OPUS,
            };
            json!({ "output": world.recorded(target, input), "cost_usd": 0.002 })
        }
        // A judge that finds every triage plausible — the regressions it cannot see.
        ("POST", "/v1/chat/completions") => {
            *world.judge_calls.lock().unwrap() += 1;
            let verdict = json!({ "plausible": { "score": 1, "reasoning": "stub" } });
            json!({
                "choices": [{ "message": { "content": verdict.to_string() },
                              "finish_reason": "stop" }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 5 },
            })
        }
        ("POST", "/v1/replays") => {
            let mut n = world.registered.lock().unwrap();
            *n += 1;
            json!({ "replay_id": format!("rid-{n}"), "served_run_id": format!("sid-{n}"),
                    "benchmark_id": "bid", "project_id": "p", "name": body["name"],
                    "mode": "caller" })
        }
        ("POST", p) => {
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

/// The lab, running: the stub, and a runner pointed at it.
pub(super) struct Lab {
    pub(super) world: Arc<World>,
    pub(super) base: String,
    cli: Cli,
    http: reqwest::blocking::Client,
    engine: EngineConfig,
    _env: EnvGuard,
}

pub(super) struct Ran {
    pub(super) result: anyhow::Result<Finished>,
    pub(super) report: Value,
}

impl Ran {
    /// The `replay` block of a replay that must have succeeded.
    pub(super) fn block(&self) -> &Value {
        assert!(self.result.is_ok(), "replay failed: {:?}", self.result);
        &self.report["replay"]
    }
}

/// The traffic: every lab issue served by `served` (a recording target id), in fixture order.
pub(super) fn traffic(served: &str) -> Vec<Value> {
    let (case, recording) = (fixture("case.json"), fixture("recording.json"));
    let system = case["system_prompt"].as_str().expect("system prompt");
    let rows = recording["results"].as_array().expect("results");
    case["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| {
            let id = item["id"].as_str().expect("id");
            let row = rows
                .iter()
                .find(|r| r["item"] == id && r["target"] == served)
                .expect("a recorded answer");
            let ev = event(
                &event_id(id),
                json!({
                    "input": { "system": system,
                               "messages": [{ "role": "user", "content": format!("issue {id}") }] },
                    "output": row["output"],
                }),
            );
            serde_json::to_value(ev).expect("event json")
        })
        .collect()
}

impl Lab {
    /// A stub holding `events`, with the maintainers' labels as an outcome on each of them.
    pub(super) fn start(events: Vec<Value>, jobs: &str) -> Lab {
        let (case, recording) = (fixture("case.json"), fixture("recording.json"));
        let mut answers: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for r in recording["results"].as_array().expect("results") {
            let (target, item) = (r["target"].as_str().unwrap(), r["item"].as_str().unwrap());
            answers
                .entry(target.to_string())
                .or_default()
                .insert(item.to_string(), r["output"].as_str().unwrap().to_string());
        }
        let mut outcomes = BTreeMap::new();
        for item in case["items"].as_array().expect("items") {
            let id = event_id(item["id"].as_str().expect("id"));
            let o: lighttrack_core::Outcome = serde_json::from_value(json!({
                "id": format!("{id}-labels"), "project_id": "p",
                "subject": format!("event:{id}"), "signal": "labels_applied",
                "value": item["expected"], "source": "connector:github-labels",
                "observed_at": item["updated_at"],
            }))
            .expect("an outcome");
            outcomes.insert(id, vec![serde_json::to_value(o).expect("outcome json")]);
        }
        let world = Arc::new(World {
            events: Mutex::new(events),
            outcomes: Mutex::new(outcomes),
            answers,
            ..World::default()
        });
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
            jobs,
            "serve",
        ]);
        let engine = EngineConfig {
            model: cli.model.clone(),
            ..EngineConfig::default()
        };
        Lab {
            world,
            base,
            http: crate::http::client().expect("client"),
            cli,
            engine,
            _env: env,
        }
    }

    /// The defaults of a lab replay: outcome scoring discovered by `auto`, no judge, no ceiling.
    pub(super) fn args<'a>(&self, candidate: &'a str) -> ReplayArgs<'a> {
        ReplayArgs {
            project: "p",
            since: "7d",
            until: None,
            name: Some("issue-triage"),
            served: None,
            candidate: Some(candidate),
            system_prompt_file: None,
            system_prompt: None,
            n: 100,
            strategy: "recent",
            score_by: "auto",
            policy: None,
            rubric: None,
            aa: false,
            max_cost: 0.0,
            registered: None,
            report: None,
            report_md: None,
            store_answers: true,
        }
    }

    pub(super) fn endpoint(&self, which: &str) -> String {
        format!("{}/t/{which}", self.base)
    }

    pub(super) fn replay(&self, args: ReplayArgs<'_>) -> Ran {
        let n = self.world.posts.lock().unwrap().len();
        let out =
            std::env::temp_dir().join(format!("lt-lab-replay-{}-{n}.json", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let result = super::run(
            &self.cli,
            &self.http,
            &self.engine,
            &ReplayArgs {
                report: out.to_str(),
                ..args
            },
        );
        let report = std::fs::read_to_string(&out)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let _ = std::fs::remove_file(&out);
        Ran { result, report }
    }

    pub(super) fn job(&self, payload: Value) -> anyhow::Result<Value> {
        let p = serde_json::from_value(payload).expect("a replay_run payload");
        let ctl = crate::runctl::RunControl::inert();
        super::job(&self.cli, &self.http, &self.engine, p, &ctl)
    }
}

/// Event ids of the flips under `key` (`lost` / `gained`), sorted.
pub(super) fn flips(block: &Value, key: &str) -> Vec<String> {
    let mut ids: Vec<String> = block["flips"][key]
        .as_array()
        .expect("flips")
        .iter()
        .map(|f| f["event_id"].as_str().expect("event id").to_string())
        .collect();
    ids.sort();
    ids
}

pub(super) fn lost_events() -> Vec<String> {
    LOST.iter().map(|i| event_id(i)).collect()
}
