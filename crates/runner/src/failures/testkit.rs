//! A loopback stub that plays the routes the failure commands use, and an OpenAI-shaped model.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use clap::Parser;
use lighttrack_core::test_env::EnvGuard;
use lighttrack_core::Trace;
use serde_json::{json, Value};

use crate::cli::Cli;
use crate::compare::stub::serve_with;

pub(super) const MODEL: &str = "openai/reader-x";

/// A directory of this test's own, gone when the test is.
pub(super) struct TempDir(pub(super) PathBuf);

impl TempDir {
    pub(super) fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lt-failures-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        TempDir(dir)
    }

    pub(super) fn file(&self, name: &str) -> String {
        self.0.join(name).to_str().expect("utf-8 path").to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a model call answers: `(status, text)`.
pub(super) type Model = Box<dyn Fn(&str) -> (u16, String) + Send>;

pub(super) struct World {
    /// `GET /v1/traces/{id}` bodies, newest first.
    pub(super) traces: Vec<Value>,
    pub(super) lists: Vec<Value>,
    pub(super) annotations: Vec<Value>,
    pub(super) model: Model,
    /// Tokens every model call reports, at $1 a thousand.
    pub(super) tokens: u64,
    /// The status every write answers with.
    pub(super) write_status: u16,
    /// Every request but the model's, as `(method, path)`.
    pub(super) requests: Vec<(String, String)>,
    pub(super) posts: Vec<(String, Value)>,
    /// Every prompt the model was sent.
    pub(super) prompts: Vec<String>,
}

impl World {
    pub(super) fn new(model: impl Fn(&str) -> (u16, String) + Send + 'static) -> World {
        World {
            traces: Vec::new(),
            lists: Vec::new(),
            annotations: Vec::new(),
            model: Box::new(model),
            tokens: 100,
            write_status: 200,
            requests: Vec::new(),
            posts: Vec::new(),
            prompts: Vec::new(),
        }
    }

    fn answer(&mut self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        if path == "/v1/chat/completions" {
            let prompt = body["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["content"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let (status, text) = (self.model)(&prompt);
            self.prompts.push(prompt);
            return (
                status,
                json!({
                    "choices": [{ "message": { "content": text }, "finish_reason": "stop" }],
                    "usage": { "prompt_tokens": self.tokens, "completion_tokens": 0 },
                }),
            );
        }
        self.requests.push((method.into(), path.into()));
        let route = path.split('?').next().unwrap_or(path);
        if method == "POST" {
            if self.write_status != 200 {
                return (self.write_status, json!({ "error": "stub refuses writes" }));
            }
            self.posts.push((route.into(), body.clone()));
            let mut stored = body.clone();
            if route == "/v1/failure-taxonomies" {
                stored["id"] = json!("tax-new");
                stored["version"] = json!(self.lists.len() + 1);
            }
            return (200, stored);
        }
        match route {
            "/v1/prices" => (
                200,
                json!([{ "provider": "openai", "model": "reader-x",
                    "input_per_mtok": 1000.0, "output_per_mtok": 1000.0 }]),
            ),
            "/v1/traces" => (200, self.traces.iter().map(summary).collect()),
            "/v1/failure-taxonomies" => (200, json!({ "taxonomies": self.lists })),
            // One row a page, so a reader that ignores the cursor sees only the first.
            "/v1/trace-annotations" => {
                let at = path
                    .split_once("cursor=")
                    .map_or(0, |(_, c)| c.parse::<usize>().expect("cursor"));
                let rows: Vec<&Value> = self.annotations.iter().skip(at).take(1).collect();
                let mut body = json!({ "annotations": rows });
                if at + 1 < self.annotations.len() {
                    body["next_cursor"] = json!((at + 1).to_string());
                }
                (200, body)
            }
            _ => {
                let id = route.rsplit('/').next().unwrap_or("");
                let hit = |v: &&Value| v["trace_id"] == id || v["id"] == id;
                match self.traces.iter().chain(&self.lists).find(hit) {
                    Some(v) => (200, v.clone()),
                    None => (404, json!({})),
                }
            }
        }
    }
}

fn summary(t: &Value) -> Value {
    json!({
        "trace_id": t["trace_id"], "project_id": t["project_id"], "started_at": t["started_at"],
        "ended_at": t["ended_at"], "duration_ms": 1, "spans": 1, "cost_usd": 0.0,
        "input_tokens": 0, "output_tokens": 0, "total_tokens": 0, "errors": 0,
        "status": t["status"],
    })
}

/// A two-step trace of project `p` whose last answer is `said`, with an optional verdict on it.
pub(super) fn trace(id: &str, said: Option<&str>, pass: Option<bool>) -> Value {
    let event = |n: u32, output: Option<&str>| {
        let mut e = json!({
            "id": format!("{id}-e{n}"), "project_id": "p", "trace_id": id, "model": "m",
            "span_id": format!("{id}-s{n}"), "ts": format!("2026-01-01T00:00:0{n}Z"),
        });
        if let Some(o) = output {
            e["output"] = json!(o);
        }
        serde_json::from_value(e).expect("event")
    };
    let first = said.map(|_| "looking it up");
    let t = Trace::from_events(vec![event(1, first), event(2, said)]).expect("trace");
    let mut v = serde_json::to_value(t).expect("json");
    v["scores"] = pass.map_or(
        json!([]),
        |p| json!([{ "rubric": "r", "value": 0.0, "pass": p }]),
    );
    v
}

pub(super) fn list(id: &str, status: &str, keys: &[&str]) -> Value {
    json!({
        "id": id, "project_id": "p", "name": "main", "version": 1, "status": status,
        "created_at": "2026-01-01T00:00:00Z",
        "modes": keys.iter().map(|k| json!({
            "key": k, "title": k, "definition": format!("defines {k}"),
            "exclusions": [format!("never {k}")],
        })).collect::<Vec<_>>(),
    })
}

/// A running stub: the CLI pointed at it, and the environment that points the engine at it too.
pub(super) struct Rig {
    pub(super) world: Arc<Mutex<World>>,
    pub(super) cli: Cli,
    pub(super) http: reqwest::blocking::Client,
    pub(super) engine: lighttrack_engine::EngineConfig,
    pub(super) dir: TempDir,
    _env: EnvGuard,
}

impl Rig {
    pub(super) fn new(name: &str, max_cost: &str, world: World) -> Rig {
        let mut env = EnvGuard::lock();
        let world = Arc::new(Mutex::new(world));
        let shared = world.clone();
        let base = serve_with(Arc::new(move |m: &str, p: &str, b: &Value| {
            shared.lock().unwrap().answer(m, p, b)
        }));
        env.set("OPENAI_API_KEY", "test-key")
            .set("LIGHTTRACK_OPENAI_BASE", &base);
        Rig {
            world,
            cli: Cli::parse_from([
                "lt-runner",
                "--base",
                &base,
                "--jobs",
                "2",
                "--max-cost",
                max_cost,
                "serve",
            ]),
            http: crate::http::client().expect("client"),
            engine: Default::default(),
            dir: TempDir::new(name),
            _env: env,
        }
    }

    pub(super) fn with<T>(&self, f: impl FnOnce(&mut World) -> T) -> T {
        f(&mut self.world.lock().unwrap())
    }

    /// Model calls made so far.
    pub(super) fn calls(&self) -> usize {
        self.with(|w| w.prompts.len())
    }

    pub(super) fn posts(&self) -> Vec<(String, Value)> {
        self.with(|w| w.posts.clone())
    }
}
