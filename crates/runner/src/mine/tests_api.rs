//! A small stateful stand-in for the LightTrack API, for the offline end-to-end tests of
//! `spec propose | apply` and of `bench --spec` on a mined spec.
//!
//! It plays the read doors mining uses (events, labels, verdicts, outcome policies, replays, case
//! statistics), the doors a spec is upserted and run through (projects, rubrics, benchmarks,
//! runs, the gate), and one `http` target that answers every case with its `expected`. It is a
//! stub: what it proves is the runner's side of each exchange, not the server's.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_engine::EngineConfig;

use crate::bench_cmd::{run, BenchArgs};
use crate::cli::Cli;
use crate::compare::stub::serve_with;

#[derive(Default)]
pub(crate) struct MiniApi {
    pub(crate) events: Mutex<BTreeMap<String, Value>>,
    pub(crate) labels: Mutex<Vec<Value>>,
    pub(crate) scores: Mutex<Vec<Value>>,
    pub(crate) policies: Mutex<Vec<Value>>,
    /// Full `GET /v1/replays/{id}` bodies.
    pub(crate) replays: Mutex<Vec<Value>>,
    pub(crate) datasets: Mutex<BTreeMap<String, Vec<Value>>>,
    pub(crate) benchmarks: Mutex<Vec<Value>>,
    pub(crate) rubrics: Mutex<Vec<Value>>,
    pub(crate) runs: Mutex<Vec<Value>>,
    pub(crate) case_stats: Mutex<Option<Value>>,
    /// Every input the `http` target was asked.
    pub(crate) asked: Mutex<Vec<String>>,
}

const NOW: &str = "2026-12-14T00:00:00.000000000Z";

fn not_found(what: &str) -> (u16, Value) {
    (404, json!({ "error": format!("{what} not found") }))
}

impl MiniApi {
    fn find(list: &Mutex<Vec<Value>>, id: &str) -> Option<Value> {
        let list = list.lock().unwrap();
        list.iter().find(|v| v["id"] == json!(id)).cloned()
    }

    fn get(&self, route: &str) -> (u16, Value) {
        let parts: Vec<&str> = route.trim_start_matches("/v1/").split('/').collect();
        let out = match parts.as_slice() {
            ["events", id] => match self.events.lock().unwrap().get(*id) {
                Some(e) => e.clone(),
                None => return not_found("event"),
            },
            ["labels"] => json!({ "labels": *self.labels.lock().unwrap(), "next_cursor": null }),
            ["scores"] => json!(*self.scores.lock().unwrap()),
            ["projects", _, "outcome-policies"] => {
                json!({ "policies": *self.policies.lock().unwrap() })
            }
            ["projects", p, "benchmarks"] => {
                let all = self.benchmarks.lock().unwrap();
                json!(all
                    .iter()
                    .filter(|b| b["project_id"] == json!(p))
                    .collect::<Vec<_>>())
            }
            ["projects", _, "datasets", "versions"] => {
                let ds = self.datasets.lock().unwrap();
                json!(ds.keys().map(|id| json!({ "id": id })).collect::<Vec<_>>())
            }
            ["datasets", id, "items"] => {
                json!(self
                    .datasets
                    .lock()
                    .unwrap()
                    .get(*id)
                    .cloned()
                    .unwrap_or_default())
            }
            ["replays"] => {
                let all = self.replays.lock().unwrap();
                json!({ "replays": all.iter().map(|r| json!({
                    "id": r["id"], "aa": r["replay"]["aa"],
                    "transitions": r["replay"]["transitions"],
                })).collect::<Vec<_>>() })
            }
            ["replays", id] => match Self::find(&self.replays, id) {
                Some(r) => r,
                None => return not_found("replay"),
            },
            ["rubrics", id] => match Self::find(&self.rubrics, id) {
                Some(r) => r,
                None => return not_found("rubric"),
            },
            ["benchmarks", id] => match Self::find(&self.benchmarks, id) {
                Some(b) => b,
                None => return not_found("benchmark"),
            },
            ["benchmarks", id, "runs"] => {
                let all = self.runs.lock().unwrap();
                json!(all
                    .iter()
                    .filter(|r| r["benchmark_id"] == json!(id))
                    .collect::<Vec<_>>())
            }
            ["benchmarks", id, "case-stats"] => {
                self.case_stats.lock().unwrap().clone().unwrap_or_else(|| {
                    json!({ "benchmark_id": id, "runs_requested": 5, "runs": [],
                            "label_source": "any", "targets": [], "cases": [],
                            "counts": { "separating": 0, "hard": 0, "saturated": 0,
                                        "unclassified": 0, "judge_check": 0 } })
                })
            }
            ["benchmarks", _, "gate"] => {
                json!({ "judge_trust": { "trust": "not_applicable", "reasons": [] } })
            }
            _ => json!([]),
        };
        (200, out)
    }

    fn post(&self, route: &str, body: &Value) -> (u16, Value) {
        let parts: Vec<&str> = route.trim_start_matches("/v1/").split('/').collect();
        let out = match parts.as_slice() {
            // The target under test: it answers every case with the case's reference.
            ["/t", "echo"] | ["t", "echo"] => {
                let input = body["input"].as_str().unwrap_or("").to_string();
                self.asked.lock().unwrap().push(input);
                json!({ "output": body["expected"], "latency_ms": 5 })
            }
            ["projects", p, "rubrics"] => {
                let mut all = self.rubrics.lock().unwrap();
                let mut r = body.clone();
                r["id"] = json!(format!("rub-{}", all.len() + 1));
                r["project_id"] = json!(p);
                all.push(r.clone());
                r
            }
            ["projects", p, "benchmarks"] => {
                let mut all = self.benchmarks.lock().unwrap();
                let b = json!({
                    "id": format!("bench-{}", all.len() + 1), "project_id": p,
                    "name": body["name"], "rubric": "", "judge_model": body["judge_model"],
                    "target": body["targets"], "dataset": body["dataset"],
                    "rubric_id": body["rubric_id"], "baseline_score": body["baseline_score"],
                    "created_at": NOW,
                });
                all.push(b.clone());
                b
            }
            ["benchmark-runs"] => {
                let mut run = body.clone();
                if run["started_at"].is_null() {
                    run["started_at"] = json!(NOW);
                }
                self.runs.lock().unwrap().push(run.clone());
                run
            }
            _ => json!({}),
        };
        (200, out)
    }

    fn answer(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let route = path.split('?').next().unwrap_or(path);
        match method {
            "GET" => self.get(route),
            "POST" if route == "/t/echo" => self.post("t/echo", body),
            "POST" => self.post(route, body),
            _ => (200, Value::Null),
        }
    }
}

/// Start the stub; returns it with its base URL.
pub(crate) fn start() -> (Arc<MiniApi>, String) {
    let api = Arc::new(MiniApi::default());
    let a = api.clone();
    let base = serve_with(Arc::new(move |m, p, b| a.answer(m, p, b)));
    (api, base)
}

/// A `Cli` pointed at the stub. The subcommand is irrelevant: tests call the commands directly.
pub(crate) fn cli(base: &str) -> Cli {
    Cli::parse_from(["lt-runner", "--base", base, "--jobs", "1", "serve"])
}

/// A scratch directory of this test's own.
pub(crate) fn scratch(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lt-mine-{tag}-{}", lighttrack_core::new_id()));
    std::fs::create_dir_all(&d).expect("scratch dir");
    d
}

/// A deterministic spec with one `http` target (the stub's echo) and the given cases block.
pub(crate) fn spec_text(base: &str, cases: &str) -> String {
    format!(
        "# mined-spec fixture\nname: triage\nproject: lab\nrubric:\n  threshold: 1.0\n  \
         dimensions:\n    - {{ key: match, kind: exact, weight: 1 }}\ntargets:\n  - label: echo\n    \
         http: {base}/t/echo\n{cases}"
    )
}

/// `lt-runner bench --spec <file> --gate --report <file>` against the stub: the exit code and the
/// gate report (`null` when none was written).
pub(crate) fn gate(
    base: &str,
    spec_path: &str,
    baseline: Option<&str>,
    write_baseline: Option<&str>,
) -> (i32, Value) {
    // Held so a test elsewhere that points a provider at its own stub cannot change this run.
    let _env = EnvGuard::lock();
    let cli = cli(base);
    let http = crate::http::client().expect("client");
    let engine = EngineConfig {
        model: cli.model.clone(),
        ..EngineConfig::default()
    };
    let report = format!("{spec_path}.report.json");
    let _ = std::fs::remove_file(&report);
    let code = run(
        &cli,
        &http,
        &engine,
        &BenchArgs {
            benchmark: None,
            spec: Some(spec_path),
            samples: 1,
            gen_samples: 1,
            batch: 1,
            heal: false,
            gate: true,
            pairwise: false,
            baseline,
            write_baseline,
            report: Some(&report),
            report_md: None,
            project: None,
            store_answers: false,
            cases: None,
        },
    )
    .expect("bench runs");
    let text = std::fs::read_to_string(&report).unwrap_or_else(|_| "null".into());
    (code, serde_json::from_str(&text).expect("report json"))
}
